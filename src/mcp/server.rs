//! MCP server implementation for cargo-ship.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{ServerCapabilities, ServerInfo};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::config::{Platform, ShipConfig, validate_all_hook_paths, validate_config};
use crate::pipeline::{PipelineEvent, ShipPipeline};

// ---------------------------------------------------------------------------
// Parameter types
// ---------------------------------------------------------------------------

/// Parameters for the `init` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct InitParams {
    /// Absolute path to the project directory containing Cargo.toml.
    pub project_dir: String,
}

/// Parameters for the `build` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BuildParams {
    /// Absolute path to the project directory containing Cargo.toml and Ship.toml.
    pub project_dir: String,
    /// Target platform: "macos", "windows", "linux", or "web". Defaults to current OS.
    pub platform: Option<String>,
}

/// Parameters for the `dry_run` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DryRunParams {
    /// Absolute path to the project directory containing Ship.toml.
    pub project_dir: String,
    /// Target platform: "macos", "windows", "linux", or "web". Defaults to current OS.
    pub platform: Option<String>,
}

/// Parameters for the `validate` tool.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ValidateParams {
    /// Absolute path to the project directory containing Ship.toml.
    pub project_dir: String,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn resolve_platform(platform: Option<&str>) -> Result<Platform, String> {
    match platform {
        Some(s) => match s.to_lowercase().as_str() {
            "macos" | "mac" | "darwin" => Ok(Platform::Macos),
            "windows" | "win" => Ok(Platform::Windows),
            "linux" => Ok(Platform::Linux),
            "web" | "wasm" => Ok(Platform::Web),
            other => Err(format!("unknown platform: {other}")),
        },
        None => Ok(detect_platform()),
    }
}

fn detect_platform() -> Platform {
    if cfg!(target_os = "macos") {
        Platform::Macos
    } else if cfg!(target_os = "windows") {
        Platform::Windows
    } else {
        Platform::Linux
    }
}

fn load_config(project_dir: &std::path::Path) -> Result<ShipConfig, String> {
    let path = project_dir.join("Ship.toml");
    if !path.exists() {
        return Err(format!(
            "Ship.toml not found at {}. Use the `init` tool to create one.",
            path.display()
        ));
    }
    let contents =
        std::fs::read_to_string(&path).map_err(|e| format!("failed to read Ship.toml: {e}"))?;
    let config: ShipConfig =
        toml::from_str(&contents).map_err(|e| format!("failed to parse Ship.toml: {e}"))?;
    Ok(config)
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

/// MCP server exposing cargo-ship's packaging pipeline as tools.
#[derive(Clone)]
pub struct CargoShipMcpServer {
    tool_router: ToolRouter<Self>,
}

impl CargoShipMcpServer {
    /// Create a new server instance.
    pub fn new() -> Self {
        Self {
            tool_router: Self::tool_router(),
        }
    }
}

impl Default for CargoShipMcpServer {
    fn default() -> Self {
        Self::new()
    }
}

#[tool_router]
impl CargoShipMcpServer {
    /// Initialize a Ship.toml configuration file in a project directory.
    /// Reads Cargo.toml for default values (name, version, description).
    #[tool(
        description = "Create a Ship.toml in a Rust project directory. Reads Cargo.toml for defaults."
    )]
    async fn init(&self, Parameters(params): Parameters<InitParams>) -> String {
        let project_dir = PathBuf::from(&params.project_dir);
        match crate::init::init_ship_toml(&project_dir) {
            Ok(result) => {
                format!(
                    "Created {} for {} v{}",
                    result.ship_toml_path.display(),
                    result.name,
                    result.version
                )
            }
            Err(e) => format!("Error: {e}"),
        }
    }

    /// Run the full build pipeline: compile → icons → bundle → sign → package.
    /// This is a long-running operation (may take minutes for large projects).
    #[tool(
        description = "Run the full cargo-ship pipeline (compile → icons → bundle → sign → package). Returns the list of produced artifacts."
    )]
    async fn build(&self, Parameters(params): Parameters<BuildParams>) -> String {
        let project_dir = PathBuf::from(&params.project_dir);

        let platform = match resolve_platform(params.platform.as_deref()) {
            Ok(p) => p,
            Err(e) => return format!("Error: {e}"),
        };

        let config = match load_config(&project_dir) {
            Ok(c) => c,
            Err(e) => return format!("Error: {e}"),
        };

        let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let log_cb = Arc::clone(&log);

        let pipeline = ShipPipeline::new(config)
            .project_dir(&project_dir)
            .on_progress(move |event: PipelineEvent| {
                if let Ok(mut entries) = log_cb.lock() {
                    entries.push(format!("{event}"));
                }
            });

        // Pipeline is synchronous and long-running — run on blocking thread.
        let result = tokio::task::spawn_blocking(move || pipeline.run(platform)).await;

        match result {
            Ok(Ok(outputs)) => {
                let mut lines = Vec::new();

                // Include progress log
                if let Ok(entries) = log.lock() {
                    for entry in entries.iter() {
                        lines.push(entry.clone());
                    }
                }

                lines.push(String::new());
                lines.push("Artifacts:".to_string());
                for output in &outputs {
                    let size_mb = output.size_bytes as f64 / 1_048_576.0;
                    lines.push(format!(
                        "  {} ({}) — {:.1} MB",
                        output.path.display(),
                        output.format,
                        size_mb
                    ));
                }
                lines.join("\n")
            }
            Ok(Err(e)) => {
                let mut lines = Vec::new();
                if let Ok(entries) = log.lock() {
                    for entry in entries.iter() {
                        lines.push(entry.clone());
                    }
                }
                lines.push(format!("\nError: {e}"));
                lines.join("\n")
            }
            Err(e) => format!("Internal error: task panicked: {e}"),
        }
    }

    /// Preview the pipeline steps that would run, without executing anything.
    #[tool(
        description = "Preview the pipeline steps for a project without running them. Shows stages, descriptions, and hooks."
    )]
    async fn dry_run(&self, Parameters(params): Parameters<DryRunParams>) -> String {
        let project_dir = PathBuf::from(&params.project_dir);

        let platform = match resolve_platform(params.platform.as_deref()) {
            Ok(p) => p,
            Err(e) => return format!("Error: {e}"),
        };

        let config = match load_config(&project_dir) {
            Ok(c) => c,
            Err(e) => return format!("Error: {e}"),
        };

        let pipeline = ShipPipeline::new(config);
        let steps = pipeline.dry_run(platform);

        let mut lines = vec![format!("Pipeline steps for {}:", platform.as_str())];
        for step in &steps {
            lines.push(format!("  {} — {}", step.stage, step.description));
            for hook in &step.hooks_after {
                lines.push(format!("    hook: {hook}"));
            }
        }
        lines.join("\n")
    }

    /// Validate a project's Ship.toml configuration and hook paths.
    #[tool(
        description = "Validate Ship.toml configuration: check for credential warnings, verify hook script paths exist and don't escape the project."
    )]
    async fn validate(&self, Parameters(params): Parameters<ValidateParams>) -> String {
        let project_dir = PathBuf::from(&params.project_dir);

        let config = match load_config(&project_dir) {
            Ok(c) => c,
            Err(e) => return format!("Error: {e}"),
        };

        let mut lines = Vec::new();

        // Config warnings (credentials in Ship.toml, etc.)
        let warnings = validate_config(&config);
        if warnings.is_empty() {
            lines.push("Configuration: OK".to_string());
        } else {
            lines.push("Configuration warnings:".to_string());
            for w in &warnings {
                lines.push(format!("  - {}", w.message));
            }
        }

        // Hook path validation
        match validate_all_hook_paths(&config, &project_dir) {
            Ok(()) => lines.push("Hook paths: OK".to_string()),
            Err(e) => lines.push(format!("Hook path error: {e}")),
        }

        lines.join("\n")
    }
}

// `router = self.tool_router`: as of rmcp 1.8 the attribute otherwise defaults
// to `Self::tool_router()`, rebuilding the router on every call and leaving the
// field we build in `new()` unread.
#[tool_handler(router = self.tool_router)]
impl ServerHandler for CargoShipMcpServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            "MCP server for cargo-ship, a Rust application packaging tool. \
             Tools: init (create Ship.toml), build (full pipeline), \
             dry_run (preview steps), validate (check config).",
        )
    }
}

use cargo_ship::config::{Platform, ShipConfig};
use cargo_ship::pipeline::{PipelineEvent, ShipPipeline};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process;

#[derive(Parser)]
#[command(name = "cargo-ship", version, about = "Build, bundle, sign, and distribute Rust applications")]
struct Cli {
    /// When invoked as `cargo ship`, cargo passes "ship" as the first arg.
    #[arg(hide = true)]
    _cargo_subcommand: Option<String>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the full build → bundle → sign → package pipeline.
    Build {
        /// Target platform (macos, windows, linux, web). Defaults to current OS.
        #[arg(short, long)]
        platform: Option<String>,

        /// Path to Ship.toml. Defaults to ./Ship.toml.
        #[arg(short, long)]
        config: Option<PathBuf>,

        /// Project directory (containing Cargo.toml). Defaults to current directory.
        #[arg(short = 'd', long)]
        project_dir: Option<PathBuf>,
    },

    /// Preview the pipeline steps without running anything.
    DryRun {
        /// Target platform.
        #[arg(short, long)]
        platform: Option<String>,

        /// Path to Ship.toml.
        #[arg(short, long)]
        config: Option<PathBuf>,
    },

    /// Initialize a Ship.toml in the current project.
    Init {
        /// Project directory.
        #[arg(short = 'd', long)]
        project_dir: Option<PathBuf>,
    },
}

fn main() {
    env_logger::init();

    let cli = Cli::parse();

    let result = match cli.command {
        Commands::Build {
            platform,
            config,
            project_dir,
        } => cmd_build(platform, config, project_dir),
        Commands::DryRun { platform, config } => cmd_dry_run(platform, config),
        Commands::Init { project_dir } => cmd_init(project_dir),
    };

    if let Err(e) = result {
        eprintln!("error: {e}");
        process::exit(1);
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

fn parse_platform(s: &str) -> Result<Platform, String> {
    match s.to_lowercase().as_str() {
        "macos" | "mac" | "darwin" => Ok(Platform::Macos),
        "windows" | "win" => Ok(Platform::Windows),
        "linux" => Ok(Platform::Linux),
        "web" | "wasm" => Ok(Platform::Web),
        other => Err(format!("unknown platform: {other}")),
    }
}

fn load_config(config_path: Option<PathBuf>, project_dir: &std::path::Path) -> Result<ShipConfig, Box<dyn std::error::Error>> {
    let path = config_path.unwrap_or_else(|| project_dir.join("Ship.toml"));

    if !path.exists() {
        return Err(format!(
            "Ship.toml not found at {}. Run `cargo ship init` to create one.",
            path.display()
        )
        .into());
    }

    let contents = std::fs::read_to_string(&path)?;
    let config: ShipConfig = toml::from_str(&contents)?;

    // Print config validation warnings
    let warnings = cargo_ship::config::validate_config(&config);
    for w in &warnings {
        eprintln!("warning: {}", w.message);
    }

    Ok(config)
}

fn cmd_build(
    platform: Option<String>,
    config_path: Option<PathBuf>,
    project_dir: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let project_dir = project_dir.unwrap_or_else(|| std::env::current_dir().expect("current dir"));
    let platform = match platform {
        Some(p) => parse_platform(&p)?,
        None => detect_platform(),
    };

    let config = load_config(config_path, &project_dir)?;

    println!("cargo-ship: building {} v{} for {}", config.package.name, config.package.version, platform.as_str());

    let pipeline = ShipPipeline::new(config)
        .project_dir(&project_dir)
        .on_progress(|event: PipelineEvent| {
            println!("{event}");
        });

    let outputs = pipeline.run(platform)?;

    println!();
    println!("Artifacts:");
    for output in &outputs {
        let size_mb = output.size_bytes as f64 / 1_048_576.0;
        println!(
            "  {} ({}) — {:.1} MB",
            output.path.display(),
            output.format,
            size_mb
        );
    }

    Ok(())
}

fn cmd_dry_run(
    platform: Option<String>,
    config_path: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let project_dir = std::env::current_dir()?;
    let platform = match platform {
        Some(p) => parse_platform(&p)?,
        None => detect_platform(),
    };

    let config = load_config(config_path, &project_dir)?;
    let pipeline = ShipPipeline::new(config);
    let steps = pipeline.dry_run(platform);

    println!("Pipeline steps for {}:", platform.as_str());
    for step in &steps {
        println!("  {} — {}", step.stage, step.description);
        for hook in &step.hooks_after {
            println!("    hook: {hook}");
        }
    }

    Ok(())
}

fn cmd_init(project_dir: Option<PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    let project_dir = project_dir.unwrap_or_else(|| std::env::current_dir().expect("current dir"));
    let ship_toml = project_dir.join("Ship.toml");

    if ship_toml.exists() {
        return Err("Ship.toml already exists".into());
    }

    // Try to read Cargo.toml for defaults
    let cargo_toml_path = project_dir.join("Cargo.toml");
    let (name, version, description) = if cargo_toml_path.exists() {
        let contents = std::fs::read_to_string(&cargo_toml_path)?;
        let doc: toml::Table = toml::from_str(&contents)?;
        let pkg = doc.get("package").and_then(|p| p.as_table());
        (
            pkg.and_then(|p| p.get("name")).and_then(|v| v.as_str()).unwrap_or("my-app").to_string(),
            pkg.and_then(|p| p.get("version")).and_then(|v| v.as_str()).unwrap_or("0.1.0").to_string(),
            pkg.and_then(|p| p.get("description")).and_then(|v| v.as_str()).map(String::from),
        )
    } else {
        ("my-app".into(), "0.1.0".into(), None)
    };

    let identifier = format!("com.example.{}", name.replace('_', "-"));
    let desc_line = description
        .map(|d| format!("description = \"{d}\"\n"))
        .unwrap_or_default();

    let content = format!(
        r#"[package]
name = "{name}"
version = "{version}"
identifier = "{identifier}"
{desc_line}
[icons]
# source = "assets/icon.png"  # Uncomment and point to a 1024x1024 PNG

# [macos]
# minimum-system-version = "12.0"
# category = "public.app-category.developer-tools"

# [hooks]
# post-compile = []
# post-bundle = []
"#
    );

    std::fs::write(&ship_toml, content)?;
    println!("Created {}", ship_toml.display());

    Ok(())
}

//! Pipeline orchestration — the core of cargo-ship.
//!
//! [`ShipPipeline`] is the programmatic API for running the full
//! compile → icons → bundle → sign → package pipeline. It can be driven
//! from the CLI (`cargo ship build`) or embedded as a library in tools
//! like lumina-builder.
//!
//! # CLI usage (internal)
//!
//! The CLI constructs a [`ShipPipeline`] from a parsed [`ShipConfig`] and
//! calls [`ShipPipeline::run`].
//!
//! # Library usage
//!
//! ```rust,ignore
//! use cargo_ship::config::{ShipConfig, Platform};
//! use cargo_ship::pipeline::{ShipPipeline, PipelineEvent};
//!
//! let config: ShipConfig = toml::from_str("[package]\nname = \"my-app\"\nversion = \"1.0.0\"\n").unwrap();
//!
//! let outputs = ShipPipeline::new(config)
//!     .project_dir("/path/to/my-app")
//!     .on_progress(|event| {
//!         println!("{event}");
//!     })
//!     .run(Platform::Macos)?;
//!
//! for output in &outputs {
//!     println!("Built: {} ({})", output.path.display(), output.format);
//! }
//! # Ok::<(), cargo_ship::error::ShipError>(())
//! ```

use crate::bundler;
use crate::compile;
use crate::config::{HookEnv, HookStage, Platform, ShipConfig};
use crate::error::ShipError;
use crate::hooks;
use crate::icons;
pub use crate::preflight::{
    PreflightReport, Requirement, RequirementStatus, preflight, preflight_all,
};
pub use crate::process::CancelToken;
use crate::process::ProgressCallback;
use crate::web::{self, WebBuildMode};
use crate::windows;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Pipeline
// ---------------------------------------------------------------------------

/// The main pipeline orchestrator.
///
/// Constructed from a [`ShipConfig`], optionally configured with a project
/// directory and progress callback, then executed with [`run`](Self::run).
pub struct ShipPipeline {
    config: ShipConfig,
    project_dir: Option<PathBuf>,
    progress: Option<ProgressCallback>,
    cancel_token: Option<CancelToken>,
}

impl ShipPipeline {
    /// Create a new pipeline from the given config.
    ///
    /// The config can be loaded from `Ship.toml` or constructed
    /// programmatically — no file on disk is required.
    pub fn new(config: ShipConfig) -> Self {
        Self {
            config,
            project_dir: None,
            progress: None,
            cancel_token: None,
        }
    }

    /// Set the project directory.
    ///
    /// This is the root of the Rust crate to build — the directory
    /// containing `Cargo.toml`. Defaults to the current working directory.
    pub fn project_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.project_dir = Some(dir.into());
        self
    }

    /// Register a progress callback.
    ///
    /// Called at each stage transition and on significant events (hook
    /// execution, subprocess output, etc.). Build tools use this to
    /// drive progress bars and log panels.
    pub fn on_progress<F>(mut self, cb: F) -> Self
    where
        F: Fn(PipelineEvent) + Send + Sync + 'static,
    {
        self.progress = Some(Arc::new(cb));
        self
    }

    /// Attach a cooperative [`CancelToken`] checked between stages and while
    /// waiting on child processes (`cargo`, `lipo`, `iconutil`, hooks).
    pub fn cancel_token(mut self, token: CancelToken) -> Self {
        self.cancel_token = Some(token);
        self
    }

    fn check_cancelled(&self) -> Result<(), crate::error::ShipError> {
        if let Some(ref tok) = self.cancel_token {
            tok.check()?;
        }
        Ok(())
    }

    /// Run the full pipeline for the given platform.
    ///
    /// Executes: compile → post-compile hooks → icons → pre-bundle hooks
    /// → bundle → post-bundle hooks → sign → post-sign hooks → package
    /// → post-package hooks.
    ///
    /// Returns the list of artifacts produced.
    pub fn run(&self, platform: Platform) -> Result<Vec<PackageOutput>, crate::error::ShipError> {
        self.check_cancelled()?;
        let cancel = self.cancel_token.as_ref();

        let project_dir = match self.project_dir.clone() {
            Some(dir) => dir,
            None => std::env::current_dir().map_err(|e| crate::error::ShipError::Config {
                message: format!("could not determine the current directory: {e}"),
            })?,
        };

        // Reject a bad build config, format, or category now rather than after
        // paying for a full release build.
        self.config.validate_build()?;
        bundler::validate_for(&self.config, platform)?;

        if platform == Platform::Web {
            return self.run_web(&project_dir);
        }

        // --- Stage 1: Compile ---
        self.check_cancelled()?;
        self.emit(PipelineEvent::StageStarted {
            stage: Stage::Compile,
            message: "Compiling with cargo build".into(),
        });

        let compile_output = compile::compile_with_cancel(
            &self.config,
            platform,
            &project_dir,
            &self.progress,
            cancel,
        )?;

        self.emit(PipelineEvent::StageCompleted {
            stage: Stage::Compile,
        });

        // Post-compile hooks
        self.check_cancelled()?;
        let mut hook_env = HookEnv::new(&self.config, platform, self.config.build.profile_name())
            .with_binary_path(&compile_output.binary_path)
            .with_target_triple(&compile_output.target_triple);
        hooks::run_hooks_with_cancel(
            &self.config.hooks,
            HookStage::PostCompile,
            platform,
            &hook_env,
            &project_dir,
            &self.progress,
            cancel,
        )?;

        // --- Stage 2: Icons ---
        self.check_cancelled()?;
        self.emit(PipelineEvent::StageStarted {
            stage: Stage::Icons,
            message: "Generating platform icons".into(),
        });

        let icon_output = icons::generate_icons_with_cancel(
            &self.config.icons,
            platform,
            &project_dir,
            &self.progress,
            cancel,
        )?;

        self.emit(PipelineEvent::StageCompleted {
            stage: Stage::Icons,
        });

        // Pre-bundle hooks
        self.check_cancelled()?;
        hooks::run_hooks_with_cancel(
            &self.config.hooks,
            HookStage::PreBundle,
            platform,
            &hook_env,
            &project_dir,
            &self.progress,
            cancel,
        )?;

        // --- Stage 3: Bundle ---
        self.check_cancelled()?;
        self.emit(PipelineEvent::StageStarted {
            stage: Stage::Bundle,
            message: format!("Bundling for {}", platform.as_str()),
        });

        let bundle_output = bundler::bundle(
            &self.config,
            platform,
            &compile_output.binary_path,
            &icon_output.icon_paths,
            &compile_output.target_triple,
            &project_dir,
            &self.progress,
        )?;

        self.emit(PipelineEvent::StageCompleted {
            stage: Stage::Bundle,
        });

        // Post-bundle hooks
        self.check_cancelled()?;
        if let Some(first_artifact) = bundle_output.artifacts.first() {
            hook_env = hook_env.with_bundle_path(first_artifact);
        }
        hooks::run_hooks_with_cancel(
            &self.config.hooks,
            HookStage::PostBundle,
            platform,
            &hook_env,
            &project_dir,
            &self.progress,
            cancel,
        )?;

        // --- Stage 4: Sign ---
        // macOS and Windows thumbprint/sign-command installer signing are handled
        // inside cargo-packager. Portable Windows `.exe` outputs — and `.pfx`
        // certificate-path signing on Windows — are signed here via signtool /
        // custom sign-command.
        self.check_cancelled()?;
        let win_signing = (platform == Platform::Windows)
            .then(|| windows::resolve_signing(self.config.windows.as_ref(), &project_dir));
        let sign_message = match win_signing.as_ref() {
            Some(s) if s.is_configured() => "Signing Windows artifacts",
            _ => "Code signing (handled by cargo-packager if configured)",
        };
        self.emit(PipelineEvent::StageStarted {
            stage: Stage::Sign,
            message: sign_message.into(),
        });
        if let Some(ref signing) = win_signing
            && signing.is_configured()
        {
            for (path, format) in bundle_output
                .artifacts
                .iter()
                .zip(bundle_output.formats.iter())
            {
                let needs_post_sign =
                    format.eq_ignore_ascii_case("exe") || signing.uses_certificate_path_only();
                if needs_post_sign {
                    windows::sign_artifact(
                        path,
                        &self.config.package.name,
                        signing,
                        &self.progress,
                        cancel,
                    )?;
                }
            }
        }
        self.emit(PipelineEvent::StageCompleted { stage: Stage::Sign });

        hooks::run_hooks_with_cancel(
            &self.config.hooks,
            HookStage::PostSign,
            platform,
            &hook_env,
            &project_dir,
            &self.progress,
            cancel,
        )?;

        // --- Stage 5: Package ---
        // Packaging (DMG, etc.) was also done in the bundle stage by cargo-packager
        // when formats like "dmg" are requested. This stage emits events and runs hooks.
        self.check_cancelled()?;
        self.emit(PipelineEvent::StageStarted {
            stage: Stage::Package,
            message: "Finalizing packages".into(),
        });

        // Build output list
        let mut outputs = Vec::new();
        for (path, format) in bundle_output
            .artifacts
            .iter()
            .zip(bundle_output.formats.iter())
        {
            let size_bytes = artifact_size_bytes(path).unwrap_or(0);
            outputs.push(PackageOutput {
                path: path.clone(),
                format: format.clone(),
                platform,
                size_bytes,
            });

            hook_env = hook_env.with_package_path(path);
        }

        self.emit(PipelineEvent::StageCompleted {
            stage: Stage::Package,
        });

        hooks::run_hooks_with_cancel(
            &self.config.hooks,
            HookStage::PostPackage,
            platform,
            &hook_env,
            &project_dir,
            &self.progress,
            cancel,
        )?;

        Ok(outputs)
    }

    /// Execute the Web/WASM + PWA pipeline (`Platform::Web`).
    fn run_web(&self, project_dir: &Path) -> Result<Vec<PackageOutput>, crate::error::ShipError> {
        let platform = Platform::Web;
        let cancel = self.cancel_token.as_ref();

        // --- Stage 1: Compile ---
        self.check_cancelled()?;
        let mode = web::detect_mode(project_dir, self.config.web.as_ref());
        let compile_msg = match mode {
            WebBuildMode::Trunk => "Compiling Web/WASM bundle with trunk",
            WebBuildMode::Manual => "Compiling Web/WASM bundle with cargo + wasm-bindgen",
        };
        self.emit(PipelineEvent::StageStarted {
            stage: Stage::Compile,
            message: compile_msg.into(),
        });

        let web_compile = web::compile_web(&self.config, project_dir, &self.progress, cancel)?;

        self.emit(PipelineEvent::StageCompleted {
            stage: Stage::Compile,
        });

        // Post-compile hooks
        self.check_cancelled()?;
        let mut hook_env = HookEnv::new(&self.config, platform, self.config.build.profile_name())
            .with_binary_path(&web_compile.dist_dir)
            .with_target_triple(web::WASM_TARGET_TRIPLE);
        hooks::run_hooks_with_cancel(
            &self.config.hooks,
            HookStage::PostCompile,
            platform,
            &hook_env,
            project_dir,
            &self.progress,
            cancel,
        )?;

        // --- Stage 2: Icons ---
        self.check_cancelled()?;
        self.emit(PipelineEvent::StageStarted {
            stage: Stage::Icons,
            message: "Generating web/PWA icons".into(),
        });

        let icon_output = icons::generate_icons_with_cancel(
            &self.config.icons,
            platform,
            project_dir,
            &self.progress,
            cancel,
        )?;

        self.emit(PipelineEvent::StageCompleted {
            stage: Stage::Icons,
        });

        // Pre-bundle hooks
        self.check_cancelled()?;
        hooks::run_hooks_with_cancel(
            &self.config.hooks,
            HookStage::PreBundle,
            platform,
            &hook_env,
            project_dir,
            &self.progress,
            cancel,
        )?;

        // --- Stage 3: Bundle (PWA manifest, icons, optional service worker) ---
        self.check_cancelled()?;
        self.emit(PipelineEvent::StageStarted {
            stage: Stage::Bundle,
            message: "Assembling PWA bundle".into(),
        });

        let size_bytes = web::assemble_pwa(
            &self.config,
            &web_compile.dist_dir,
            &icon_output.icon_paths,
            &self.progress,
        )?;

        self.emit(PipelineEvent::StageCompleted {
            stage: Stage::Bundle,
        });

        // Post-bundle hooks
        self.check_cancelled()?;
        hook_env = hook_env.with_bundle_path(&web_compile.dist_dir);
        hooks::run_hooks_with_cancel(
            &self.config.hooks,
            HookStage::PostBundle,
            platform,
            &hook_env,
            project_dir,
            &self.progress,
            cancel,
        )?;

        // --- Stage 4: Sign (not applicable for Web) ---
        self.check_cancelled()?;
        self.emit(PipelineEvent::StageStarted {
            stage: Stage::Sign,
            message: "Code signing not applicable for Web".into(),
        });
        self.emit(PipelineEvent::StageCompleted { stage: Stage::Sign });

        hooks::run_hooks_with_cancel(
            &self.config.hooks,
            HookStage::PostSign,
            platform,
            &hook_env,
            project_dir,
            &self.progress,
            cancel,
        )?;

        // --- Stage 5: Package ---
        self.check_cancelled()?;
        self.emit(PipelineEvent::StageStarted {
            stage: Stage::Package,
            message: "Finalizing Web/PWA bundle".into(),
        });

        let dist_dir = web_compile.dist_dir;
        let outputs = vec![PackageOutput {
            path: dist_dir.clone(),
            format: "web".into(),
            platform,
            size_bytes,
        }];
        hook_env = hook_env.with_package_path(&dist_dir);

        self.emit(PipelineEvent::StageCompleted {
            stage: Stage::Package,
        });

        hooks::run_hooks_with_cancel(
            &self.config.hooks,
            HookStage::PostPackage,
            platform,
            &hook_env,
            project_dir,
            &self.progress,
            cancel,
        )?;

        Ok(outputs)
    }

    /// Dry-run: return the steps that *would* execute without running anything.
    ///
    /// Useful for previewing the pipeline, debugging config, and testing.
    /// Build tools can use this to show a preview before the user commits.
    pub fn dry_run(&self, platform: Platform) -> Vec<PipelineStep> {
        if platform == Platform::Web {
            return self.dry_run_web();
        }

        let mut steps = Vec::new();

        let mut details = Vec::new();
        if let Some(pkg) = self.config.build.package() {
            details.push(format!("-p {pkg}"));
        }
        if let Some(example) = self.config.build.example() {
            details.push(format!("--example {example}"));
        }
        let profile = self.config.build.profile_name();
        if profile != "release" {
            details.push(format!("--profile {profile}"));
        }
        if self.config.build.no_default_features {
            details.push("--no-default-features".into());
        }
        if self.config.build.all_features {
            details.push("--all-features".into());
        }
        if !self.config.build.features.is_empty() {
            details.push(format!(
                "--features {}",
                self.config.build.features.join(",")
            ));
        }
        let compile_desc = if details.is_empty() {
            "Compile with cargo build".to_string()
        } else {
            format!("Compile with cargo build ({})", details.join(" "))
        };

        steps.push(PipelineStep {
            stage: Stage::Compile,
            description: compile_desc,
            hooks_after: self
                .config
                .hooks
                .resolve(HookStage::PostCompile, platform)
                .to_vec(),
        });

        steps.push(PipelineStep {
            stage: Stage::Icons,
            description: "Generate platform icons from source PNG".into(),
            hooks_after: Vec::new(),
        });

        steps.push(PipelineStep {
            stage: Stage::Bundle,
            description: format!("Bundle for {}", platform.as_str()),
            hooks_after: self
                .config
                .hooks
                .resolve(HookStage::PostBundle, platform)
                .to_vec(),
        });

        steps.push(PipelineStep {
            stage: Stage::Sign,
            description: "Code signing".into(),
            hooks_after: self
                .config
                .hooks
                .resolve(HookStage::PostSign, platform)
                .to_vec(),
        });

        steps.push(PipelineStep {
            stage: Stage::Package,
            description: "Create distributable package".into(),
            hooks_after: self
                .config
                .hooks
                .resolve(HookStage::PostPackage, platform)
                .to_vec(),
        });

        steps
    }

    fn dry_run_web(&self) -> Vec<PipelineStep> {
        let platform = Platform::Web;
        let project_dir = self
            .project_dir
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));

        let web_cfg = self.config.web.as_ref();
        let mode = web::detect_mode(&project_dir, web_cfg);
        let optimize = web_cfg.is_none_or(|w| w.optimize);
        let service_worker = web_cfg.is_some_and(|w| w.service_worker);
        let out_dir = web::output_dir(&project_dir);

        let compile_desc = match mode {
            WebBuildMode::Trunk => "Compile WASM bundle with trunk build --release".into(),
            WebBuildMode::Manual if optimize => {
                "Compile WASM with cargo build + wasm-bindgen + wasm-opt".into()
            }
            WebBuildMode::Manual => "Compile WASM with cargo build + wasm-bindgen".into(),
        };

        let bundle_desc = if service_worker {
            "Assemble PWA bundle (manifest.json, service worker sw.js, icons)".into()
        } else {
            "Assemble PWA bundle (manifest.json, icons)".into()
        };

        vec![
            PipelineStep {
                stage: Stage::Compile,
                description: compile_desc,
                hooks_after: self
                    .config
                    .hooks
                    .resolve(HookStage::PostCompile, platform)
                    .to_vec(),
            },
            PipelineStep {
                stage: Stage::Icons,
                description: "Generate web/PWA icons (192x192, 512x512, 32x32 favicon)".into(),
                hooks_after: Vec::new(),
            },
            PipelineStep {
                stage: Stage::Bundle,
                description: bundle_desc,
                hooks_after: self
                    .config
                    .hooks
                    .resolve(HookStage::PostBundle, platform)
                    .to_vec(),
            },
            PipelineStep {
                stage: Stage::Sign,
                description: "Code signing skipped (not applicable for Web)".into(),
                hooks_after: self
                    .config
                    .hooks
                    .resolve(HookStage::PostSign, platform)
                    .to_vec(),
            },
            PipelineStep {
                stage: Stage::Package,
                description: format!("Emit Web/PWA bundle at {}", out_dir.display()),
                hooks_after: self
                    .config
                    .hooks
                    .resolve(HookStage::PostPackage, platform)
                    .to_vec(),
            },
        ]
    }

    /// Emit a progress event if a callback is registered.
    #[allow(dead_code)] // Used once pipeline stages are implemented
    fn emit(&self, event: PipelineEvent) {
        if let Some(cb) = &self.progress {
            cb(event);
        }
    }
}

// ---------------------------------------------------------------------------
// Pipeline stages
// ---------------------------------------------------------------------------

/// A named pipeline stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    /// `cargo build` (+ universal binary merge on macOS).
    Compile,
    /// Icon generation from source PNG.
    Icons,
    /// Platform bundle creation (via cargo-packager).
    Bundle,
    /// Code signing (codesign / signtool).
    Sign,
    /// Final packaging (DMG / NSIS / deb / AppImage).
    Package,
}

impl Stage {
    /// Returns a fractional progress value (0.0–1.0) for UI progress bars.
    pub fn progress_fraction(self) -> f32 {
        match self {
            Stage::Compile => 0.0,
            Stage::Icons => 0.2,
            Stage::Bundle => 0.4,
            Stage::Sign => 0.7,
            Stage::Package => 0.9,
        }
    }
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Stage::Compile => write!(f, "Compiling"),
            Stage::Icons => write!(f, "Generating icons"),
            Stage::Bundle => write!(f, "Bundling"),
            Stage::Sign => write!(f, "Signing"),
            Stage::Package => write!(f, "Packaging"),
        }
    }
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

/// Events emitted during pipeline execution.
///
/// Consumers (CLI, GUI tools) use these to drive progress indicators,
/// log panels, and status messages.
#[derive(Debug, Clone)]
pub enum PipelineEvent {
    /// A pipeline stage is starting.
    StageStarted {
        /// Which stage is starting.
        stage: Stage,
        /// Human-readable description of what's about to happen.
        message: String,
    },

    /// A pipeline stage completed successfully.
    StageCompleted {
        /// Which stage completed.
        stage: Stage,
    },

    /// A user-defined hook is starting.
    HookStarted {
        /// Which pipeline transition this hook belongs to.
        hook_stage: HookStage,
        /// The command being executed.
        command: String,
    },

    /// A user-defined hook completed.
    HookCompleted {
        /// Which pipeline transition this hook belongs to.
        hook_stage: HookStage,
        /// The command that ran.
        command: String,
        /// Exit code (0 = success).
        exit_code: i32,
    },

    /// Subprocess output (stdout or stderr) from a build step or hook.
    Output {
        /// The line of output.
        line: String,
        /// Whether this came from stderr.
        is_stderr: bool,
    },

    /// A non-fatal warning.
    Warning {
        /// Human-readable warning message.
        message: String,
    },
}

impl fmt::Display for PipelineEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PipelineEvent::StageStarted { stage, .. } => write!(f, "▶ {stage}"),
            PipelineEvent::StageCompleted { stage } => write!(f, "✓ {stage}"),
            PipelineEvent::HookStarted { command, .. } => write!(f, "  hook: {command}"),
            PipelineEvent::HookCompleted {
                command, exit_code, ..
            } => {
                write!(f, "  hook: {command} (exit {exit_code})")
            }
            PipelineEvent::Output { line, is_stderr } => {
                if *is_stderr {
                    write!(f, "  stderr: {line}")
                } else {
                    write!(f, "  {line}")
                }
            }
            PipelineEvent::Warning { message } => write!(f, "  ⚠ {message}"),
        }
    }
}

// ---------------------------------------------------------------------------
// Outputs
// ---------------------------------------------------------------------------

/// A distributable artifact produced by the pipeline.
#[derive(Debug, Clone)]
pub struct PackageOutput {
    /// Absolute path to the artifact on disk.
    pub path: PathBuf,

    /// Human-readable format name (e.g. "dmg", "nsis", "deb", "appimage").
    pub format: String,

    /// Platform this artifact targets.
    pub platform: Platform,

    /// Total size in bytes (for bundle directories such as `.app` or web output,
    /// the recursive sum of regular files inside).
    pub size_bytes: u64,
}

/// A single step in the pipeline, as returned by [`ShipPipeline::dry_run`].
#[derive(Debug, Clone)]
pub struct PipelineStep {
    /// Which stage this step belongs to.
    pub stage: Stage,

    /// Human-readable description of what this step does.
    pub description: String,

    /// Hook commands that would run after this stage.
    pub hooks_after: Vec<String>,
}

/// Compute the total size in bytes of an artifact on disk.
///
/// Regular files return their byte length. Directories (such as macOS `.app`
/// bundles or web `dist/` trees) return the recursive sum of regular files
/// inside them rather than the directory inode size.
pub(crate) fn artifact_size_bytes(path: &Path) -> Result<u64, ShipError> {
    let meta = fs::metadata(path).map_err(|e| ShipError::Io {
        path: Some(path.to_path_buf()),
        source: e,
    })?;
    if meta.is_dir() {
        dir_size_bytes(path)
    } else {
        Ok(meta.len())
    }
}

/// Recursively compute the total size in bytes of all regular files under `dir`.
///
/// Uses `DirEntry::file_type()` (non-following) so symlinks inside macOS
/// framework bundles are neither double-counted nor traversed into cycles.
pub(crate) fn dir_size_bytes(dir: &Path) -> Result<u64, ShipError> {
    let mut total = 0u64;
    let entries = fs::read_dir(dir).map_err(|e| ShipError::Io {
        path: Some(dir.to_path_buf()),
        source: e,
    })?;

    for entry in entries {
        let entry = entry.map_err(|e| ShipError::Io {
            path: Some(dir.to_path_buf()),
            source: e,
        })?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|e| ShipError::Io {
            path: Some(path.clone()),
            source: e,
        })?;

        if file_type.is_dir() {
            total = total.saturating_add(dir_size_bytes(&path)?);
        } else if file_type.is_file() {
            let meta = entry.metadata().map_err(|e| ShipError::Io {
                path: Some(path),
                source: e,
            })?;
            total = total.saturating_add(meta.len());
        }
    }

    Ok(total)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn artifact_size_bytes_returns_regular_file_length() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("app.dmg");
        fs::write(&file, vec![0u8; 1234]).unwrap();

        assert_eq!(artifact_size_bytes(&file).unwrap(), 1234);
    }

    #[test]
    fn artifact_size_bytes_sums_nested_bundle_directory() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Music Visualizer.app");
        let macos = app.join("Contents").join("MacOS");
        let resources = app.join("Contents").join("Resources");
        fs::create_dir_all(&macos).unwrap();
        fs::create_dir_all(&resources).unwrap();

        fs::write(app.join("Contents").join("Info.plist"), vec![0u8; 100]).unwrap();
        fs::write(macos.join("music-visualizer"), vec![0u8; 250]).unwrap();
        fs::write(resources.join("icon.icns"), vec![0u8; 50]).unwrap();

        assert_eq!(artifact_size_bytes(&app).unwrap(), 400);
    }

    #[cfg(unix)]
    #[test]
    fn dir_size_bytes_skips_symlinks_without_double_counting_or_looping() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let real_file = dir.path().join("binary");
        fs::write(&real_file, vec![0u8; 300]).unwrap();

        // Symlink to an existing file (must not double-count) and cyclic dir symlink.
        symlink(&real_file, dir.path().join("binary-link")).unwrap();
        symlink(dir.path(), dir.path().join("self-loop")).unwrap();

        assert_eq!(dir_size_bytes(dir.path()).unwrap(), 300);
    }
}

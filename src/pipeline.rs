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

    fn check_cancelled(&self) -> Result<(), ShipError> {
        if let Some(ref tok) = self.cancel_token {
            tok.check()?;
        }
        Ok(())
    }

    /// Execute one pipeline stage: check cancellation, emit `StageStarted`,
    /// run `work`, and emit `StageCompleted` on success.
    fn run_stage<T, F>(
        &self,
        stage: Stage,
        message: impl Into<String>,
        work: F,
    ) -> Result<T, ShipError>
    where
        F: FnOnce() -> Result<T, ShipError>,
    {
        self.check_cancelled()?;
        self.emit(PipelineEvent::StageStarted {
            stage,
            message: message.into(),
        });
        let result = work()?;
        self.emit(PipelineEvent::StageCompleted { stage });
        Ok(result)
    }

    /// Check cancellation and execute hooks for `stage`.
    fn run_hooks(
        &self,
        stage: HookStage,
        platform: Platform,
        hook_env: &HookEnv,
        project_dir: &Path,
    ) -> Result<(), ShipError> {
        self.check_cancelled()?;
        hooks::run_hooks_with_cancel(
            &self.config.hooks,
            stage,
            platform,
            hook_env,
            project_dir,
            &self.progress,
            self.cancel_token.as_ref(),
        )
    }

    /// Run the full pipeline for the given platform.
    ///
    /// Executes: compile → post-compile hooks → icons → pre-bundle hooks
    /// → bundle → post-bundle hooks → sign → post-sign hooks → package
    /// → post-package hooks.
    ///
    /// Returns the list of artifacts produced.
    pub fn run(&self, platform: Platform) -> Result<Vec<PackageOutput>, ShipError> {
        self.check_cancelled()?;
        let cancel = self.cancel_token.as_ref();

        let project_dir = match self.project_dir.clone() {
            Some(dir) => dir,
            None => std::env::current_dir().map_err(|e| ShipError::Config {
                message: format!("could not determine the current directory: {e}"),
            })?,
        };

        // Reject a bad build config, format, or category now rather than after
        // paying for a full release build.
        self.config.validate_build()?;
        bundler::validate_for(&self.config, platform)?;

        let is_web = platform == Platform::Web;

        // --- Stage 1: Compile ---
        let compile_msg = if is_web {
            match web::detect_mode(&project_dir, self.config.web.as_ref()) {
                WebBuildMode::Trunk => "Compiling Web/WASM bundle with trunk",
                WebBuildMode::Manual => "Compiling Web/WASM bundle with cargo + wasm-bindgen",
            }
        } else {
            "Compiling with cargo build"
        };
        let compiled = self.run_stage(Stage::Compile, compile_msg, || {
            if is_web {
                let web_compile =
                    web::compile_web(&self.config, &project_dir, &self.progress, cancel)?;
                Ok(CompiledTarget::Web(web_compile.dist_dir))
            } else {
                let native = compile::compile_with_cancel(
                    &self.config,
                    platform,
                    &project_dir,
                    &self.progress,
                    cancel,
                )?;
                Ok(CompiledTarget::Native(native))
            }
        })?;

        let mut hook_env = HookEnv::new(&self.config, platform, self.config.build.profile_name())
            .with_binary_path(compiled.hook_binary_path())
            .with_target_triple(compiled.target_triple());
        self.run_hooks(HookStage::PostCompile, platform, &hook_env, &project_dir)?;

        // --- Stage 2: Icons ---
        let icons_msg = if is_web {
            "Generating web/PWA icons"
        } else {
            "Generating platform icons"
        };
        let icon_output = self.run_stage(Stage::Icons, icons_msg, || {
            icons::generate_icons_with_cancel(
                &self.config.icons,
                platform,
                &project_dir,
                &self.progress,
                cancel,
            )
        })?;

        self.run_hooks(HookStage::PreBundle, platform, &hook_env, &project_dir)?;

        // --- Stage 3: Bundle ---
        let bundle_msg = if is_web {
            "Assembling PWA bundle".to_string()
        } else {
            format!("Bundling for {}", platform.as_str())
        };
        let bundled = self.run_stage(Stage::Bundle, bundle_msg, || match compiled {
            CompiledTarget::Web(dist_dir) => {
                let size_bytes = web::assemble_pwa(
                    &self.config,
                    &dist_dir,
                    &icon_output.icon_paths,
                    &self.progress,
                )?;
                Ok(vec![BundledArtifact {
                    path: dist_dir,
                    format: "web".into(),
                    size_bytes: Some(size_bytes),
                }])
            }
            CompiledTarget::Native(compile_output) => {
                let bundle_output = bundler::bundle(
                    &self.config,
                    platform,
                    &compile_output.binary_path,
                    &icon_output.icon_paths,
                    &compile_output.target_triple,
                    &project_dir,
                    &self.progress,
                )?;
                Ok(bundle_output
                    .artifacts
                    .into_iter()
                    .zip(bundle_output.formats)
                    .map(|(path, format)| BundledArtifact {
                        path,
                        format,
                        size_bytes: None,
                    })
                    .collect())
            }
        })?;

        if let Some(first_artifact) = bundled.first() {
            hook_env = hook_env.with_bundle_path(&first_artifact.path);
        }
        self.run_hooks(HookStage::PostBundle, platform, &hook_env, &project_dir)?;

        // --- Stage 4: Sign ---
        // macOS and Windows thumbprint/sign-command installer signing are handled
        // inside cargo-packager. Portable Windows `.exe` outputs — and `.pfx`
        // certificate-path signing on Windows — are signed here via signtool /
        // custom sign-command. Web does not use code signing.
        let win_signing = (platform == Platform::Windows)
            .then(|| windows::resolve_signing(self.config.windows.as_ref(), &project_dir));
        let sign_message = if is_web {
            "Code signing not applicable for Web"
        } else if win_signing
            .as_ref()
            .is_some_and(windows::ResolvedWindowsSigning::is_configured)
        {
            "Signing Windows artifacts"
        } else {
            "Code signing (handled by cargo-packager if configured)"
        };
        self.run_stage(Stage::Sign, sign_message, || {
            if let Some(ref signing) = win_signing
                && signing.is_configured()
            {
                for item in &bundled {
                    let needs_post_sign = item.format.eq_ignore_ascii_case("exe")
                        || signing.uses_certificate_path_only();
                    if needs_post_sign {
                        windows::sign_artifact(
                            &item.path,
                            &self.config.package.name,
                            signing,
                            &self.progress,
                            cancel,
                        )?;
                    }
                }
            }
            Ok(())
        })?;

        self.run_hooks(HookStage::PostSign, platform, &hook_env, &project_dir)?;

        // --- Stage 5: Package ---
        // Packaging (DMG, etc.) was also done in the bundle stage by cargo-packager
        // when formats like "dmg" are requested. This stage computes sizes, emits
        // events, and runs post-package hooks.
        let package_msg = if is_web {
            "Finalizing Web/PWA bundle"
        } else {
            "Finalizing packages"
        };
        let outputs = self.run_stage(Stage::Package, package_msg, || {
            Ok(bundled
                .into_iter()
                .map(|item| {
                    let size_bytes = item
                        .size_bytes
                        .unwrap_or_else(|| artifact_size_bytes(&item.path).unwrap_or(0));
                    PackageOutput {
                        path: item.path,
                        format: item.format,
                        platform,
                        size_bytes,
                    }
                })
                .collect::<Vec<_>>())
        })?;

        for output in &outputs {
            hook_env = hook_env.with_package_path(&output.path);
        }
        self.run_hooks(HookStage::PostPackage, platform, &hook_env, &project_dir)?;

        Ok(outputs)
    }

    /// Dry-run: return the steps that *would* execute without running anything.
    ///
    /// Useful for previewing the pipeline, debugging config, and testing.
    /// Build tools can use this to show a preview before the user commits.
    pub fn dry_run(&self, platform: Platform) -> Vec<PipelineStep> {
        let [
            compile_desc,
            icons_desc,
            bundle_desc,
            sign_desc,
            package_desc,
        ] = if platform == Platform::Web {
            self.web_dry_run_descriptions()
        } else {
            self.native_dry_run_descriptions(platform)
        };

        let step =
            |stage: Stage, description: String, hook_stage: Option<HookStage>| PipelineStep {
                stage,
                description,
                hooks_after: hook_stage
                    .map(|hs| self.config.hooks.resolve(hs, platform).to_vec())
                    .unwrap_or_default(),
            };

        vec![
            step(Stage::Compile, compile_desc, Some(HookStage::PostCompile)),
            step(Stage::Icons, icons_desc, None),
            step(Stage::Bundle, bundle_desc, Some(HookStage::PostBundle)),
            step(Stage::Sign, sign_desc, Some(HookStage::PostSign)),
            step(Stage::Package, package_desc, Some(HookStage::PostPackage)),
        ]
    }

    fn native_dry_run_descriptions(&self, platform: Platform) -> [String; 5] {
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

        [
            compile_desc,
            "Generate platform icons from source PNG".into(),
            format!("Bundle for {}", platform.as_str()),
            "Code signing".into(),
            "Create distributable package".into(),
        ]
    }

    fn web_dry_run_descriptions(&self) -> [String; 5] {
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

        [
            compile_desc,
            "Generate web/PWA icons (192x192, 512x512, 32x32 favicon)".into(),
            bundle_desc,
            "Code signing skipped (not applicable for Web)".into(),
            format!("Emit Web/PWA bundle at {}", out_dir.display()),
        ]
    }

    /// Emit a progress event if a callback is registered.
    fn emit(&self, event: PipelineEvent) {
        if let Some(cb) = &self.progress {
            cb(event);
        }
    }
}

enum CompiledTarget {
    Native(compile::CompileOutput),
    Web(PathBuf),
}

impl CompiledTarget {
    fn hook_binary_path(&self) -> &Path {
        match self {
            Self::Native(out) => &out.binary_path,
            Self::Web(dist_dir) => dist_dir,
        }
    }

    fn target_triple(&self) -> &str {
        match self {
            Self::Native(out) => &out.target_triple,
            Self::Web(_) => web::WASM_TARGET_TRIPLE,
        }
    }
}

struct BundledArtifact {
    path: PathBuf,
    format: String,
    size_bytes: Option<u64>,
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

impl fmt::Display for PackageOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let size_mb = self.size_bytes as f64 / 1_048_576.0;
        write!(
            f,
            "{} ({}) — {:.1} MB",
            self.path.display(),
            self.format,
            size_mb
        )
    }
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

/// Format the steps returned by [`ShipPipeline::dry_run`] for CLI or MCP display.
pub fn format_dry_run(platform: Platform, steps: &[PipelineStep]) -> String {
    let mut lines = vec![format!("Pipeline steps for {}:", platform.as_str())];
    for step in steps {
        lines.push(format!("  {} — {}", step.stage, step.description));
        for hook in &step.hooks_after {
            lines.push(format!("    hook: {hook}"));
        }
    }
    lines.join("\n")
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

    #[test]
    fn format_dry_run_and_package_output_display() {
        let steps = vec![
            PipelineStep {
                stage: Stage::Compile,
                description: "Compile with cargo build".into(),
                hooks_after: vec!["scripts/post.sh".into()],
            },
            PipelineStep {
                stage: Stage::Icons,
                description: "Generate icons".into(),
                hooks_after: Vec::new(),
            },
        ];
        let rendered = format_dry_run(Platform::Macos, &steps);
        assert_eq!(
            rendered,
            "Pipeline steps for macos:\n  Compiling — Compile with cargo build\n    hook: scripts/post.sh\n  Generating icons — Generate icons"
        );

        let output = PackageOutput {
            path: PathBuf::from("/tmp/App.dmg"),
            format: "Dmg".into(),
            platform: Platform::Macos,
            size_bytes: 2 * 1_048_576,
        };
        assert_eq!(output.to_string(), "/tmp/App.dmg (Dmg) — 2.0 MB");
    }
}

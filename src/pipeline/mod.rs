//! Pipeline orchestration — the core of `cargo-ship`.
//!
//! [`ShipPipeline`] is the programmatic API for running the full
//! compile → icons → bundle → sign → package pipeline. It can be driven
//! from the CLI (`cargo ship build`) or embedded as a library in tools
//! like `lumina-builder`.
//!
//! # Library usage
//!
//! ```rust,ignore
//! use cargo_ship::config::{PackageConfig, Platform, ShipConfig};
//! use cargo_ship::pipeline::ShipPipeline;
//!
//! let config = ShipConfig::new(PackageConfig::new("my-app", "1.0.0"));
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

mod types;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

pub use crate::preflight::{
    PreflightReport, Requirement, RequirementStatus, preflight, preflight_all,
};
pub use crate::process::CancelToken;
pub use types::{PackageOutput, PipelineEvent, PipelineStep, Stage, format_dry_run};

use crate::bundler;
use crate::compile;
use crate::config::{HookEnv, HookStage, Platform, ShipConfig};
use crate::error::ShipError;
use crate::hooks;
use crate::icons;
use crate::process::ProgressCallback;
use crate::web::{self, WebBuildMode};
use crate::windows;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
        hooks::run_hooks(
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

        let compiled = self.stage_compile(platform, &project_dir)?;

        let mut hook_env = HookEnv::new(&self.config, platform, self.config.build.profile_name())
            .with_binary_path(compiled.hook_binary_path())
            .with_target_triple(compiled.target_triple());
        self.run_hooks(HookStage::PostCompile, platform, &hook_env, &project_dir)?;

        let icon_output = self.stage_icons(platform, &project_dir)?;
        self.run_hooks(HookStage::PreBundle, platform, &hook_env, &project_dir)?;

        let bundled =
            self.stage_bundle(platform, &project_dir, compiled, &icon_output.icon_paths)?;
        if let Some(first_artifact) = bundled.first() {
            hook_env = hook_env.with_bundle_path(&first_artifact.path);
        }
        self.run_hooks(HookStage::PostBundle, platform, &hook_env, &project_dir)?;

        self.stage_sign(platform, &project_dir, &bundled)?;
        self.run_hooks(HookStage::PostSign, platform, &hook_env, &project_dir)?;

        let outputs = self.stage_package(platform, bundled)?;
        for output in &outputs {
            hook_env = hook_env.with_package_path(&output.path);
        }
        self.run_hooks(HookStage::PostPackage, platform, &hook_env, &project_dir)?;

        Ok(outputs)
    }

    fn stage_compile(
        &self,
        platform: Platform,
        project_dir: &Path,
    ) -> Result<CompiledTarget, ShipError> {
        let cancel = self.cancel_token.as_ref();
        let compile_msg = if platform == Platform::Web {
            match web::detect_mode(project_dir, self.config.web.as_ref()) {
                WebBuildMode::Trunk => "Compiling Web/WASM bundle with trunk",
                WebBuildMode::Manual => "Compiling Web/WASM bundle with cargo + wasm-bindgen",
            }
        } else {
            "Compiling with cargo build"
        };
        self.run_stage(Stage::Compile, compile_msg, || {
            if platform == Platform::Web {
                let web_compile =
                    web::compile_web(&self.config, project_dir, &self.progress, cancel)?;
                Ok(CompiledTarget::Web(web_compile.dist_dir))
            } else {
                let native =
                    compile::compile(&self.config, platform, project_dir, &self.progress, cancel)?;
                Ok(CompiledTarget::Native(native))
            }
        })
    }

    fn stage_icons(
        &self,
        platform: Platform,
        project_dir: &Path,
    ) -> Result<icons::IconOutput, ShipError> {
        let icons_msg = if platform == Platform::Web {
            "Generating web/PWA icons"
        } else {
            "Generating platform icons"
        };
        self.run_stage(Stage::Icons, icons_msg, || {
            icons::generate_icons(
                &self.config.icons,
                platform,
                project_dir,
                &self.progress,
                self.cancel_token.as_ref(),
            )
        })
    }

    fn stage_bundle(
        &self,
        platform: Platform,
        project_dir: &Path,
        compiled: CompiledTarget,
        icon_paths: &[PathBuf],
    ) -> Result<Vec<BundledArtifact>, ShipError> {
        let bundle_msg = if platform == Platform::Web {
            "Assembling PWA bundle".to_string()
        } else {
            format!("Bundling for {}", platform.as_str())
        };
        self.run_stage(Stage::Bundle, bundle_msg, || match compiled {
            CompiledTarget::Web(dist_dir) => {
                let size_bytes =
                    web::assemble_pwa(&self.config, &dist_dir, icon_paths, &self.progress)?;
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
                    icon_paths,
                    &compile_output.target_triple,
                    project_dir,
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
        })
    }

    fn stage_sign(
        &self,
        platform: Platform,
        project_dir: &Path,
        bundled: &[BundledArtifact],
    ) -> Result<(), ShipError> {
        // macOS and Windows thumbprint/sign-command installer signing are handled
        // inside cargo-packager. Portable Windows `.exe` outputs — and `.pfx`
        // certificate-path signing on Windows — are signed here via signtool /
        // custom sign-command. Web does not use code signing.
        let win_signing = (platform == Platform::Windows)
            .then(|| windows::resolve_signing(self.config.windows.as_ref(), project_dir));
        let sign_message = if platform == Platform::Web {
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
                for item in bundled {
                    let needs_post_sign = item.format.eq_ignore_ascii_case("exe")
                        || signing.uses_certificate_path_only();
                    if needs_post_sign {
                        windows::sign_artifact(
                            &item.path,
                            &self.config.package.name,
                            signing,
                            &self.progress,
                            self.cancel_token.as_ref(),
                        )?;
                    }
                }
            }
            Ok(())
        })
    }

    fn stage_package(
        &self,
        platform: Platform,
        bundled: Vec<BundledArtifact>,
    ) -> Result<Vec<PackageOutput>, ShipError> {
        // Packaging (DMG, etc.) was also done in the bundle stage by cargo-packager
        // when formats like "dmg" are requested. This stage computes sizes and emits
        // final package outputs.
        let package_msg = if platform == Platform::Web {
            "Finalizing Web/PWA bundle"
        } else {
            "Finalizing packages"
        };
        self.run_stage(Stage::Package, package_msg, || {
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
                .collect())
        })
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

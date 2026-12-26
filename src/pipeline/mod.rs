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

use crate::bundler::{self, BundleOptions};
use crate::compile;
use crate::config::{HookEnv, HookStage, Platform, ShipConfig, resolve_project_path};
use crate::error::ShipError;
use crate::hooks;
use crate::icons;
use crate::macos::{self, ResolvedMacosSigning};
use crate::process::{ProgressCallback, emit_output};
use crate::web::{self, WebBuildMode};
use crate::windows;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The main pipeline orchestrator.
///
/// Constructed from a [`ShipConfig`], optionally configured with a project
/// directory, progress callback, cancellation token, and per-run build
/// overrides, then executed with [`run`](Self::run).
pub struct ShipPipeline {
    config: ShipConfig,
    project_dir: Option<PathBuf>,
    progress: Option<ProgressCallback>,
    cancel_token: Option<CancelToken>,
    formats: Option<Vec<String>>,
    no_universal: bool,
    no_sign: bool,
    profile: Option<String>,
    target: Option<String>,
    output_dir: Option<PathBuf>,
    checksums: bool,
    include_legal_notices: Option<bool>,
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
            formats: None,
            no_universal: false,
            no_sign: false,
            profile: None,
            target: None,
            output_dir: None,
            checksums: false,
            include_legal_notices: None,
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

    /// Override the configured output package formats for this run
    /// (e.g. `["app"]` or `["deb"]`).
    ///
    /// Passing an empty iterator clears any previous override and restores the
    /// formats from [`ShipConfig`].
    pub fn formats<I, S>(mut self, formats: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let list: Vec<String> = formats.into_iter().map(Into::into).collect();
        self.formats = if list.is_empty() { None } else { Some(list) };
        self
    }

    /// Disable macOS universal binary (`lipo`) compilation for this run,
    /// building only the single host (or `--target`) architecture.
    pub fn no_universal(mut self, disable: bool) -> Self {
        self.no_universal = disable;
        self
    }

    /// Skip code signing, notarization, and default hardened-runtime
    /// entitlements for this run (ignoring both config and `SHIP_*` env vars).
    pub fn no_sign(mut self, disable: bool) -> Self {
        self.no_sign = disable;
        self
    }

    /// Override `[build].profile` for this run (e.g. `"dev"` or `"dist"`).
    pub fn profile(mut self, profile: impl Into<String>) -> Self {
        self.profile = Some(profile.into());
        self
    }

    /// Override the Rust compilation target triple for this run
    /// (e.g. `"aarch64-pc-windows-msvc"` or `"x86_64-apple-darwin"`).
    ///
    /// When set on macOS, builds only the specified triple instead of running
    /// universal `lipo` compilation.
    pub fn target(mut self, target: impl Into<String>) -> Self {
        self.target = Some(target.into());
        self
    }

    /// Override the output directory where artifacts are written.
    ///
    /// Defaults to `<target-dir>/ship` (and `<output-dir>/web` for Web builds).
    /// Relative paths are resolved relative to [`Self::project_dir`].
    pub fn output_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.output_dir = Some(dir.into());
        self
    }

    /// Emit a `SHA256SUMS.txt` file alongside the built artifacts in the output
    /// directory and include it in the returned [`PackageOutput`] list.
    pub fn checksums(mut self, enabled: bool) -> Self {
        self.checksums = enabled;
        self
    }

    /// Override whether standard root legal/notice files in `project_dir`
    /// (`LICENSE*`, `NOTICE*`, `THIRD_PARTY_NOTICES*`) are automatically bundled
    /// alongside packaged artifacts (defaults to `[assets].include-legal-notices`,
    /// which is `true`).
    pub fn include_legal_notices(mut self, include: bool) -> Self {
        self.include_legal_notices = Some(include);
        self
    }

    fn effective_config(&self, platform: Platform) -> Result<ShipConfig, ShipError> {
        let mut cfg = self.config.clone();
        if self.no_universal {
            cfg.package.universal_binary = false;
        }
        if let Some(ref profile) = self.profile {
            cfg.build.profile = Some(profile.clone());
        }
        if let Some(ref formats) = self.formats {
            let cleaned: Vec<String> = formats.iter().map(|s| s.trim().to_string()).collect();
            if cleaned.iter().any(String::is_empty) {
                return Err(ShipError::Config {
                    message: "--format must not contain empty values".into(),
                });
            }
            match platform {
                Platform::Macos => cfg.macos.get_or_insert_default().formats = cleaned,
                Platform::Windows => cfg.windows.get_or_insert_default().formats = cleaned,
                Platform::Linux => cfg.linux.get_or_insert_default().formats = cleaned,
                Platform::Web => {
                    return Err(ShipError::Config {
                        message: "--format override is not supported for platform web".into(),
                    });
                }
            }
        }
        if let Some(include) = self.include_legal_notices {
            cfg.assets.get_or_insert_default().include_legal_notices = include;
        }
        Ok(cfg)
    }

    fn resolve_out_dir(&self, project_dir: &Path) -> Option<PathBuf> {
        self.output_dir
            .as_ref()
            .map(|p| resolve_project_path(project_dir, p))
    }

    fn effective_ship_dir(&self, project_dir: &Path) -> PathBuf {
        self.resolve_out_dir(project_dir)
            .unwrap_or_else(|| compile::target_dir(project_dir).join("ship"))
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

        let config = self.effective_config(platform)?;
        let out_dir_override = self.resolve_out_dir(&project_dir);
        let bundle_options = BundleOptions {
            out_dir: out_dir_override.clone(),
            no_sign: self.no_sign,
        };

        if let Some(ref target) = self.target {
            compile::validate_target_triple(target)?;
        }

        // Reject a bad build config, format, category, or partial signing credentials
        // now rather than after paying for a full release build.
        config.validate_build()?;
        bundler::validate_for_with_options(&config, platform, &project_dir, &bundle_options)?;

        let macos_signing = if platform == Platform::Macos {
            Some(macos::resolve_signing(&config, &project_dir, self.no_sign)?)
        } else {
            None
        };

        let compiled =
            self.stage_compile(&config, platform, &project_dir, out_dir_override.as_deref())?;
        let target_triple = compiled.target_triple().to_string();

        let mut hook_env = HookEnv::new(&config, platform, config.build.profile_name())
            .with_binary_path(compiled.hook_binary_path())
            .with_target_triple(&target_triple);
        self.run_hooks(HookStage::PostCompile, platform, &hook_env, &project_dir)?;

        let icon_output = self.stage_icons(&config, platform, &project_dir)?;
        self.run_hooks(HookStage::PreBundle, platform, &hook_env, &project_dir)?;

        let bundled = self.stage_bundle(
            &config,
            platform,
            &project_dir,
            compiled,
            &icon_output.icon_paths,
            &bundle_options,
        )?;
        if let Some(first_artifact) = bundled.first() {
            hook_env = hook_env.with_bundle_path(&first_artifact.path);
        }
        self.run_hooks(HookStage::PostBundle, platform, &hook_env, &project_dir)?;

        let ship_dir = self.effective_ship_dir(&project_dir);
        self.stage_sign(
            &config,
            platform,
            &project_dir,
            &ship_dir,
            &bundled,
            macos_signing.as_ref(),
        )?;
        self.run_hooks(HookStage::PostSign, platform, &hook_env, &project_dir)?;

        let outputs = self.stage_package(
            &config,
            platform,
            &project_dir,
            &target_triple,
            &icon_output.icon_paths,
            bundled,
            &ship_dir,
            macos_signing.as_ref(),
        )?;
        for output in &outputs {
            if output.format != "sha256sums" {
                hook_env = hook_env.with_package_path(&output.path);
            }
        }
        self.run_hooks(HookStage::PostPackage, platform, &hook_env, &project_dir)?;

        Ok(outputs)
    }

    fn stage_compile(
        &self,
        config: &ShipConfig,
        platform: Platform,
        project_dir: &Path,
        out_dir_override: Option<&Path>,
    ) -> Result<CompiledTarget, ShipError> {
        let cancel = self.cancel_token.as_ref();
        let compile_msg = if platform == Platform::Web {
            match web::detect_mode(project_dir, config.web.as_ref()) {
                WebBuildMode::Trunk => "Compiling Web/WASM bundle with trunk",
                WebBuildMode::Manual => "Compiling Web/WASM bundle with cargo + wasm-bindgen",
            }
        } else {
            "Compiling with cargo build"
        };
        self.run_stage(Stage::Compile, compile_msg, || {
            if platform == Platform::Web {
                let web_compile = web::compile_web(
                    config,
                    project_dir,
                    out_dir_override,
                    &self.progress,
                    cancel,
                )?;
                Ok(CompiledTarget::Web(web_compile.dist_dir))
            } else {
                let native = compile::compile(
                    config,
                    platform,
                    project_dir,
                    self.target.as_deref(),
                    &self.progress,
                    cancel,
                )?;
                Ok(CompiledTarget::Native(native))
            }
        })
    }

    fn stage_icons(
        &self,
        config: &ShipConfig,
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
                &config.icons,
                platform,
                project_dir,
                &self.progress,
                self.cancel_token.as_ref(),
            )
        })
    }

    fn stage_bundle(
        &self,
        config: &ShipConfig,
        platform: Platform,
        project_dir: &Path,
        compiled: CompiledTarget,
        icon_paths: &[PathBuf],
        bundle_options: &BundleOptions,
    ) -> Result<Vec<BundledArtifact>, ShipError> {
        let bundle_msg = match platform {
            Platform::Web => "Assembling PWA bundle".to_string(),
            Platform::Macos => "Bundling macOS .app application bundle".to_string(),
            _ => format!("Bundling for {}", platform.as_str()),
        };
        self.run_stage(Stage::Bundle, bundle_msg, || match compiled {
            CompiledTarget::Web(dist_dir) => {
                let size_bytes =
                    web::assemble_pwa(config, project_dir, &dist_dir, icon_paths, &self.progress)?;
                Ok(vec![BundledArtifact {
                    path: dist_dir,
                    format: "web".into(),
                    size_bytes: Some(size_bytes),
                }])
            }
            CompiledTarget::Native(compile_output) => {
                let bundle_output = bundler::bundle(
                    config,
                    platform,
                    &compile_output.binary_path,
                    icon_paths,
                    &compile_output.target_triple,
                    project_dir,
                    bundle_options,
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
        config: &ShipConfig,
        platform: Platform,
        project_dir: &Path,
        ship_dir: &Path,
        bundled: &[BundledArtifact],
        macos_signing: Option<&ResolvedMacosSigning>,
    ) -> Result<(), ShipError> {
        // On macOS, `.app` signing and notarization execute here — after
        // `post-bundle` hooks and before `post-sign` hooks / `.dmg` creation.
        // On Windows, thumbprint/sign-command installer signing is handled inside
        // cargo-packager while portable `.exe` and `.pfx` certificate-path
        // artifacts are signed here via signtool / custom sign-command.
        // Web does not use code signing.
        if self.no_sign {
            return self.run_stage(Stage::Sign, "Code signing skipped (--no-sign)", || Ok(()));
        }

        if platform == Platform::Macos {
            let signing = macos_signing.cloned().unwrap_or_default();
            let sign_message = if signing.will_notarize() {
                "Signing and notarizing macOS .app bundle"
            } else if signing.is_configured() {
                "Signing macOS .app bundle"
            } else {
                "Code signing skipped (no signing identity configured)"
            };
            return self.run_stage(Stage::Sign, sign_message, || {
                for item in bundled {
                    if item.format.eq_ignore_ascii_case("app") {
                        macos::sign_and_notarize_app(
                            &item.path,
                            ship_dir,
                            &signing,
                            &self.progress,
                            self.cancel_token.as_ref(),
                        )?;
                    }
                }
                Ok(())
            });
        }

        let win_signing = (platform == Platform::Windows)
            .then(|| windows::resolve_signing(config.windows.as_ref(), project_dir));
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
                            &config.package.name,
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

    #[allow(clippy::too_many_arguments)]
    fn stage_package(
        &self,
        config: &ShipConfig,
        platform: Platform,
        project_dir: &Path,
        target_triple: &str,
        icon_paths: &[PathBuf],
        mut bundled: Vec<BundledArtifact>,
        ship_dir: &Path,
        macos_signing: Option<&ResolvedMacosSigning>,
    ) -> Result<Vec<PackageOutput>, ShipError> {
        // On macOS, `.dmg` creation (and `.dmg` signing/notarization) executes
        // here from the signed `.app` bundle after `post-sign` hooks. On other
        // platforms cargo-packager produces final packages in `stage_bundle`,
        // and this stage computes sizes and optionally emits `SHA256SUMS.txt`.
        let macos_formats = if platform == Platform::Macos {
            let requested = config.formats_for(Platform::Macos)?;
            Some(macos::split_macos_formats(&requested))
        } else {
            None
        };

        let package_msg = match (platform, macos_formats) {
            (Platform::Web, _) => "Finalizing Web/PWA bundle",
            (Platform::Macos, Some((_, true))) => "Packaging macOS .dmg disk image",
            (Platform::Macos, Some((_, false))) => "Finalizing macOS .app bundle",
            _ => "Finalizing packages",
        };
        self.run_stage(Stage::Package, package_msg, || {
            if let Some((wants_app, wants_dmg)) = macos_formats
                && wants_dmg
            {
                let app_path = bundled
                    .iter()
                    .find(|item| item.format.eq_ignore_ascii_case("app"))
                    .map(|item| item.path.clone())
                    .ok_or_else(|| ShipError::Bundle {
                        message: "macOS .app bundle missing before .dmg packaging stage".into(),
                    })?;

                let dmg_path = macos::create_dmg(
                    config,
                    &app_path,
                    target_triple,
                    icon_paths,
                    project_dir,
                    ship_dir,
                    &self.progress,
                    self.cancel_token.as_ref(),
                )?;

                if !self.no_sign
                    && let Some(signing) = macos_signing
                    && signing.is_configured()
                {
                    macos::sign_and_notarize_dmg(
                        &dmg_path,
                        signing,
                        &self.progress,
                        self.cancel_token.as_ref(),
                    )?;
                }

                if !wants_app {
                    if app_path.is_dir() {
                        fs::remove_dir_all(&app_path).map_err(|source| ShipError::Io {
                            path: Some(app_path.clone()),
                            source,
                        })?;
                    }
                    bundled.retain(|item| !item.format.eq_ignore_ascii_case("app"));
                }

                bundled.push(BundledArtifact {
                    path: dmg_path,
                    format: "Dmg".into(),
                    size_bytes: None,
                });
            }

            let mut outputs: Vec<PackageOutput> = bundled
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
                .collect();

            if self.checksums && !outputs.is_empty() {
                let sums = write_checksums(ship_dir, &outputs, platform, &self.progress)?;
                outputs.push(sums);
            }

            Ok(outputs)
        })
    }

    /// Dry-run: return the steps that *would* execute without running anything.
    ///
    /// Useful for previewing the pipeline, debugging config, and testing.
    /// Build tools can use this to show a preview before the user commits.
    pub fn dry_run(&self, platform: Platform) -> Vec<PipelineStep> {
        let effective = self
            .effective_config(platform)
            .unwrap_or_else(|_| self.config.clone());
        let [
            compile_desc,
            icons_desc,
            bundle_desc,
            sign_desc,
            package_desc,
        ] = if platform == Platform::Web {
            self.web_dry_run_descriptions(&effective)
        } else {
            self.native_dry_run_descriptions(&effective, platform)
        };

        let step =
            |stage: Stage, description: String, hook_stage: Option<HookStage>| PipelineStep {
                stage,
                description,
                hooks_after: hook_stage
                    .map(|hs| effective.hooks.resolve(hs, platform).to_vec())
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

    fn native_dry_run_descriptions(&self, config: &ShipConfig, platform: Platform) -> [String; 5] {
        let mut details = Vec::new();
        if let Some(pkg) = config.build.package() {
            details.push(format!("-p {pkg}"));
        }
        if let Some(example) = config.build.example() {
            details.push(format!("--example {example}"));
        }
        let profile = config.build.profile_name();
        if profile != "release" {
            details.push(format!("--profile {profile}"));
        }
        if let Some(ref target) = self.target {
            details.push(format!("--target {target}"));
        } else if platform == Platform::Macos && config.package.universal_binary {
            details.push("universal (aarch64 + x86_64)".into());
        }
        if config.build.no_default_features {
            details.push("--no-default-features".into());
        }
        if config.build.all_features {
            details.push("--all-features".into());
        }
        if !config.build.features.is_empty() {
            details.push(format!("--features {}", config.build.features.join(",")));
        }
        let compile_desc = if details.is_empty() {
            "Compile with cargo build".to_string()
        } else {
            format!("Compile with cargo build ({})", details.join(" "))
        };

        if platform == Platform::Macos {
            let (wants_app, wants_dmg) = config
                .formats_for(Platform::Macos)
                .map(|fmts| macos::split_macos_formats(&fmts))
                .unwrap_or((true, true));

            let project_dir = self
                .project_dir
                .clone()
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));
            let macos_signing = macos::resolve_signing(config, &project_dir, self.no_sign).ok();

            let bundle_desc = if wants_app {
                "Bundle macOS .app application bundle".into()
            } else {
                "Bundle macOS .app application bundle (intermediate for .dmg)".into()
            };

            let sign_desc = if self.no_sign {
                "Code signing skipped (--no-sign)".into()
            } else if macos_signing
                .as_ref()
                .is_some_and(ResolvedMacosSigning::will_notarize)
            {
                "Sign and notarize macOS .app bundle (codesign + notarytool)".into()
            } else if macos_signing
                .as_ref()
                .is_some_and(ResolvedMacosSigning::is_configured)
            {
                "Sign macOS .app bundle (codesign)".into()
            } else {
                "Code signing skipped (no signing identity configured)".into()
            };

            let mut package_desc = if wants_dmg {
                let mut desc = "Create macOS .dmg disk image".to_string();
                if !self.no_sign {
                    if macos_signing
                        .as_ref()
                        .is_some_and(ResolvedMacosSigning::will_notarize)
                    {
                        desc.push_str(" (signed + notarized)");
                    } else if macos_signing
                        .as_ref()
                        .is_some_and(ResolvedMacosSigning::is_configured)
                    {
                        desc.push_str(" (signed)");
                    }
                }
                if !wants_app {
                    desc.push_str(" (removes intermediate .app)");
                }
                desc
            } else {
                "Finalize macOS .app bundle".to_string()
            };
            if let Some(ref out_dir) = self.output_dir {
                package_desc.push_str(&format!(" in {}", out_dir.display()));
            }
            if self.checksums {
                package_desc.push_str(" + SHA256SUMS.txt");
            }

            return [
                compile_desc,
                "Generate platform icons from source PNG".into(),
                bundle_desc,
                sign_desc,
                package_desc,
            ];
        }

        let bundle_desc = match config.formats_for(platform) {
            Ok(fmts) if !fmts.is_empty() => {
                format!("Bundle for {} ({})", platform.as_str(), fmts.join(", "))
            }
            _ => format!("Bundle for {}", platform.as_str()),
        };

        let sign_desc = if self.no_sign {
            "Code signing skipped (--no-sign)".into()
        } else {
            "Code signing".into()
        };

        let mut package_desc = if let Some(ref out_dir) = self.output_dir {
            format!("Create distributable package in {}", out_dir.display())
        } else {
            "Create distributable package".into()
        };
        if self.checksums {
            package_desc.push_str(" + SHA256SUMS.txt");
        }

        [
            compile_desc,
            "Generate platform icons from source PNG".into(),
            bundle_desc,
            sign_desc,
            package_desc,
        ]
    }

    fn web_dry_run_descriptions(&self, config: &ShipConfig) -> [String; 5] {
        let project_dir = self
            .project_dir
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));

        let web_cfg = config.web.as_ref();
        let mode = web::detect_mode(&project_dir, web_cfg);
        let optimize = web_cfg.is_none_or(|w| w.optimize);
        let service_worker = web_cfg.is_some_and(|w| w.service_worker);
        let out_dir_override = self.resolve_out_dir(&project_dir);
        let out_dir = web::output_dir(&project_dir, out_dir_override.as_deref());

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

        let mut package_desc = format!("Emit Web/PWA bundle at {}", out_dir.display());
        if self.checksums {
            package_desc.push_str(" + SHA256SUMS.txt");
        }

        [
            compile_desc,
            "Generate web/PWA icons (192x192, 512x512, 32x32 favicon)".into(),
            bundle_desc,
            "Code signing skipped (not applicable for Web)".into(),
            package_desc,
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

/// Write `SHA256SUMS.txt` into `out_dir` containing SHA-256 digests for all
/// built artifacts (hashing individual regular files inside directory bundles
/// such as `.app` or `web/` with relative forward-slash paths so standard
/// `sha256sum -c SHA256SUMS.txt` verification succeeds).
pub(crate) fn write_checksums(
    out_dir: &Path,
    outputs: &[PackageOutput],
    platform: Platform,
    progress: &Option<ProgressCallback>,
) -> Result<PackageOutput, ShipError> {
    fs::create_dir_all(out_dir).map_err(|source| ShipError::Io {
        path: Some(out_dir.to_path_buf()),
        source,
    })?;

    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for output in outputs {
        collect_checksum_files(out_dir, &output.path, &mut files)?;
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files.dedup_by(|a, b| a.0 == b.0);

    let mut content = String::new();
    for (rel_name, abs_path) in &files {
        let digest = sha256_file_streaming(abs_path)?;
        content.push_str(&digest);
        content.push_str("  ");
        content.push_str(rel_name);
        content.push('\n');
    }

    let sums_path = out_dir.join("SHA256SUMS.txt");
    fs::write(&sums_path, content.as_bytes()).map_err(|source| ShipError::Io {
        path: Some(sums_path.clone()),
        source,
    })?;

    emit_output(
        progress,
        format!("Wrote SHA-256 checksums to {}", sums_path.display()),
    );

    Ok(PackageOutput {
        path: sums_path,
        format: "sha256sums".into(),
        platform,
        size_bytes: u64::try_from(content.len()).unwrap_or(u64::MAX),
    })
}

fn collect_checksum_files(
    base_dir: &Path,
    path: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), ShipError> {
    let meta = fs::symlink_metadata(path).map_err(|source| ShipError::Io {
        path: Some(path.to_path_buf()),
        source,
    })?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_file() {
        let rel = checksum_display_path(base_dir, path);
        out.push((rel, path.to_path_buf()));
    } else if meta.is_dir() {
        let entries = fs::read_dir(path).map_err(|source| ShipError::Io {
            path: Some(path.to_path_buf()),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| ShipError::Io {
                path: Some(path.to_path_buf()),
                source,
            })?;
            collect_checksum_files(base_dir, &entry.path(), out)?;
        }
    }
    Ok(())
}

fn checksum_display_path(base_dir: &Path, file: &Path) -> String {
    let stripped = file
        .strip_prefix(base_dir)
        .ok()
        .map(Path::to_path_buf)
        .or_else(|| {
            let canon_base = fs::canonicalize(base_dir).ok()?;
            let canon_file = fs::canonicalize(file).ok()?;
            canon_file
                .strip_prefix(&canon_base)
                .ok()
                .map(Path::to_path_buf)
        });
    let rel = stripped
        .as_deref()
        .unwrap_or_else(|| file.file_name().map(Path::new).unwrap_or(file));
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn sha256_file_streaming(path: &Path) -> Result<String, ShipError> {
    let mut file = fs::File::open(path).map_err(|source| ShipError::Io {
        path: Some(path.to_path_buf()),
        source,
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf).map_err(|source| ShipError::Io {
            path: Some(path.to_path_buf()),
            source,
        })?;
        if read == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..read) {
            hasher.update(chunk);
        }
    }
    Ok(hex::encode(hasher.finalize()))
}

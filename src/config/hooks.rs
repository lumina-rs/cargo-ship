//! Pipeline hook configuration, resolution, environment construction, and path validation.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{Platform, ShipConfig};
use crate::error::ShipError;

/// Pipeline hooks — user-defined scripts that run at specific stages.
///
/// Hooks execute as shell commands. A non-zero exit code aborts the pipeline.
/// Each hook receives context via environment variables:
///
/// | Variable | Available from | Description |
/// |---|---|---|
/// | `SHIP_PACKAGE_NAME` | always | Package name from config |
/// | `SHIP_VERSION` | always | Package version |
/// | `SHIP_TARGET_TRIPLE` | post-compile | Target triple being built |
/// | `SHIP_PLATFORM` | always | One of: macos, windows, linux, web |
/// | `SHIP_BINARY_PATH` | post-compile | Path to compiled binary |
/// | `SHIP_BUNDLE_PATH` | post-bundle | Path to bundle output dir |
/// | `SHIP_PACKAGE_PATH` | post-package | Path to final artifact |
/// | `SHIP_PROFILE` | always | Build profile (release/debug) |
///
/// # Example
///
/// ```toml
/// [hooks]
/// post-compile = ["scripts/embed-version.sh"]
/// pre-bundle = ["scripts/strip-binary.sh"]
/// post-bundle = ["scripts/validate-app.sh"]
/// post-sign = ["scripts/upload-dsym.sh"]
/// post-package = ["scripts/notify-slack.sh"]
///
/// [hooks.macos]
/// post-bundle = ["scripts/macos-fixup.sh"]
///
/// [hooks.windows]
/// post-bundle = ["scripts\\windows-fixup.ps1"]
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct HooksConfig {
    /// Maximum seconds a hook may run before being killed (default: 300).
    #[serde(default = "default_hook_timeout")]
    pub timeout: u64,

    /// Scripts to run after `cargo build` completes (before icon generation).
    #[serde(default)]
    pub post_compile: Vec<String>,

    /// Scripts to run after icon generation, before bundling.
    #[serde(default)]
    pub pre_bundle: Vec<String>,

    /// Scripts to run after bundle creation, before signing.
    #[serde(default)]
    pub post_bundle: Vec<String>,

    /// Scripts to run after code signing completes.
    #[serde(default)]
    pub post_sign: Vec<String>,

    /// Scripts to run after final packaging (DMG, NSIS, etc.) completes.
    #[serde(default)]
    pub post_package: Vec<String>,

    /// Platform-specific hook overrides. When present, these *replace* the
    /// cross-platform hooks for that stage on the matching platform.
    #[serde(default)]
    pub macos: Option<PlatformHooks>,

    /// Platform-specific hook overrides for Windows.
    #[serde(default)]
    pub windows: Option<PlatformHooks>,

    /// Platform-specific hook overrides for Linux.
    #[serde(default)]
    pub linux: Option<PlatformHooks>,

    /// Platform-specific hook overrides for Web/WASM.
    #[serde(default)]
    pub web: Option<PlatformHooks>,
}

impl Default for HooksConfig {
    fn default() -> Self {
        Self {
            timeout: default_hook_timeout(),
            post_compile: Vec::new(),
            pre_bundle: Vec::new(),
            post_bundle: Vec::new(),
            post_sign: Vec::new(),
            post_package: Vec::new(),
            macos: None,
            windows: None,
            linux: None,
            web: None,
        }
    }
}

/// Platform-specific hook overrides.
///
/// When a platform section is present, its hooks **replace** the corresponding
/// cross-platform hooks for that stage — they do not append. This keeps
/// behavior predictable: you always know exactly which scripts run.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct PlatformHooks {
    /// Overrides `hooks.post-compile` on this platform.
    #[serde(default)]
    pub post_compile: Vec<String>,

    /// Overrides `hooks.pre-bundle` on this platform.
    #[serde(default)]
    pub pre_bundle: Vec<String>,

    /// Overrides `hooks.post-bundle` on this platform.
    #[serde(default)]
    pub post_bundle: Vec<String>,

    /// Overrides `hooks.post-sign` on this platform.
    #[serde(default)]
    pub post_sign: Vec<String>,

    /// Overrides `hooks.post-package` on this platform.
    #[serde(default)]
    pub post_package: Vec<String>,
}

/// The pipeline stages where hooks can be injected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HookStage {
    /// After compilation, before icon generation.
    PostCompile,
    /// After icons, before bundling.
    PreBundle,
    /// After bundle creation, before signing.
    PostBundle,
    /// After code signing.
    PostSign,
    /// After final packaging.
    PostPackage,
}

impl HooksConfig {
    /// Resolve which scripts to run for a given stage and platform.
    ///
    /// If a platform-specific override exists for this stage, it is returned.
    /// Otherwise the cross-platform hooks are returned.
    pub fn resolve(&self, stage: HookStage, platform: Platform) -> &[String] {
        let platform_hooks = match platform {
            Platform::Macos => self.macos.as_ref(),
            Platform::Windows => self.windows.as_ref(),
            Platform::Linux => self.linux.as_ref(),
            Platform::Web => self.web.as_ref(),
        };

        if let Some(ph) = platform_hooks {
            let overrides = match stage {
                HookStage::PostCompile => &ph.post_compile,
                HookStage::PreBundle => &ph.pre_bundle,
                HookStage::PostBundle => &ph.post_bundle,
                HookStage::PostSign => &ph.post_sign,
                HookStage::PostPackage => &ph.post_package,
            };
            if !overrides.is_empty() {
                return overrides;
            }
        }

        match stage {
            HookStage::PostCompile => &self.post_compile,
            HookStage::PreBundle => &self.pre_bundle,
            HookStage::PostBundle => &self.post_bundle,
            HookStage::PostSign => &self.post_sign,
            HookStage::PostPackage => &self.post_package,
        }
    }
}

/// Environment variables injected into hook processes.
#[derive(Debug, Clone, Default)]
pub(crate) struct HookEnv {
    /// All key-value pairs to set as environment variables.
    pub vars: BTreeMap<String, String>,
}

impl HookEnv {
    /// Create a new hook environment with the base variables available at all stages.
    pub(crate) fn new(config: &ShipConfig, platform: Platform, profile: &str) -> Self {
        let mut vars = BTreeMap::new();
        vars.insert("SHIP_PACKAGE_NAME".into(), config.package.name.clone());
        vars.insert(
            "SHIP_BINARY_NAME".into(),
            config.effective_binary_name().to_string(),
        );
        vars.insert("SHIP_VERSION".into(), config.package.version.clone());
        vars.insert("SHIP_PLATFORM".into(), platform.as_str().into());
        vars.insert("SHIP_PROFILE".into(), profile.into());
        Self { vars }
    }

    /// Add the binary path (available from post-compile onward).
    pub(crate) fn with_binary_path(mut self, path: &Path) -> Self {
        vars_insert_path(&mut self.vars, "SHIP_BINARY_PATH", path);
        self
    }

    /// Add the target triple (available from post-compile onward).
    pub(crate) fn with_target_triple(mut self, triple: &str) -> Self {
        self.vars.insert("SHIP_TARGET_TRIPLE".into(), triple.into());
        self
    }

    /// Add the bundle output path (available from post-bundle onward).
    pub(crate) fn with_bundle_path(mut self, path: &Path) -> Self {
        vars_insert_path(&mut self.vars, "SHIP_BUNDLE_PATH", path);
        self
    }

    /// Add the final package artifact path (available at post-package).
    pub(crate) fn with_package_path(mut self, path: &Path) -> Self {
        vars_insert_path(&mut self.vars, "SHIP_PACKAGE_PATH", path);
        self
    }
}

fn vars_insert_path(vars: &mut BTreeMap<String, String>, key: &str, path: &Path) {
    if let Some(s) = path.to_str() {
        vars.insert(key.into(), s.into());
    }
}

fn default_hook_timeout() -> u64 {
    300
}

/// Validate that a hook script path is relative and resolves within the project root.
///
/// Returns the canonicalized path on success. Rejects absolute paths and
/// directory traversal that escapes the project root.
pub fn validate_hook_path(project_root: &Path, hook: &str) -> Result<PathBuf, ShipError> {
    let path = Path::new(hook);

    // Reject absolute or rooted paths (on Windows, `/usr/bin/evil` or
    // `\Windows\cmd.exe` has `has_root() == true` even without a drive prefix).
    if path.is_absolute() || path.has_root() {
        return Err(ShipError::Hook {
            command: hook.into(),
            exit_code: -1,
            stderr: Some(format!(
                "hook path must be relative, got absolute path: {hook}"
            )),
        });
    }

    let resolved = project_root
        .join(path)
        .canonicalize()
        .map_err(|e| ShipError::Io {
            path: Some(project_root.join(path)),
            source: e,
        })?;

    // Canonicalize the project root too for consistent comparison
    let canonical_root = project_root.canonicalize().map_err(|e| ShipError::Io {
        path: Some(project_root.into()),
        source: e,
    })?;

    if !resolved.starts_with(&canonical_root) {
        return Err(ShipError::Hook {
            command: hook.into(),
            exit_code: -1,
            stderr: Some(format!("hook path escapes project root: {hook}")),
        });
    }

    Ok(resolved)
}

/// Validate all hook script paths in the config against the project root.
pub fn validate_all_hook_paths(config: &ShipConfig, project_root: &Path) -> Result<(), ShipError> {
    let all_hooks = [
        &config.hooks.post_compile,
        &config.hooks.pre_bundle,
        &config.hooks.post_bundle,
        &config.hooks.post_sign,
        &config.hooks.post_package,
    ];

    for hooks in &all_hooks {
        for hook in hooks.iter() {
            validate_hook_path(project_root, hook)?;
        }
    }

    let platform_sections: [Option<&PlatformHooks>; 4] = [
        config.hooks.macos.as_ref(),
        config.hooks.windows.as_ref(),
        config.hooks.linux.as_ref(),
        config.hooks.web.as_ref(),
    ];

    for section in platform_sections.into_iter().flatten() {
        let platform_hooks = [
            &section.post_compile,
            &section.pre_bundle,
            &section.post_bundle,
            &section.post_sign,
            &section.post_package,
        ];
        for hooks in &platform_hooks {
            for hook in hooks.iter() {
                validate_hook_path(project_root, hook)?;
            }
        }
    }

    Ok(())
}

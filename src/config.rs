//! Configuration types for cargo-ship.
//!
//! Read from `[package.metadata.ship]` in Cargo.toml or from a standalone
//! `Ship.toml` file.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Top-level Ship.toml configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ShipConfig {
    /// Package metadata (name, version, identifier, etc.).
    pub package: PackageConfig,

    /// Icon generation settings.
    #[serde(default)]
    pub icons: IconConfig,

    /// macOS-specific settings.
    #[serde(default)]
    pub macos: Option<MacosConfig>,

    /// Windows-specific settings.
    #[serde(default)]
    pub windows: Option<WindowsConfig>,

    /// Linux-specific settings.
    #[serde(default)]
    pub linux: Option<LinuxConfig>,

    /// Web/WASM-specific settings.
    #[serde(default)]
    pub web: Option<WebConfig>,

    /// Asset file mappings.
    #[serde(default)]
    pub assets: Option<AssetConfig>,

    /// Pipeline hooks — user scripts that run at defined pipeline stages.
    #[serde(default)]
    pub hooks: HooksConfig,
}

/// Package metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct PackageConfig {
    /// Application name.
    pub name: String,

    /// Application version (semver).
    pub version: String,

    /// Reverse-domain identifier (e.g. "com.example.myapp").
    #[serde(default)]
    pub identifier: Option<String>,

    /// Human-readable description.
    #[serde(default)]
    pub description: Option<String>,

    /// Authors list.
    #[serde(default)]
    pub authors: Vec<String>,

    /// License identifier (SPDX).
    #[serde(default)]
    pub license: Option<String>,

    /// Homepage URL.
    #[serde(default)]
    pub homepage: Option<String>,

    /// Build as a macOS universal binary (arm64 + x86_64).
    #[serde(default)]
    pub universal_binary: bool,

    /// Output formats to produce (e.g. ["app", "dmg", "deb"]).
    #[serde(default)]
    pub formats: Vec<String>,
}

/// Icon generation settings.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct IconConfig {
    /// Path to the source PNG (1024x1024 recommended).
    #[serde(default)]
    pub source: Option<PathBuf>,

    /// Pre-built .icns file (skips generation for macOS).
    #[serde(default)]
    pub icns: Option<PathBuf>,

    /// Pre-built .ico file (skips generation for Windows).
    #[serde(default)]
    pub ico: Option<PathBuf>,
}

/// macOS-specific configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct MacosConfig {
    /// Minimum macOS version (e.g. "11.0").
    #[serde(default)]
    pub minimum_system_version: Option<String>,

    /// Code signing identity name.
    #[serde(default)]
    pub signing_identity: Option<String>,

    /// Path to entitlements plist.
    #[serde(default)]
    pub entitlements: Option<PathBuf>,

    /// App category (e.g. "public.app-category.developer-tools").
    #[serde(default)]
    pub category: Option<String>,

    /// Apple ID for notarization.
    #[serde(default)]
    pub apple_id: Option<String>,

    /// Team ID for notarization.
    #[serde(default)]
    pub team_id: Option<String>,
}

/// Windows-specific configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct WindowsConfig {
    /// Installer format: "nsis" (default) or "wix".
    #[serde(default)]
    pub installer: Option<String>,

    /// Code signing certificate path.
    #[serde(default)]
    pub certificate_path: Option<PathBuf>,

    /// Certificate thumbprint (for store-based certs).
    #[serde(default)]
    pub certificate_thumbprint: Option<String>,

    /// Timestamp server URL.
    #[serde(default)]
    pub timestamp_url: Option<String>,

    /// Digest algorithm (e.g. "sha256").
    #[serde(default)]
    pub digest_algorithm: Option<String>,
}

/// Linux-specific configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct LinuxConfig {
    /// Package formats to produce (e.g. ["deb", "appimage"]).
    #[serde(default)]
    pub formats: Vec<String>,

    /// Debian package dependencies.
    #[serde(default)]
    pub dependencies: Vec<String>,

    /// Desktop file category.
    #[serde(default)]
    pub category: Option<String>,
}

/// Web/WASM-specific configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct WebConfig {
    /// Use Trunk for building (auto-detected if index.html with trunk directives exists).
    #[serde(default)]
    pub use_trunk: Option<bool>,

    /// Run wasm-opt on the output.
    #[serde(default = "default_true")]
    pub optimize: bool,

    /// PWA display mode (e.g. "standalone").
    #[serde(default)]
    pub display_mode: Option<String>,

    /// PWA theme color.
    #[serde(default)]
    pub theme_color: Option<String>,

    /// Generate a service worker for offline support.
    #[serde(default)]
    pub service_worker: bool,
}

fn default_true() -> bool {
    true
}

/// Asset file mappings.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct AssetConfig {
    /// File glob patterns to include as resources.
    #[serde(default)]
    pub files: Vec<String>,
}

// ---------------------------------------------------------------------------
// Pipeline Hooks
// ---------------------------------------------------------------------------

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
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct HooksConfig {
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

/// Platform-specific hook overrides.
///
/// When a platform section is present, its hooks **replace** the corresponding
/// cross-platform hooks for that stage — they do not append. This keeps
/// behavior predictable: you always know exactly which scripts run.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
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

/// The target platform being built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    /// macOS (.app, .dmg)
    Macos,
    /// Windows (NSIS, MSI)
    Windows,
    /// Linux (.deb, AppImage, RPM, Flatpak)
    Linux,
    /// Web/WASM (PWA)
    Web,
}

impl Platform {
    /// Returns the string used in `SHIP_PLATFORM` env var and TOML keys.
    pub fn as_str(&self) -> &'static str {
        match self {
            Platform::Macos => "macos",
            Platform::Windows => "windows",
            Platform::Linux => "linux",
            Platform::Web => "web",
        }
    }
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
pub struct HookEnv {
    /// All key-value pairs to set as environment variables.
    pub vars: BTreeMap<String, String>,
}

impl HookEnv {
    /// Create a new hook environment with the base variables available at all stages.
    pub fn new(config: &ShipConfig, platform: Platform, profile: &str) -> Self {
        let mut vars = BTreeMap::new();
        vars.insert("SHIP_PACKAGE_NAME".into(), config.package.name.clone());
        vars.insert("SHIP_VERSION".into(), config.package.version.clone());
        vars.insert("SHIP_PLATFORM".into(), platform.as_str().into());
        vars.insert("SHIP_PROFILE".into(), profile.into());
        Self { vars }
    }

    /// Add the binary path (available from post-compile onward).
    pub fn with_binary_path(mut self, path: &std::path::Path) -> Self {
        vars_insert_path(&mut self.vars, "SHIP_BINARY_PATH", path);
        self
    }

    /// Add the target triple (available from post-compile onward).
    pub fn with_target_triple(mut self, triple: &str) -> Self {
        self.vars.insert("SHIP_TARGET_TRIPLE".into(), triple.into());
        self
    }

    /// Add the bundle output path (available from post-bundle onward).
    pub fn with_bundle_path(mut self, path: &std::path::Path) -> Self {
        vars_insert_path(&mut self.vars, "SHIP_BUNDLE_PATH", path);
        self
    }

    /// Add the final package artifact path (available at post-package).
    pub fn with_package_path(mut self, path: &std::path::Path) -> Self {
        vars_insert_path(&mut self.vars, "SHIP_PACKAGE_PATH", path);
        self
    }
}

fn vars_insert_path(vars: &mut BTreeMap<String, String>, key: &str, path: &std::path::Path) {
    if let Some(s) = path.to_str() {
        vars.insert(key.into(), s.into());
    }
}

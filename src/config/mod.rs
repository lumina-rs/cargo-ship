//! Configuration types for `cargo-ship`.
//!
//! Loaded from a standalone `Ship.toml` file or `[package.metadata.ship]` in
//! `Cargo.toml` via [`ShipConfig::load`] / [`ShipConfig::load_from_dir`], or
//! constructed programmatically via [`ShipConfig::new`] and `Default`.

mod associations;
mod cargo_metadata;
mod distribute;
mod hooks;
mod legal;
mod platform;
mod validate;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

pub use associations::{BundleTypeRole, DeepLinkProtocol, FileAssociation};
pub use distribute::{DistributeConfig, HomebrewConfig};
pub(crate) use distribute::{validate_homebrew_tap, validate_homebrew_token};
pub(crate) use hooks::HookEnv;
pub use hooks::{
    HookStage, HooksConfig, PlatformHooks, validate_all_hook_paths, validate_hook_path,
};
pub use legal::{STANDARD_LEGAL_NOTICE_FILES, discover_legal_notice_files};
pub(crate) use legal::{copy_legal_notice_files, discover_legal_notice_files_deduped};
pub use platform::{
    AppImageConfig, DebConfig, DmgConfig, DmgPosition, DmgSize, LinuxConfig, MacosConfig,
    NsisConfig, PacmanConfig, PortableExeConfig, RpmConfig, WebConfig, WindowsConfig, WixConfig,
};
pub use validate::{ConfigWarning, validate_config};

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::error::ShipError;

/// Top-level `Ship.toml` configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct ShipConfig {
    /// Package metadata (name, version, identifier, etc.).
    pub package: PackageConfig,

    /// Cargo compilation settings (`[build]`).
    #[serde(default)]
    pub build: BuildConfig,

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

    /// File type associations (`[[file-associations]]`) for desktop integration
    /// (Linux `.desktop` `MimeType`, macOS `CFBundleDocumentTypes`, Windows NSIS/WiX).
    #[serde(default)]
    pub file_associations: Vec<FileAssociation>,

    /// Custom URL scheme / deep-link protocol handlers (`[[deep-link-protocols]]`)
    /// (Linux `.desktop` `x-scheme-handler/<scheme>`, macOS `CFBundleURLTypes`, Windows registry).
    #[serde(default)]
    pub deep_link_protocols: Vec<DeepLinkProtocol>,

    /// Distribution channel settings (`[distribute]`, e.g. `[distribute.homebrew]`).
    #[serde(default)]
    pub distribute: Option<DistributeConfig>,
}

/// Package metadata.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct PackageConfig {
    /// Application display name.
    pub name: String,

    /// Compiled Cargo binary name, when it differs from the display `name`.
    ///
    /// Defaults to `name` when omitted. Set this when `name` contains spaces or
    /// punctuation that cannot be a Cargo binary name (e.g. `name = "Order History"`,
    /// `binary-name = "order-history"`).
    #[serde(default)]
    pub binary_name: Option<String>,

    /// Application version (semver).
    ///
    /// May be omitted in standalone `Ship.toml` when a sibling `Cargo.toml` is
    /// present; [`ShipConfig::load`] and [`ShipConfig::load_from_dir`] inherit
    /// it automatically from `[package].version` (or `[workspace.package].version`).
    #[serde(default)]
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

    /// Output formats to produce (e.g. `["app", "dmg", "deb"]`).
    #[serde(default)]
    pub formats: Vec<String>,
}

impl PackageConfig {
    /// Create a minimal package configuration with display `name` and semver `version`.
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            ..Self::default()
        }
    }

    /// Effective Cargo binary name (`binary_name` if set and non-empty, otherwise `name`).
    pub fn binary_name(&self) -> &str {
        self.binary_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.name)
    }
}

/// Cargo compilation settings (`[build]`).
///
/// Controls which Cargo workspace package, target, build profile, and feature
/// set `cargo build` compiles before icons, bundling, and packaging run. All
/// fields are optional; omitting `[build]` builds the crate's binary
/// (`package.binary-name`) in the `release` profile with default features.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct BuildConfig {
    /// Cargo workspace package to build (`cargo build -p <package>`).
    ///
    /// Use this when running `cargo ship` from a workspace root or targeting a
    /// specific workspace member.
    #[serde(default)]
    pub package: Option<String>,

    /// Cargo `[[example]]` target to build (`cargo build --example <name>`)
    /// instead of a `[[bin]]` target.
    ///
    /// Mutually exclusive with `package.binary-name`: when set, `cargo-ship`
    /// compiles the named example and resolves the binary from
    /// `<target-dir>/<triple>/<profile>/examples/`.
    #[serde(default)]
    pub example: Option<String>,

    /// Cargo build profile (`--profile <name>`).
    ///
    /// Defaults to `"release"`. Built-in `"release"` passes `--release`;
    /// `"dev"` passes `--profile dev` (output under `debug/`); any custom
    /// profile (e.g. `"dist"`, `"embedded"`) passes `--profile <name>` and
    /// reads from `<target-dir>/<triple>/<name>/`.
    #[serde(default)]
    pub profile: Option<String>,

    /// Cargo features to enable (`--features a,b`).
    #[serde(default)]
    pub features: Vec<String>,

    /// Disable the crate's default features (`--no-default-features`).
    #[serde(default)]
    pub no_default_features: bool,

    /// Enable all available features (`--all-features`).
    #[serde(default)]
    pub all_features: bool,
}

impl BuildConfig {
    /// Effective workspace package name, if set and non-empty.
    pub fn package(&self) -> Option<&str> {
        self.package
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Effective Cargo `[[example]]` target name, if set and non-empty.
    pub fn example(&self) -> Option<&str> {
        self.example
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Effective Cargo profile name (`"release"` when omitted).
    pub fn profile_name(&self) -> &str {
        self.profile
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("release")
    }

    /// Directory name Cargo writes artifacts into under `<target-dir>/<triple>/`.
    ///
    /// Cargo maps the built-in `dev` profile to `debug/`; `release` and all
    /// custom profiles write into a directory with the profile's own name.
    pub fn target_profile_dir(&self) -> &str {
        match self.profile_name() {
            "dev" => "debug",
            other => other,
        }
    }

    /// Returns `true` when the active profile is Cargo's built-in `dev` profile.
    pub fn is_dev_profile(&self) -> bool {
        self.profile_name() == "dev"
    }
}

/// Icon generation settings.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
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

/// Asset file mappings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct AssetConfig {
    /// File glob patterns to include as resources.
    #[serde(default)]
    pub files: Vec<String>,

    /// Automatically discover and bundle standard root legal/notice files
    /// (see [`STANDARD_LEGAL_NOTICE_FILES`]) from the project directory
    /// (default: `true`).
    #[serde(default = "default_true")]
    pub include_legal_notices: bool,
}

impl Default for AssetConfig {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            include_legal_notices: true,
        }
    }
}

fn default_true() -> bool {
    true
}

/// The target platform being built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Platform {
    /// macOS (.app, .dmg)
    Macos,
    /// Windows (portable .exe, NSIS, MSI)
    Windows,
    /// Linux (.deb, AppImage, Pacman, .rpm)
    Linux,
    /// Web/WASM (PWA)
    Web,
}

impl Platform {
    /// The platform matching the current host operating system.
    pub fn host() -> Self {
        if cfg!(target_os = "macos") {
            Platform::Macos
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }

    /// Returns the string used in `SHIP_PLATFORM` env var and TOML keys.
    pub fn as_str(&self) -> &'static str {
        match self {
            Platform::Macos => "macos",
            Platform::Windows => "windows",
            Platform::Linux => "linux",
            Platform::Web => "web",
        }
    }

    /// The package formats this platform can produce.
    pub fn formats(&self) -> &'static [&'static str] {
        match self {
            Platform::Macos => &["app", "dmg"],
            Platform::Windows => &["exe", "nsis", "wix", "msi"],
            Platform::Linux => &["deb", "appimage", "pacman", "rpm"],
            Platform::Web => &[],
        }
    }

    /// Whether `format` is a format this platform can produce.
    pub fn produces(&self, format: &str) -> bool {
        let format = format.to_lowercase();
        self.formats().contains(&format.as_str())
    }

    /// Parse an optional platform name, defaulting to [`Platform::host`] when `None`.
    pub fn resolve(name: Option<&str>) -> Result<Self, ShipError> {
        match name {
            Some(s) => s.parse(),
            None => Ok(Self::host()),
        }
    }
}

impl std::str::FromStr for Platform {
    type Err = ShipError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "macos" | "mac" | "darwin" => Ok(Platform::Macos),
            "windows" | "win" => Ok(Platform::Windows),
            "linux" => Ok(Platform::Linux),
            "web" | "wasm" => Ok(Platform::Web),
            other => Err(ShipError::Config {
                message: format!("unknown platform: {other}"),
            }),
        }
    }
}

impl ShipConfig {
    /// Create a configuration from `package` metadata with defaults for all other sections.
    pub fn new(package: PackageConfig) -> Self {
        Self {
            package,
            ..Self::default()
        }
    }

    /// Load and parse a `cargo-ship` configuration from `path`.
    ///
    /// If `path` is named `Cargo.toml`, reads `[package.metadata.ship]` (or
    /// `[workspace.metadata.ship]`) via [`Self::load_from_cargo_toml`].
    /// Otherwise parses `path` as a standalone `Ship.toml` and inherits omitted
    /// `package.version` and `package.binary-name` from a sibling `Cargo.toml`
    /// when present.
    ///
    /// Returns [`ShipError::Config`] if the file does not exist, cannot be parsed
    /// as valid TOML, or omits `package.version` without an inheritable `Cargo.toml`,
    /// and [`ShipError::Io`] on read failures.
    pub fn load(path: &Path) -> Result<Self, ShipError> {
        Self::load_with_fallback_dir(path, None)
    }

    /// Load a configuration from `path`, falling back to `project_dir/Cargo.toml`
    /// for `package.version` and `package.binary-name` inheritance when `path`
    /// is a standalone `Ship.toml` located outside `project_dir`.
    pub fn load_with_project_dir(path: &Path, project_dir: &Path) -> Result<Self, ShipError> {
        Self::load_with_fallback_dir(path, Some(project_dir))
    }

    fn load_with_fallback_dir(path: &Path, fallback_dir: Option<&Path>) -> Result<Self, ShipError> {
        if path.file_name().is_some_and(|name| name == "Cargo.toml") {
            return Self::load_from_cargo_toml(path);
        }

        if !path.exists() {
            return Err(ShipError::Config {
                message: format!(
                    "Ship.toml not found at {}. Run `cargo ship init` to create one.",
                    path.display()
                ),
            });
        }

        let contents = std::fs::read_to_string(path).map_err(|e| ShipError::Io {
            path: Some(path.to_path_buf()),
            source: e,
        })?;

        let mut config: Self = toml::from_str(&contents).map_err(|e| ShipError::Config {
            message: format!("failed to parse {}: {e}", path.display()),
        })?;

        let manifest_dir = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty() && dir.join("Cargo.toml").is_file())
            .or_else(|| fallback_dir.filter(|dir| dir.join("Cargo.toml").is_file()));

        cargo_metadata::inherit_from_cargo_manifest(&mut config, manifest_dir, path)?;
        Ok(config)
    }

    /// Load configuration from `[package.metadata.ship]` (or
    /// `[workspace.metadata.ship]`) inside a `Cargo.toml` manifest.
    ///
    /// Package fields (`name`, `version`, `description`, `authors`, `license`,
    /// `homepage`) are inherited from `[package]` (including `{ workspace = true }`
    /// inheritance from an enclosing `[workspace.package]`) unless overridden
    /// under `[package.metadata.ship]`.
    pub fn load_from_cargo_toml(path: &Path) -> Result<Self, ShipError> {
        cargo_metadata::load_from_cargo_toml(path)
    }

    /// Load configuration from `project_dir`.
    ///
    /// Checks `project_dir/Ship.toml` first; if absent, falls back to
    /// `[package.metadata.ship]` (or `[workspace.metadata.ship]`) in
    /// `project_dir/Cargo.toml`.
    pub fn load_from_dir(project_dir: &Path) -> Result<Self, ShipError> {
        let ship_toml = project_dir.join("Ship.toml");
        if ship_toml.exists() {
            return Self::load(&ship_toml);
        }

        let cargo_toml = project_dir.join("Cargo.toml");
        if cargo_metadata::cargo_toml_has_ship_metadata(&cargo_toml) {
            return Self::load_from_cargo_toml(&cargo_toml);
        }

        Err(ShipError::Config {
            message: format!(
                "Ship.toml not found at {} and no [package.metadata.ship] section found in Cargo.toml. \
                 Run `cargo ship init` or add [package.metadata.ship] to Cargo.toml.",
                ship_toml.display()
            ),
        })
    }

    /// Load configuration from `project_dir` if either `Ship.toml` or a
    /// `[package.metadata.ship]` / `[workspace.metadata.ship]` table exists.
    ///
    /// Returns `Ok(None)` when neither configuration source is present, while
    /// still propagating parse errors if a present configuration is malformed.
    pub fn load_optional_from_dir(project_dir: &Path) -> Result<Option<Self>, ShipError> {
        let ship_toml = project_dir.join("Ship.toml");
        if ship_toml.exists() {
            return Self::load(&ship_toml).map(Some);
        }

        let cargo_toml = project_dir.join("Cargo.toml");
        if cargo_metadata::cargo_toml_has_ship_metadata(&cargo_toml) {
            return Self::load_from_cargo_toml(&cargo_toml).map(Some);
        }

        Ok(None)
    }

    /// Validate `[[file-associations]]` and `[[deep-link-protocols]]` entries.
    pub fn validate_associations(&self) -> Result<(), ShipError> {
        associations::validate_associations(&self.file_associations, &self.deep_link_protocols)
    }

    /// Returns whether standard root legal/notice files in `project_dir` should
    /// be auto-discovered and bundled into distributable artifacts.
    ///
    /// Defaults to `true` unless `[assets].include-legal-notices = false`.
    pub fn include_legal_notices(&self) -> bool {
        self.assets.as_ref().is_none_or(|a| a.include_legal_notices)
    }

    /// The formats to build for `platform`.
    ///
    /// A platform's own `formats` list wins outright. Otherwise
    /// `package.formats` is filtered down to the formats this platform can
    /// actually produce, so one cross-platform list — `["app", "dmg",
    /// "deb"]` — does the right thing on each OS. An empty result means
    /// "no preference": cargo-packager picks the platform defaults.
    ///
    /// Returns an error if a configured format is not one this platform
    /// produces, rather than silently building nothing.
    pub fn formats_for(&self, platform: Platform) -> Result<Vec<String>, ShipError> {
        let platform_formats = match platform {
            Platform::Macos => self.macos.as_ref().map(|m| &m.formats),
            Platform::Linux => self.linux.as_ref().map(|l| &l.formats),
            Platform::Windows => self.windows.as_ref().map(|w| &w.formats),
            Platform::Web => None,
        };

        // An explicit per-platform list must be entirely valid for that
        // platform — the user named these formats under this heading.
        if let Some(formats) = platform_formats.filter(|f| !f.is_empty()) {
            if let Some(bad) = formats.iter().find(|f| !platform.produces(f)) {
                return Err(ShipError::Config {
                    message: format!(
                        "[{}] formats lists \"{}\", which {} cannot produce (expected one of: {})",
                        platform.as_str(),
                        bad,
                        platform.as_str(),
                        platform.formats().join(", "),
                    ),
                });
            }
            return Ok(formats.clone());
        }

        if self.package.formats.is_empty() {
            // Fall back to legacy `[windows].installer` shorthand if present.
            if platform == Platform::Windows
                && let Some(installer) = self
                    .windows
                    .as_ref()
                    .and_then(|w| w.installer.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                if !platform.produces(installer) {
                    return Err(ShipError::Config {
                        message: format!(
                            "[windows] installer = \"{installer}\" is not a valid Windows format \
                             (expected one of: {})",
                            platform.formats().join(", "),
                        ),
                    });
                }
                return Ok(vec![installer.to_string()]);
            }
            return Ok(Vec::new());
        }

        // The package-level list may legitimately span platforms, so filter
        // rather than reject...
        let matching: Vec<String> = self
            .package
            .formats
            .iter()
            .filter(|f| platform.produces(f))
            .cloned()
            .collect();

        // ...but a list that names no format for this platform would build
        // nothing at all, which is never what was meant.
        if matching.is_empty() {
            return Err(ShipError::Config {
                message: format!(
                    "package.formats = [{}] names no format {} can produce (expected one of: {})",
                    self.package
                        .formats
                        .iter()
                        .map(|f| format!("\"{f}\""))
                        .collect::<Vec<_>>()
                        .join(", "),
                    platform.as_str(),
                    platform.formats().join(", "),
                ),
            });
        }

        Ok(matching)
    }

    /// Effective compiled binary filename stem for this configuration.
    ///
    /// Uses `[build].example` when set, otherwise `package.binary_name()`.
    pub fn effective_binary_name(&self) -> &str {
        self.build
            .example()
            .unwrap_or_else(|| self.package.binary_name())
    }

    /// Validate `[build]` settings before invoking `cargo` or `trunk`.
    ///
    /// Rejects contradictory target/feature combinations, invalid Cargo
    /// profile aliases such as `"debug"`, and flag-like or empty tokens.
    pub fn validate_build(&self) -> Result<(), ShipError> {
        let build = &self.build;

        validate_optional_cargo_token("[build].package", build.package.as_deref())?;
        validate_optional_cargo_token("[build].example", build.example.as_deref())?;
        validate_optional_cargo_token("[build].profile", build.profile.as_deref())?;

        if build.example().is_some()
            && self
                .package
                .binary_name
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
        {
            return Err(ShipError::Config {
                message: "package.binary-name and [build].example cannot both be set — \
                          choose one Cargo target to build"
                    .into(),
            });
        }

        if build.profile_name() == "debug" {
            return Err(ShipError::Config {
                message: "[build].profile = \"debug\" is not a Cargo profile; use \"dev\" instead"
                    .into(),
            });
        }

        if build.all_features && (build.no_default_features || !build.features.is_empty()) {
            return Err(ShipError::Config {
                message: "[build].all-features cannot be combined with \
                          no-default-features or features"
                    .into(),
            });
        }

        for feat in &build.features {
            let trimmed = feat.trim();
            if trimmed.is_empty() {
                return Err(ShipError::Config {
                    message: "[build].features entries must not be empty".into(),
                });
            }
            if trimmed.starts_with('-') || trimmed.chars().any(char::is_whitespace) {
                return Err(ShipError::Config {
                    message: format!(
                        "[build].features contains invalid feature name \"{feat}\" \
                         (must not contain whitespace or start with '-')"
                    ),
                });
            }
        }

        Ok(())
    }
}

fn validate_optional_cargo_token(field: &str, value: Option<&str>) -> Result<(), ShipError> {
    let Some(raw) = value else {
        return Ok(());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ShipError::Config {
            message: format!("{field} must not be empty when specified"),
        });
    }
    if trimmed.starts_with('-')
        || trimmed.chars().any(char::is_whitespace)
        || trimmed.contains('/')
        || trimmed.contains('\\')
    {
        return Err(ShipError::Config {
            message: format!(
                "{field} = \"{raw}\" is not a valid Cargo target/profile name \
                 (must not contain whitespace, path separators, or start with '-')"
            ),
        });
    }
    Ok(())
}

/// Read an environment variable, returning `None` if unset or whitespace-only.
pub(crate) fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Resolve `path` relative to `project_dir`, returning it unchanged if already absolute.
pub(crate) fn resolve_project_path(project_dir: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        project_dir.join(path)
    }
}

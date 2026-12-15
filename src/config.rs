//! Configuration types for cargo-ship.
//!
//! Read from `[package.metadata.ship]` in Cargo.toml or from a standalone
//! `Ship.toml` file.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::ShipError;

/// Top-level Ship.toml configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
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
}

/// Package metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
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

impl PackageConfig {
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
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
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
///
/// Signing fields and `formats` apply to Windows builds as a whole. The
/// `[windows.exe]`, `[windows.nsis]`, and `[windows.wix]` sub-tables carry
/// options that only one format understands.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct WindowsConfig {
    /// Package formats to produce (e.g. `["exe"]`, `["exe", "nsis"]`, `["wix"]`).
    ///
    /// When set, this overrides `package.formats` for Windows builds.
    #[serde(default)]
    pub formats: Vec<String>,

    /// Legacy single-format shorthand: `"exe"`, `"nsis"`, or `"wix"`.
    ///
    /// Used when neither `[windows].formats` nor `package.formats` names a
    /// Windows format. Prefer `formats` for new configs.
    #[serde(default)]
    pub installer: Option<String>,

    /// Path to a `.pfx` / `.p12` code signing certificate (prefer `SHIP_WINDOWS_CERTIFICATE_PATH`).
    ///
    /// Supply the certificate password via `SHIP_WINDOWS_CERTIFICATE_PASSWORD`
    /// rather than in `Ship.toml`.
    #[serde(default)]
    pub certificate_path: Option<PathBuf>,

    /// Certificate thumbprint for store-based certs (prefer `SHIP_WINDOWS_CERTIFICATE_THUMBPRINT`).
    #[serde(default)]
    pub certificate_thumbprint: Option<String>,

    /// Timestamp server URL (overridden by `SHIP_WINDOWS_TIMESTAMP_URL`).
    #[serde(default)]
    pub timestamp_url: Option<String>,

    /// Use RFC 3161 Time-Stamp Protocol (`/tr` + `/td`) instead of Authenticode `/t`.
    #[serde(default)]
    pub tsp: bool,

    /// Digest algorithm for Authenticode signing (default: `"sha256"`).
    #[serde(default)]
    pub digest_algorithm: Option<String>,

    /// Allow installing an older version over a newer one (default: `true`).
    #[serde(default = "default_true")]
    pub allow_downgrades: bool,

    /// Custom signing command containing `%1` as the file placeholder
    /// (overridden by `SHIP_WINDOWS_SIGN_COMMAND`).
    #[serde(default)]
    pub sign_command: Option<String>,

    /// Portable `.exe` options (`[windows.exe]`).
    #[serde(default)]
    pub exe: Option<PortableExeConfig>,

    /// NSIS installer options (`[windows.nsis]`).
    #[serde(default)]
    pub nsis: Option<NsisConfig>,

    /// WiX MSI installer options (`[windows.wix]`).
    #[serde(default)]
    pub wix: Option<WixConfig>,
}

impl Default for WindowsConfig {
    fn default() -> Self {
        Self {
            formats: Vec::new(),
            installer: None,
            certificate_path: None,
            certificate_thumbprint: None,
            timestamp_url: None,
            tsp: false,
            digest_algorithm: None,
            allow_downgrades: true,
            sign_command: None,
            exe: None,
            nsis: None,
            wix: None,
        }
    }
}

/// Portable `.exe` options (`[windows.exe]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct PortableExeConfig {
    /// Embed the application `.ico` into the PE executable (default: `true`).
    #[serde(default = "default_true")]
    pub embed_icon: bool,

    /// Embed a Windows application manifest into the PE executable (default: `true`).
    ///
    /// When `manifest` is unset and the compiled binary does not already carry
    /// an embedded manifest, cargo-ship embeds a PerMonitorV2 DPI-aware, UTF-8,
    /// `asInvoker` manifest.
    #[serde(default = "default_true")]
    pub embed_manifest: bool,

    /// Path to a custom Windows `.manifest` XML file to embed.
    #[serde(default)]
    pub manifest: Option<PathBuf>,

    /// Embed Windows `VS_VERSION_INFO` metadata (product name, version, description,
    /// company) into the PE executable (default: `true`).
    #[serde(default = "default_true")]
    pub embed_version_info: bool,
}

impl Default for PortableExeConfig {
    fn default() -> Self {
        Self {
            embed_icon: true,
            embed_manifest: true,
            manifest: None,
            embed_version_info: true,
        }
    }
}

/// NSIS installer options (`[windows.nsis]`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct NsisConfig {
    /// Compression algorithm: `"zlib"`, `"bzip2"`, `"lzma"` (default), or `"off"`.
    #[serde(default)]
    pub compression: Option<String>,

    /// Install scope: `"current-user"` (default), `"per-machine"`, or `"both"`.
    #[serde(default)]
    pub install_mode: Option<String>,

    /// NSIS installer languages (e.g. `["English", "German"]`).
    #[serde(default)]
    pub languages: Vec<String>,

    /// Show a language picker before the installer runs when multiple languages are configured.
    #[serde(default)]
    pub display_language_selector: bool,

    /// Path to a custom `.nsi` Handlebars template.
    #[serde(default)]
    pub template: Option<PathBuf>,

    /// Custom NSIS script snippet inserted before the install section.
    #[serde(default)]
    pub preinstall_section: Option<String>,

    /// Path to a 150x57 BMP header image for installer pages.
    #[serde(default)]
    pub header_image: Option<PathBuf>,

    /// Path to a 164x314 BMP sidebar image for Welcome and Finish pages.
    #[serde(default)]
    pub sidebar_image: Option<PathBuf>,

    /// Path to an `.ico` used as the installer's own icon (defaults to the app `.ico`).
    #[serde(default)]
    pub installer_icon: Option<PathBuf>,

    /// App data paths offered for optional cleanup during uninstall
    /// (e.g. `["$LOCALAPPDATA/$PUBLISHER/$PRODUCTNAME"]`).
    #[serde(default)]
    pub appdata_paths: Vec<String>,
}

/// WiX MSI installer options (`[windows.wix]`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct WixConfig {
    /// WiX language identifiers (e.g. `["en-US", "de-DE"]`).
    #[serde(default)]
    pub languages: Vec<String>,

    /// Path to a custom `.wxs` template.
    #[serde(default)]
    pub template: Option<PathBuf>,

    /// Path to a 493x58 BMP banner image for installer dialogs.
    #[serde(default)]
    pub banner_path: Option<PathBuf>,

    /// Path to a 493x312 BMP image for Welcome and Finish dialogs.
    #[serde(default)]
    pub dialog_image_path: Option<PathBuf>,

    /// Enable FIPS-compliant algorithms in WiX.
    #[serde(default)]
    pub fips_compliant: bool,
}

/// Linux-specific configuration.
///
/// `dependencies` and `category` apply to every Linux format. The
/// `[linux.deb]`, `[linux.appimage]` and `[linux.pacman]` sub-tables carry
/// options that only one format understands.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct LinuxConfig {
    /// Package formats to produce (e.g. ["deb", "appimage"]).
    ///
    /// When set, this overrides `package.formats` for Linux builds.
    #[serde(default)]
    pub formats: Vec<String>,

    /// Runtime package dependencies, shared by the deb and pacman formats.
    ///
    /// Either format can override this with its own `depends` list.
    #[serde(default)]
    pub dependencies: Vec<String>,

    /// Desktop entry category.
    ///
    /// Accepts a freedesktop main category ("Development", "Graphics",
    /// "Utility", ...) or the same names [`MacosConfig::category`] takes.
    #[serde(default)]
    pub category: Option<String>,

    /// Generate a `.desktop` entry for the application.
    ///
    /// Defaults to true. Set false for CLI tools that should not appear in
    /// an application menu.
    #[serde(default = "default_true")]
    pub desktop_entry: bool,

    /// Debian-specific options.
    #[serde(default)]
    pub deb: Option<DebConfig>,

    /// AppImage-specific options.
    #[serde(default)]
    pub appimage: Option<AppImageConfig>,

    /// Pacman-specific options.
    #[serde(default)]
    pub pacman: Option<PacmanConfig>,
}

/// Debian package options (`[linux.deb]`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct DebConfig {
    /// Package dependencies, overriding [`LinuxConfig::dependencies`].
    #[serde(default)]
    pub depends: Vec<String>,

    /// Section in the Debian control file (e.g. "devel", "utils").
    #[serde(default)]
    pub section: Option<String>,

    /// Package priority ("required", "important", "standard", "optional",
    /// "extra"). Debian's own default is "optional".
    #[serde(default)]
    pub priority: Option<String>,

    /// Path to a custom desktop entry Handlebars template.
    ///
    /// Available variables: `categories`, `comment`, `exec`, `exec_arg`,
    /// `icon`, `name` and `mime_type`.
    ///
    /// Replaces cargo-ship's default entry, which sets `StartupNotify=true`
    /// so the desktop hands the application a startup activation token —
    /// without that key the window opens unfocused or behind the active one.
    /// A custom template should keep it.
    #[serde(default)]
    pub desktop_template: Option<PathBuf>,

    /// Name for the control file's `Package` field.
    ///
    /// Defaults to the kebab-cased package name.
    #[serde(default)]
    pub package_name: Option<String>,

    /// Extra files to place in the package, mapping source path to the
    /// destination path inside the package.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
}

/// AppImage options (`[linux.appimage]`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct AppImageConfig {
    /// Libraries from `/usr/lib*` to bundle into the AppImage.
    #[serde(default)]
    pub libs: Vec<String>,

    /// Binary paths to bundle into the AppImage (e.g. "/usr/bin/xdg-open").
    #[serde(default)]
    pub bins: Vec<String>,

    /// Globs of libraries to exclude from the AppImage (e.g. "libnss3*").
    #[serde(default)]
    pub excluded_libs: Vec<String>,

    /// linuxdeploy plugins to run, mapping plugin name to its download URL.
    #[serde(default)]
    pub linuxdeploy_plugins: BTreeMap<String, String>,

    /// Extra files to place in the AppImage, mapping source path to the
    /// destination path inside the package.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
}

/// Pacman package options (`[linux.pacman]`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct PacmanConfig {
    /// Package dependencies, overriding [`LinuxConfig::dependencies`].
    #[serde(default)]
    pub depends: Vec<String>,

    /// Additional packages this one provides.
    #[serde(default)]
    pub provides: Vec<String>,

    /// Packages that conflict with this one.
    #[serde(default)]
    pub conflicts: Vec<String>,

    /// Obsolete packages this one replaces.
    #[serde(default)]
    pub replaces: Vec<String>,

    /// Package sources recorded in the generated PKGBUILD.
    #[serde(default)]
    pub source: Vec<String>,

    /// Extra files to place in the package, mapping source path to the
    /// destination path inside the package.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
}

/// Web/WASM-specific configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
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
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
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
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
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
    /// Windows (portable .exe, NSIS, MSI)
    Windows,
    /// Linux (.deb, AppImage, RPM, Flatpak)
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
            Platform::Linux => &["deb", "appimage", "pacman"],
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
    /// Load and parse a `Ship.toml` configuration from `path`.
    ///
    /// Returns [`ShipError::Config`] if the file does not exist or cannot be parsed
    /// as valid TOML, and [`ShipError::Io`] on read failures.
    pub fn load(path: &Path) -> Result<Self, ShipError> {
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

        toml::from_str(&contents).map_err(|e| ShipError::Config {
            message: format!("failed to parse {}: {e}", path.display()),
        })
    }

    /// Load `Ship.toml` from `project_dir` (i.e. `project_dir.join("Ship.toml")`).
    pub fn load_from_dir(project_dir: &Path) -> Result<Self, ShipError> {
        Self::load(&project_dir.join("Ship.toml"))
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
            Platform::Linux => self.linux.as_ref().map(|l| &l.formats),
            Platform::Windows => self.windows.as_ref().map(|w| &w.formats),
            _ => None,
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

fn default_hook_timeout() -> u64 {
    300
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

// ---------------------------------------------------------------------------
// Hook path validation (H2)
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Config validation and credential warnings (C2)
// ---------------------------------------------------------------------------

/// Warnings produced by config validation.
#[derive(Debug, Clone)]
pub struct ConfigWarning {
    /// Human-readable warning message.
    pub message: String,
}

/// Validate a loaded config and return any warnings.
///
/// This checks for security issues like credentials stored in config files
/// rather than environment variables.
pub fn validate_config(config: &ShipConfig) -> Vec<ConfigWarning> {
    let mut warnings = Vec::new();

    if let Some(ref macos) = config.macos {
        if macos.signing_identity.is_some() {
            warnings.push(ConfigWarning {
                message: "Signing identity is set in Ship.toml — consider using \
                          SHIP_MACOS_SIGNING_IDENTITY environment variable instead \
                          to avoid committing credentials to version control"
                    .into(),
            });
        }
        if macos.apple_id.is_some() {
            warnings.push(ConfigWarning {
                message: "Apple ID is set in Ship.toml — consider using \
                          SHIP_APPLE_ID environment variable instead"
                    .into(),
            });
        }
        if macos.team_id.is_some() {
            warnings.push(ConfigWarning {
                message: "Team ID is set in Ship.toml — consider using \
                          SHIP_APPLE_TEAM_ID environment variable instead"
                    .into(),
            });
        }
    }

    if let Some(ref windows) = config.windows {
        if windows.certificate_path.is_some() {
            warnings.push(ConfigWarning {
                message: "Windows certificate path is set in Ship.toml — consider using \
                          SHIP_WINDOWS_CERTIFICATE_PATH environment variable instead"
                    .into(),
            });
        }
        if windows.certificate_thumbprint.is_some() {
            warnings.push(ConfigWarning {
                message: "Windows certificate thumbprint is set in Ship.toml — consider using \
                          SHIP_WINDOWS_CERTIFICATE_THUMBPRINT environment variable instead"
                    .into(),
            });
        }
    }

    warnings
}

// ---------------------------------------------------------------------------
// Validate all hook paths in a config
// ---------------------------------------------------------------------------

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

    // Validate platform-specific hooks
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

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// Minimal valid Ship.toml for testing.
    const MINIMAL_TOML: &str = r#"
[package]
name = "test-app"
version = "0.1.0"
"#;

    /// Full Ship.toml with all sections populated.
    const FULL_TOML: &str = r##"
[package]
name = "my-app"
version = "1.2.3"
identifier = "com.example.my-app"
description = "A test application"
authors = ["Alice", "Bob"]
license = "MIT"
homepage = "https://example.com"
universal-binary = true
formats = ["app", "dmg"]

[icons]
source = "assets/icon.png"

[macos]
minimum-system-version = "12.0"
signing-identity = "Developer ID Application: Test (TEAM123)"
entitlements = "assets/entitlements.plist"
category = "public.app-category.developer-tools"
apple-id = "test@example.com"
team-id = "TEAM123"

[windows]
installer = "nsis"
certificate-path = "certs/cert.pfx"
timestamp-url = "http://timestamp.digicert.com"
digest-algorithm = "sha256"

[linux]
formats = ["deb", "appimage"]
dependencies = ["libgtk-3-0"]
category = "Development"

[web]
use-trunk = true
optimize = true
display-mode = "standalone"
theme-color = "#ffffff"
service-worker = true

[assets]
files = ["data/**/*", "LICENSE"]

[hooks]
post-compile = ["scripts/version.sh"]
pre-bundle = ["scripts/strip.sh"]
post-bundle = ["scripts/validate.sh"]
post-sign = ["scripts/dsym.sh"]
post-package = ["scripts/notify.sh"]
timeout = 600

[hooks.macos]
post-bundle = ["scripts/macos-fixup.sh"]
"##;

    // -- Round-trip TOML parsing --

    #[test]
    fn parse_minimal_config() {
        let config: ShipConfig = toml::from_str(MINIMAL_TOML).expect("parse minimal TOML");
        assert_eq!(config.package.name, "test-app");
        assert_eq!(config.package.version, "0.1.0");
        assert!(config.macos.is_none());
        assert!(config.windows.is_none());
        assert!(config.linux.is_none());
        assert!(config.web.is_none());
        assert!(config.assets.is_none());
    }

    #[test]
    fn parse_full_config() {
        let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse full TOML");
        assert_eq!(config.package.name, "my-app");
        assert_eq!(config.package.version, "1.2.3");
        assert_eq!(
            config.package.identifier.as_deref(),
            Some("com.example.my-app")
        );
        assert!(config.package.universal_binary);
        assert_eq!(config.package.formats, vec!["app", "dmg"]);

        let macos = config.macos.as_ref().expect("macos section");
        assert_eq!(macos.minimum_system_version.as_deref(), Some("12.0"));
        assert_eq!(
            macos.category.as_deref(),
            Some("public.app-category.developer-tools")
        );

        let linux = config.linux.as_ref().expect("linux section");
        assert_eq!(linux.formats, vec!["deb", "appimage"]);
        assert_eq!(linux.dependencies, vec!["libgtk-3-0"]);

        let web = config.web.as_ref().expect("web section");
        assert_eq!(web.use_trunk, Some(true));
        assert!(web.optimize);
        assert!(web.service_worker);
    }

    #[test]
    fn round_trip_serialization() {
        let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse");
        let serialized = toml::to_string(&config).expect("serialize");
        let reparsed: ShipConfig = toml::from_str(&serialized).expect("reparse");
        assert_eq!(config.package.name, reparsed.package.name);
        assert_eq!(config.package.version, reparsed.package.version);
        assert_eq!(
            config.package.universal_binary,
            reparsed.package.universal_binary
        );
    }

    // -- Default values --

    #[test]
    fn default_values_applied() {
        let config: ShipConfig = toml::from_str(MINIMAL_TOML).expect("parse");
        assert!(!config.package.universal_binary);
        assert!(config.package.formats.is_empty());
        assert!(config.package.authors.is_empty());
        assert!(config.hooks.post_compile.is_empty());
        assert_eq!(config.hooks.timeout, 300); // default hook timeout
    }

    #[test]
    fn custom_hook_timeout() {
        let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse");
        assert_eq!(config.hooks.timeout, 600);
    }

    #[test]
    fn web_optimize_defaults_true() {
        let toml_str = r#"
[package]
name = "test"
version = "0.1.0"

[web]
"#;
        let config: ShipConfig = toml::from_str(toml_str).expect("parse");
        let web = config.web.expect("web section");
        assert!(web.optimize);
    }

    // -- Hook resolution --

    #[test]
    fn hook_resolution_cross_platform() {
        let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse");
        // Linux has no platform-specific overrides, so cross-platform hooks apply
        let hooks = config.hooks.resolve(HookStage::PostBundle, Platform::Linux);
        assert_eq!(hooks, &["scripts/validate.sh"]);
    }

    #[test]
    fn hook_resolution_platform_override() {
        let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse");
        // macOS has a post-bundle override
        let hooks = config.hooks.resolve(HookStage::PostBundle, Platform::Macos);
        assert_eq!(hooks, &["scripts/macos-fixup.sh"]);
    }

    #[test]
    fn hook_resolution_platform_no_override_falls_through() {
        let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse");
        // macOS has no post-compile override, so cross-platform applies
        let hooks = config
            .hooks
            .resolve(HookStage::PostCompile, Platform::Macos);
        assert_eq!(hooks, &["scripts/version.sh"]);
    }

    #[test]
    fn hook_resolution_empty_platform_section() {
        let toml_str = r#"
[package]
name = "test"
version = "0.1.0"

[hooks]
post-compile = ["global.sh"]

[hooks.macos]
"#;
        let config: ShipConfig = toml::from_str(toml_str).expect("parse");
        // Empty platform section should fall through to cross-platform
        let hooks = config
            .hooks
            .resolve(HookStage::PostCompile, Platform::Macos);
        assert_eq!(hooks, &["global.sh"]);
    }

    // -- Credential warnings (C2) --

    #[test]
    fn warns_on_credentials_in_config() {
        let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse");
        let warnings = validate_config(&config);
        // Should warn about signing_identity, apple_id, team_id, certificate_path
        assert!(warnings.len() >= 4);
        assert!(
            warnings
                .iter()
                .any(|w| w.message.contains("SHIP_MACOS_SIGNING_IDENTITY"))
        );
        assert!(warnings.iter().any(|w| w.message.contains("SHIP_APPLE_ID")));
        assert!(
            warnings
                .iter()
                .any(|w| w.message.contains("SHIP_APPLE_TEAM_ID"))
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.message.contains("SHIP_WINDOWS_CERTIFICATE_PATH"))
        );
    }

    #[test]
    fn no_warnings_for_clean_config() {
        let config: ShipConfig = toml::from_str(MINIMAL_TOML).expect("parse");
        let warnings = validate_config(&config);
        assert!(warnings.is_empty());
    }

    // -- Hook path validation (H2) --

    #[test]
    fn validate_hook_path_rejects_absolute() {
        let project_root = std::env::temp_dir();
        let result = validate_hook_path(&project_root, "/usr/bin/evil");
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("absolute path") || err.contains("hook"));
    }

    #[test]
    fn validate_hook_path_rejects_traversal() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let inner = dir.path().join("project");
        std::fs::create_dir_all(&inner).expect("create project dir");

        // Create a file outside the project
        let outside = dir.path().join("evil.sh");
        std::fs::write(&outside, "#!/bin/sh\necho pwned").expect("write");

        let result = validate_hook_path(&inner, "../evil.sh");
        assert!(result.is_err());
    }

    #[test]
    fn validate_hook_path_accepts_valid() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let scripts = dir.path().join("scripts");
        std::fs::create_dir_all(&scripts).expect("create scripts dir");
        let script = scripts.join("build.sh");
        std::fs::write(&script, "#!/bin/sh\necho ok").expect("write script");

        let result = validate_hook_path(dir.path(), "scripts/build.sh");
        assert!(result.is_ok());
    }

    // -- Platform as_str --

    #[test]
    fn platform_as_str() {
        assert_eq!(Platform::Macos.as_str(), "macos");
        assert_eq!(Platform::Windows.as_str(), "windows");
        assert_eq!(Platform::Linux.as_str(), "linux");
        assert_eq!(Platform::Web.as_str(), "web");
    }

    #[test]
    fn platform_from_str_and_resolve() {
        for (input, expected) in [
            ("macos", Platform::Macos),
            ("MAC", Platform::Macos),
            ("darwin", Platform::Macos),
            ("windows", Platform::Windows),
            ("win", Platform::Windows),
            ("linux", Platform::Linux),
            ("web", Platform::Web),
            ("wasm", Platform::Web),
            ("  MacOS  ", Platform::Macos),
        ] {
            assert_eq!(input.parse::<Platform>().expect("parse platform"), expected);
            assert_eq!(
                Platform::resolve(Some(input)).expect("resolve platform"),
                expected
            );
        }
        assert_eq!(
            Platform::resolve(None).expect("default host"),
            Platform::host()
        );
        assert!("solaris".parse::<Platform>().is_err());
    }

    #[test]
    fn ship_config_load_reads_and_reports_errors() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("Ship.toml");
        let err = ShipConfig::load(&missing).unwrap_err();
        assert!(err.to_string().contains("Ship.toml not found"));

        std::fs::write(&missing, MINIMAL_TOML).expect("write Ship.toml");
        let loaded = ShipConfig::load_from_dir(dir.path()).expect("load Ship.toml");
        assert_eq!(loaded.package.name, "test-app");
        assert_eq!(loaded.package.version, "0.1.0");

        std::fs::write(&missing, "not valid = [toml").expect("write invalid");
        let parse_err = ShipConfig::load(&missing).unwrap_err();
        assert!(parse_err.to_string().contains("failed to parse"));
    }

    #[test]
    fn resolve_project_path_preserves_absolute_and_joins_relative() {
        let project = Path::new("/workspace/app");
        assert_eq!(
            resolve_project_path(project, Path::new("certs/cert.pfx")),
            PathBuf::from("/workspace/app/certs/cert.pfx")
        );
        let abs = std::env::temp_dir().join("cert.pfx");
        assert_eq!(resolve_project_path(project, &abs), abs);
    }

    // -- HookEnv --

    #[test]
    fn hook_env_base_vars() {
        let config: ShipConfig = toml::from_str(MINIMAL_TOML).expect("parse");
        let env = HookEnv::new(&config, Platform::Macos, "release");
        assert_eq!(env.vars.get("SHIP_PACKAGE_NAME").unwrap(), "test-app");
        assert_eq!(env.vars.get("SHIP_BINARY_NAME").unwrap(), "test-app");
        assert_eq!(env.vars.get("SHIP_VERSION").unwrap(), "0.1.0");
        assert_eq!(env.vars.get("SHIP_PLATFORM").unwrap(), "macos");
        assert_eq!(env.vars.get("SHIP_PROFILE").unwrap(), "release");
    }

    #[test]
    fn binary_name_separates_display_name_from_cargo_binary() {
        let config: ShipConfig = toml::from_str(
            r#"
[package]
name = "Order History"
binary-name = "order-history"
version = "1.0.0"
"#,
        )
        .expect("parse");
        assert_eq!(config.package.name, "Order History");
        assert_eq!(config.package.binary_name(), "order-history");

        let env = HookEnv::new(&config, Platform::Linux, "release");
        assert_eq!(env.vars.get("SHIP_PACKAGE_NAME").unwrap(), "Order History");
        assert_eq!(env.vars.get("SHIP_BINARY_NAME").unwrap(), "order-history");
    }

    #[test]
    fn binary_name_defaults_to_package_name() {
        let config: ShipConfig = toml::from_str(MINIMAL_TOML).expect("parse");
        assert_eq!(config.package.binary_name, None);
        assert_eq!(config.package.binary_name(), "test-app");
    }

    #[test]
    fn build_config_parses_all_fields_and_resolves_profile_dirs() {
        let config: ShipConfig = toml::from_str(
            r#"
[package]
name = "Workspace App"
binary-name = "ws-app"
version = "0.1.0"

[build]
package = "ws-app-crate"
profile = "dist"
features = ["metal", "lumina/text"]
no-default-features = true
"#,
        )
        .expect("parse");

        assert!(config.validate_build().is_ok());
        assert_eq!(config.build.package(), Some("ws-app-crate"));
        assert_eq!(config.build.example(), None);
        assert_eq!(config.build.profile_name(), "dist");
        assert_eq!(config.build.target_profile_dir(), "dist");
        assert!(!config.build.is_dev_profile());
        assert_eq!(config.build.features, vec!["metal", "lumina/text"]);
        assert!(config.build.no_default_features);
        assert!(!config.build.all_features);
        assert_eq!(config.effective_binary_name(), "ws-app");
    }

    #[test]
    fn build_config_dev_profile_maps_to_debug_target_dir() {
        let config: ShipConfig = toml::from_str(
            r#"
[package]
name = "demo"
version = "0.1.0"

[build]
profile = "dev"
"#,
        )
        .expect("parse");

        assert!(config.validate_build().is_ok());
        assert_eq!(config.build.profile_name(), "dev");
        assert_eq!(config.build.target_profile_dir(), "debug");
        assert!(config.build.is_dev_profile());
    }

    #[test]
    fn build_config_example_sets_effective_binary_name_and_hook_env() {
        let config: ShipConfig = toml::from_str(
            r#"
[package]
name = "Music Visualizer"
version = "0.1.0"

[build]
example = "music_visualizer"
"#,
        )
        .expect("parse");

        assert!(config.validate_build().is_ok());
        assert_eq!(config.effective_binary_name(), "music_visualizer");

        let env = HookEnv::new(&config, Platform::Macos, config.build.profile_name());
        assert_eq!(
            env.vars.get("SHIP_PACKAGE_NAME").unwrap(),
            "Music Visualizer"
        );
        assert_eq!(
            env.vars.get("SHIP_BINARY_NAME").unwrap(),
            "music_visualizer"
        );
        assert_eq!(env.vars.get("SHIP_PROFILE").unwrap(), "release");
    }

    #[test]
    fn validate_build_rejects_conflicting_and_invalid_settings() {
        let both_targets: ShipConfig = toml::from_str(
            r#"
[package]
name = "Music Visualizer"
binary-name = "music-visualizer"
version = "0.1.0"

[build]
example = "music_visualizer"
"#,
        )
        .expect("parse");
        assert!(
            both_targets
                .validate_build()
                .unwrap_err()
                .to_string()
                .contains("cannot both be set")
        );

        let debug_profile: ShipConfig = toml::from_str(
            r#"
[package]
name = "demo"
version = "0.1.0"

[build]
profile = "debug"
"#,
        )
        .expect("parse");
        assert!(
            debug_profile
                .validate_build()
                .unwrap_err()
                .to_string()
                .contains("use \"dev\"")
        );

        let all_plus_features: ShipConfig = toml::from_str(
            r#"
[package]
name = "demo"
version = "0.1.0"

[build]
all-features = true
features = ["foo"]
"#,
        )
        .expect("parse");
        assert!(
            all_plus_features
                .validate_build()
                .unwrap_err()
                .to_string()
                .contains("all-features")
        );

        let flag_injection: ShipConfig = toml::from_str(
            r#"
[package]
name = "demo"
version = "0.1.0"

[build]
package = "--manifest-path=/etc/passwd"
"#,
        )
        .expect("parse");
        assert!(flag_injection.validate_build().is_err());

        let bad_feature: ShipConfig = toml::from_str(
            r#"
[package]
name = "demo"
version = "0.1.0"

[build]
features = ["--release"]
"#,
        )
        .expect("parse");
        assert!(bad_feature.validate_build().is_err());
    }

    #[test]
    fn hook_env_progressive_vars() {
        let config: ShipConfig = toml::from_str(MINIMAL_TOML).expect("parse");
        let env = HookEnv::new(&config, Platform::Linux, "debug")
            .with_target_triple("x86_64-unknown-linux-gnu")
            .with_binary_path(Path::new("/target/release/myapp"))
            .with_bundle_path(Path::new("/output/MyApp.app"))
            .with_package_path(Path::new("/output/MyApp.dmg"));
        assert_eq!(
            env.vars.get("SHIP_TARGET_TRIPLE").unwrap(),
            "x86_64-unknown-linux-gnu"
        );
        assert_eq!(
            env.vars.get("SHIP_BINARY_PATH").unwrap(),
            "/target/release/myapp"
        );
        assert_eq!(
            env.vars.get("SHIP_BUNDLE_PATH").unwrap(),
            "/output/MyApp.app"
        );
        assert_eq!(
            env.vars.get("SHIP_PACKAGE_PATH").unwrap(),
            "/output/MyApp.dmg"
        );
    }

    // -- Property-based tests (T3) --

    proptest::proptest! {
        #[test]
        fn arbitrary_toml_doesnt_panic(s in "\\PC*") {
            // Parsing arbitrary strings should never panic
            let _ = toml::from_str::<ShipConfig>(&s);
        }

        #[test]
        fn valid_config_round_trips(
            name in "[a-z][a-z0-9-]{0,20}",
            version in "[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}",
        ) {
            let toml_str = format!(
                "[package]\nname = \"{name}\"\nversion = \"{version}\"\n"
            );
            let config: ShipConfig = toml::from_str(&toml_str).expect("parse generated TOML");
            assert_eq!(config.package.name, name);
            assert_eq!(config.package.version, version);

            let serialized = toml::to_string(&config).expect("serialize");
            let reparsed: ShipConfig = toml::from_str(&serialized).expect("reparse");
            assert_eq!(reparsed.package.name, name);
            assert_eq!(reparsed.package.version, version);
        }
    }
}

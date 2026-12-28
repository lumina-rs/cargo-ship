//! Platform-specific configuration tables (`[macos]`, `[windows]`, `[linux]`, `[web]`).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// macOS-specific configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct MacosConfig {
    /// Package formats to produce (e.g. `["app"]`, `["app", "dmg"]`).
    ///
    /// When set, this overrides `package.formats` for macOS builds.
    #[serde(default)]
    pub formats: Vec<String>,

    /// Minimum macOS version (e.g. "11.0").
    #[serde(default)]
    pub minimum_system_version: Option<String>,

    /// Code signing identity name.
    #[serde(default)]
    pub signing_identity: Option<String>,

    /// Path to entitlements plist.
    ///
    /// Resolved relative to the project root. When signing is enabled and this
    /// field is omitted, `cargo-ship` generates a default hardened-runtime
    /// entitlements plist automatically.
    #[serde(default)]
    pub entitlements: Option<PathBuf>,

    /// Path to a custom `Info.plist` fragment merged into the bundle's `Info.plist`.
    ///
    /// Resolved relative to the project root. Any top-level `<dict>` keys in
    /// this file (such as `NSCameraUsageDescription` or `LSUIElement`) are
    /// merged into the generated `Info.plist` by `cargo-packager`.
    #[serde(default)]
    pub info_plist: Option<PathBuf>,

    /// Mark the application as a background/agent app (`LSUIElement = true`).
    ///
    /// Background apps do not appear in the Dock or Force Quit window.
    #[serde(default)]
    pub background_app: bool,

    /// App category (e.g. "public.app-category.developer-tools").
    #[serde(default)]
    pub category: Option<String>,

    /// Apple ID for notarization (prefer `SHIP_APPLE_ID`).
    #[serde(default)]
    pub apple_id: Option<String>,

    /// Team ID for notarization (prefer `SHIP_APPLE_TEAM_ID`).
    #[serde(default)]
    pub team_id: Option<String>,

    /// Path to an App Store Connect API `.p8` private key for notarization
    /// (prefer `SHIP_APPLE_API_KEY_PATH`).
    ///
    /// Resolved relative to the project root. Must be paired with `api-key-id`
    /// and `api-issuer` (or their `SHIP_APPLE_API_*` environment variables).
    #[serde(default)]
    pub api_key_path: Option<PathBuf>,

    /// App Store Connect API Key ID for notarization (prefer `SHIP_APPLE_API_KEY_ID`).
    #[serde(default)]
    pub api_key_id: Option<String>,

    /// App Store Connect API Issuer UUID for notarization (prefer `SHIP_APPLE_API_ISSUER`).
    #[serde(default)]
    pub api_issuer: Option<String>,

    /// Apple Disk Image (`.dmg`) window and layout options (`[macos.dmg]`).
    #[serde(default)]
    pub dmg: Option<DmgConfig>,
}

/// 2D coordinate used in macOS `.dmg` layout settings (`[macos.dmg]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct DmgPosition {
    /// Horizontal coordinate in points.
    pub x: u32,
    /// Vertical coordinate in points.
    pub y: u32,
}

impl DmgPosition {
    /// Create a new 2D point `(x, y)`.
    pub fn new(x: u32, y: u32) -> Self {
        Self { x, y }
    }
}

/// 2D window dimensions used in macOS `.dmg` layout settings (`[macos.dmg]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct DmgSize {
    /// Window width in points.
    pub width: u32,
    /// Window height in points.
    pub height: u32,
}

impl DmgSize {
    /// Create a new window size `(width, height)`.
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

/// Apple Disk Image (`.dmg`) customization options (`[macos.dmg]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct DmgConfig {
    /// Background image path (`png`, `jpg`, or `gif`), resolved relative to the project root.
    #[serde(default)]
    pub background: Option<PathBuf>,

    /// Initial Finder window position on screen (`{ x = 400, y = 200 }`).
    #[serde(default)]
    pub window_position: Option<DmgPosition>,

    /// Finder window dimensions (`{ width = 660, height = 400 }`).
    #[serde(default)]
    pub window_size: Option<DmgSize>,

    /// Application `.app` icon coordinates inside the DMG window.
    #[serde(default)]
    pub app_position: Option<DmgPosition>,

    /// `/Applications` symlink folder icon coordinates inside the DMG window.
    #[serde(default)]
    pub application_folder_position: Option<DmgPosition>,
}

/// Windows-specific configuration.
///
/// Signing fields and `formats` apply to Windows builds as a whole. The
/// `[windows.exe]`, `[windows.nsis]`, and `[windows.wix]` sub-tables carry
/// options that only one format understands.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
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
#[non_exhaustive]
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
#[non_exhaustive]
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
#[non_exhaustive]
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
/// `[linux.deb]`, `[linux.appimage]`, `[linux.pacman]`, and `[linux.rpm]`
/// sub-tables carry options that only one format understands.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct LinuxConfig {
    /// Package formats to produce (e.g. `["deb", "rpm", "appimage"]`).
    ///
    /// When set, this overrides `package.formats` for Linux builds.
    #[serde(default)]
    pub formats: Vec<String>,

    /// Runtime package dependencies, shared by the deb, pacman, and rpm formats.
    ///
    /// Each format can override this with its own dependency list
    /// (`[linux.deb].depends`, `[linux.pacman].depends`, `[linux.rpm].requires`).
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
    /// Defaults to `true`. Set `false` for CLI tools that should not appear in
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

    /// RPM-specific options (`[linux.rpm]`).
    #[serde(default)]
    pub rpm: Option<RpmConfig>,
}

impl Default for LinuxConfig {
    fn default() -> Self {
        Self {
            formats: Vec::new(),
            dependencies: Vec::new(),
            category: None,
            desktop_entry: true,
            deb: None,
            appimage: None,
            pacman: None,
            rpm: None,
        }
    }
}

/// Debian package options (`[linux.deb]`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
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
#[non_exhaustive]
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
#[non_exhaustive]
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

/// RPM package options (`[linux.rpm]`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct RpmConfig {
    /// RPM `Name` header field (defaults to a sanitized slug of `binary-name`
    /// or `package.name`).
    #[serde(default)]
    pub package_name: Option<String>,

    /// RPM `Release` tag (defaults to `"1"`, e.g. `"1.fc41"`, `"2.el9"`).
    #[serde(default)]
    pub release: Option<String>,

    /// Optional RPM `Epoch` tag (omitted when unset).
    #[serde(default)]
    pub epoch: Option<u32>,

    /// Single-line RPM `Summary` tag (defaults to the first non-empty line of
    /// `package.description`, or `package.name`).
    #[serde(default)]
    pub summary: Option<String>,

    /// Optional legacy RPM `Group` tag (e.g. `"Development/Tools"`).
    #[serde(default)]
    pub group: Option<String>,

    /// Optional RPM `Vendor` tag.
    #[serde(default)]
    pub vendor: Option<String>,

    /// Payload compression algorithm: `"gzip"` (default) or `"none"`.
    #[serde(default)]
    pub compression: Option<String>,

    /// Runtime dependencies (`Requires`), overriding [`LinuxConfig::dependencies`].
    ///
    /// Entries accept a bare package/capability name (`"glibc"`) or a versioned
    /// comparison (`"glibc >= 2.34"`, `"libfoo = 1.0"`, `"bar < 2.0"`).
    #[serde(default)]
    pub requires: Vec<String>,

    /// Additional capabilities or package names this package provides (`Provides`).
    #[serde(default)]
    pub provides: Vec<String>,

    /// Packages or capabilities that conflict with this package (`Conflicts`).
    #[serde(default)]
    pub conflicts: Vec<String>,

    /// Obsolete packages superseded by this package (`Obsoletes`).
    #[serde(default)]
    pub obsoletes: Vec<String>,

    /// Weak recommended dependencies (`Recommends`).
    #[serde(default)]
    pub recommends: Vec<String>,

    /// Weak suggested dependencies (`Suggests`).
    #[serde(default)]
    pub suggests: Vec<String>,

    /// Path to a custom `.desktop` entry template (resolved relative to
    /// `project_dir`).
    ///
    /// Supports the same `categories`, `comment`, `exec`, `exec_arg`, `icon`,
    /// `name`, and `mime_type` variables as `[linux.deb].desktop-template`.
    #[serde(default)]
    pub desktop_template: Option<PathBuf>,

    /// Extra files to place in the RPM, mapping source path (relative to
    /// `project_dir`) to the destination path inside the RPM.
    #[serde(default)]
    pub files: BTreeMap<String, String>,

    /// Configuration files marked `%config(noreplace)` inside the RPM, mapping
    /// source path (relative to `project_dir`) to the destination path inside
    /// the RPM (e.g. `"/etc/my-app/config.toml"`).
    #[serde(default)]
    pub config_files: BTreeMap<String, String>,

    /// Optional `%pre` scriptlet executed before installation.
    #[serde(default)]
    pub pre_install_script: Option<String>,

    /// Optional `%post` scriptlet executed after installation.
    #[serde(default)]
    pub post_install_script: Option<String>,

    /// Optional `%preun` scriptlet executed before uninstallation.
    #[serde(default)]
    pub pre_uninstall_script: Option<String>,

    /// Optional `%postun` scriptlet executed after uninstallation.
    #[serde(default)]
    pub post_uninstall_script: Option<String>,
}

/// Web/WASM-specific configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct WebConfig {
    /// Use Trunk for building (auto-detected if index.html with trunk directives exists).
    #[serde(default)]
    pub use_trunk: Option<bool>,

    /// Run wasm-opt on the output (default: `true`).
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

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            use_trunk: None,
            optimize: true,
            display_mode: None,
            theme_color: None,
            service_worker: false,
        }
    }
}

fn default_true() -> bool {
    true
}

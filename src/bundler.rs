//! Bundler — maps ShipConfig to cargo-packager's Config and invokes packaging.

use crate::compile;
use crate::config::{Platform, ShipConfig};
use crate::error::ShipError;
use crate::pipeline::PipelineEvent;
use crate::process::ProgressCallback;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Result of the bundling stage.
#[derive(Debug, Clone)]
pub struct BundleOutput {
    /// Paths to produced artifacts (.app, .dmg, .deb, etc.).
    pub artifacts: Vec<PathBuf>,
    /// Human-readable format name for each artifact.
    pub formats: Vec<String>,
}

/// Map a Ship.toml format string to cargo-packager's PackageFormat.
///
/// Note: `"exe"` (portable Windows executable) is handled directly by
/// [`crate::windows::package_portable_exe`] rather than `cargo-packager`.
fn parse_format(s: &str) -> Result<cargo_packager::PackageFormat, ShipError> {
    match s.to_lowercase().as_str() {
        "app" => Ok(cargo_packager::PackageFormat::App),
        "dmg" => Ok(cargo_packager::PackageFormat::Dmg),
        "nsis" => Ok(cargo_packager::PackageFormat::Nsis),
        "wix" | "msi" => Ok(cargo_packager::PackageFormat::Wix),
        "deb" => Ok(cargo_packager::PackageFormat::Deb),
        "appimage" => Ok(cargo_packager::PackageFormat::AppImage),
        "pacman" => Ok(cargo_packager::PackageFormat::Pacman),
        other => Err(ShipError::Config {
            message: format!("unknown package format: {other}"),
        }),
    }
}

/// Partition Windows requested formats into `(wants_portable_exe, packager_formats)`.
fn split_windows_formats(requested: &[String]) -> (bool, Vec<String>) {
    let mut wants_exe = false;
    let mut packager = Vec::new();
    for fmt in requested {
        if fmt.eq_ignore_ascii_case("exe") {
            wants_exe = true;
        } else {
            packager.push(fmt.clone());
        }
    }
    (wants_exe, packager)
}

fn parse_nsis_compression(s: &str) -> Result<cargo_packager::config::NsisCompression, ShipError> {
    match s.trim().to_ascii_lowercase().as_str() {
        "zlib" => Ok(cargo_packager::config::NsisCompression::Zlib),
        "bzip2" => Ok(cargo_packager::config::NsisCompression::Bzip2),
        "lzma" => Ok(cargo_packager::config::NsisCompression::Lzma),
        "off" | "none" => Ok(cargo_packager::config::NsisCompression::Off),
        other => Err(ShipError::Config {
            message: format!(
                "unknown [windows.nsis] compression: \"{other}\" (expected one of: zlib, bzip2, lzma, off)"
            ),
        }),
    }
}

fn parse_nsis_install_mode(
    s: &str,
) -> Result<cargo_packager::config::NSISInstallerMode, ShipError> {
    match s.trim().to_ascii_lowercase().as_str() {
        "current-user" | "currentuser" => {
            Ok(cargo_packager::config::NSISInstallerMode::CurrentUser)
        }
        "per-machine" | "permachine" => Ok(cargo_packager::config::NSISInstallerMode::PerMachine),
        "both" => Ok(cargo_packager::config::NSISInstallerMode::Both),
        other => Err(ShipError::Config {
            message: format!(
                "unknown [windows.nsis] install-mode: \"{other}\" (expected one of: current-user, per-machine, both)"
            ),
        }),
    }
}

/// Map a category string from Ship.toml to cargo-packager's AppCategory.
///
/// `AppCategory` is macOS-flavoured, but cargo-packager also derives the
/// freedesktop `Categories=` line of a `.desktop` entry from it. So this
/// accepts three spellings of the same idea — the macOS plist form
/// ("public.app-category.developer-tools"), the `AppCategory` variant name
/// ("DeveloperTool"), and the freedesktop main category ("Development") —
/// letting a Linux user write the word they would expect to write.
fn parse_category(s: &str) -> Option<cargo_packager::config::AppCategory> {
    use cargo_packager::config::AppCategory;
    // Accept both "public.app-category.X" (macOS plist style) and plain names
    let key = s
        .strip_prefix("public.app-category.")
        .unwrap_or(s)
        .to_lowercase()
        .replace('-', "");
    match key.as_str() {
        // freedesktop main categories whose name differs from the
        // AppCategory variant that produces them
        "development" => Some(AppCategory::DeveloperTool),
        "graphics" => Some(AppCategory::GraphicsAndDesign),
        "office" => Some(AppCategory::Productivity),
        "network" => Some(AppCategory::SocialNetworking),
        "audiovideo" => Some(AppCategory::Video),
        "audio" => Some(AppCategory::Music),
        "science" => Some(AppCategory::HealthcareAndFitness),
        // no AppCategory maps to "Settings;" or "System;"; Utility is the
        // closest sensible desktop-menu placement
        "settings" | "system" => Some(AppCategory::Utility),
        "developertools" | "developertool" => Some(AppCategory::DeveloperTool),
        "business" => Some(AppCategory::Business),
        "education" => Some(AppCategory::Education),
        "entertainment" => Some(AppCategory::Entertainment),
        "finance" => Some(AppCategory::Finance),
        "game" | "games" => Some(AppCategory::Game),
        "graphicsanddesign" | "graphicsdesign" => Some(AppCategory::GraphicsAndDesign),
        "healthcareandfitness" | "healthfitness" => Some(AppCategory::HealthcareAndFitness),
        "lifestyle" => Some(AppCategory::Lifestyle),
        "medical" => Some(AppCategory::Medical),
        "music" => Some(AppCategory::Music),
        "news" => Some(AppCategory::News),
        "photography" => Some(AppCategory::Photography),
        "productivity" => Some(AppCategory::Productivity),
        "reference" => Some(AppCategory::Reference),
        "socialnetworking" => Some(AppCategory::SocialNetworking),
        "sports" => Some(AppCategory::Sports),
        "travel" => Some(AppCategory::Travel),
        "utility" | "utilities" => Some(AppCategory::Utility),
        "video" => Some(AppCategory::Video),
        "weather" => Some(AppCategory::Weather),
        _ => None,
    }
}

/// The category string that applies to `platform`.
///
/// A Linux build prefers `[linux].category`, so a desktop entry can be
/// categorised without inventing a `[macos]` section, but falls back to it.
fn category_str(config: &ShipConfig, platform: Platform) -> Option<&str> {
    match platform {
        Platform::Linux => config.linux.as_ref().and_then(|l| l.category.as_deref()),
        _ => None,
    }
    .or_else(|| config.macos.as_ref().and_then(|m| m.category.as_deref()))
}

/// Resolve the configured category for `platform`.
///
/// A category that does not parse is an error: it used to be dropped
/// silently, which shipped a `.desktop` entry with an empty `Categories=`.
fn category_for(
    config: &ShipConfig,
    platform: Platform,
) -> Result<Option<cargo_packager::config::AppCategory>, ShipError> {
    let Some(cat) = category_str(config, platform) else {
        return Ok(None);
    };

    parse_category(cat)
        .map(Some)
        .ok_or_else(|| ShipError::Config {
            message: format!(
                "unknown category: {cat:?} (expected a freedesktop category such as \
             \"Development\", \"Graphics\" or \"Utility\", or a macOS category \
             such as \"public.app-category.developer-tools\")"
            ),
        })
}

/// Check the platform-dependent config that the bundler would otherwise only
/// reject at the bundling stage — after a full release build has been paid
/// for. Called at the top of the pipeline so a typo fails in milliseconds.
pub fn validate_for(config: &ShipConfig, platform: Platform) -> Result<(), ShipError> {
    if platform == Platform::Web {
        return Ok(());
    }
    for format in config.formats_for(platform)? {
        if platform == Platform::Windows && format.eq_ignore_ascii_case("exe") {
            continue;
        }
        parse_format(&format)?;
    }
    if platform == Platform::Windows
        && let Some(nsis) = config.windows.as_ref().and_then(|w| w.nsis.as_ref())
    {
        if let Some(ref comp) = nsis.compression {
            parse_nsis_compression(comp)?;
        }
        if let Some(ref mode) = nsis.install_mode {
            parse_nsis_install_mode(mode)?;
        }
    }
    category_for(config, platform)?;
    Ok(())
}

/// Build the cargo-packager Config from our ShipConfig + compilation outputs.
pub fn build_packager_config(
    config: &ShipConfig,
    platform: Platform,
    binary_path: &Path,
    icon_paths: &[PathBuf],
    target_triple: &str,
    project_dir: &Path,
) -> Result<cargo_packager::Config, ShipError> {
    let pkg = &config.package;

    // Determine output directory (honouring CARGO_TARGET_DIR when set)
    let out_dir = compile::target_dir(project_dir).join("ship");

    // Determine formats. `formats_for` picks the platform's own list over
    // the package-level one and rejects a list this platform cannot build,
    // so a cross-platform `package.formats` does the right thing per OS.
    // On Windows, `"exe"` is handled outside cargo-packager, so strip it here.
    let requested = config.formats_for(platform)?;
    let packager_requested = if platform == Platform::Windows {
        split_windows_formats(&requested).1
    } else {
        requested
    };
    let formats = if packager_requested.is_empty() {
        None // let cargo-packager use platform defaults
    } else {
        let fmts: Result<Vec<_>, _> = packager_requested.iter().map(|s| parse_format(s)).collect();
        Some(fmts?)
    };

    // Binary: cargo-packager resolves from binaries_dir using the compiled
    // Cargo binary name, which may differ from the user-facing `product_name`.
    let binary = cargo_packager::config::Binary::new(pkg.binary_name()).main(true);

    // Icon paths as strings (cargo-packager expects string paths/globs)
    let icons: Vec<String> = icon_paths
        .iter()
        .filter_map(|p| p.to_str().map(String::from))
        .collect();

    // Resources from [assets]
    let resources = config.assets.as_ref().and_then(|a| {
        if a.files.is_empty() {
            None
        } else {
            Some(
                a.files
                    .iter()
                    .map(|f| cargo_packager::config::Resource::Single(f.clone()))
                    .collect::<Vec<_>>(),
            )
        }
    });

    // Build the config — must use Default + field assignment since Config has private fields
    let mut packager_config = cargo_packager::Config::default();
    packager_config.product_name = pkg.name.clone();
    packager_config.version = pkg.version.clone();
    packager_config.binaries = vec![binary];
    packager_config.identifier = pkg.identifier.clone();
    packager_config.formats = formats;
    packager_config.out_dir = out_dir.clone();
    packager_config.binaries_dir = Some(binary_path.parent().unwrap_or(&out_dir).to_path_buf());
    packager_config.target_triple = Some(target_triple.to_string());
    packager_config.description = pkg.description.clone();
    packager_config.homepage = pkg.homepage.clone();
    packager_config.authors = if pkg.authors.is_empty() {
        None
    } else {
        Some(pkg.authors.clone())
    };
    packager_config.icons = if icons.is_empty() { None } else { Some(icons) };
    packager_config.resources = resources;

    packager_config.category = category_for(config, platform)?;

    // macOS-specific config
    if platform == Platform::Macos {
        packager_config.macos = Some(build_macos_config(config));
    }

    // Linux-specific config
    if platform == Platform::Linux {
        let linux = config.linux.clone().unwrap_or_default();

        // cargo-packager's LinuxConfig is #[non_exhaustive], so it has to be
        // built by assignment. Note its derived Default sets
        // generate_desktop_entry to false, the opposite of its serde default —
        // always assign the field rather than relying on Default.
        let mut linux_cfg = cargo_packager::config::LinuxConfig::default();
        linux_cfg.generate_desktop_entry = linux.desktop_entry;
        packager_config.linux = Some(linux_cfg);
        packager_config.deb = Some(build_deb_config(&linux, pkg));
        packager_config.appimage = Some(build_appimage_config(&linux));
        packager_config.pacman = Some(build_pacman_config(&linux));
    }

    // Windows-specific config (signing, NSIS, WiX, and `.ico` installer wiring)
    if platform == Platform::Windows {
        let win = config.windows.clone().unwrap_or_default();
        packager_config.windows = Some(build_windows_config(&win));
        packager_config.nsis = Some(build_nsis_config(&win, icon_paths, project_dir)?);
        packager_config.wix = Some(build_wix_config(&win, project_dir));
    }

    Ok(packager_config)
}

/// Convert a `BTreeMap` of extra package files to the `HashMap` cargo-packager
/// takes. We keep `BTreeMap` in our own config so Ship.toml round-trips in a
/// stable order.
fn file_map(files: &BTreeMap<String, String>) -> Option<HashMap<String, String>> {
    if files.is_empty() {
        None
    } else {
        Some(files.clone().into_iter().collect())
    }
}

/// Wrap a dependency list, treating empty as unset.
fn depends(list: &[String]) -> Option<cargo_packager::config::Dependencies> {
    if list.is_empty() {
        None
    } else {
        Some(cargo_packager::config::Dependencies::List(list.to_vec()))
    }
}

/// Sanitize a binary/crate name into a valid Debian control `Package` name
/// (lowercase ASCII letters, digits, `+`, `-`, `.`, starting with alphanumeric).
fn debian_package_slug(raw: &str) -> Option<String> {
    let mut slug = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() || matches!(lower, '+' | '.') {
            slug.push(lower);
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.len() >= 2
        && trimmed
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
    {
        Some(trimmed.to_string())
    } else {
        None
    }
}

/// Build the Debian-specific cargo-packager config.
fn build_deb_config(
    linux: &crate::config::LinuxConfig,
    pkg: &crate::config::PackageConfig,
) -> cargo_packager::config::DebianConfig {
    let mut deb = cargo_packager::config::DebianConfig::default();
    let cfg = linux.deb.clone().unwrap_or_default();

    // [linux.deb].depends overrides the shared [linux].dependencies
    deb.depends = depends(if cfg.depends.is_empty() {
        &linux.dependencies
    } else {
        &cfg.depends
    });
    deb.section = cfg.section.clone();
    deb.priority = cfg.priority.clone();
    deb.desktop_template = cfg.desktop_template.clone();
    // When `binary-name` separates the display name from the Cargo binary
    // (e.g. "Order History" vs "order-history"), default the Debian Package
    // field to the sanitized binary slug so dpkg never sees spaces or capitals.
    deb.package_name = cfg
        .package_name
        .clone()
        .or_else(|| pkg.binary_name.as_deref().and_then(debian_package_slug));
    deb.files = file_map(&cfg.files);

    deb
}

/// Build the AppImage-specific cargo-packager config.
fn build_appimage_config(
    linux: &crate::config::LinuxConfig,
) -> cargo_packager::config::AppImageConfig {
    let mut appimage = cargo_packager::config::AppImageConfig::default();
    let cfg = linux.appimage.clone().unwrap_or_default();

    let some_if_any = |v: &Vec<String>| (!v.is_empty()).then(|| v.clone());
    appimage.libs = some_if_any(&cfg.libs);
    appimage.bins = some_if_any(&cfg.bins);
    appimage.excluded_libs = some_if_any(&cfg.excluded_libs);
    appimage.linuxdeploy_plugins = file_map(&cfg.linuxdeploy_plugins);
    appimage.files = file_map(&cfg.files);

    appimage
}

/// Build the pacman-specific cargo-packager config.
fn build_pacman_config(linux: &crate::config::LinuxConfig) -> cargo_packager::config::PacmanConfig {
    let mut pacman = cargo_packager::config::PacmanConfig::default();
    let cfg = linux.pacman.clone().unwrap_or_default();

    // [linux.pacman].depends overrides the shared [linux].dependencies
    pacman.depends = depends(if cfg.depends.is_empty() {
        &linux.dependencies
    } else {
        &cfg.depends
    });
    let some_if_any = |v: &Vec<String>| (!v.is_empty()).then(|| v.clone());
    pacman.provides = some_if_any(&cfg.provides);
    pacman.conflicts = some_if_any(&cfg.conflicts);
    pacman.replaces = some_if_any(&cfg.replaces);
    pacman.source = some_if_any(&cfg.source);
    pacman.files = file_map(&cfg.files);

    pacman
}

/// Build the macOS-specific cargo-packager config.
fn build_macos_config(config: &ShipConfig) -> cargo_packager::config::MacOsConfig {
    let mut macos = cargo_packager::config::MacOsConfig::default();

    if let Some(ref cfg) = config.macos {
        macos.minimum_system_version = cfg.minimum_system_version.clone();
        macos.entitlements = cfg
            .entitlements
            .as_ref()
            .and_then(|p| p.to_str().map(String::from));

        // Signing identity: env var takes precedence
        macos.signing_identity = std::env::var("SHIP_MACOS_SIGNING_IDENTITY")
            .ok()
            .or_else(|| cfg.signing_identity.clone());

        // Notarization credentials from env vars
        let apple_id = std::env::var("SHIP_APPLE_ID")
            .ok()
            .or_else(|| cfg.apple_id.clone());
        let team_id = std::env::var("SHIP_APPLE_TEAM_ID")
            .ok()
            .or_else(|| cfg.team_id.clone());
        let password = std::env::var("SHIP_APPLE_PASSWORD").ok();

        if let (Some(id), Some(pw), Some(team)) = (apple_id, password, team_id) {
            macos.notarization_credentials = Some(
                cargo_packager::config::MacOsNotarizationCredentials::AppleId {
                    apple_id: OsString::from(id),
                    password: OsString::from(pw),
                    team_id: OsString::from(team),
                },
            );
        }
    }

    macos
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn resolve_optional_path(project_dir: &Path, path: Option<&PathBuf>) -> Option<PathBuf> {
    path.map(|p| {
        if p.is_absolute() {
            p.clone()
        } else {
            project_dir.join(p)
        }
    })
}

/// Build the Windows-specific cargo-packager config (with `SHIP_WINDOWS_*` env overrides).
fn build_windows_config(
    win: &crate::config::WindowsConfig,
) -> cargo_packager::config::WindowsConfig {
    let mut cfg = cargo_packager::config::WindowsConfig::default();
    cfg.digest_algorithm = win
        .digest_algorithm
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| Some("sha256".into()));
    cfg.certificate_thumbprint = env_non_empty("SHIP_WINDOWS_CERTIFICATE_THUMBPRINT")
        .or_else(|| win.certificate_thumbprint.clone());
    cfg.timestamp_url =
        env_non_empty("SHIP_WINDOWS_TIMESTAMP_URL").or_else(|| win.timestamp_url.clone());
    cfg.tsp = win.tsp;
    cfg.allow_downgrades = win.allow_downgrades;
    cfg.sign_command =
        env_non_empty("SHIP_WINDOWS_SIGN_COMMAND").or_else(|| win.sign_command.clone());
    cfg
}

/// Build the NSIS-specific cargo-packager config, wiring the generated `.ico`
/// as the installer icon when `[windows.nsis].installer-icon` is unset.
fn build_nsis_config(
    win: &crate::config::WindowsConfig,
    icon_paths: &[PathBuf],
    project_dir: &Path,
) -> Result<cargo_packager::config::NsisConfig, ShipError> {
    let mut nsis = cargo_packager::config::NsisConfig::default();
    let cfg = win.nsis.clone().unwrap_or_default();

    if let Some(ref comp) = cfg.compression {
        nsis.compression = Some(parse_nsis_compression(comp)?);
    }
    if let Some(ref mode) = cfg.install_mode {
        nsis.install_mode = parse_nsis_install_mode(mode)?;
    }
    if !cfg.languages.is_empty() {
        nsis.languages = Some(cfg.languages.clone());
    }
    nsis.display_language_selector = cfg.display_language_selector;
    nsis.template = resolve_optional_path(project_dir, cfg.template.as_ref());
    nsis.preinstall_section = cfg.preinstall_section.clone();
    nsis.header_image = resolve_optional_path(project_dir, cfg.header_image.as_ref());
    nsis.sidebar_image = resolve_optional_path(project_dir, cfg.sidebar_image.as_ref());
    nsis.installer_icon =
        resolve_optional_path(project_dir, cfg.installer_icon.as_ref()).or_else(|| {
            icon_paths
                .iter()
                .find(|p| {
                    p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("ico"))
                })
                .cloned()
        });
    if !cfg.appdata_paths.is_empty() {
        nsis.appdata_paths = Some(cfg.appdata_paths.clone());
    }

    Ok(nsis)
}

/// Build the WiX MSI cargo-packager config.
fn build_wix_config(
    win: &crate::config::WindowsConfig,
    project_dir: &Path,
) -> cargo_packager::config::WixConfig {
    let mut wix = cargo_packager::config::WixConfig::default();
    let cfg = win.wix.clone().unwrap_or_default();

    if !cfg.languages.is_empty() {
        wix.languages = Some(
            cfg.languages
                .iter()
                .map(|lang| cargo_packager::config::WixLanguage::Identifier(lang.clone()))
                .collect(),
        );
    }
    wix.template = resolve_optional_path(project_dir, cfg.template.as_ref());
    wix.banner_path = resolve_optional_path(project_dir, cfg.banner_path.as_ref());
    wix.dialog_image_path = resolve_optional_path(project_dir, cfg.dialog_image_path.as_ref());
    wix.fips_compliant = cfg.fips_compliant;

    wix
}

/// cargo-ship's default `.desktop` entry template.
///
/// cargo-packager's own default omits `StartupNotify`, and without that key a
/// launcher does not hand the application a startup token — winit's
/// `startup_notify` documentation names the key as the precondition for
/// delivery. An application that reads the token still opens unfocused or
/// behind the active window, because the desktop has nothing to distinguish it
/// from a window that raised itself and falls back to a timing heuristic.
///
/// Everything else matches cargo-packager's template, so overriding it changes
/// only this one key. The variables are the ones cargo-packager binds:
/// `categories`, `comment`, `exec`, `exec_arg`, `icon`, `name`, `mime_type`.
///
/// There is deliberately no `StartupWMClass`. The entry is written as
/// `{binary}.desktop`, and a toolkit's default application id is normally the
/// binary name too, so the two already agree; a hardcoded value would only
/// help an application that overrides its id, and would then be wrong for
/// every application that does not.
const DESKTOP_ENTRY_TEMPLATE: &str = r#"[Desktop Entry]
Categories={{categories}}
{{#if comment}}
Comment={{comment}}
{{/if}}
Exec={{exec}} {{exec_arg}}
{{#if icon}}
Icon={{icon}}
{{/if}}
Name={{name}}
StartupNotify=true
Terminal=false
Type=Application
{{#if mime_type}}
MimeType={{mime_type}}
{{/if}}
"#;

/// Whether cargo-ship should supply [`DESKTOP_ENTRY_TEMPLATE`] for this build.
///
/// Only when a desktop entry is actually being generated and the project has
/// not supplied a template of its own — a custom template is the author's
/// business, including whatever it says about `StartupNotify`.
fn needs_default_desktop_template(config: &cargo_packager::Config) -> bool {
    let generating = config
        .linux
        .as_ref()
        .is_some_and(|linux| linux.generate_desktop_entry);
    let has_custom = config
        .deb
        .as_ref()
        .is_some_and(|deb| deb.desktop_template.is_some());
    generating && !has_custom
}

/// Write [`DESKTOP_ENTRY_TEMPLATE`] beside the build output and point the
/// Debian config at it. AppImage and pacman read the same field, so one write
/// covers every Linux format.
fn apply_default_desktop_template(
    config: &mut cargo_packager::Config,
    out_dir: &Path,
) -> Result<(), ShipError> {
    let path = out_dir.join("desktop-entry.hbs");
    std::fs::write(&path, DESKTOP_ENTRY_TEMPLATE).map_err(|e| ShipError::Io {
        path: Some(path.clone()),
        source: e,
    })?;
    if let Some(deb) = config.deb.as_mut() {
        deb.desktop_template = Some(path);
    }
    Ok(())
}

/// Run the bundling stage (portable Windows `.exe` and/or `cargo-packager`).
pub fn bundle(
    config: &ShipConfig,
    platform: Platform,
    binary_path: &Path,
    icon_paths: &[PathBuf],
    target_triple: &str,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
) -> Result<BundleOutput, ShipError> {
    let mut artifacts = Vec::new();
    let mut formats = Vec::new();

    // Handle portable Windows `.exe` directly without invoking cargo-packager.
    let run_packager = if platform == Platform::Windows {
        let requested = config.formats_for(platform)?;
        let (wants_exe, packager_formats) = split_windows_formats(&requested);
        if wants_exe {
            let exe_path = crate::windows::package_portable_exe(
                config,
                binary_path,
                icon_paths,
                project_dir,
                progress,
            )?;
            artifacts.push(exe_path);
            formats.push("exe".to_string());
        }
        // Invoke cargo-packager if installer formats were explicitly requested,
        // or if no formats were specified at all (platform default).
        requested.is_empty() || !packager_formats.is_empty()
    } else {
        true
    };

    if run_packager {
        emit(progress, "Building packager configuration");

        let mut packager_config = build_packager_config(
            config,
            platform,
            binary_path,
            icon_paths,
            target_triple,
            project_dir,
        )?;

        // Ensure output directory exists
        std::fs::create_dir_all(&packager_config.out_dir).map_err(|e| ShipError::Io {
            path: Some(packager_config.out_dir.clone()),
            source: e,
        })?;

        // The template is written rather than embedded because cargo-packager
        // takes it as a path, and it needs the output directory to exist first.
        if needs_default_desktop_template(&packager_config) {
            let out_dir = packager_config.out_dir.clone();
            apply_default_desktop_template(&mut packager_config, &out_dir)?;
        }

        emit(progress, "Invoking cargo-packager");

        let outputs = cargo_packager::package(&packager_config).map_err(|e| ShipError::Bundle {
            message: format!("{e}"),
        })?;

        for output in &outputs {
            for path in &output.paths {
                artifacts.push(path.clone());
                formats.push(format!("{:?}", output.format));
            }
        }
    }

    Ok(BundleOutput { artifacts, formats })
}

fn emit(progress: &Option<ProgressCallback>, msg: &str) {
    if let Some(cb) = progress {
        cb(PipelineEvent::Output {
            line: msg.to_string(),
            is_stderr: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_known_formats() {
        assert!(matches!(
            parse_format("app"),
            Ok(cargo_packager::PackageFormat::App)
        ));
        assert!(matches!(
            parse_format("dmg"),
            Ok(cargo_packager::PackageFormat::Dmg)
        ));
        assert!(matches!(
            parse_format("nsis"),
            Ok(cargo_packager::PackageFormat::Nsis)
        ));
        assert!(matches!(
            parse_format("deb"),
            Ok(cargo_packager::PackageFormat::Deb)
        ));
        assert!(matches!(
            parse_format("appimage"),
            Ok(cargo_packager::PackageFormat::AppImage)
        ));
        assert!(parse_format("unknown").is_err());
    }

    #[test]
    fn category_mapping() {
        assert!(parse_category("public.app-category.developer-tools").is_some());
        assert!(parse_category("DeveloperTool").is_some());
        assert!(parse_category("not-a-real-category").is_none());
    }

    /// The keys cargo-packager's own template sets, which ours must keep.
    #[test]
    fn default_desktop_template_keeps_upstream_keys() {
        for key in [
            "Categories={{categories}}",
            "Comment={{comment}}",
            "Exec={{exec}} {{exec_arg}}",
            "Icon={{icon}}",
            "Name={{name}}",
            "Terminal=false",
            "Type=Application",
            "MimeType={{mime_type}}",
        ] {
            assert!(
                DESKTOP_ENTRY_TEMPLATE.contains(key),
                "default template dropped `{key}`"
            );
        }
    }

    /// The one key cargo-ship adds, and the reason this template exists.
    #[test]
    fn default_desktop_template_declares_startup_notify() {
        assert!(DESKTOP_ENTRY_TEMPLATE.contains("\nStartupNotify=true\n"));
    }

    /// A hardcoded WM class would be wrong for any app that sets its own
    /// application id; the entry name and the default id already agree.
    #[test]
    fn default_desktop_template_sets_no_wm_class() {
        assert!(!DESKTOP_ENTRY_TEMPLATE.contains("StartupWMClass"));
    }

    fn linux_config(generate_desktop_entry: bool) -> cargo_packager::Config {
        let mut config = cargo_packager::Config::default();
        let mut linux = cargo_packager::config::LinuxConfig::default();
        linux.generate_desktop_entry = generate_desktop_entry;
        config.linux = Some(linux);
        config.deb = Some(cargo_packager::config::DebianConfig::default());
        config
    }

    #[test]
    fn default_template_wanted_for_a_linux_entry() {
        assert!(needs_default_desktop_template(&linux_config(true)));
    }

    #[test]
    fn default_template_skipped_when_no_entry_is_generated() {
        assert!(!needs_default_desktop_template(&linux_config(false)));
    }

    #[test]
    fn default_template_never_overrides_a_custom_one() {
        let mut config = linux_config(true);
        if let Some(deb) = config.deb.as_mut() {
            deb.desktop_template = Some(PathBuf::from("/tmp/mine.hbs"));
        }
        assert!(!needs_default_desktop_template(&config));
    }

    /// macOS and Windows builds never populate `linux`, so nothing is written.
    #[test]
    fn default_template_skipped_off_linux() {
        assert!(!needs_default_desktop_template(
            &cargo_packager::Config::default()
        ));
    }

    #[test]
    fn applying_the_template_writes_it_and_points_deb_at_it() {
        let dir = std::env::temp_dir().join(format!(
            "cargo-ship-desktop-template-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let mut config = linux_config(true);
        apply_default_desktop_template(&mut config, &dir).unwrap();

        let path = config
            .deb
            .as_ref()
            .and_then(|deb| deb.desktop_template.clone())
            .expect("deb template path");
        assert_eq!(path, dir.join("desktop-entry.hbs"));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            DESKTOP_ENTRY_TEMPLATE
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn build_config_minimal() {
        let ship_config: ShipConfig = toml::from_str(
            r#"
[package]
name = "test-app"
version = "1.0.0"
identifier = "com.example.test"
"#,
        )
        .unwrap();

        let binary_path = Path::new("/tmp/target/release/test-app");
        let result = build_packager_config(
            &ship_config,
            Platform::Macos,
            binary_path,
            &[],
            "aarch64-apple-darwin",
            Path::new("/tmp/project"),
        );
        assert!(result.is_ok());
        let cfg = result.unwrap();
        assert_eq!(cfg.product_name, "test-app");
        assert_eq!(cfg.version, "1.0.0");
        assert_eq!(cfg.identifier.as_deref(), Some("com.example.test"));
        assert!(cfg.macos.is_some());
    }

    #[test]
    fn build_config_separates_display_name_and_binary_name() {
        let ship_config: ShipConfig = toml::from_str(
            r#"
[package]
name = "Order History"
binary-name = "order-history"
version = "1.0.0"
identifier = "com.example.order-history"
"#,
        )
        .unwrap();

        let binary_path = Path::new("/tmp/target/release/order-history");
        let cfg = build_packager_config(
            &ship_config,
            Platform::Linux,
            binary_path,
            &[],
            "x86_64-unknown-linux-gnu",
            Path::new("/tmp/project"),
        )
        .unwrap();

        assert_eq!(cfg.product_name, "Order History");
        assert_eq!(cfg.binaries.len(), 1);
        assert_eq!(cfg.binaries[0].path, Path::new("order-history"));
        assert_eq!(
            cfg.deb.as_ref().and_then(|d| d.package_name.as_deref()),
            Some("order-history")
        );
        assert!(cfg.icons.is_none());
    }

    #[test]
    fn build_windows_config_maps_nsis_wix_signing_and_ico() {
        let ship_config: ShipConfig = toml::from_str(
            r#"
[package]
name = "TaskFlow"
binary-name = "taskflow"
version = "1.2.0"
identifier = "com.example.taskflow"

[windows]
formats = ["exe", "nsis", "wix"]
certificate-thumbprint = "DEADBEEF"
timestamp-url = "http://timestamp.digicert.com"
tsp = true
digest-algorithm = "sha256"
allow-downgrades = false

[windows.nsis]
compression = "lzma"
install-mode = "per-machine"
languages = ["English", "German"]
display-language-selector = true
appdata-paths = ["$LOCALAPPDATA/$PUBLISHER/$PRODUCTNAME"]

[windows.wix]
languages = ["en-US", "de-DE"]
fips-compliant = true
"#,
        )
        .unwrap();

        assert!(validate_for(&ship_config, Platform::Windows).is_ok());

        let ico = PathBuf::from("/tmp/ship-icons/icon.ico");
        let cfg = build_packager_config(
            &ship_config,
            Platform::Windows,
            Path::new("/tmp/target/x86_64-pc-windows-msvc/release/taskflow.exe"),
            std::slice::from_ref(&ico),
            "x86_64-pc-windows-msvc",
            Path::new("/tmp/project"),
        )
        .unwrap();

        // `"exe"` is handled outside cargo-packager, so only Nsis + Wix reach packager.
        assert_eq!(
            cfg.formats,
            Some(vec![
                cargo_packager::PackageFormat::Nsis,
                cargo_packager::PackageFormat::Wix,
            ])
        );

        let win = cfg.windows.expect("windows config");
        assert_eq!(win.certificate_thumbprint.as_deref(), Some("DEADBEEF"));
        assert_eq!(
            win.timestamp_url.as_deref(),
            Some("http://timestamp.digicert.com")
        );
        assert!(win.tsp);
        assert!(!win.allow_downgrades);
        assert_eq!(win.digest_algorithm.as_deref(), Some("sha256"));

        let nsis = cfg.nsis.expect("nsis config");
        assert_eq!(
            nsis.compression,
            Some(cargo_packager::config::NsisCompression::Lzma)
        );
        assert_eq!(
            nsis.install_mode,
            cargo_packager::config::NSISInstallerMode::PerMachine
        );
        assert_eq!(
            nsis.languages,
            Some(vec!["English".to_string(), "German".to_string()])
        );
        assert!(nsis.display_language_selector);
        assert_eq!(nsis.installer_icon, Some(ico));
        assert_eq!(
            nsis.appdata_paths,
            Some(vec!["$LOCALAPPDATA/$PUBLISHER/$PRODUCTNAME".to_string()])
        );

        let wix = cfg.wix.expect("wix config");
        assert!(wix.fips_compliant);
        assert_eq!(wix.languages.as_ref().map(Vec::len), Some(2));
    }

    #[test]
    fn validate_for_rejects_bad_windows_nsis_options_and_accepts_exe() {
        let exe_only: ShipConfig = toml::from_str(
            r#"
[package]
name = "TaskFlow"
version = "0.1.0"
formats = ["exe"]
"#,
        )
        .unwrap();
        assert!(validate_for(&exe_only, Platform::Windows).is_ok());

        let bad_comp: ShipConfig = toml::from_str(
            r#"
[package]
name = "TaskFlow"
version = "0.1.0"

[windows]
formats = ["nsis"]

[windows.nsis]
compression = "gzip"
"#,
        )
        .unwrap();
        let err = validate_for(&bad_comp, Platform::Windows).unwrap_err();
        assert!(err.to_string().contains("compression"));

        let bad_mode: ShipConfig = toml::from_str(
            r#"
[package]
name = "TaskFlow"
version = "0.1.0"

[windows]
formats = ["nsis"]

[windows.nsis]
install-mode = "everybody"
"#,
        )
        .unwrap();
        let err = validate_for(&bad_mode, Platform::Windows).unwrap_err();
        assert!(err.to_string().contains("install-mode"));
    }

    #[test]
    fn formats_for_windows_supports_windows_formats_and_legacy_installer() {
        let with_installer: ShipConfig = toml::from_str(
            r#"
[package]
name = "demo"
version = "0.1.0"

[windows]
installer = "wix"
"#,
        )
        .unwrap();
        assert_eq!(
            with_installer.formats_for(Platform::Windows).unwrap(),
            vec!["wix"]
        );

        let with_formats: ShipConfig = toml::from_str(
            r#"
[package]
name = "demo"
version = "0.1.0"
formats = ["dmg", "deb"]

[windows]
formats = ["exe", "nsis"]
"#,
        )
        .unwrap();
        assert_eq!(
            with_formats.formats_for(Platform::Windows).unwrap(),
            vec!["exe", "nsis"]
        );
    }
}

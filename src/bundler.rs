//! Bundler — maps ShipConfig to cargo-packager's Config and invokes packaging.

use crate::config::{Platform, ShipConfig};
use crate::error::ShipError;
use crate::pipeline::PipelineEvent;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Result of the bundling stage.
#[derive(Debug, Clone)]
pub struct BundleOutput {
    /// Paths to produced artifacts (.app, .dmg, .deb, etc.).
    pub artifacts: Vec<PathBuf>,
    /// Human-readable format name for each artifact.
    pub formats: Vec<String>,
}

/// Map a Ship.toml format string to cargo-packager's PackageFormat.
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

    parse_category(cat).map(Some).ok_or_else(|| ShipError::Config {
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
    for format in config.formats_for(platform)? {
        parse_format(&format)?;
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

    // Determine output directory
    let out_dir = project_dir.join("target").join("ship");

    // Determine formats. `formats_for` picks the platform's own list over
    // the package-level one and rejects a list this platform cannot build,
    // so a cross-platform `package.formats` does the right thing per OS.
    let requested = config.formats_for(platform)?;
    let formats = if requested.is_empty() {
        None // let cargo-packager use platform defaults
    } else {
        let fmts: Result<Vec<_>, _> = requested.iter().map(|s| parse_format(s)).collect();
        Some(fmts?)
    };

    // Binary: cargo-packager resolves from binaries_dir
    let binary = cargo_packager::config::Binary::new(&pkg.name).main(true);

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
        packager_config.deb = Some(build_deb_config(&linux));
        packager_config.appimage = Some(build_appimage_config(&linux));
        packager_config.pacman = Some(build_pacman_config(&linux));
    }

    // Windows-specific config
    if platform == Platform::Windows {
        if let Some(ref win) = config.windows {
            let mut win_cfg = cargo_packager::config::WindowsConfig::default();
            win_cfg.digest_algorithm = win.digest_algorithm.clone();
            win_cfg.certificate_thumbprint = win.certificate_thumbprint.clone();
            win_cfg.timestamp_url = win.timestamp_url.clone();
            packager_config.windows = Some(win_cfg);
        }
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

/// Build the Debian-specific cargo-packager config.
fn build_deb_config(linux: &crate::config::LinuxConfig) -> cargo_packager::config::DebianConfig {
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
    deb.package_name = cfg.package_name.clone();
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
        macos.entitlements = cfg.entitlements.as_ref().and_then(|p| p.to_str().map(String::from));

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
            macos.notarization_credentials =
                Some(cargo_packager::config::MacOsNotarizationCredentials::AppleId {
                    apple_id: OsString::from(id),
                    password: OsString::from(pw),
                    team_id: OsString::from(team),
                });
        }
    }

    macos
}

/// Run the bundling stage via cargo-packager.
pub fn bundle(
    config: &ShipConfig,
    platform: Platform,
    binary_path: &Path,
    icon_paths: &[PathBuf],
    target_triple: &str,
    project_dir: &Path,
    progress: &Option<Arc<dyn Fn(PipelineEvent) + Send + Sync>>,
) -> Result<BundleOutput, ShipError> {
    emit(progress, "Building packager configuration");

    let packager_config = build_packager_config(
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

    emit(progress, "Invoking cargo-packager");

    let outputs =
        cargo_packager::package(&packager_config).map_err(|e| ShipError::Bundle {
            message: format!("{e}"),
        })?;

    let mut artifacts = Vec::new();
    let mut formats = Vec::new();

    for output in &outputs {
        for path in &output.paths {
            artifacts.push(path.clone());
            formats.push(format!("{:?}", output.format));
        }
    }

    Ok(BundleOutput { artifacts, formats })
}

fn emit(progress: &Option<Arc<dyn Fn(PipelineEvent) + Send + Sync>>, msg: &str) {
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
        assert!(matches!(parse_format("app"), Ok(cargo_packager::PackageFormat::App)));
        assert!(matches!(parse_format("dmg"), Ok(cargo_packager::PackageFormat::Dmg)));
        assert!(matches!(parse_format("nsis"), Ok(cargo_packager::PackageFormat::Nsis)));
        assert!(matches!(parse_format("deb"), Ok(cargo_packager::PackageFormat::Deb)));
        assert!(matches!(parse_format("appimage"), Ok(cargo_packager::PackageFormat::AppImage)));
        assert!(parse_format("unknown").is_err());
    }

    #[test]
    fn category_mapping() {
        assert!(parse_category("public.app-category.developer-tools").is_some());
        assert!(parse_category("DeveloperTool").is_some());
        assert!(parse_category("not-a-real-category").is_none());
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
}

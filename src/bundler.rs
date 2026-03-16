//! Bundler — maps ShipConfig to cargo-packager's Config and invokes packaging.

use crate::config::{Platform, ShipConfig};
use crate::error::ShipError;
use crate::pipeline::PipelineEvent;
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

/// Map category string from Ship.toml to cargo-packager's AppCategory.
fn parse_category(s: &str) -> Option<cargo_packager::config::AppCategory> {
    use cargo_packager::config::AppCategory;
    // Accept both "public.app-category.X" (macOS plist style) and plain names
    let key = s
        .strip_prefix("public.app-category.")
        .unwrap_or(s)
        .to_lowercase()
        .replace('-', "");
    match key.as_str() {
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

    // Determine formats
    let formats = if pkg.formats.is_empty() {
        None // let cargo-packager use platform defaults
    } else {
        let fmts: Result<Vec<_>, _> = pkg.formats.iter().map(|s| parse_format(s)).collect();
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

    // Category
    if let Some(ref macos_cfg) = config.macos {
        if let Some(ref cat) = macos_cfg.category {
            packager_config.category = parse_category(cat);
        }
    }

    // macOS-specific config
    if platform == Platform::Macos {
        packager_config.macos = Some(build_macos_config(config));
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

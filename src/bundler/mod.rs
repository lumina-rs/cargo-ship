//! Bundler — maps `ShipConfig` to `cargo-packager`'s `Config` and invokes packaging.

mod linux_fixups;
mod macos_fixups;
mod packager_config;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

use crate::config::{Platform, ShipConfig};
use crate::error::ShipError;
use crate::process::{ProgressCallback, emit_output};
pub(crate) use linux_fixups::DESKTOP_ENTRY_TEMPLATE;
use linux_fixups::{
    appimage_tools_dir, apply_appimage_apprun_fixup, apply_default_desktop_template,
    needs_appimage, needs_default_desktop_template,
};
pub(crate) use macos_fixups::DEFAULT_HARDENED_RUNTIME_ENTITLEMENTS;
#[cfg(test)]
pub(crate) use packager_config::build_packager_config;
pub(crate) use packager_config::build_packager_config_with_options;
use std::path::{Path, PathBuf};

/// Per-run bundler overrides supplied by [`crate::pipeline::ShipPipeline`].
#[derive(Debug, Clone, Default)]
pub(crate) struct BundleOptions {
    /// Custom output directory (defaults to `<target-dir>/ship`).
    pub out_dir: Option<PathBuf>,
    /// Skip code signing, notarization, and default hardened-runtime entitlements.
    pub no_sign: bool,
}

/// Result of the bundling stage.
#[derive(Debug, Clone)]
pub(crate) struct BundleOutput {
    /// Paths to produced artifacts (.app, .dmg, .deb, etc.).
    pub artifacts: Vec<PathBuf>,
    /// Human-readable format name for each artifact.
    pub formats: Vec<String>,
}

/// Map a `Ship.toml` format string to `cargo-packager`'s `PackageFormat`.
///
/// Note: `"exe"` (portable Windows executable) and `"rpm"` (pure-Rust Linux
/// RPM package) are handled directly by [`crate::windows::package_portable_exe`]
/// and [`crate::linux::package_rpm`] rather than `cargo-packager`.
pub(super) fn parse_format(s: &str) -> Result<cargo_packager::PackageFormat, ShipError> {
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
pub(super) fn split_windows_formats(requested: &[String]) -> (bool, Vec<String>) {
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

/// Partition Linux requested formats into `(wants_rpm, packager_formats)`.
pub(super) fn split_linux_formats(requested: &[String]) -> (bool, Vec<String>) {
    let mut wants_rpm = false;
    let mut packager = Vec::new();
    for fmt in requested {
        if fmt.eq_ignore_ascii_case("rpm") {
            wants_rpm = true;
        } else {
            packager.push(fmt.clone());
        }
    }
    (wants_rpm, packager)
}

pub(super) fn parse_nsis_compression(
    s: &str,
) -> Result<cargo_packager::config::NsisCompression, ShipError> {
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

pub(super) fn parse_nsis_install_mode(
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

/// Map a category string from `Ship.toml` to `cargo-packager`'s `AppCategory`.
///
/// `AppCategory` is macOS-flavoured, but cargo-packager also derives the
/// freedesktop `Categories=` line of a `.desktop` entry from it. So this
/// accepts three spellings of the same idea — the macOS plist form
/// ("public.app-category.developer-tools"), the `AppCategory` variant name
/// ("DeveloperTool"), and the freedesktop main category ("Development") —
/// letting a Linux user write the word they would expect to write.
pub(super) fn parse_category(s: &str) -> Option<cargo_packager::config::AppCategory> {
    use cargo_packager::config::AppCategory;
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
pub(crate) fn category_for(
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
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn validate_for(config: &ShipConfig, platform: Platform) -> Result<(), ShipError> {
    validate_for_with_options(config, platform, Path::new("."), &BundleOptions::default())
}

/// Validate platform-dependent config taking per-run [`BundleOptions`] into account.
pub(crate) fn validate_for_with_options(
    config: &ShipConfig,
    platform: Platform,
    project_dir: &Path,
    options: &BundleOptions,
) -> Result<(), ShipError> {
    if platform == Platform::Web {
        return Ok(());
    }
    let requested = config.formats_for(platform)?;
    for format in &requested {
        if (platform == Platform::Windows && format.eq_ignore_ascii_case("exe"))
            || (platform == Platform::Linux && format.eq_ignore_ascii_case("rpm"))
        {
            continue;
        }
        parse_format(format)?;
    }
    if platform == Platform::Linux {
        let (wants_rpm, _) = split_linux_formats(&requested);
        if wants_rpm || config.linux.as_ref().and_then(|l| l.rpm.as_ref()).is_some() {
            crate::linux::validate_rpm_config(config)?;
        }
        // cargo-packager's Linux platform default includes AppImage, and its
        // AppImage bundler hard-requires a square icon. Reject missing icons
        // here rather than after paying for a full release build.
        let explicit_appimage = requested.iter().any(|f| f.eq_ignore_ascii_case("appimage"));
        if (requested.is_empty() || explicit_appimage) && config.icons.source.is_none() {
            let message = if explicit_appimage {
                "AppImage packaging requires an application icon; set [icons].source to a square PNG (1024x1024 recommended)"
            } else {
                "Linux default formats include AppImage, which requires an application icon; set [icons].source to a square PNG (1024x1024 recommended), or set [linux].formats (e.g. [\"deb\"] or [\"rpm\"])"
            };
            return Err(ShipError::Config {
                message: message.into(),
            });
        }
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
    if platform == Platform::Macos {
        if let Some(dmg) = config.macos.as_ref().and_then(|m| m.dmg.as_ref())
            && let Some(size) = dmg.window_size
            && (size.width == 0 || size.height == 0)
        {
            return Err(ShipError::Config {
                message: format!(
                    "[macos.dmg] window-size must have non-zero width and height (got {}x{})",
                    size.width, size.height
                ),
            });
        }
        packager_config::validate_macos_notarization(config, project_dir, options.no_sign)?;
    }
    category_for(config, platform)?;
    config.validate_associations()?;
    Ok(())
}

/// Run the bundling stage (portable Windows `.exe` and/or `cargo-packager`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn bundle(
    config: &ShipConfig,
    platform: Platform,
    binary_path: &Path,
    icon_paths: &[PathBuf],
    target_triple: &str,
    project_dir: &Path,
    options: &BundleOptions,
    progress: &Option<ProgressCallback>,
) -> Result<BundleOutput, ShipError> {
    let mut artifacts = Vec::new();
    let mut formats = Vec::new();

    // Handle formats built natively outside cargo-packager (portable Windows
    // `.exe` and pure-Rust Linux `.rpm`).
    let run_packager = match platform {
        Platform::Windows => {
            let requested = config.formats_for(platform)?;
            let (wants_exe, packager_formats) = split_windows_formats(&requested);
            if wants_exe {
                let exe_path = crate::windows::package_portable_exe(
                    config,
                    binary_path,
                    icon_paths,
                    project_dir,
                    options.out_dir.as_deref(),
                    progress,
                )?;
                artifacts.push(exe_path);
                formats.push("exe".to_string());
            }
            // Invoke cargo-packager if installer formats were explicitly requested,
            // or if no formats were specified at all (platform default).
            requested.is_empty() || !packager_formats.is_empty()
        }
        Platform::Linux => {
            let requested = config.formats_for(platform)?;
            let (wants_rpm, packager_formats) = split_linux_formats(&requested);
            if wants_rpm {
                let rpm_path = crate::linux::package_rpm(
                    config,
                    binary_path,
                    icon_paths,
                    target_triple,
                    project_dir,
                    options.out_dir.as_deref(),
                    progress,
                )?;
                artifacts.push(rpm_path);
                formats.push("Rpm".to_string());
            }
            // Invoke cargo-packager if .deb/AppImage/pacman formats were requested,
            // or if no formats were specified at all (platform default).
            requested.is_empty() || !packager_formats.is_empty()
        }
        _ => true,
    };

    if run_packager {
        emit_output(progress, "Building packager configuration");

        let mut packager_config = build_packager_config_with_options(
            config,
            platform,
            binary_path,
            icon_paths,
            target_triple,
            project_dir,
            options,
        )?;

        std::fs::create_dir_all(&packager_config.out_dir).map_err(|e| ShipError::Io {
            path: Some(packager_config.out_dir.clone()),
            source: e,
        })?;

        // On macOS, restrict cargo-packager's bundle stage to creating an
        // unsigned `.app` bundle only. Code signing/notarization run in
        // `Stage::Sign` (after `post-bundle` hooks) and `.dmg` creation runs
        // in `Stage::Package` (after `post-sign` hooks).
        if platform == Platform::Macos {
            prepare_macos_bundle_stage_config(&mut packager_config);
        }

        // The template is written rather than embedded because cargo-packager
        // takes it as a path, and it needs the output directory to exist first.
        if needs_default_desktop_template(&packager_config) {
            let out_dir = packager_config.out_dir.clone();
            apply_default_desktop_template(&mut packager_config, &out_dir)?;
        }

        // Work around cargo-packager 0.11 caching AppRun-<arch> as 0764, which
        // newer appimagetool builds reject unless AppDir/AppRun is >= 0755.
        if needs_appimage(&packager_config, platform) {
            let tools_dir = appimage_tools_dir(&packager_config.out_dir);
            apply_appimage_apprun_fixup(&mut packager_config, &tools_dir)?;
        }

        emit_output(progress, "Invoking cargo-packager");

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

/// Strip signing/notarization/DMG from a macOS `cargo_packager::Config` so
/// `Stage::Bundle` produces only the unsigned `.app` bundle.
///
/// Signing and notarization execute later in `Stage::Sign` (after `post-bundle`
/// hooks have had a chance to modify `$SHIP_BUNDLE_PATH`), and `.dmg` creation
/// executes in `Stage::Package` (after `post-sign` hooks).
pub(super) fn prepare_macos_bundle_stage_config(config: &mut cargo_packager::Config) {
    config.formats = Some(vec![cargo_packager::PackageFormat::App]);
    if let Some(macos) = config.macos.as_mut() {
        macos.signing_identity = None;
        macos.notarization_credentials = None;
        macos.entitlements = None;
    }
}

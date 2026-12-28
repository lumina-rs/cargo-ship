//! Translation from `ShipConfig` into `cargo_packager::Config` and its per-platform tables.

use super::{
    BundleOptions, category_for, parse_format, parse_nsis_compression, parse_nsis_install_mode,
    split_linux_formats, split_windows_formats,
};
use crate::compile;
use crate::config::{
    BundleTypeRole, DeepLinkProtocol, FileAssociation, Platform, ShipConfig,
    discover_legal_notice_files_deduped, env_non_empty, resolve_project_path,
};
use crate::error::ShipError;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// Build the `cargo-packager` `Config` from our `ShipConfig` + compilation outputs
/// using default [`BundleOptions`].
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn build_packager_config(
    config: &ShipConfig,
    platform: Platform,
    binary_path: &Path,
    icon_paths: &[PathBuf],
    target_triple: &str,
    project_dir: &Path,
) -> Result<cargo_packager::Config, ShipError> {
    build_packager_config_with_options(
        config,
        platform,
        binary_path,
        icon_paths,
        target_triple,
        project_dir,
        &BundleOptions::default(),
    )
}

/// Build the `cargo-packager` `Config` from our `ShipConfig`, compilation outputs,
/// and per-run [`BundleOptions`].
pub(crate) fn build_packager_config_with_options(
    config: &ShipConfig,
    platform: Platform,
    binary_path: &Path,
    icon_paths: &[PathBuf],
    target_triple: &str,
    project_dir: &Path,
    options: &BundleOptions,
) -> Result<cargo_packager::Config, ShipError> {
    let pkg = &config.package;
    let out_dir = options
        .out_dir
        .clone()
        .unwrap_or_else(|| compile::target_dir(project_dir).join("ship"));

    // On Windows (`"exe"`) and Linux (`"rpm"`), native-packaged formats are
    // handled outside cargo-packager, so strip them here.
    let requested = config.formats_for(platform)?;
    let packager_requested = match platform {
        Platform::Windows => split_windows_formats(&requested).1,
        Platform::Linux => split_linux_formats(&requested).1,
        _ => requested,
    };
    let formats = if packager_requested.is_empty() {
        None // let cargo-packager use platform defaults
    } else {
        let fmts: Result<Vec<_>, _> = packager_requested.iter().map(|s| parse_format(s)).collect();
        Some(fmts?)
    };

    // Binary: cargo-packager resolves from binaries_dir using the compiled
    // Cargo binary or example name, which may differ from `product_name`.
    let binary = cargo_packager::config::Binary::new(config.effective_binary_name()).main(true);

    let icons: Vec<String> = icon_paths
        .iter()
        .filter_map(|p| p.to_str().map(String::from))
        .collect();

    let resources = build_resources(config, project_dir);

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
    packager_config.file_associations =
        build_file_associations(&config.file_associations, platform);
    packager_config.deep_link_protocols = build_deep_link_protocols(&config.deep_link_protocols);

    if platform == Platform::Macos {
        packager_config.macos = Some(build_macos_config(config, project_dir, options.no_sign)?);
        packager_config.dmg = build_dmg_config(config, project_dir);
    }

    if platform == Platform::Linux {
        let linux = config.linux.clone().unwrap_or_default();

        // cargo-packager's LinuxConfig is #[non_exhaustive], so it has to be
        // built by assignment. Note its derived Default sets
        // generate_desktop_entry to false, the opposite of its serde default —
        // always assign the field rather than relying on Default.
        let mut linux_cfg = cargo_packager::config::LinuxConfig::default();
        linux_cfg.generate_desktop_entry = linux.desktop_entry;
        packager_config.linux = Some(linux_cfg);
        packager_config.deb = Some(build_deb_config(&linux, config));
        packager_config.appimage = Some(build_appimage_config(&linux));
        packager_config.pacman = Some(build_pacman_config(&linux));
    }

    if platform == Platform::Windows {
        let win = config.windows.clone().unwrap_or_default();
        packager_config.windows = Some(build_windows_config(&win, project_dir, options.no_sign));
        packager_config.nsis = Some(build_nsis_config(&win, icon_paths, project_dir)?);
        packager_config.wix = Some(build_wix_config(&win, project_dir));
    }

    Ok(packager_config)
}

/// Resolve explicit `[assets].files` against `project_dir` and append any
/// auto-discovered root legal/notice files not already covered by explicit
/// entries.
///
/// Regular files are passed as `Resource::Mapped` so `cargo-packager` copies
/// them directly without running `glob::glob` (which resolves relative to
/// process CWD and treats `[`/`]` in directory names as glob patterns).
fn build_resources(
    config: &ShipConfig,
    project_dir: &Path,
) -> Option<Vec<cargo_packager::config::Resource>> {
    let explicit_files: &[String] = config
        .assets
        .as_ref()
        .map(|a| a.files.as_slice())
        .unwrap_or(&[]);

    let mut resources = Vec::new();
    for entry in explicit_files {
        let resolved = resolve_project_path(project_dir, Path::new(entry));
        let resolved_str = resolved.to_string_lossy().into_owned();
        if resolved.is_file()
            && let Some(name) = resolved.file_name().and_then(|n| n.to_str())
        {
            resources.push(cargo_packager::config::Resource::Mapped {
                src: resolved_str,
                target: PathBuf::from(name),
            });
        } else {
            resources.push(cargo_packager::config::Resource::Single(resolved_str));
        }
    }

    if config.include_legal_notices() {
        for notice_path in discover_legal_notice_files_deduped(project_dir, explicit_files) {
            let Some(name) = notice_path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            resources.push(cargo_packager::config::Resource::Mapped {
                src: notice_path.to_string_lossy().into_owned(),
                target: PathBuf::from(name),
            });
        }
    }

    (!resources.is_empty()).then_some(resources)
}

/// Convert a `BTreeMap` of extra package files to the `HashMap` cargo-packager
/// takes. We keep `BTreeMap` in our own config so `Ship.toml` round-trips in a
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

fn build_deb_config(
    linux: &crate::config::LinuxConfig,
    config: &ShipConfig,
) -> cargo_packager::config::DebianConfig {
    let pkg = &config.package;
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
    // When `binary-name` or `[build].example` separates the display name from
    // the Cargo binary (e.g. "Order History" vs "order-history"), default the
    // Debian Package field to the sanitized binary slug so dpkg never sees
    // spaces or capitals.
    deb.package_name = cfg.package_name.clone().or_else(|| {
        pkg.binary_name
            .as_deref()
            .or_else(|| config.build.example())
            .and_then(debian_package_slug)
    });
    deb.files = file_map(&cfg.files);

    deb
}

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

fn build_macos_config(
    config: &ShipConfig,
    project_dir: &Path,
    no_sign: bool,
) -> Result<cargo_packager::config::MacOsConfig, ShipError> {
    build_macos_config_with(config, project_dir, no_sign, env_non_empty)
}

/// Pure, env-injectable macOS packager config builder so unit tests can verify
/// environment-variable precedence and partial-credential errors without
/// mutating process-wide environment state.
pub(super) fn build_macos_config_with<F>(
    config: &ShipConfig,
    project_dir: &Path,
    no_sign: bool,
    env_fn: F,
) -> Result<cargo_packager::config::MacOsConfig, ShipError>
where
    F: Fn(&str) -> Option<String>,
{
    let cfg = config.macos.clone().unwrap_or_default();
    let mut macos = cargo_packager::config::MacOsConfig::default();

    macos.minimum_system_version = cfg.minimum_system_version.clone();
    macos.info_plist_path = cfg
        .info_plist
        .as_ref()
        .map(|p| resolve_project_path(project_dir, p));
    macos.background_app = cfg.background_app;

    if no_sign {
        return Ok(macos);
    }

    let resolved = crate::macos::resolve_signing_with(config, project_dir, no_sign, env_fn)?;
    macos.entitlements = resolved
        .entitlements
        .map(|p| p.to_string_lossy().into_owned());
    macos.signing_identity = resolved.signing_identity;
    macos.notarization_credentials = resolved
        .notarization
        .as_ref()
        .map(crate::macos::MacosNotarization::to_packager_credentials);

    Ok(macos)
}

/// Validate macOS notarization credentials against the live environment.
pub(super) fn validate_macos_notarization(
    config: &ShipConfig,
    project_dir: &Path,
    no_sign: bool,
) -> Result<(), ShipError> {
    crate::macos::validate_notarization(config, project_dir, no_sign)
}

fn build_dmg_config(
    config: &ShipConfig,
    project_dir: &Path,
) -> Option<cargo_packager::config::DmgConfig> {
    let cfg = config.macos.as_ref()?.dmg.as_ref()?;
    let mut dmg = cargo_packager::config::DmgConfig::new();
    if let Some(ref bg) = cfg.background {
        dmg = dmg.background(resolve_project_path(project_dir, bg));
    }
    if let Some(pos) = cfg.window_position {
        dmg = dmg.window_position(cargo_packager::config::Position { x: pos.x, y: pos.y });
    }
    if let Some(size) = cfg.window_size {
        dmg = dmg.window_size(cargo_packager::config::Size {
            width: size.width,
            height: size.height,
        });
    }
    if let Some(pos) = cfg.app_position {
        dmg = dmg.app_position(cargo_packager::config::Position { x: pos.x, y: pos.y });
    }
    if let Some(pos) = cfg.application_folder_position {
        dmg = dmg.app_folder_position(cargo_packager::config::Position { x: pos.x, y: pos.y });
    }
    Some(dmg)
}

fn resolve_optional_path(project_dir: &Path, path: Option<&PathBuf>) -> Option<PathBuf> {
    path.map(|p| resolve_project_path(project_dir, p))
}

fn build_windows_config(
    win: &crate::config::WindowsConfig,
    project_dir: &Path,
    no_sign: bool,
) -> cargo_packager::config::WindowsConfig {
    let mut cfg = cargo_packager::config::WindowsConfig::default();
    cfg.allow_downgrades = win.allow_downgrades;
    if !no_sign {
        let signing = crate::windows::resolve_signing(Some(win), project_dir);
        cfg.digest_algorithm = Some(signing.digest_algorithm);
        cfg.certificate_thumbprint = signing.certificate_thumbprint;
        cfg.timestamp_url = signing.timestamp_url;
        cfg.tsp = signing.tsp;
        cfg.sign_command = signing.sign_command;
    }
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

fn map_bundle_type_role(role: BundleTypeRole) -> cargo_packager::config::BundleTypeRole {
    match role {
        BundleTypeRole::Editor => cargo_packager::config::BundleTypeRole::Editor,
        BundleTypeRole::Viewer => cargo_packager::config::BundleTypeRole::Viewer,
        BundleTypeRole::Shell => cargo_packager::config::BundleTypeRole::Shell,
        BundleTypeRole::QlGenerator => cargo_packager::config::BundleTypeRole::QLGenerator,
        BundleTypeRole::None => cargo_packager::config::BundleTypeRole::None,
    }
}

fn build_file_associations(
    associations: &[FileAssociation],
    platform: Platform,
) -> Option<Vec<cargo_packager::config::FileAssociation>> {
    let mapped: Vec<_> = associations
        .iter()
        .filter(|assoc| {
            // macOS `CFBundleDocumentTypes` indexes `extensions[0]` when `name` is unset,
            // and Windows registry entries require extensions. Linux `.desktop` entries can
            // still carry MIME-only associations (e.g. `inode/directory`).
            platform == Platform::Linux || !assoc.extensions.is_empty()
        })
        .map(|assoc| {
            let mut item = cargo_packager::config::FileAssociation::new(
                assoc.extensions.iter().map(|e| e.trim()),
            )
            .role(map_bundle_type_role(assoc.role));
            if let Some(ref mime) = assoc.mime_type {
                item = item.mime_type(mime.trim());
            }
            if let Some(ref desc) = assoc.description {
                item = item.description(desc.clone());
            }
            if let Some(ref name) = assoc.name {
                item = item.name(name.clone());
            }
            item
        })
        .collect();

    (!mapped.is_empty()).then_some(mapped)
}

fn build_deep_link_protocols(
    protocols: &[DeepLinkProtocol],
) -> Option<Vec<cargo_packager::config::DeepLinkProtocol>> {
    let mapped: Vec<_> = protocols
        .iter()
        .map(|proto| {
            let mut item = cargo_packager::config::DeepLinkProtocol::new(
                proto.schemes.iter().map(|s| s.trim()),
            )
            .role(map_bundle_type_role(proto.role));
            if let Some(ref name) = proto.name {
                item = item.name(name.clone());
            }
            item
        })
        .collect();

    (!mapped.is_empty()).then_some(mapped)
}

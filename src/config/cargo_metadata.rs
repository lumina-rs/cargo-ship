//! Loading `ShipConfig` from `[package.metadata.ship]` (or `[workspace.metadata.ship]`)
//! inside a `Cargo.toml` manifest.

use serde::Deserialize;
use std::path::{Path, PathBuf};

use super::{
    AssetConfig, BuildConfig, DeepLinkProtocol, DistributeConfig, FileAssociation, HooksConfig,
    IconConfig, LinuxConfig, MacosConfig, PackageConfig, ShipConfig, WebConfig, WindowsConfig,
};
use crate::error::ShipError;

/// Optional `[package.metadata.ship.package]` sub-table mirroring `Ship.toml`'s `[package]`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct CargoMetadataPackageOverride {
    name: Option<String>,
    binary_name: Option<String>,
    version: Option<String>,
    identifier: Option<String>,
    description: Option<String>,
    authors: Option<Vec<String>>,
    license: Option<String>,
    homepage: Option<String>,
    universal_binary: Option<bool>,
    formats: Option<Vec<String>>,
}

/// Shape of `[package.metadata.ship]` (or `[workspace.metadata.ship]`) in `Cargo.toml`.
///
/// Accepts package-level keys either directly under `[package.metadata.ship]`
/// (the ergonomic Cargo metadata style, inheriting `name`, `version`,
/// `description`, `authors`, `license`, and `homepage` from `[package]`) or
/// under a nested `[package.metadata.ship.package]` table mirroring `Ship.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct CargoMetadataShip {
    // Flat package-level overrides (ergonomic Cargo.toml metadata style).
    name: Option<String>,
    binary_name: Option<String>,
    version: Option<String>,
    identifier: Option<String>,
    description: Option<String>,
    authors: Option<Vec<String>>,
    license: Option<String>,
    homepage: Option<String>,
    universal_binary: Option<bool>,
    formats: Option<Vec<String>>,

    // Optional nested `[package.metadata.ship.package]` table mirroring `Ship.toml`.
    package: Option<CargoMetadataPackageOverride>,

    // Standard `Ship.toml` sections.
    #[serde(default)]
    build: BuildConfig,
    #[serde(default)]
    icons: IconConfig,
    #[serde(default)]
    macos: Option<MacosConfig>,
    #[serde(default)]
    windows: Option<WindowsConfig>,
    #[serde(default)]
    linux: Option<LinuxConfig>,
    #[serde(default)]
    web: Option<WebConfig>,
    #[serde(default)]
    assets: Option<AssetConfig>,
    #[serde(default)]
    hooks: HooksConfig,
    #[serde(default)]
    file_associations: Vec<FileAssociation>,
    #[serde(default)]
    deep_link_protocols: Vec<DeepLinkProtocol>,
    #[serde(default)]
    distribute: Option<DistributeConfig>,
}

/// Returns `true` if `cargo_toml_path` exists and declares a
/// `[package.metadata.ship]` or `[workspace.metadata.ship]` table.
///
/// Returns `false` if the file is missing or does not contain either section.
/// Parse errors on an unreadable or malformed `Cargo.toml` are handled when
/// [`load_from_cargo_toml`] actually loads the file; here, malformed TOML
/// returns `false` unless the caller explicitly loads `Cargo.toml`.
pub(crate) fn cargo_toml_has_ship_metadata(cargo_toml_path: &Path) -> bool {
    let Ok(contents) = std::fs::read_to_string(cargo_toml_path) else {
        return false;
    };
    let Ok(doc) = contents.parse::<toml::Table>() else {
        return false;
    };
    extract_ship_metadata(&doc).is_some()
}

/// Load a [`ShipConfig`] from `[package.metadata.ship]` (or
/// `[workspace.metadata.ship]`) inside the given `Cargo.toml`.
pub(crate) fn load_from_cargo_toml(path: &Path) -> Result<ShipConfig, ShipError> {
    if !path.exists() {
        return Err(ShipError::Config {
            message: format!("Cargo.toml not found at {}", path.display()),
        });
    }

    let contents = std::fs::read_to_string(path).map_err(|source| ShipError::Io {
        path: Some(path.to_path_buf()),
        source,
    })?;

    let doc: toml::Table = toml::from_str(&contents).map_err(|e| ShipError::Config {
        message: format!("failed to parse {}: {e}", path.display()),
    })?;

    let (section_name, metadata_value) =
        extract_ship_metadata(&doc).ok_or_else(|| ShipError::Config {
            message: format!(
                "no [package.metadata.ship] (or [workspace.metadata.ship]) section found in {}",
                path.display()
            ),
        })?;

    if !metadata_value.is_table() {
        return Err(ShipError::Config {
            message: format!("{section_name} in {} must be a TOML table", path.display()),
        });
    }

    let meta: CargoMetadataShip =
        metadata_value
            .clone()
            .try_into()
            .map_err(|e| ShipError::Config {
                message: format!("failed to parse {section_name} in {}: {e}", path.display()),
            })?;

    let cargo_pkg = doc.get("package").and_then(toml::Value::as_table);
    let workspace_pkg = load_workspace_package(&doc, path);

    let nested = meta.package.unwrap_or_default();

    let name_override = merge_override("name", meta.name, nested.name, section_name)?;
    let binary_name_override = merge_override(
        "binary-name",
        meta.binary_name,
        nested.binary_name,
        section_name,
    )?;
    let version_override = merge_override("version", meta.version, nested.version, section_name)?;
    let identifier = merge_override(
        "identifier",
        meta.identifier,
        nested.identifier,
        section_name,
    )?;
    let description_override = merge_override(
        "description",
        meta.description,
        nested.description,
        section_name,
    )?;
    let authors_override = merge_override("authors", meta.authors, nested.authors, section_name)?;
    let license_override = merge_override("license", meta.license, nested.license, section_name)?;
    let homepage_override =
        merge_override("homepage", meta.homepage, nested.homepage, section_name)?;
    let universal_binary = merge_override(
        "universal-binary",
        meta.universal_binary,
        nested.universal_binary,
        section_name,
    )?
    .unwrap_or(false);
    let formats =
        merge_override("formats", meta.formats, nested.formats, section_name)?.unwrap_or_default();

    let cargo_pkg_name = cargo_pkg
        .and_then(|p| p.get("name"))
        .and_then(toml::Value::as_str)
        .map(String::from);

    let name = name_override
        .or_else(|| cargo_pkg_name.clone())
        .ok_or_else(|| ShipError::Config {
            message: format!(
                "{section_name} in {} is missing `name` (and Cargo.toml has no `[package].name`)",
                path.display()
            ),
        })?;

    let version = match version_override {
        Some(v) => v,
        None => resolve_pkg_string(cargo_pkg, workspace_pkg.as_ref(), "version")?.ok_or_else(
            || ShipError::Config {
                message: format!(
                    "{section_name} in {} is missing `version` \
                     (could not read `[package].version` or inherited `[workspace.package].version`)",
                    path.display()
                ),
            },
        )?,
    };

    let description = match description_override {
        Some(d) => Some(d),
        None => resolve_pkg_string(cargo_pkg, workspace_pkg.as_ref(), "description")?,
    };
    let authors = match authors_override {
        Some(a) => a,
        None => {
            resolve_pkg_string_vec(cargo_pkg, workspace_pkg.as_ref(), "authors").unwrap_or_default()
        }
    };
    let license = match license_override {
        Some(l) => Some(l),
        None => resolve_pkg_string(cargo_pkg, workspace_pkg.as_ref(), "license")?,
    };
    let homepage = match homepage_override {
        Some(h) => Some(h),
        None => resolve_pkg_string(cargo_pkg, workspace_pkg.as_ref(), "homepage")?,
    };

    // When `binary-name` is not explicitly set and `[build].example` is unset,
    // infer the Cargo binary name from `default-run`, a single `[[bin]]`, or
    // `[package].name` when it differs from the display `name`.
    let binary_name = match binary_name_override {
        Some(explicit) => Some(explicit),
        None if meta.build.example().is_none() => {
            infer_cargo_binary_name(&doc, cargo_pkg, cargo_pkg_name.as_deref())
                .filter(|inferred| inferred != &name)
        }
        None => None,
    };

    let mut package = PackageConfig::new(name, version);
    package.binary_name = binary_name;
    package.identifier = identifier;
    package.description = description;
    package.authors = authors;
    package.license = license;
    package.homepage = homepage;
    package.universal_binary = universal_binary;
    package.formats = formats;

    Ok(ShipConfig {
        package,
        build: meta.build,
        icons: meta.icons,
        macos: meta.macos,
        windows: meta.windows,
        linux: meta.linux,
        web: meta.web,
        assets: meta.assets,
        hooks: meta.hooks,
        file_associations: meta.file_associations,
        deep_link_protocols: meta.deep_link_protocols,
        distribute: meta.distribute,
    })
}

/// Inherit omitted `package.version` and `package.binary-name` in a standalone
/// `Ship.toml` from `project_dir/Cargo.toml` (via `cargo metadata` when
/// available, with a direct TOML + workspace manifest fallback).
pub(crate) fn inherit_from_cargo_manifest(
    config: &mut ShipConfig,
    project_dir: Option<&Path>,
    source_path: &Path,
) -> Result<(), ShipError> {
    let needs_version = config.package.version.trim().is_empty();
    let needs_binary = config.package.binary_name.is_none() && config.build.example().is_none();

    if (needs_version || needs_binary)
        && let Some(dir) = project_dir
    {
        let (cargo_version, cargo_binary) =
            resolve_cargo_version_and_binary(dir, config.build.package())?;

        if needs_version
            && let Some(version) = cargo_version
            && !version.trim().is_empty()
        {
            config.package.version = version;
        }

        if needs_binary
            && let Some(inferred) = cargo_binary
            && inferred != config.package.name
        {
            config.package.binary_name = Some(inferred);
        }
    }

    if config.package.version.trim().is_empty() {
        return Err(ShipError::Config {
            message: format!(
                "{} is missing `package.version` (and could not inherit it from Cargo.toml)",
                source_path.display()
            ),
        });
    }

    Ok(())
}

/// Resolve `(version, inferred_binary_name)` for `project_dir`, preferring
/// `cargo metadata --no-deps --format-version 1` and falling back to direct
/// `Cargo.toml` / `[workspace.package]` TOML parsing.
fn resolve_cargo_version_and_binary(
    project_dir: &Path,
    build_package: Option<&str>,
) -> Result<(Option<String>, Option<String>), ShipError> {
    if let Some(meta) = crate::compile::query_cargo_metadata(project_dir) {
        let local_manifest = project_dir.join("Cargo.toml");
        let canonical_local = std::fs::canonicalize(&local_manifest).ok();

        let selected = if let Some(pkg_name) = build_package {
            meta.packages.iter().find(|p| p.name == pkg_name)
        } else {
            meta.packages
                .iter()
                .find(|p| {
                    canonical_local.as_ref().is_some_and(|local| {
                        std::fs::canonicalize(&p.manifest_path)
                            .ok()
                            .as_ref()
                            .is_some_and(|m| m == local)
                    })
                })
                .or_else(|| {
                    (meta.packages.len() == 1)
                        .then(|| meta.packages.first())
                        .flatten()
                })
        };

        if let Some(pkg) = selected {
            let bin_targets: Vec<&str> = pkg
                .targets
                .iter()
                .filter(|t| t.kind.iter().any(|k| k == "bin"))
                .map(|t| t.name.as_str())
                .collect();
            let inferred_bin = pkg
                .default_run
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .or_else(|| {
                    if bin_targets.len() == 1 {
                        bin_targets.first().map(|s| (*s).to_string())
                    } else {
                        None
                    }
                })
                .or_else(|| Some(pkg.name.clone()));
            return Ok((Some(pkg.version.clone()), inferred_bin));
        }
    }

    // Fallback: parse sibling Cargo.toml + enclosing workspace manifest directly.
    let cargo_toml_path = project_dir.join("Cargo.toml");
    let Ok(contents) = std::fs::read_to_string(&cargo_toml_path) else {
        return Ok((None, None));
    };
    let Ok(doc) = toml::from_str::<toml::Table>(&contents) else {
        return Ok((None, None));
    };

    let cargo_pkg = doc.get("package").and_then(toml::Value::as_table);
    let workspace_pkg = load_workspace_package(&doc, &cargo_toml_path);
    let cargo_pkg_name = cargo_pkg
        .and_then(|p| p.get("name"))
        .and_then(toml::Value::as_str)
        .map(String::from);

    let version = resolve_pkg_string(cargo_pkg, workspace_pkg.as_ref(), "version")?;
    let binary = infer_cargo_binary_name(&doc, cargo_pkg, cargo_pkg_name.as_deref());
    Ok((version, binary))
}

fn extract_ship_metadata(doc: &toml::Table) -> Option<(&'static str, &toml::Value)> {
    if let Some(val) = doc
        .get("package")
        .and_then(toml::Value::as_table)
        .and_then(|p| p.get("metadata"))
        .and_then(toml::Value::as_table)
        .and_then(|m| m.get("ship"))
    {
        return Some(("[package.metadata.ship]", val));
    }

    if let Some(val) = doc
        .get("workspace")
        .and_then(toml::Value::as_table)
        .and_then(|w| w.get("metadata"))
        .and_then(toml::Value::as_table)
        .and_then(|m| m.get("ship"))
    {
        return Some(("[workspace.metadata.ship]", val));
    }

    None
}

fn merge_override<T>(
    field: &str,
    flat: Option<T>,
    nested: Option<T>,
    section_name: &str,
) -> Result<Option<T>, ShipError> {
    match (flat, nested) {
        (Some(_), Some(_)) => Err(ShipError::Config {
            message: format!(
                "{section_name} sets `{field}` both directly and inside a nested `package` table — set it in only one place"
            ),
        }),
        (Some(v), None) | (None, Some(v)) => Ok(Some(v)),
        (None, None) => Ok(None),
    }
}

fn is_workspace_inherited(val: &toml::Value) -> bool {
    val.as_table()
        .and_then(|t| t.get("workspace"))
        .and_then(toml::Value::as_bool)
        == Some(true)
}

fn resolve_pkg_string(
    cargo_pkg: Option<&toml::Table>,
    workspace_pkg: Option<&toml::Table>,
    key: &str,
) -> Result<Option<String>, ShipError> {
    let Some(pkg) = cargo_pkg else {
        return Ok(workspace_pkg
            .and_then(|wp| wp.get(key))
            .and_then(toml::Value::as_str)
            .map(String::from));
    };

    let Some(val) = pkg.get(key) else {
        return Ok(None);
    };

    if let Some(s) = val.as_str() {
        return Ok(Some(s.to_string()));
    }

    if is_workspace_inherited(val) {
        return Ok(workspace_pkg
            .and_then(|wp| wp.get(key))
            .and_then(toml::Value::as_str)
            .map(String::from));
    }

    Ok(None)
}

fn resolve_pkg_string_vec(
    cargo_pkg: Option<&toml::Table>,
    workspace_pkg: Option<&toml::Table>,
    key: &str,
) -> Option<Vec<String>> {
    let from_table = |t: &toml::Table| -> Option<Vec<String>> {
        let arr = t.get(key)?.as_array()?;
        let items: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
        Some(items)
    };

    let Some(pkg) = cargo_pkg else {
        return workspace_pkg.and_then(from_table);
    };

    let val = pkg.get(key)?;
    if is_workspace_inherited(val) {
        return workspace_pkg.and_then(from_table);
    }

    from_table(pkg)
}

/// Find the `[workspace.package]` table from `doc` itself or the nearest
/// enclosing workspace root manifest.
fn load_workspace_package(doc: &toml::Table, manifest_path: &Path) -> Option<toml::Table> {
    if let Some(wp) = doc
        .get("workspace")
        .and_then(toml::Value::as_table)
        .and_then(|w| w.get("package"))
        .and_then(toml::Value::as_table)
    {
        return Some(wp.clone());
    }

    // If this Cargo.toml is itself a workspace root without `[workspace.package]`,
    // do not walk past it into an unrelated parent workspace.
    if doc.contains_key("workspace") {
        return None;
    }

    let manifest_dir = manifest_path.parent()?;
    let mut dir: Option<&Path> = manifest_dir.parent();
    while let Some(parent) = dir {
        let candidate: PathBuf = parent.join("Cargo.toml");
        if candidate.is_file()
            && let Ok(contents) = std::fs::read_to_string(&candidate)
            && let Ok(parent_doc) = contents.parse::<toml::Table>()
            && let Some(ws) = parent_doc.get("workspace").and_then(toml::Value::as_table)
        {
            return ws.get("package").and_then(toml::Value::as_table).cloned();
        }
        dir = parent.parent();
    }

    None
}

fn infer_cargo_binary_name(
    doc: &toml::Table,
    cargo_pkg: Option<&toml::Table>,
    cargo_pkg_name: Option<&str>,
) -> Option<String> {
    if let Some(default_run) = cargo_pkg
        .and_then(|p| p.get("default-run"))
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(default_run.to_string());
    }

    if let Some(bins) = doc.get("bin").and_then(toml::Value::as_array)
        && bins.len() == 1
        && let Some(bin_name) = bins
            .first()
            .and_then(toml::Value::as_table)
            .and_then(|b| b.get("name"))
            .and_then(toml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(bin_name.to_string());
    }

    cargo_pkg_name.map(String::from)
}

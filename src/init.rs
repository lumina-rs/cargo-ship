//! Ship.toml initialization logic.

use std::path::{Path, PathBuf};

use crate::error::ShipError;

/// Result of initializing a Ship.toml file.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct InitResult {
    /// Path to the created Ship.toml.
    pub ship_toml_path: PathBuf,
    /// Package name (from Cargo.toml or default).
    pub name: String,
    /// Package version (from Cargo.toml or default).
    pub version: String,
}

/// Create a Ship.toml in `project_dir` by reading defaults from Cargo.toml.
///
/// Returns `Err` if Ship.toml already exists or on I/O failure.
pub fn init_ship_toml(project_dir: &Path) -> Result<InitResult, ShipError> {
    let ship_toml = project_dir.join("Ship.toml");

    if ship_toml.exists() {
        return Err(ShipError::Config {
            message: "Ship.toml already exists".into(),
        });
    }

    // Try to read Cargo.toml for defaults
    let cargo_toml_path = project_dir.join("Cargo.toml");
    let (name, version, description) = if cargo_toml_path.exists() {
        let contents =
            std::fs::read_to_string(&cargo_toml_path).map_err(|source| ShipError::Io {
                path: Some(cargo_toml_path.clone()),
                source,
            })?;
        let doc: toml::Table = toml::from_str(&contents).map_err(|e| ShipError::Config {
            message: format!("failed to parse Cargo.toml: {e}"),
        })?;
        let pkg = doc.get("package").and_then(|p| p.as_table());
        (
            pkg.and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("my-app")
                .to_string(),
            pkg.and_then(|p| p.get("version"))
                .and_then(|v| v.as_str())
                .unwrap_or("0.1.0")
                .to_string(),
            pkg.and_then(|p| p.get("description"))
                .and_then(|v| v.as_str())
                .map(String::from),
        )
    } else {
        ("my-app".into(), "0.1.0".into(), None)
    };

    let identifier = format!("com.example.{}", name.replace('_', "-"));
    let desc_line = description
        .map(|d| format!("description = \"{d}\"\n"))
        .unwrap_or_default();

    let content = format!(
        r#"[package]
name = "{name}"
version = "{version}"
identifier = "{identifier}"
{desc_line}
[icons]
# source = "assets/icon.png"  # Uncomment and point to a 1024x1024 PNG

# [macos]
# minimum-system-version = "12.0"
# category = "public.app-category.developer-tools"

# [hooks]
# post-compile = []
# post-bundle = []
"#
    );

    std::fs::write(&ship_toml, content).map_err(|source| ShipError::Io {
        path: Some(ship_toml.clone()),
        source,
    })?;

    Ok(InitResult {
        ship_toml_path: ship_toml,
        name,
        version,
    })
}

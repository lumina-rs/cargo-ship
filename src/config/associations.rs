//! File association and deep-link URL protocol configuration.
//!
//! Configured via `[[file-associations]]` and `[[deep-link-protocols]]` in
//! `Ship.toml` or `[package.metadata.ship]` in `Cargo.toml`. Mapped down to
//! `cargo-packager` across all desktop platforms:
//!
//! - **Linux**: populates `MimeType=` and `Exec=... %F` / `%U` in `.desktop` entries
//! - **macOS**: populates `CFBundleDocumentTypes` and `CFBundleURLTypes` in `Info.plist`
//! - **Windows**: registers file extension and URL protocol handlers in NSIS / WiX installers

use serde::{Deserialize, Serialize};

use crate::error::ShipError;

/// Application role for a file association or deep-link protocol (`CFBundleTypeRole` on macOS).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum BundleTypeRole {
    /// Files or URLs can be read and edited (`CFBundleTypeRole = Editor`).
    #[default]
    Editor,
    /// Files or URLs can be read (`CFBundleTypeRole = Viewer`).
    Viewer,
    /// Shell / executable document role (`CFBundleTypeRole = Shell`).
    Shell,
    /// Quick Look generator role (`CFBundleTypeRole = QLGenerator`).
    #[serde(alias = "qlgenerator")]
    QlGenerator,
    /// No specific role (`CFBundleTypeRole = None`).
    None,
}

/// File type association for desktop integration (`[[file-associations]]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct FileAssociation {
    /// File extensions to associate with this app, without leading dots (e.g. `["png", "jpg"]`).
    #[serde(default)]
    pub extensions: Vec<String>,

    /// MIME type for Linux `.desktop` `MimeType=` entries (e.g. `"image/png"`, `"text/plain"`).
    #[serde(default)]
    pub mime_type: Option<String>,

    /// Human-readable file type description (shown in Windows Explorer's `Type` column).
    #[serde(default)]
    pub description: Option<String>,

    /// Document type name (maps to `CFBundleTypeName` on macOS; defaults to the first extension).
    #[serde(default)]
    pub name: Option<String>,

    /// macOS document role (`CFBundleTypeRole`; defaults to [`BundleTypeRole::Editor`]).
    #[serde(default)]
    pub role: BundleTypeRole,
}

impl FileAssociation {
    /// Create a file association for the given extensions (without leading dots).
    pub fn new<I, S>(extensions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            extensions: extensions.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }
}

/// Custom URL scheme / deep-link protocol handler (`[[deep-link-protocols]]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct DeepLinkProtocol {
    /// URL schemes to register without `://` (e.g. `["myapp", "myapp-dev"]`).
    #[serde(default)]
    pub schemes: Vec<String>,

    /// Protocol display name (maps to `CFBundleURLName` on macOS).
    #[serde(default)]
    pub name: Option<String>,

    /// macOS URL role (`CFBundleTypeRole`; defaults to [`BundleTypeRole::Editor`]).
    #[serde(default)]
    pub role: BundleTypeRole,
}

impl DeepLinkProtocol {
    /// Create a deep-link protocol handler for the given URL schemes (without `://`).
    pub fn new<I, S>(schemes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            schemes: schemes.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }
}

/// Validate `[[file-associations]]` and `[[deep-link-protocols]]` entries before
/// invoking the bundler.
///
/// Rejects empty entries, leading dots on extensions, `://` suffixes or invalid
/// characters in URL schemes, malformed MIME types, and control characters that
/// would corrupt generated `.desktop` files, `Info.plist`, or installer scripts.
pub(crate) fn validate_associations(
    file_associations: &[FileAssociation],
    deep_link_protocols: &[DeepLinkProtocol],
) -> Result<(), ShipError> {
    for (idx, assoc) in file_associations.iter().enumerate() {
        let label = format!("[[file-associations]] entry #{}", idx + 1);

        if assoc.extensions.is_empty() && assoc.mime_type.is_none() {
            return Err(ShipError::Config {
                message: format!("{label} must specify at least one extension or a mime-type"),
            });
        }

        for ext in &assoc.extensions {
            validate_extension(&label, ext)?;
        }

        if let Some(ref mime) = assoc.mime_type {
            validate_mime_type(&label, mime)?;
        }

        validate_single_line(&label, "name", assoc.name.as_deref())?;
        validate_single_line(&label, "description", assoc.description.as_deref())?;
    }

    for (idx, proto) in deep_link_protocols.iter().enumerate() {
        let label = format!("[[deep-link-protocols]] entry #{}", idx + 1);

        if proto.schemes.is_empty() {
            return Err(ShipError::Config {
                message: format!("{label} must specify at least one URL scheme"),
            });
        }

        for scheme in &proto.schemes {
            validate_scheme(&label, scheme)?;
        }

        validate_single_line(&label, "name", proto.name.as_deref())?;
    }

    Ok(())
}

fn validate_extension(label: &str, raw: &str) -> Result<(), ShipError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ShipError::Config {
            message: format!("{label} contains an empty file extension"),
        });
    }
    if trimmed.starts_with('.') {
        return Err(ShipError::Config {
            message: format!(
                "{label} extension \"{raw}\" must not start with '.' (use \"{}\")",
                trimmed.trim_start_matches('.')
            ),
        });
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | ';'))
    {
        return Err(ShipError::Config {
            message: format!(
                "{label} extension \"{raw}\" contains invalid characters \
                 (must not contain whitespace, path separators, ';', or control characters)"
            ),
        });
    }
    Ok(())
}

fn validate_mime_type(label: &str, raw: &str) -> Result<(), ShipError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ShipError::Config {
            message: format!("{label} mime-type must not be empty when specified"),
        });
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == ';')
    {
        return Err(ShipError::Config {
            message: format!(
                "{label} mime-type \"{raw}\" must not contain whitespace, ';', or control characters"
            ),
        });
    }
    let Some((kind, subtype)) = trimmed.split_once('/') else {
        return Err(ShipError::Config {
            message: format!(
                "{label} mime-type \"{raw}\" is not a valid type/subtype MIME type (e.g. \"text/plain\")"
            ),
        });
    };
    if kind.is_empty() || subtype.is_empty() || subtype.contains('/') {
        return Err(ShipError::Config {
            message: format!(
                "{label} mime-type \"{raw}\" is not a valid type/subtype MIME type (e.g. \"text/plain\")"
            ),
        });
    }
    Ok(())
}

fn validate_scheme(label: &str, raw: &str) -> Result<(), ShipError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ShipError::Config {
            message: format!("{label} contains an empty URL scheme"),
        });
    }
    if trimmed.contains("://") {
        let stripped = trimmed.split("://").next().unwrap_or(trimmed);
        return Err(ShipError::Config {
            message: format!(
                "{label} scheme \"{raw}\" must not include \"://\" (use \"{stripped}\")"
            ),
        });
    }
    let mut chars = trimmed.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    let rest_ok = chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !first_ok || !rest_ok {
        return Err(ShipError::Config {
            message: format!(
                "{label} scheme \"{raw}\" is not a valid RFC 3986 URL scheme \
                 (must start with an ASCII letter and contain only letters, digits, '+', '-', or '.')"
            ),
        });
    }
    Ok(())
}

fn validate_single_line(label: &str, field: &str, value: Option<&str>) -> Result<(), ShipError> {
    if let Some(text) = value
        && text.chars().any(char::is_control)
    {
        return Err(ShipError::Config {
            message: format!("{label} {field} must not contain control characters or newlines"),
        });
    }
    Ok(())
}

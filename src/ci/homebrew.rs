//! Pure-Rust Homebrew Cask (`Casks/<token>.rb`) renderer.

use std::fmt::Write as _;

use crate::config::{ShipConfig, validate_homebrew_token};
use crate::error::ShipError;

/// Inputs required to render a Homebrew Cask Ruby definition (`Casks/<token>.rb`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct HomebrewCaskSpec {
    /// Cask token (e.g. `"order-history"`), used in `cask "<token>" do` and `Casks/<token>.rb`.
    pub token: String,
    /// Application version without a leading `v` (e.g. `"1.2.3"`).
    pub version: String,
    /// Lowercase 64-character hex SHA-256 digest of the `.dmg`, or `":no_check"`.
    pub sha256: String,
    /// Download URL for the `.dmg` asset (may contain Homebrew's `#{version}` interpolation).
    pub url: String,
    /// Human-readable display name for the `name` stanza (e.g. `"Order History"`).
    pub name: String,
    /// Optional one-line description for the `desc` stanza.
    pub desc: Option<String>,
    /// Optional homepage URL for the `homepage` stanza.
    pub homepage: Option<String>,
    /// Application bundle name inside the DMG (e.g. `"Order History.app"`).
    pub app_bundle: String,
}

impl HomebrewCaskSpec {
    /// Create a new cask specification with required fields.
    ///
    /// Defaults `name` to `token`; set [`Self::name`], [`Self::desc`], and
    /// [`Self::homepage`] via builder methods or field assignment.
    pub fn new(
        token: impl Into<String>,
        version: impl Into<String>,
        sha256: impl Into<String>,
        url: impl Into<String>,
        app_bundle: impl Into<String>,
    ) -> Self {
        let token = token.into();
        Self {
            name: token.clone(),
            token,
            version: version.into(),
            sha256: sha256.into(),
            url: url.into(),
            desc: None,
            homepage: None,
            app_bundle: app_bundle.into(),
        }
    }

    /// Build a [`HomebrewCaskSpec`] from a loaded [`ShipConfig`], download `url`,
    /// and `.dmg` `sha256` digest.
    pub fn from_config(
        config: &ShipConfig,
        url: impl Into<String>,
        sha256: impl Into<String>,
    ) -> Self {
        let hb = config.distribute.as_ref().and_then(|d| d.homebrew.as_ref());
        let token = hb
            .and_then(|h| h.token.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| default_cask_token(config.effective_binary_name()));
        let name = hb
            .and_then(|h| h.cask_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| config.package.name.clone());
        let app_bundle = format!("{}.app", config.package.name);

        Self {
            token,
            version: config.package.version.trim_start_matches('v').to_string(),
            sha256: sha256.into(),
            url: url.into(),
            name,
            desc: config
                .package
                .description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from),
            homepage: config
                .package
                .homepage
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from),
            app_bundle,
        }
    }

    /// Set the human-readable `name` stanza.
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Set the `desc` stanza.
    pub fn desc(mut self, desc: impl Into<String>) -> Self {
        self.desc = Some(desc.into());
        self
    }

    /// Set the `homepage` stanza.
    pub fn homepage(mut self, homepage: impl Into<String>) -> Self {
        self.homepage = Some(homepage.into());
        self
    }
}

/// Derive a valid lowercase kebab-case Homebrew Cask token from an arbitrary
/// binary or package name.
pub(crate) fn default_cask_token(raw: &str) -> String {
    let mut token = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            token.push(lower);
            prev_dash = false;
        } else if !token.is_empty() && !prev_dash {
            token.push('-');
            prev_dash = true;
        }
    }
    let trimmed = token.trim_matches('-');
    if trimmed.is_empty() {
        "app".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Render a valid Homebrew Cask Ruby definition (`Casks/<token>.rb`) from `spec`.
///
/// Escapes double-quoted Ruby literals so app names with spaces, quotes,
/// backslashes, or `#{...}` sequences produce valid, injection-safe Ruby
/// syntax. Inside `url`, Homebrew's standard `#{version}` interpolation is
/// preserved while all other Ruby interpolation sigils are escaped.
pub fn render_homebrew_cask(spec: &HomebrewCaskSpec) -> Result<String, ShipError> {
    let token = validate_homebrew_token(&spec.token)?;

    let version = spec.version.trim();
    if version.is_empty() || version.chars().any(char::is_control) {
        return Err(ShipError::Config {
            message: format!("invalid Homebrew cask version \"{}\"", spec.version),
        });
    }

    let sha256_raw = spec.sha256.trim();
    let sha256_line = if sha256_raw == ":no_check" {
        "  sha256 :no_check".to_string()
    } else if sha256_raw.len() == 64 && sha256_raw.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("  sha256 \"{}\"", sha256_raw.to_ascii_lowercase())
    } else {
        return Err(ShipError::Config {
            message: format!(
                "invalid Homebrew cask sha256 \"{}\" (expected 64 hex characters or \":no_check\")",
                spec.sha256
            ),
        });
    };

    let url = spec.url.trim();
    if url.is_empty() || url.chars().any(char::is_control) {
        return Err(ShipError::Config {
            message: "Homebrew cask url must not be empty".into(),
        });
    }

    let app_bundle = spec.app_bundle.trim();
    if app_bundle.is_empty()
        || !app_bundle.ends_with(".app")
        || app_bundle.chars().any(char::is_control)
    {
        return Err(ShipError::Config {
            message: format!(
                "invalid Homebrew cask app bundle \"{}\" (expected a non-empty \"<Name>.app\")",
                spec.app_bundle
            ),
        });
    }

    let name = if spec.name.trim().is_empty() {
        token.as_str()
    } else {
        spec.name.trim()
    };

    let mut out = String::with_capacity(512);
    let _ = writeln!(out, "cask \"{token}\" do");
    let _ = writeln!(out, "  version \"{}\"", escape_ruby_string(version));
    let _ = writeln!(out, "{sha256_line}");
    out.push('\n');
    let _ = writeln!(out, "  url \"{}\"", escape_ruby_url(url));
    let _ = writeln!(out, "  name \"{}\"", escape_ruby_string(name));
    if let Some(desc) = spec
        .desc
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let _ = writeln!(out, "  desc \"{}\"", escape_ruby_string(desc));
    }
    if let Some(homepage) = spec
        .homepage
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let _ = writeln!(out, "  homepage \"{}\"", escape_ruby_string(homepage));
    }
    out.push('\n');
    let _ = writeln!(out, "  app \"{}\"", escape_ruby_string(app_bundle));
    out.push_str("end\n");

    Ok(out)
}

/// Escape a string for safe embedding inside a Ruby double-quoted literal (`"..."`).
pub(crate) fn escape_ruby_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '#' if matches!(chars.peek(), Some('{' | '@' | '$')) => {
                out.push_str("\\#");
            }
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

/// Escape a URL for a Ruby double-quoted literal while preserving Homebrew's
/// `#{version}` interpolation token.
fn escape_ruby_url(input: &str) -> String {
    const VERSION_INTERP: &str = "#{version}";
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(VERSION_INTERP) {
        if let Some(before) = rest.get(..idx) {
            out.push_str(&escape_ruby_string(before));
        }
        out.push_str(VERSION_INTERP);
        rest = rest.get(idx + VERSION_INTERP.len()..).unwrap_or("");
    }
    out.push_str(&escape_ruby_string(rest));
    out
}

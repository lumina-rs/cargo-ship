//! Distribution channel configuration (`[distribute]`), such as Homebrew Casks.

use serde::{Deserialize, Serialize};

use crate::error::ShipError;

/// Distribution channel settings (`[distribute]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct DistributeConfig {
    /// Homebrew Cask tap publishing settings (`[distribute.homebrew]`).
    #[serde(default)]
    pub homebrew: Option<HomebrewConfig>,
}

/// Homebrew Cask distribution settings (`[distribute.homebrew]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub struct HomebrewConfig {
    /// GitHub tap repository in `"owner/homebrew-tap"` (or `"owner/repo"`) format.
    pub tap: String,

    /// Cask token used for `cask "<token>" do` and `Casks/<token>.rb`.
    ///
    /// Defaults to a lowercase kebab-case slug derived from the package name
    /// or binary name.
    #[serde(default)]
    pub token: Option<String>,

    /// Display name for the cask's `name` stanza.
    ///
    /// Defaults to `package.name`.
    #[serde(default)]
    pub cask_name: Option<String>,

    /// Commit message template when pushing to the tap repository.
    ///
    /// Supports `{token}` and `{version}` placeholders. Defaults to
    /// `"Update {token} to {version}"`.
    #[serde(default)]
    pub commit_message: Option<String>,
}

impl HomebrewConfig {
    /// Create a minimal Homebrew tap configuration for `tap` (e.g. `"owner/homebrew-tap"`).
    pub fn new(tap: impl Into<String>) -> Self {
        Self {
            tap: tap.into(),
            ..Self::default()
        }
    }
}

/// Validate a GitHub tap repository slug (`"owner/repo"`).
pub(crate) fn validate_homebrew_tap(raw: &str) -> Result<String, ShipError> {
    let trimmed = raw.trim();
    let Some((owner, repo)) = trimmed.split_once('/') else {
        return Err(ShipError::Config {
            message: format!(
                "invalid Homebrew tap \"{raw}\" (expected \"owner/repo\", e.g. \"acme/homebrew-tap\")"
            ),
        });
    };
    if repo.contains('/') || !is_valid_github_slug_part(owner) || !is_valid_github_slug_part(repo) {
        return Err(ShipError::Config {
            message: format!(
                "invalid Homebrew tap \"{raw}\" (expected \"owner/repo\" with ASCII alphanumeric, '-', '_', or '.' characters)"
            ),
        });
    }
    Ok(format!("{owner}/{repo}"))
}

/// Validate a Homebrew Cask token (used as `Casks/<token>.rb` and `cask "<token>"`).
pub(crate) fn validate_homebrew_token(raw: &str) -> Result<String, ShipError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ShipError::Config {
            message: "Homebrew cask token must not be empty".into(),
        });
    }
    let first_ok = trimmed
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let chars_ok = trimmed
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '@' | '.'));
    if !first_ok || !chars_ok || trimmed.contains("..") {
        return Err(ShipError::Config {
            message: format!(
                "invalid Homebrew cask token \"{raw}\" (expected lowercase ASCII letters, digits, '-', '@', or '.' starting with alphanumeric)"
            ),
        });
    }
    Ok(trimmed.to_string())
}

fn is_valid_github_slug_part(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && !part.starts_with('-')
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

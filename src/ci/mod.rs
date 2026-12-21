//! CI/CD release workflow template generation (GitHub Actions and GitLab CI).
//!
//! Generates platform-matrix release workflows tailored to a project's
//! [`ShipConfig`] (target platforms, macOS universal binary targets, Linux
//! AppImage extraction settings, Web Trunk vs `wasm-bindgen` tooling, and
//! documented signing/notarization secret blocks).

mod github;
mod gitlab;
mod homebrew;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

pub use homebrew::{HomebrewCaskSpec, render_homebrew_cask};

use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::config::{Platform, ShipConfig, validate_homebrew_tap, validate_homebrew_token};
use crate::error::ShipError;

/// Supported CI/CD providers for release workflow generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CiProvider {
    /// GitHub Actions (`.github/workflows/release.yml`).
    GitHub,
    /// GitLab CI (`.gitlab-ci.yml`).
    GitLab,
}

impl CiProvider {
    /// Default relative output path for this provider's workflow file.
    pub fn default_path(&self) -> &'static str {
        match self {
            Self::GitHub => ".github/workflows/release.yml",
            Self::GitLab => ".gitlab-ci.yml",
        }
    }

    /// Canonical lowercase provider identifier (`"github"` or `"gitlab"`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
        }
    }
}

impl FromStr for CiProvider {
    type Err = ShipError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "github" | "gh" | "github-actions" => Ok(Self::GitHub),
            "gitlab" | "gl" | "gitlab-ci" => Ok(Self::GitLab),
            other => Err(ShipError::Config {
                message: format!(
                    "unknown CI provider: \"{other}\" (expected \"github\" or \"gitlab\")"
                ),
            }),
        }
    }
}

/// Options controlling CI workflow generation.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct CiOptions {
    /// Target platforms to include in the workflow.
    ///
    /// When empty, platforms are inferred from `config` via [`infer_platforms`].
    pub platforms: Vec<Platform>,

    /// Custom output path (relative to `project_dir` or absolute).
    ///
    /// Defaults to [`CiProvider::default_path`] under `project_dir`.
    pub output_path: Option<PathBuf>,

    /// Overwrite an existing workflow file instead of returning an error.
    pub force: bool,

    /// Pin a specific `cargo-ship-cli` version in the generated workflow
    /// (e.g. `"0.1.1"`). When `None`, installs the latest published release.
    pub cargo_ship_version: Option<String>,

    /// Optional GitHub Homebrew tap repository (`"owner/homebrew-tap"`) used
    /// to emit a `homebrew` cask publishing job in GitHub Actions workflows.
    ///
    /// Overrides `[distribute.homebrew].tap` when both are set.
    pub homebrew_tap: Option<String>,
}

/// Result of writing a CI workflow file to disk.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct CiResult {
    /// CI provider the workflow was generated for.
    pub provider: CiProvider,
    /// Path where the workflow file was written.
    pub output_path: PathBuf,
    /// Target platforms included in the workflow.
    pub platforms: Vec<Platform>,
    /// Full rendered YAML contents.
    pub content: String,
}

/// Resolved Homebrew Cask CI job configuration.
pub(crate) struct ResolvedHomebrew {
    pub tap: String,
    pub token: String,
    pub cask_name: String,
    pub desc: Option<String>,
    pub homepage: Option<String>,
    pub app_bundle: String,
    pub commit_message: String,
}

/// Resolved, validated parameters shared by both GitHub and GitLab renderers.
pub(crate) struct WorkflowSpec {
    pub app_slug: String,
    pub platforms: Vec<Platform>,
    pub macos_universal: bool,
    pub linux_may_build_appimage: bool,
    pub linux_includes_pacman: bool,
    pub web_use_trunk: bool,
    pub web_optimize: bool,
    pub install_cmd: String,
    pub homebrew: Option<ResolvedHomebrew>,
}

/// Infer the target platforms to include in a CI workflow from `config`.
///
/// - When `config` is `None`, defaults to all three desktop platforms
///   (`Macos`, `Linux`, `Windows`).
/// - When `config` is `Some`, includes every desktop platform for which
///   [`ShipConfig::formats_for`] succeeds (so a config restricting
///   `package.formats = ["app", "dmg", "deb"]` does not emit a broken Windows
///   job), plus `Platform::Web` whenever `[web]` is configured.
/// - Falls back to `[Macos, Linux, Windows]` if no platforms matched.
pub fn infer_platforms(config: Option<&ShipConfig>) -> Vec<Platform> {
    let Some(cfg) = config else {
        return vec![Platform::Macos, Platform::Linux, Platform::Windows];
    };

    let mut platforms = Vec::new();
    for desktop in [Platform::Macos, Platform::Linux, Platform::Windows] {
        if cfg.formats_for(desktop).is_ok() {
            platforms.push(desktop);
        }
    }
    if cfg.web.is_some() {
        platforms.push(Platform::Web);
    }

    if platforms.is_empty() {
        vec![Platform::Macos, Platform::Linux, Platform::Windows]
    } else {
        platforms
    }
}

/// Render a CI release workflow for `provider` as a YAML string.
pub fn render_workflow(
    provider: CiProvider,
    config: Option<&ShipConfig>,
    options: &CiOptions,
) -> Result<String, ShipError> {
    let spec = build_spec(config, options)?;
    Ok(match provider {
        CiProvider::GitHub => github::render(&spec),
        CiProvider::GitLab => gitlab::render(&spec),
    })
}

/// Render and write a CI release workflow file into `project_dir`.
///
/// Refuses to overwrite an existing file unless `options.force` is `true`.
pub fn write_workflow(
    provider: CiProvider,
    project_dir: &Path,
    config: Option<&ShipConfig>,
    options: &CiOptions,
) -> Result<CiResult, ShipError> {
    let spec = build_spec(config, options)?;
    let content = match provider {
        CiProvider::GitHub => github::render(&spec),
        CiProvider::GitLab => gitlab::render(&spec),
    };

    let output_path = match &options.output_path {
        Some(path) if path.is_absolute() => path.clone(),
        Some(path) => project_dir.join(path),
        None => project_dir.join(provider.default_path()),
    };

    if output_path.exists() && !options.force {
        return Err(ShipError::Config {
            message: format!(
                "{} already exists — pass `--force` to overwrite, `--output` to write elsewhere, or `--stdout` to preview",
                output_path.display()
            ),
        });
    }

    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| ShipError::Io {
            path: Some(parent.to_path_buf()),
            source,
        })?;
    }

    std::fs::write(&output_path, &content).map_err(|source| ShipError::Io {
        path: Some(output_path.clone()),
        source,
    })?;

    Ok(CiResult {
        provider,
        output_path,
        platforms: spec.platforms,
        content,
    })
}

fn build_spec(config: Option<&ShipConfig>, options: &CiOptions) -> Result<WorkflowSpec, ShipError> {
    let platforms = if options.platforms.is_empty() {
        infer_platforms(config)
    } else {
        let mut deduped = Vec::new();
        for &p in &options.platforms {
            if !deduped.contains(&p) {
                deduped.push(p);
            }
        }
        deduped
    };

    let install_cmd = match options.cargo_ship_version.as_deref() {
        Some(raw) => {
            let ver = validate_ship_version(raw)?;
            format!("cargo install cargo-ship-cli --version {ver} --locked")
        }
        None => "cargo install cargo-ship-cli --locked".to_string(),
    };

    let app_slug = config
        .map(|c| sanitize_slug(c.effective_binary_name()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "app".to_string());

    let macos_universal = config.is_some_and(|c| c.package.universal_binary);
    let macos_formats = config
        .and_then(|c| c.formats_for(Platform::Macos).ok())
        .unwrap_or_default();
    let macos_produces_dmg =
        macos_formats.is_empty() || macos_formats.iter().any(|f| f.eq_ignore_ascii_case("dmg"));

    let cfg_homebrew = config
        .and_then(|c| c.distribute.as_ref())
        .and_then(|d| d.homebrew.as_ref());
    let raw_tap = options
        .homebrew_tap
        .as_deref()
        .or_else(|| cfg_homebrew.map(|h| h.tap.as_str()));

    let homebrew = if let Some(tap_raw) = raw_tap {
        let tap = validate_homebrew_tap(tap_raw)?;
        let token = match cfg_homebrew
            .and_then(|h| h.token.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(explicit) => validate_homebrew_token(explicit)?,
            None => homebrew::default_cask_token(
                config
                    .map(ShipConfig::effective_binary_name)
                    .unwrap_or(&app_slug),
            ),
        };
        let cask_name = cfg_homebrew
            .and_then(|h| h.cask_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .or_else(|| config.map(|c| c.package.name.clone()))
            .unwrap_or_else(|| app_slug.clone());
        let app_bundle = config
            .map(|c| format!("{}.app", c.package.name))
            .unwrap_or_else(|| format!("{app_slug}.app"));
        let desc = config
            .and_then(|c| c.package.description.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        let homepage = config
            .and_then(|c| c.package.homepage.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        let commit_message = cfg_homebrew
            .and_then(|h| h.commit_message.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| "Update {token} to {version}".to_string());

        if platforms.contains(&Platform::Macos) && macos_produces_dmg {
            Some(ResolvedHomebrew {
                tap,
                token,
                cask_name,
                desc,
                homepage,
                app_bundle,
                commit_message,
            })
        } else {
            None
        }
    } else {
        None
    };

    let linux_formats = config
        .and_then(|c| c.formats_for(Platform::Linux).ok())
        .unwrap_or_default();
    let linux_may_build_appimage = linux_formats.is_empty()
        || linux_formats
            .iter()
            .any(|f| f.eq_ignore_ascii_case("appimage"));
    let linux_includes_pacman = linux_formats
        .iter()
        .any(|f| f.eq_ignore_ascii_case("pacman"));

    let web_use_trunk = config
        .and_then(|c| c.web.as_ref())
        .and_then(|w| w.use_trunk)
        .unwrap_or(true);
    let web_optimize = config
        .and_then(|c| c.web.as_ref())
        .is_none_or(|w| w.optimize);

    Ok(WorkflowSpec {
        app_slug,
        platforms,
        macos_universal,
        linux_may_build_appimage,
        linux_includes_pacman,
        web_use_trunk,
        web_optimize,
        install_cmd,
        homebrew,
    })
}

fn validate_ship_version(raw: &str) -> Result<&str, ShipError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ShipError::Config {
            message: "cargo-ship version must not be empty".into(),
        });
    }
    let valid = trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        && trimmed.chars().next().is_some_and(|c| c.is_ascii_digit());
    if !valid {
        return Err(ShipError::Config {
            message: format!(
                "invalid cargo-ship version \"{raw}\" (expected a semver version like \"0.1.1\")"
            ),
        });
    }
    Ok(trimmed)
}

/// Sanitize a package/binary name into a URL- and filename-safe slug.
pub(crate) fn sanitize_slug(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() || matches!(lower, '_' | '.') {
            slug.push(lower);
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    slug.trim_matches('-').to_string()
}

/// Format `WorkflowSpec` helper queries used by both providers.
impl WorkflowSpec {
    pub(crate) fn has(&self, platform: Platform) -> bool {
        self.platforms.contains(&platform)
    }

    pub(crate) fn macos_targets(&self) -> &'static str {
        if self.macos_universal {
            "aarch64-apple-darwin,x86_64-apple-darwin"
        } else {
            "aarch64-apple-darwin"
        }
    }
}

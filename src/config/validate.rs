//! Configuration security and hygiene validation warnings.

use super::ShipConfig;

/// Warning produced by [`validate_config`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ConfigWarning {
    /// Human-readable warning message.
    pub message: String,
}

/// Validate a loaded config and return any warnings.
///
/// Checks for security issues such as signing credentials stored in `Ship.toml`
/// rather than environment variables.
pub fn validate_config(config: &ShipConfig) -> Vec<ConfigWarning> {
    let mut warnings = Vec::new();

    if let Some(ref macos) = config.macos {
        if macos.signing_identity.is_some() {
            warnings.push(ConfigWarning {
                message: "Signing identity is set in Ship.toml — consider using \
                          SHIP_MACOS_SIGNING_IDENTITY environment variable instead \
                          to avoid committing credentials to version control"
                    .into(),
            });
        }
        if macos.apple_id.is_some() {
            warnings.push(ConfigWarning {
                message: "Apple ID is set in Ship.toml — consider using \
                          SHIP_APPLE_ID environment variable instead"
                    .into(),
            });
        }
        if macos.team_id.is_some() {
            warnings.push(ConfigWarning {
                message: "Team ID is set in Ship.toml — consider using \
                          SHIP_APPLE_TEAM_ID environment variable instead"
                    .into(),
            });
        }
    }

    if let Some(ref windows) = config.windows {
        if windows.certificate_path.is_some() {
            warnings.push(ConfigWarning {
                message: "Windows certificate path is set in Ship.toml — consider using \
                          SHIP_WINDOWS_CERTIFICATE_PATH environment variable instead"
                    .into(),
            });
        }
        if windows.certificate_thumbprint.is_some() {
            warnings.push(ConfigWarning {
                message: "Windows certificate thumbprint is set in Ship.toml — consider using \
                          SHIP_WINDOWS_CERTIFICATE_THUMBPRINT environment variable instead"
                    .into(),
            });
        }
    }

    warnings
}

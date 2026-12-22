//! macOS packaging helpers applied before invoking `cargo-packager`.
//!
//! Generates a default hardened-runtime entitlements plist when macOS code
//! signing is enabled and the project did not supply a custom `[macos].entitlements`
//! file.

#[cfg(test)]
use crate::error::ShipError;
#[cfg(test)]
use std::path::Path;

/// Default hardened-runtime entitlements plist for Developer ID distribution.
///
/// Explicitly disables dangerous JIT, unsigned-executable-memory, and library
/// validation bypasses so Apple's notarization service (`notarytool`) accepts
/// the signed bundle out of the box. Projects that require additional
/// capabilities (e.g. audio input, camera, JIT) should set `[macos].entitlements`
/// to their own plist file.
pub(crate) const DEFAULT_HARDENED_RUNTIME_ENTITLEMENTS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>com.apple.security.cs.allow-jit</key>
	<false/>
	<key>com.apple.security.cs.allow-unsigned-executable-memory</key>
	<false/>
	<key>com.apple.security.cs.disable-library-validation</key>
	<false/>
</dict>
</plist>
"#;

/// Returns `true` when macOS signing is enabled and no custom entitlements
/// plist was supplied by the user.
#[cfg(test)]
pub(super) fn needs_default_macos_entitlements(config: &cargo_packager::Config) -> bool {
    config
        .macos
        .as_ref()
        .is_some_and(|macos| macos.signing_identity.is_some() && macos.entitlements.is_none())
}

/// Write [`DEFAULT_HARDENED_RUNTIME_ENTITLEMENTS`] into `out_dir` and point
/// `config.macos.entitlements` at the generated file.
#[cfg(test)]
pub(super) fn apply_default_macos_entitlements(
    config: &mut cargo_packager::Config,
    out_dir: &Path,
) -> Result<(), ShipError> {
    let path = out_dir.join("default-entitlements.plist");
    std::fs::write(&path, DEFAULT_HARDENED_RUNTIME_ENTITLEMENTS).map_err(|source| {
        ShipError::Io {
            path: Some(path.clone()),
            source,
        }
    })?;
    if let Some(macos) = config.macos.as_mut() {
        macos.entitlements = Some(path.to_string_lossy().into_owned());
    }
    Ok(())
}

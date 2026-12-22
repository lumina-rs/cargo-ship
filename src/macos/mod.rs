//! macOS-specific pipeline stages: code signing, notarization, and `.dmg` packaging.
//!
//! Keeping signing/notarization ([`signing`]) and `.dmg` creation ([`dmg`])
//! separate from `cargo-packager`'s `.app` bundling lets `cargo-ship` run
//! `post-bundle` hooks on the unsigned `.app` before `codesign`, and
//! `post-sign` hooks on the signed `.app` before `.dmg` creation.

pub(crate) mod dmg;
pub(crate) mod signing;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests;

pub(crate) use dmg::{create_dmg, has_custom_dmg_layout};
pub(crate) use signing::{
    MacosNotarization, ResolvedMacosSigning, resolve_signing, resolve_signing_with,
    sign_and_notarize_app, sign_and_notarize_dmg, validate_notarization,
};

/// Partition requested macOS formats into `(wants_app, wants_dmg)`.
///
/// An empty format list uses macOS's platform default (`[app, dmg]`), matching
/// `cargo_packager::PackageFormat::platform_default()`.
pub(crate) fn split_macos_formats(requested: &[String]) -> (bool, bool) {
    if requested.is_empty() {
        return (true, true);
    }
    let wants_app = requested.iter().any(|f| f.eq_ignore_ascii_case("app"));
    let wants_dmg = requested.iter().any(|f| f.eq_ignore_ascii_case("dmg"));
    (wants_app, wants_dmg)
}

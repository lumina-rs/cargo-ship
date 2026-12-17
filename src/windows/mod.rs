//! Windows-specific distribution support: portable `.exe` packaging, PE
//! resource embedding (icon, manifest, version info), and Authenticode signing.

mod portable;
mod signing;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

pub(crate) use portable::package_portable_exe;
pub(crate) use signing::{ResolvedWindowsSigning, find_signtool, resolve_signing, sign_artifact};

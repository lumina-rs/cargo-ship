//! Linux native packaging (pure-Rust `.rpm` generation).
//!
//! `.deb`, AppImage, and Pacman remain delegated to `cargo-packager`.
//! `.rpm` is built directly in pure Rust using the `rpm` crate so Fedora,
//! RHEL, openSUSE, and RPM-based distributions can be targeted from any Linux
//! host or CI runner without `rpmbuild` or external CLI tools.

mod rpm;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

pub(crate) use rpm::{package_rpm, validate_rpm_config};

//! Build, bundle, sign, and distribute Lumina applications for every platform.
//!
//! `lumina-package` orchestrates the full pipeline from `cargo build` to a
//! distributable artifact. Platform-specific bundling (.app, .dmg, NSIS, MSI,
//! .deb, AppImage) is delegated to [`cargo-packager`]. This crate adds:
//!
//! - **Pipeline orchestration**: compile → icons → bundle → sign → package
//! - **Universal binaries**: macOS `lipo` for arm64 + x86_64
//! - **Icon generation**: one PNG → .icns, .ico, hicolor PNGs, PWA icons
//! - **WASM/PWA**: web distribution via Trunk or manual wasm-bindgen pipeline
//! - **CI templates**: generated GitHub Actions / GitLab CI workflows
//! - **Unified config**: `Lumina.toml` mapping down to cargo-packager's Config
//!
//! Both a CLI tool and a library — lumina-builder calls into this crate
//! directly for its "Export → Distribute" workflow.
//!
//! [`cargo-packager`]: https://github.com/crabnebula-dev/cargo-packager

#![deny(unsafe_code)]
#![warn(missing_docs)]

pub mod config;

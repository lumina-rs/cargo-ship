//! Build, bundle, sign, and distribute Rust applications for every platform.
//!
//! `cargo-ship` orchestrates the full pipeline from `cargo build` to a
//! distributable artifact. Platform-specific bundling (.app, .dmg, NSIS, MSI,
//! .deb, AppImage, Pacman) is delegated to [`cargo-packager`], while pure-Rust
//! Linux `.rpm` packages (`rpm`) and portable Windows `.exe` outputs (`editpe`)
//! are built natively. This crate adds:
//!
//! - **Pipeline orchestration**: compile → icons → bundle → sign → package
//! - **Pipeline hooks**: user-defined scripts at each stage transition (post-compile, pre-bundle, post-bundle, post-sign, post-package) — the "post-build.rs" that cargo doesn't have
//! - **Streaming output & cancellation**: live stdout/stderr delivery through [`pipeline::PipelineEvent::Output`] and cooperative [`pipeline::CancelToken`]
//! - **Host preflight**: [`preflight::preflight`] and `cargo ship doctor` check OS, rustup targets, and platform tools up front
//! - **Universal binaries**: macOS `lipo` for arm64 + x86_64
//! - **Icon generation**: optional single PNG → .icns, .ico, hicolor PNGs, PWA icons (cached by SHA-256)
//! - **WASM/PWA**: web distribution via Trunk or `cargo build` + `wasm-bindgen` + optional `wasm-opt`, with `manifest.json` and optional `sw.js`
//! - **Unified config**: `Ship.toml` (inheriting omitted `version` / `binary-name` from `Cargo.toml`) or `[package.metadata.ship]` in `Cargo.toml` mapping down to cargo-packager's Config
//! - **CI workflows & Homebrew Casks**: `cargo ship ci github` / `gitlab` release workflow generation with ephemeral macOS keychain import and optional Homebrew Cask publishing (`[distribute.homebrew]`)
//!
//! Both a CLI tool and a library — works as `cargo ship` on the command line,
//! or as a library dependency for build tools like lumina-builder.
//!
//! [`cargo-packager`]: https://github.com/crabnebula-dev/cargo-packager

pub(crate) mod bundler;
pub mod ci;
pub(crate) mod compile;
pub mod config;
pub mod error;
pub(crate) mod hooks;
pub(crate) mod icons;
pub mod init;
pub(crate) mod linux;
pub(crate) mod macos;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod pipeline;
pub mod preflight;
pub(crate) mod process;
pub(crate) mod tool_env;
pub(crate) mod web;
pub(crate) mod windows;

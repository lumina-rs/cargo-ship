//! Build, bundle, sign, and distribute Lumina applications for every platform.
//!
//! `lumina-package` is both a CLI tool and a library. The CLI orchestrates the
//! full pipeline from `cargo build` to a distributable artifact. The library
//! exposes each stage for programmatic use (e.g., from lumina-builder).

#![deny(unsafe_code)]
#![warn(missing_docs)]

pub mod config;

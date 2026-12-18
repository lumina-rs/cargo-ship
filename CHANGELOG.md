# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.1] - 2026-12-18

### Fixed
- Resolved tool discovery and subprocess `PATH` (plus `CARGO_HOME` and `RUSTUP_HOME`) for GUI hosts launched outside a terminal (macOS `.app` bundles, Linux desktop launchers), probing the user's non-interactive login shell when `cargo` is missing from inherited `PATH` and appending standard toolchain/Homebrew fallback directories.

## [0.1.0] - 2026-12-17

### Added
- Full Rust application distribution pipeline (`compile → icons → bundle → sign → package`) via `cargo-ship` CLI, `cargo_ship` library API, and optional `cargo-ship-mcp` MCP server (`--features mcp`).
- Single-file `Ship.toml` configuration with workspace/profile/feature `[build]` knobs, platform format selection, and `[hooks]` scripts with progressive `SHIP_*` environment variables.
- Host readiness checks (`cargo ship doctor` / `preflight`) including release-profile optimization warnings (`lto`, `strip`, `opt-level`).
- Cross-platform bundling via `cargo-packager` (`.app`, `.dmg`, NSIS, WiX, `.deb`, AppImage, Pacman), standalone Windows portable `.exe` packaging with PE resource embedding and Authenticode signing, macOS universal binaries via `lipo`, single-PNG icon generation with SHA-256 caching, and WASM/PWA assembly (Trunk or `wasm-bindgen` + `wasm-opt`).

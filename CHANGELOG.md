# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- CI/CD release workflow generation via `cargo ship ci github` (`.github/workflows/release.yml`) and `cargo ship ci gitlab` (`.gitlab-ci.yml`), plus the `cargo_ship::ci` library API (`CiProvider`, `CiOptions`, `CiResult`, `infer_platforms`, `render_workflow`, `write_workflow`), tailored to project config (target platforms, macOS universal binary targets, Linux `APPIMAGE_EXTRACT_AND_RUN`, Web Trunk/`wasm-bindgen` tooling, artifact staging, `SHA256SUMS.txt`, and signing/notarization secret docs).
- `Cargo.toml` `[package.metadata.ship]` (and `[workspace.metadata.ship]`) configuration support as an alternative to standalone `Ship.toml`, inheriting `[package]` metadata (including `{ workspace = true }` inheritance) and inferring `binary-name` when omitted (`ShipConfig::load_from_cargo_toml`, `ShipConfig::load_optional_from_dir`, and automatic fallback in `ShipConfig::load_from_dir` / `ShipConfig::load`).
- Desktop file associations (`[[file-associations]]`) and custom URL scheme / deep-link protocol handlers (`[[deep-link-protocols]]`) via `FileAssociation`, `DeepLinkProtocol`, and `BundleTypeRole`, mapped to Linux `.desktop` `MimeType=` (with trailing semicolon) and `Exec=... %F`/`%U`, macOS `Info.plist` (`CFBundleDocumentTypes` / `CFBundleURLTypes`), and Windows NSIS/WiX installers.
- `-d`/`--project-dir` flag on `cargo ship dry-run` for consistency with `build`, `init`, `doctor`, and `ci`.

## [0.1.1] - 2026-12-18

### Fixed
- Resolved tool discovery and subprocess `PATH` (plus `CARGO_HOME` and `RUSTUP_HOME`) for GUI hosts launched outside a terminal (macOS `.app` bundles, Linux desktop launchers), probing the user's non-interactive login shell when `cargo` is missing from inherited `PATH` and appending standard toolchain/Homebrew fallback directories.

## [0.1.0] - 2026-12-17

### Added
- Full Rust application distribution pipeline (`compile → icons → bundle → sign → package`) via `cargo-ship` CLI, `cargo_ship` library API, and optional `cargo-ship-mcp` MCP server (`--features mcp`).
- Single-file `Ship.toml` configuration with workspace/profile/feature `[build]` knobs, platform format selection, and `[hooks]` scripts with progressive `SHIP_*` environment variables.
- Host readiness checks (`cargo ship doctor` / `preflight`) including release-profile optimization warnings (`lto`, `strip`, `opt-level`).
- Cross-platform bundling via `cargo-packager` (`.app`, `.dmg`, NSIS, WiX, `.deb`, AppImage, Pacman), standalone Windows portable `.exe` packaging with PE resource embedding and Authenticode signing, macOS universal binaries via `lipo`, single-PNG icon generation with SHA-256 caching, and WASM/PWA assembly (Trunk or `wasm-bindgen` + `wasm-opt`).

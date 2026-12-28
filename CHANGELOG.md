# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.3] - 2026-12-27

### Added
- Pure-Rust Linux `.rpm` packaging (`formats = ["rpm"]` or `[linux] formats = ["deb", "rpm"]`) backed by the `rpm` crate with zero external `rpmbuild` or CLI tool requirements: adds `[linux.rpm]` (`RpmConfig`: `package-name`, `release`, `epoch`, `summary`, `group`, `vendor`, `compression`, `requires` overriding `[linux].dependencies`, `provides`, `conflicts`, `obsoletes`, `recommends`, `suggests`, `desktop-template`, `files`, `%config(noreplace)` `config-files`, and `%pre`/`%post`/`%preun`/`%postun` scriptlets), automatic SemVer prerelease (`-` → `~`) version normalization, target-triple architecture mapping, `StartupNotify=true` `.desktop` entries with `MimeType=` / `%F` / `%U` associations, hicolor PNG icons, `/usr/lib/<binary>` assets, `%license` root legal notices in `/usr/share/licenses/<pkg>/`, `SOURCE_DATE_EPOCH` reproducible timestamps, and `target/ship/*.rpm` staging in `cargo ship ci github` / `gitlab`.

## [0.2.2] - 2026-12-26

### Added
- Automatic discovery and bundling of standard root legal and third-party notice files (`LICENSE`, `LICENSE.md`, `LICENSE.txt`, `LICENSE-APACHE`, `LICENSE-MIT`, `NOTICE`, `NOTICE.md`, `NOTICE.txt`, `THIRD_PARTY_NOTICES`, `THIRD_PARTY_NOTICES.md`, `THIRD_PARTY_NOTICES.txt`) across desktop bundles (`.app`/`.dmg`, `.deb`, AppImage, Pacman, NSIS, WiX — deduplicated against explicit `[assets].files`), Windows portable `.exe` output directories, and Web/PWA `dist` outputs (copied before service-worker precaching without overwriting Trunk-copied files), with opt-out via `[assets].include-legal-notices = false` or `ShipPipeline::include_legal_notices(false)`, plus `cargo_ship::config::{STANDARD_LEGAL_NOTICE_FILES, discover_legal_notice_files}`.

### Fixed
- Resolved relative `[assets].files` entries against `project_dir` (and mapped existing regular files directly via `Resource::Mapped`) when building `cargo-packager` configs so asset bundling works reliably when invoked via `-d`/`--project-dir` or as a library with a working directory outside the target crate.

## [0.2.1] - 2026-12-22

### Fixed
- Separated macOS `.app` bundling, code signing/notarization, and `.dmg` packaging into distinct pipeline stages (`Stage::Bundle` → `post-bundle` → `Stage::Sign` → `post-sign` → `Stage::Package` → `post-package`). Previously `cargo-packager` executed `.app` creation, `codesign`, notarization, and `.dmg` creation in one call inside `Stage::Bundle`, causing `post-bundle` and `post-sign` hooks to run after signing and DMG packaging. `post-bundle` now receives the unsigned `.app` at `SHIP_BUNDLE_PATH` so added helpers/resources/frameworks are sealed by inside-out `codesign`, `post-sign` runs on the signed (and notarized) `.app` before `.dmg` wrapping, `.dmg` creation wraps the final signed `.app` (signing/notarizing the `.dmg` when configured and removing the intermediate `.app` for `formats = ["dmg"]`), and `cargo ship dry-run` accurately describes each separated macOS stage.

## [0.2.0] - 2026-12-21

### Added
- App Store Connect API Key notarization for macOS via `[macos]` (`api-key-path`, `api-key-id`, `api-issuer`) and `SHIP_APPLE_API_KEY_PATH` / `SHIP_APPLE_API_KEY_ID` / `SHIP_APPLE_API_ISSUER` environment variables (taking precedence over config), alongside existing Apple ID notarization, with fail-fast validation errors on partial credentials and config warnings when API key fields are committed in `Ship.toml`.
- Custom macOS `Info.plist` fragment merging (`[macos].info-plist`), background/menu-bar app toggle (`[macos].background-app` → `LSUIElement`), and automatic default hardened-runtime entitlements plist generation whenever macOS signing is enabled without a user-supplied `[macos].entitlements`.
- Ephemeral macOS keychain `.p12` certificate import (`MACOS_CERTIFICATE_BASE64` + `MACOS_CERTIFICATE_PASSWORD`), App Store Connect `.p8` key decoding (`APPLE_API_KEY_BASE64`), and `if: always()` cleanup steps in `cargo ship ci github`.
- Per-run build override flags on `cargo ship build` and `cargo ship dry-run` (`--format`, `--no-universal`, `--no-sign`, `--profile`, `--target`, `--output-dir`, `--checksums`) plus matching `ShipPipeline` builder methods (`formats`, `no_universal`, `no_sign`, `profile`, `target`, `output_dir`, `checksums`), including local `SHA256SUMS.txt` generation.
- Automatic `package.version` and `package.binary-name` inheritance from `Cargo.toml` (including `{ workspace = true }` and `[build].package` members) when omitted in standalone `Ship.toml`, plus `cargo metadata --no-deps --format-version 1` target-directory resolution honoring `.cargo/config.toml` `build.target-dir`.
- Host-architecture detection on Windows (`aarch64-pc-windows-msvc` on ARM64, `x86_64-pc-windows-msvc` on x64) instead of hardcoding x86_64.
- Homebrew Cask distribution support via `[distribute.homebrew]` (`DistributeConfig`, `HomebrewConfig`: `tap`, optional `token`, `cask-name`, `commit-message`), `--homebrew-tap <owner/repo>` on `cargo ship ci github`, a `homebrew` release job in `.github/workflows/release.yml` pushing `Casks/<token>.rb` using `HOMEBREW_TAP_TOKEN`, and the pure-Rust `cargo_ship::ci::render_homebrew_cask` / `HomebrewCaskSpec` API.

### Fixed
- Resolved `SHIP_MACOS_SIGNING_IDENTITY`, `SHIP_APPLE_*`, and `SHIP_APPLE_API_*` environment variables in `build_macos_config` even when `[macos]` is omitted from `Ship.toml` (previously dropped silently).
- Resolved relative `[macos].entitlements` paths against `project_dir` consistently with other config paths.

## [0.1.2] - 2026-12-18

### Added
- CI/CD release workflow generation via `cargo ship ci github` (`.github/workflows/release.yml`) and `cargo ship ci gitlab` (`.gitlab-ci.yml`), plus the `cargo_ship::ci` library API (`CiProvider`, `CiOptions`, `CiResult`, `infer_platforms`, `render_workflow`, `write_workflow`), tailored to project config (target platforms, macOS universal binary targets, Linux `APPIMAGE_EXTRACT_AND_RUN`, Web Trunk/`wasm-bindgen` tooling, artifact staging, `SHA256SUMS.txt`, and signing/notarization secret docs).
- `Cargo.toml` `[package.metadata.ship]` (and `[workspace.metadata.ship]`) configuration support as an alternative to standalone `Ship.toml`, inheriting `[package]` metadata (including `{ workspace = true }` inheritance) and inferring `binary-name` when omitted (`ShipConfig::load_from_cargo_toml`, `ShipConfig::load_optional_from_dir`, and automatic fallback in `ShipConfig::load_from_dir` / `ShipConfig::load`).
- Desktop file associations (`[[file-associations]]`) and custom URL scheme / deep-link protocol handlers (`[[deep-link-protocols]]`) via `FileAssociation`, `DeepLinkProtocol`, and `BundleTypeRole`, mapped to Linux `.desktop` `MimeType=` (with trailing semicolon) and `Exec=... %F`/`%U`, macOS `Info.plist` (`CFBundleDocumentTypes` / `CFBundleURLTypes`), and Windows NSIS/WiX installers.
- Per-platform macOS format selection (`[macos].formats`) and Apple Disk Image layout customization (`[macos.dmg]` via `DmgConfig`, `DmgPosition`, `DmgSize`: background image, window position/size, `.app` and `/Applications` icon coordinates).
- Source icon file-size (50 MiB) and pre-decode header dimension (4096×4096) validation plus non-square source warnings in the icon generator.
- `-d`/`--project-dir` flag on `cargo ship dry-run` for consistency with `build`, `init`, `doctor`, and `ci`.

### Fixed
- Scoped icon generation SHA-256 cache hashes per platform (`.hash-<platform>`) and required the full platform icon set before taking a cache hit, preventing stale cached icons when rebuilding another platform after updating the source PNG.

## [0.1.1] - 2026-12-18

### Fixed
- Resolved tool discovery and subprocess `PATH` (plus `CARGO_HOME` and `RUSTUP_HOME`) for GUI hosts launched outside a terminal (macOS `.app` bundles, Linux desktop launchers), probing the user's non-interactive login shell when `cargo` is missing from inherited `PATH` and appending standard toolchain/Homebrew fallback directories.

## [0.1.0] - 2026-12-17

### Added
- Full Rust application distribution pipeline (`compile → icons → bundle → sign → package`) via `cargo-ship` CLI, `cargo_ship` library API, and optional `cargo-ship-mcp` MCP server (`--features mcp`).
- Single-file `Ship.toml` configuration with workspace/profile/feature `[build]` knobs, platform format selection, and `[hooks]` scripts with progressive `SHIP_*` environment variables.
- Host readiness checks (`cargo ship doctor` / `preflight`) including release-profile optimization warnings (`lto`, `strip`, `opt-level`).
- Cross-platform bundling via `cargo-packager` (`.app`, `.dmg`, NSIS, WiX, `.deb`, AppImage, Pacman), standalone Windows portable `.exe` packaging with PE resource embedding and Authenticode signing, macOS universal binaries via `lipo`, single-PNG icon generation with SHA-256 caching, and WASM/PWA assembly (Trunk or `wasm-bindgen` + `wasm-opt`).

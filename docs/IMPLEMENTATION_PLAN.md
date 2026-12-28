# cargo-ship Implementation Plan

This document is the central source of truth for feature planning and implementation status.

## Design Decision: cargo-packager as Engine

The platform-specific bundling logic (creating .app structures, generating NSIS scripts, building .deb archives, DMG creation) is handled by [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) used as a library dependency. This avoids reimplementing thousands of lines of battle-tested, platform-specific code.

cargo-ship adds value in three areas:
1. **Pipeline orchestration** — compile → icons → bundle → sign → notarize → package as one command
2. **Gap features** — universal binaries, icon generation, pipeline hooks, WASM/PWA, CI templates
3. **Config UX** — Ship.toml as a single unified config that maps down to cargo-packager's Config

## Phase 1: Foundation & Config
**Status**: Complete
**Goal**: Parse configuration and establish the CLI skeleton.

- [x] **CLI skeleton**: `clap` derive-based with subcommands: `build`, `dry-run`, `init`, `doctor` (`src/main.rs`)
- [x] **Ship.toml types**: `ShipConfig` with sections: `PackageConfig` (including optional `binary-name` separate from display `name`), `IconConfig`, `MacosConfig`, `WindowsConfig`, `LinuxConfig`, `WebConfig`, `AssetConfig` (`src/config.rs`)
- [x] **Config parsing**: Read `Ship.toml` (primary) with `toml` crate
- [x] **Config mapping**: `ShipConfig → cargo_packager::Config` conversion (`src/bundler.rs`) — maps Ship.toml fields to cargo-packager's Config struct, MacOsConfig, WindowsConfig, etc.
- [x] **Credential resolution**: Environment variables (`SHIP_MACOS_SIGNING_IDENTITY`, `SHIP_APPLE_ID`, `SHIP_APPLE_TEAM_ID`, `SHIP_APPLE_PASSWORD`) override config file values for CI
- [x] **`init` command**: Read `Cargo.toml`, generate `Ship.toml` with inferred defaults (name, version, identifier from package name)
- [x] **Platform detection**: Detect host OS for default platform selection; `which` crate for tool discovery (`lipo`)
- [x] **Hook config types**: `HooksConfig`, `PlatformHooks`, `HookStage`, `HookEnv` — pipeline hook definitions parsed from `[hooks]` table
- [x] **Error types**: `thiserror` enum: `Config`, `Compile`, `Icon`, `Bundle`, `Sign`, `Hook`, `Web`, `ToolNotFound`, `Io` (`src/error.rs`)
- [x] **Strict keys**: Every config struct is `deny_unknown_fields`, so a misspelled key (`minimum_system_version` for `minimum-system-version`, `[icon]` for `[icons]`) is an error naming the valid keys instead of a setting that silently does nothing. All Ship.toml keys are kebab-case
- [x] **Tests**: Config parsing, TOML round-trip, config-to-cargo-packager mapping, credential warnings, hook resolution, property-based fuzzing, and a check that every Ship.toml example in the README and the one `cargo ship init` generates both parse (`tests/readme_config_test.rs`)

### Remaining work
- [x] **Config from Cargo.toml**: Read `[package.metadata.ship]` (and `[workspace.metadata.ship]`) from `Cargo.toml` as alternative to `Ship.toml`, inheriting `[package]` fields (including `{ workspace = true }`) and inferring `binary-name`
- [ ] **Additional CLI subcommands**: `compile`, `bundle`, `sign`, `notarize`, `package` (individual stage commands; `ci` is complete)

## Phase 1.5: Pipeline Hooks
**Status**: Complete
**Goal**: User-defined scripts that run at defined pipeline stages — the "post-build.rs" that cargo doesn't have.

**Motivation**: [epage's "Are We GUI Build Yet?"](https://epage.github.io/blog/2023/08/are-we-gui-build-yet/) identifies a key gap in the Rust ecosystem: cargo's pipeline ends at producing a binary, but GUI apps need post-build processing (signing, stripping, embedding metadata, validating bundles, uploading symbols). The blog proposes a "post-build equivalent of `build.rs`." Because cargo-ship owns the full pipeline, we can offer exactly this — without needing cargo's permission.

### Config

```toml
[hooks]
post-compile = ["scripts/embed-version.sh"]
pre-bundle = ["scripts/strip-binary.sh"]
post-bundle = ["scripts/validate-app.sh"]
post-sign = ["scripts/upload-dsym.sh"]
post-package = ["scripts/notify-slack.sh"]

# Platform-specific overrides (replace, not append)
[hooks.macos]
post-bundle = ["scripts/macos-fixup.sh"]

[hooks.windows]
post-bundle = ["scripts\\windows-fixup.ps1"]
```

### Pipeline stages

```
compile ──▶ [post-compile] ──▶ icons ──▶ [pre-bundle] ──▶ bundle ──▶ [post-bundle] ──▶ sign ──▶ [post-sign] ──▶ package ──▶ [post-package]
```

### Implementation

- [x] **Hook executor**: `src/hooks.rs` — takes `&[String]` commands + `HookEnv`, spawns each as a subprocess with injected env vars, fails pipeline on non-zero exit
- [x] **Environment variables**: `SHIP_PACKAGE_NAME`, `SHIP_VERSION`, `SHIP_TARGET_TRIPLE`, `SHIP_PLATFORM`, `SHIP_BINARY_PATH`, `SHIP_BUNDLE_PATH`, `SHIP_PACKAGE_PATH`, `SHIP_PROFILE` — progressively available by stage
- [x] **Platform resolution**: `HooksConfig::resolve(stage, platform)` returns platform-specific hooks if present, else cross-platform hooks
- [x] **Shell execution**: Use `sh -c` on Unix, `cmd /C` on Windows
- [x] **Logging**: Each hook invocation streams stdout/stderr via `PipelineEvent::Output`, exit code via `PipelineEvent::HookCompleted`
- [x] **Timeout**: Configurable per-config timeout (default 300s), thread-based enforcement
- [x] **Pipeline integration points**: Hook calls wired into `pipeline.run()` at each stage transition
- [x] **Dry run**: `cargo ship dry-run` lists hooks that would execute at each stage without running them
- [x] **Tests**: Hook resolution (cross-platform vs platform-specific), env var construction, real execution tests (success, failure, env var injection)

### Use cases this enables

| Use case | Hook stage | Example |
|---|---|---|
| Embed git hash in binary | post-compile | `scripts/embed-version.sh` writes to resource file |
| Strip debug symbols | post-compile | `strip -x $SHIP_BINARY_PATH` |
| Extract dSYM bundle | post-compile | `dsymutil $SHIP_BINARY_PATH` |
| Copy runtime dylibs | pre-bundle | Copy `.dylib`/`.dll` into bundle staging area |
| Validate bundle structure | post-bundle | Custom lint checking `.app` contents |
| Upload debug symbols | post-sign | Upload dSYM to crash reporting service |
| Notify CI/Slack | post-package | Webhook call with artifact URL |
| Generate license file | pre-bundle | Aggregate dependency licenses |

## Phase 2: Compilation & Universal Binaries
**Status**: Complete
**Goal**: Invoke `cargo build` and handle macOS universal binary creation.

- [x] **Single-target compile**: Invoke `cargo build --release --target <triple>` (`src/compile.rs`)
- [x] **macOS dual compile**: Build for both `aarch64-apple-darwin` and `x86_64-apple-darwin` when `universal_binary = true`
- [x] **Universal binary creation**: Invoke `lipo -create` to merge both architectures into `target/universal-apple-darwin/release/`
- [x] **Streaming output & cancellation**: `src/process.rs` pipes stdout/stderr live into `PipelineEvent::Output` for `cargo build`, `lipo`, `iconutil`, and hooks, and honours `CancelToken` (returning `ShipError::Cancelled`)
- [x] **Build output discovery**: Locate compiled binary in `target/<triple>/release/` (with `.exe` on Windows), honouring `CARGO_TARGET_DIR` and `.cargo/config.toml` `build.target-dir` (via `cargo metadata --no-deps --format-version 1` with workspace-root fallback) across `compile`, `icons`, and `bundler`

### Remaining work
- [x] **Workspace & Cargo build knobs (`[build]`)**: `package` (`-p`), `--bin` scoping, `example` (`--example`), `profile` (`--profile` with `inherits` profile-warning checks), `features` / `no-default-features` / `all-features`, and workspace-member `target/` resolution
- [x] **Tests**: Command construction verification (`cargo_build_args`, `trunk_build_args`, `expected_binary_path`) plus end-to-end workspace/profile/feature/example compile tests
- [x] **Auto-detect binary name & version**: Inherit omitted `package.version` and `package.binary-name` from `Cargo.toml` in standalone `Ship.toml` as well as `[package.metadata.ship]`
- [x] **CLI & library build overrides**: `--format`, `--no-universal`, `--no-sign`, `--profile`, `--target` (plus host-arch detection on Windows), `--output-dir`, and `--checksums` on `cargo ship build`/`dry-run` and `ShipPipeline`

## Phase 3: Icon Generation
**Status**: Complete
**Goal**: One source PNG → all platform icon formats.

- [x] **PNG resizing**: Use `image` crate with Lanczos3 filtering for high-quality downscaling (`src/icons.rs`)
- [x] **macOS .icns**: Generate iconset directory (16, 32, 128, 256, 512 + @2x variants), invoke `iconutil --convert icns` on macOS, fall back to PNG set for cross-platform
- [x] **Windows .ico**: Generate multi-resolution .ico (16, 32, 48, 256px) using `image` crate ICO encoder
- [x] **Linux hicolor**: Generate PNGs at standard sizes (16, 32, 48, 64, 128, 256, 512px)
- [x] **Web**: Generate 192px + 512px PNGs for PWA manifest, 32px favicon
- [x] **Passthrough**: Skip generation if pre-built `.icns`/`.ico` files are specified in config
- [x] **Optional icons**: Unset `icons.source` emits `PipelineEvent::Warning` and bundles without an icon (explicit missing paths still error)
- [x] **Caching**: Hash source PNG with SHA-256 per platform; skip regeneration only if unchanged and complete (stored in `<target-dir>/ship-icons/.hash-<platform>`)
- [x] **Integration**: Pass generated icon paths into `cargo_packager::Config.icons`

### Remaining work
- [x] **Tests**: Verify output dimensions (Linux hicolor, Web, Windows `.ico`, macOS `.icns`), passthrough, per-platform cache hit/invalidation, and V1 bounds (`src/icons.rs`)
- [x] **Input validation**: File size limit (50 MiB), pre-decode header dimension cap (4096×4096), and non-square warning on source PNG (SECURITY_AUDIT.md V1)

## Phase 4: Desktop Bundling (via cargo-packager)
**Status**: Phase 4.1 complete, 4.2–4.4 partial

This phase is primarily **integration code** — constructing `cargo_packager::Config` from our config and calling `cargo_packager::package()`.

### Phase 4.1: macOS Bundle + DMG
**Status**: Complete

- [x] **Config mapping**: Map `ShipConfig.macos` to `cargo_packager::MacOsConfig` (minimum_system_version, signing_identity, notarization_credentials, entitlements, category) — `src/bundler.rs`
- [x] **Package formats**: Configurable via `formats = ["app", "dmg"]` in Ship.toml, mapped to `PackageFormat::App`, `PackageFormat::Dmg`, etc.
- [x] **Binary path**: Point cargo-packager at the universal binary (or single-arch) from Phase 2 via `binaries_dir`
- [x] **Asset mapping**: Map `[assets].files` to cargo-packager's `resources` field
- [x] **Icon wiring**: Pass generated `.icns` path from Phase 3 into config
- [x] **Tests**: Config construction unit tests, integration test for pipeline error propagation

### Remaining work
- [x] **Entitlements**: Generate default hardened-runtime entitlements plist automatically when signing without a user-provided `[macos].entitlements`
- [x] **Custom `Info.plist` & background apps**: Wire `[macos].info-plist` (merged plist fragment) and `[macos].background-app` (`LSUIElement`)
- [x] **DMG customization**: Wire `DmgConfig` (`[macos.dmg]`: background image, window size/position, app & `/Applications` icon positions) and `[macos].formats` from Ship.toml

### Phase 4.2: Windows Distribution
**Status**: Complete — portable `.exe` verified end-to-end on Windows; NSIS/WiX config and signing mapped

- [x] **Config mapping**: Map `ShipConfig.windows` (`formats`, `allow-downgrades`, `tsp`, `digest-algorithm`, `certificate-thumbprint`, `timestamp-url`, `sign-command` with `SHIP_WINDOWS_*` env overrides) to `cargo_packager::WindowsConfig`
- [x] **Package formats**: `"exe"` (portable), `"nsis"`, and `"wix"` / `"msi"` supported via `[windows].formats` or `package.formats` (plus legacy `[windows].installer` fallback)
- [x] **Portable .exe**: Standalone executable staged into `<target-dir>/ship/<Product>.exe` with pure-Rust PE embedding via `editpe` (multi-res `.ico`, default PerMonitorV2 DPI-aware + UTF-8 + `asInvoker` manifest or custom `[windows.exe].manifest`, and `VS_VERSION_INFO`), zero external installer tools required
- [x] **Signing config**: `signtool.exe` auto-discovery (PATH + Windows 10/11 SDK), `.pfx` `certificate-path` + `SHIP_WINDOWS_CERTIFICATE_PASSWORD`, store thumbprint, RFC 3161 TSP (`/tr`/`/td`), and custom `sign-command`
- [x] **NSIS/WiX config**: Map `[windows.nsis]` (`compression`, `install-mode`, `languages`, `display-language-selector`, images, template, `preinstall-section`, `appdata-paths`) and `[windows.wix]` (`languages`, `template`, `banner-path`, `dialog-image-path`, `fips-compliant`)
- [x] **Icon wiring**: Pass generated `.ico` to both portable `.exe` PE resources and `cargo-packager` (`config.icons` + automatic `nsis.installer_icon` fallback)
- [x] **Tests**: Unit tests for config mapping, preflight, `signtool` args, and `tests/windows_package_test.rs` end-to-end portable `.exe` build, PE resource verification, and live execution on Windows

### Phase 4.3: Linux Packages
**Status**: Complete — verified end-to-end on Linux

This is the first phase whose output has been verified as a real artifact
rather than as config construction. `tests/linux_package_test.rs` builds a
fixture crate, runs the full pipeline, and reads the generated `.deb` back
with `ar`/`tar`/`flate2` to assert what actually landed in it. cargo-packager
builds Debian archives in pure Rust, so this needs no `dpkg` on the host.

- [x] **Config mapping**: Map `ShipConfig.linux` to `cargo_packager::DebianConfig`, `AppImageConfig`, `PacmanConfig` and `LinuxConfig` (`src/bundler.rs`). Before this, `config.linux` was parsed and then never read — every setting under `[linux]` silently did nothing
- [x] **Package formats**: `PackageFormat::Deb`, `PackageFormat::AppImage`, `PackageFormat::Pacman` supported via format strings
- [x] **Per-platform formats**: `[linux].formats` overrides `package.formats` for Linux builds; a package-level list that spans platforms (`["app", "dmg", "deb"]`) is filtered to what the target can build, and a list naming nothing buildable is an error rather than a silent no-op
- [x] **Desktop file**: Generated from cargo-ship's own template — cargo-packager's, plus `StartupNotify=true`, without which a launcher hands the application no activation token and its window opens unfocused. `[linux].desktop-entry = false` suppresses the entry for CLI tools, and `[linux.deb].desktop-template` replaces the template outright (and should keep the key)
- [x] **Category**: `[linux].category` accepts a freedesktop main category ("Development", "Graphics", "Utility") as well as the macOS spellings, and reaches `Categories=` in the desktop entry. Previously the category could only be set via `[macos].category`, and an unrecognised value was dropped silently
- [x] **Icon wiring**: Generated hicolor PNGs land at `usr/share/icons/hicolor/<size>x<size>/apps/` for all seven sizes
- [x] **Dependencies**: `[linux].dependencies` maps to deb `Depends` and pacman `depends`, with `[linux.deb].depends` / `[linux.pacman].depends` overriding per format
- [x] **Fail fast**: `bundler::validate_for` runs at the top of the pipeline, so a bad format or category is rejected before paying for a release build
- [x] **Tests**: End-to-end `.deb` contents (binary, desktop entry, icons), control-file metadata, freedesktop category, `StartupNotify`, desktop-entry suppression, pacman PKGBUILD relationships, and the three config-error paths

### Remaining work
- [ ] **AppImage end-to-end**: the `[linux.appimage]` mapping is wired but untested — building one downloads and runs `linuxdeploy`, so it needs a network-enabled CI job rather than a unit test
- [x] **`.desktop` MIME types**: `[[file-associations]]` / `[[deep-link-protocols]]` exposed in `Ship.toml` and `[package.metadata.ship]`, validated fail-fast, and mapped to `.desktop` `MimeType=...;` + `Exec=... %F/%U` (plus macOS `Info.plist` and Windows NSIS/WiX)

### Phase 4.4: Signing & Notarization (macOS extras beyond cargo-packager)
**Status**: Partial (credentials wired, not end-to-end tested)

- [x] **cargo-packager signing**: `MacOsConfig.signing_identity` wired from config/env var (works even when `[macos]` is omitted)
- [x] **Notarization credentials**: `MacOsNotarizationCredentials::ApiKey` (`SHIP_APPLE_API_KEY_PATH`, `SHIP_APPLE_API_KEY_ID`, `SHIP_APPLE_API_ISSUER` / `[macos].api-key-*`) and `MacOsNotarizationCredentials::AppleId` (`SHIP_APPLE_ID`, `SHIP_APPLE_PASSWORD`, `SHIP_APPLE_TEAM_ID`) with fail-fast partial-credential validation
- [x] **Credential sources**: Env vars → config file → skip (or `--no-sign`)
- [x] **Windows signtool**: Auto-discovery + `.pfx` / thumbprint / TSP / custom `sign-command` wired for portable `.exe` and installers
- [ ] **End-to-end testing**: Test with real signing identity and notarization credentials

## Phase 5: WASM / Web Distribution
**Status**: Complete
**Goal**: Produce optimized, deployable WASM bundles. This is entirely cargo-ship — cargo-packager doesn't cover web targets.

- [x] **Trunk integration**: Detect Trunk project (presence of `index.html` with `data-trunk` directives), invoke `trunk build --release --dist <out_dir>` (`src/web.rs`)
- [x] **Manual pipeline**: For non-Trunk projects: `cargo build --release --target wasm32-unknown-unknown` → `wasm-bindgen --target web` → output directory
- [x] **wasm-opt**: Invoke `wasm-opt -Oz` on the output `.wasm` file if `wasm-opt` is available (non-fatal warning if absent)
- [x] **Size optimization hints**: Warn if `Cargo.toml` `[profile.release]` doesn't set `opt-level = "z"` or `"s"`
- [x] **PWA manifest**: Generate `manifest.json` with name, icons (from Phase 3), display mode, theme color
- [x] **Service worker**: Generate a basic cache-first `sw.js` when `[web].service-worker = true`
- [x] **Output directory**: Collect everything into `<target-dir>/ship/web/` with recursive `size_bytes`
- [x] **Tests**: Mode detection, `.wasm` stem normalization, `manifest.json` escaping & icons, `sw.js` generation, recursive dir size, `dry_run(Platform::Web)`, and cancellation

## Phase 6: Additional Linux Formats
**Status**: Planned
**Goal**: Formats beyond what cargo-packager provides.

### Phase 6.1: .rpm
**Status**: Complete — pure-Rust `.rpm` verified end-to-end on Linux
- [x] **Pure-Rust `rpm` integration (`src/linux/rpm.rs`)**: Build `.rpm` packages natively in pure Rust using `rpm 0.30` (`payload` + `gzip-compression`, zero external `rpmbuild`/CLI tools required) from the compiled binary, `.desktop` entry (`StartupNotify=true` + file associations/deep links), hicolor icons, `[assets].files`, `%license` legal notices, `[linux.rpm].files`, and `%config(noreplace)` `[linux.rpm].config-files`
- [x] **Config mapping**: `[linux.rpm]` (`RpmConfig`) with SemVer prerelease (`~`) normalization, target-triple arch mapping, versioned/rich dependency parsing, scriptlets, `SOURCE_DATE_EPOCH` reproducible builds, fail-fast pre-compile validation, and `*.rpm` staging in `cargo ship ci github` / `gitlab`
- [x] **Tests**: Unit tests (`src/linux/tests.rs`, `src/config/tests.rs`, `src/bundler/tests.rs`, `src/ci/tests.rs`, `src/preflight.rs`) plus end-to-end Linux compilation + `rpm::Package::open` payload & header verification (`tests/linux_package_test.rs`)

### Phase 6.2: Flatpak
- [ ] **Manifest generation**: Generate `flatpak.yml` via minijinja template with runtime, SDK, permissions, build commands
- [ ] **Default permissions**: Sensible defaults for GPU apps: `--share=ipc`, `--socket=wayland`, `--socket=fallback-x11`, `--device=dri`
- [ ] **flatpak-builder invocation**: Build the Flatpak from the generated manifest
- [ ] **Tests**: Verify manifest content

## Phase 7: CI Template Generation
**Status**: Complete
**Goal**: Generate platform-matrix CI workflows.

- [x] **`cargo ship ci github`**: Generate `.github/workflows/release.yml` (pure-Rust renderer, zero extra dependencies) — matrix of macOS/Windows/Linux/Web runners tailored to `ShipConfig`, conditional ephemeral macOS keychain `.p12` import & `if: always()` cleanup, App Store Connect API key decoding, `cargo install cargo-ship-cli --locked`, `cargo ship build`, artifact staging (including `ditto` zipping of `.app` bundles and `APPIMAGE_EXTRACT_AND_RUN=1`), `SHA256SUMS.txt`, upload to GitHub Releases, and optional `homebrew` Cask publishing job (`[distribute.homebrew]` / `--homebrew-tap`)
- [x] **Homebrew Cask renderer**: Pure-Rust `cargo_ship::ci::render_homebrew_cask` + `HomebrewCaskSpec` with Ruby escaping and syntax verification
- [x] **`cargo ship ci gitlab`**: Generate `.gitlab-ci.yml` equivalent with per-platform build jobs, Generic Package Registry upload via `CI_JOB_TOKEN`, and GitLab Release creation via `release-cli`
- [x] **Secret documentation**: Generated workflows include comments listing which repository secrets / CI variables to configure for the selected platforms
- [x] **Tests**: Unit and CLI integration tests verifying YAML validity, platform inference, universal binary / Web tailoring, overwrite protection, and secret wiring

## Phase 8: Library API & Builder Integration
**Status**: Complete (core API)
**Goal**: Build tools (like lumina-builder) can invoke packaging programmatically.

- [x] **Public API**: `ShipPipeline::new(config: ShipConfig) -> ShipPipeline`
- [x] **Build method**: `pipeline.run(platform: Platform) -> Result<Vec<PackageOutput>>`
- [x] **Progress & cancellation**: `pipeline.on_progress(|event: PipelineEvent| { ... })` + `pipeline.cancel_token(CancelToken)`
- [x] **Host preflight**: `preflight(platform, config)` / `preflight_all(config)` (`src/preflight.rs`) and `cargo ship doctor`
- [x] **Dry run**: `pipeline.dry_run(platform) -> Vec<PipelineStep>` — returns what would execute without running anything
- [x] **Programmatic config**: `ShipConfig` can be constructed in code without reading any files
- [x] **Tests**: Full pipeline dry-run, streaming stderr, cancellation, optional icons, `binary-name`, preflight matrix, and live macOS `.app` packaging

## Phase 9: GUI
**Status**: Planned (after CLI pipeline is proven)
**Goal**: Visual Ship.toml editor and pipeline runner — built with Lumina + lumina-ui.

A standalone GUI app for developers who'd rather click than type. Not a replacement for the CLI (which remains the primary interface and the CI path), but a visual shell over the same `cargo_ship` library API.

### Scope

The GUI does exactly four things:
1. Open a Rust project
2. Edit its `Ship.toml` (or scaffold one)
3. Run the pipeline with a progress bar
4. Show the output artifacts

It does **not** do project scaffolding, dependency management, code editing, or anything that would make it an IDE. It stays utilitarian and simple.

### Architecture

```
cargo-ship (workspace)
├── cargo_ship          (library — config, pipeline, hooks, errors)
├── cargo-ship          (CLI binary — thin wrapper)
└── cargo-ship-gui      (GUI binary — Ship.toml editor + pipeline runner)
    ├── lumina           (rendering)
    └── lumina-ui        (widgets)
```

The GUI reads/writes `Ship.toml` — unlike lumina-builder (which constructs config programmatically), the GUI is the visual editor for the config file. This keeps CLI and GUI in sync through the file.

### Screens

- [ ] **Project picker**: recent projects list, "Open folder" button, drag-and-drop a Cargo project directory
- [ ] **Config editor**: tabbed panel mapping 1:1 to Ship.toml sections
  - General: name, version, identifier, description, formats
  - Icons: source PNG preview with drag-to-replace, passthrough .icns/.ico fields
  - macOS: universal binary toggle, minimum version, signing identity, entitlements, notarization
  - Windows: installer type (NSIS/MSI), certificate, timestamp URL
  - Linux: format checkboxes (deb/AppImage), dependencies, desktop category
  - Web: Trunk toggle, wasm-opt, PWA settings
  - Hooks: list editor for each stage, platform-specific overrides
- [ ] **Build view**: platform selector, "Ship" button, stage progress bar, streaming log panel, cancel button
- [ ] **Output view**: artifact list with format, size, path — Reveal / Open actions

### Implementation

- [ ] **Ship.toml round-trip**: read with `toml`, write with `toml_edit` to preserve formatting and comments
- [ ] **Pipeline integration**: `ShipPipeline::new(config).on_progress(|e| update_ui(e)).run(platform)`
- [ ] **Build on separate thread**: pipeline runs off the UI thread, events sent via channel to drive progress widgets
- [ ] **Error display**: `ShipError` variants mapped to actionable dialogs (e.g. "codesign not found — install Xcode Command Line Tools")
- [ ] **Config validation**: real-time feedback as the user edits (e.g. warn if identifier is missing, highlight invalid paths)
- [ ] **Tests**: Config round-trip (read → edit → write preserves structure), mock pipeline dry-run

### Dog-fooding

The cargo-ship GUI is itself a Lumina app, packaged with cargo-ship. This makes it a real-world proof-of-concept for the entire Lumina stack: lumina (rendering) → lumina-ui (widgets) → cargo-ship (packaging) → distributable app.

## Source Files

| File | Module | Purpose |
|------|--------|---------|
| `src/lib.rs` | `cargo_ship` | Library root — re-exports all public modules |
| `src/main.rs` | CLI | `clap`-based CLI: `build`, `dry-run`, `init`, `doctor`, `ci` |
| `src/config/` | `config` | `Ship.toml` + `Cargo.toml` metadata types, associations, hook config, validation |
| `src/ci/` | `ci` | GitHub Actions & GitLab CI release workflow generation |
| `src/error.rs` | `error` | `ShipError` enum with `thiserror` |
| `src/pipeline.rs` | `pipeline` | `ShipPipeline` orchestrator, events, outputs |
| `src/compile.rs` | `compile` | `cargo build` invocation, universal binary via `lipo` |
| `src/icons.rs` | `icons` | PNG resize, .icns/.ico generation, SHA-256 cache |
| `src/bundler.rs` | `bundler` | ShipConfig → cargo_packager::Config mapping, `package()` call |
| `src/hooks.rs` | `hooks` | Hook executor — shell command spawning with env/timeout |

## Priority Order

Implementation order driven by practical value:

1. ~~**Phase 1** (Config + CLI)~~ — **Done**
2. ~~**Phase 1.5** (Pipeline Hooks)~~ — **Done**
3. ~~**Phase 2** (Compilation + universal binaries)~~ — **Done**
4. ~~**Phase 3** (Icon generation)~~ — **Done**
5. ~~**Phase 4.1** (macOS bundle via cargo-packager)~~ — **Done**
6. ~~**Phase 8** (Library API)~~ — **Done** (moved up — fell out naturally from pipeline implementation)
7. ~~**Phase 4.3** (Linux packages via cargo-packager)~~ — **Done**, verified end-to-end
8. ~~**Phase 7** (CI templates)~~ — **Done** (`cargo ship ci github` / `gitlab`)
9. **Phase 4.2** (Windows installer via cargo-packager) — wire NsisConfig/WixConfig, portable .exe, verify on a Windows runner
10. **Phase 4.4** (Signing + notarization) — end-to-end test with real credentials on a macOS runner
11. **Phase 5** (WASM/PWA) — web distribution; testable locally, so it can run in parallel with the above
12. **Phase 6** (rpm, Flatpak) — Linux format breadth
13. **Phase 9** (GUI) — after library API is stable, dog-food for Lumina stack

**Reordering rationale**: phases 4.1, 4.2 and 4.4 were all written as config
mapping and were all "complete" in that sense while never having produced an
artifact. 4.3 closed that gap for Linux because Linux is the host we build on.
Doing the same for Windows and macOS is not a matter of more mapping code —
it needs runners, which is Phase 7.

---

*This plan is a living document. Phases may be reordered based on user demand.*

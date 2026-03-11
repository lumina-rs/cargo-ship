# cargo-ship Implementation Plan

This document is the central source of truth for feature planning and implementation status.

## Design Decision: cargo-packager as Engine

The platform-specific bundling logic (creating .app structures, generating NSIS scripts, building .deb archives, DMG creation) is handled by [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) used as a library dependency. This avoids reimplementing thousands of lines of battle-tested, platform-specific code.

cargo-ship adds value in three areas:
1. **Pipeline orchestration** — compile → icons → bundle → sign → notarize → package as one command
2. **Gap features** — universal binaries, icon generation, pipeline hooks, WASM/PWA, CI templates
3. **Config UX** — Ship.toml as a single unified config that maps down to cargo-packager's Config

## Phase 1: Foundation & Config
**Status**: Planned
**Goal**: Parse configuration and establish the CLI skeleton.

- [ ] **CLI skeleton**: `clap` derive-based with subcommands: `init`, `build`, `compile`, `bundle`, `sign`, `notarize`, `package`, `ci`
- [ ] **Ship.toml types**: `ShipConfig` with sections: `PackageConfig`, `IconConfig`, `MacosConfig`, `WindowsConfig`, `LinuxConfig`, `WebConfig`, `AssetConfig`
- [ ] **Config parsing**: Read `Ship.toml` (primary) or `[package.metadata.ship]` from `Cargo.toml` (alternative)
- [ ] **Config mapping**: `ShipConfig → cargo_packager::Config` conversion — maps Ship.toml fields to cargo-packager's Config struct, MacOsConfig, WindowsConfig, etc.
- [ ] **Credential resolution**: Environment variables (`SHIP_MACOS_SIGNING_IDENTITY`, `SHIP_APPLE_ID`, etc.) override config file values for CI
- [ ] **`init` command**: Read `Cargo.toml`, generate `Ship.toml` with inferred defaults (name, version, authors, identifier from package name)
- [ ] **Platform detection**: Detect host OS and available tools (`lipo`, `codesign`, `notarytool`, `signtool`, `trunk`, `wasm-opt`)
- [ ] **Hook config types**: `HooksConfig`, `PlatformHooks`, `HookStage`, `HookEnv` — pipeline hook definitions parsed from `[hooks]` table
- [ ] **Error types**: `thiserror` enum: `ConfigError`, `CompileError`, `IconError`, `BundleError`, `SignError`, `WebError`, `HookError`
- [ ] **Tests**: Config parsing, TOML round-trip, config-to-cargo-packager mapping, credential override precedence, hook resolution

## Phase 1.5: Pipeline Hooks
**Status**: Planned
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

- [ ] **Hook executor**: Function that takes `&[String]` commands + `HookEnv`, spawns each as a subprocess with injected env vars, fails pipeline on non-zero exit
- [ ] **Environment variables**: `SHIP_PACKAGE_NAME`, `SHIP_VERSION`, `SHIP_TARGET_TRIPLE`, `SHIP_PLATFORM`, `SHIP_BINARY_PATH`, `SHIP_BUNDLE_PATH`, `SHIP_PACKAGE_PATH`, `SHIP_PROFILE` — progressively available by stage
- [ ] **Platform resolution**: `HooksConfig::resolve(stage, platform)` returns platform-specific hooks if present, else cross-platform hooks
- [ ] **Shell execution**: Use `sh -c` on Unix, `cmd /C` on Windows (or detect `.ps1` → `powershell -File`)
- [ ] **Logging**: Log each hook invocation, its stdout/stderr (streamed), exit code
- [ ] **Timeout**: Optional per-hook timeout with sensible default (5 minutes), configurable via `hook-timeout` field
- [ ] **Pipeline integration points**: Wire hook calls into the pipeline at each stage transition (implemented as phases are built)
- [ ] **Dry run**: `--dry-run` lists hooks that would execute at each stage without running them
- [ ] **Tests**: Hook resolution (cross-platform vs platform-specific), env var construction, mock execution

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
**Status**: Planned
**Goal**: Invoke `cargo build` and handle macOS universal binary creation.

- [ ] **Single-target compile**: Invoke `cargo build --release --target <triple>`
- [ ] **macOS dual compile**: Build for both `aarch64-apple-darwin` and `x86_64-apple-darwin` when `universal_binary = true`
- [ ] **Universal binary creation**: Invoke `lipo -create` to merge both architectures; verify with `lipo -info`
- [ ] **Workspace support**: `--package` flag for workspaces; auto-detect binary name from `Cargo.toml`
- [ ] **Build output discovery**: Locate compiled binary in `target/<triple>/release/`
- [ ] **Tests**: Command construction verification (mock process execution)

## Phase 3: Icon Generation
**Status**: Planned
**Goal**: One source PNG → all platform icon formats.

- [ ] **PNG resizing**: Use `image` crate with lanczos3 filtering for high-quality downscaling
- [ ] **macOS .icns**: Generate iconset directory (16, 32, 128, 256, 512, 1024 + @2x variants), invoke `iconutil --convert icns` on macOS, or pure-Rust icns writer for cross-platform
- [ ] **Windows .ico**: Generate multi-resolution .ico (16, 32, 48, 256px) using `image` crate ICO encoder
- [ ] **Linux hicolor**: Generate PNGs at standard sizes (16, 32, 48, 64, 128, 256, 512px)
- [ ] **Web**: Generate 192px + 512px PNGs for PWA manifest, 32px favicon
- [ ] **Passthrough**: Skip generation if pre-built `.icns`/`.ico` files are specified in config
- [ ] **Caching**: Hash source PNG with SHA-256; skip regeneration if unchanged
- [ ] **Integration**: Pass generated icon paths into `cargo_packager::Config.icons`
- [ ] **Tests**: Verify output dimensions, format correctness, cache behavior

## Phase 4: Desktop Bundling (via cargo-packager)
**Status**: Planned
**Goal**: Wire Ship.toml config into cargo-packager to produce platform bundles.

This phase is primarily **integration code** — constructing `cargo_packager::Config` from our config and calling `cargo_packager::package()`.

### Phase 4.1: macOS Bundle + DMG
- [ ] **Config mapping**: Map `ShipConfig.macos` to `cargo_packager::MacOsConfig` (minimum_system_version, signing_identity, notarization_credentials, entitlements, category)
- [ ] **Package formats**: Request `PackageFormat::App` and `PackageFormat::Dmg`
- [ ] **Binary path**: Point cargo-packager at the universal binary (or single-arch) from Phase 2
- [ ] **Asset mapping**: Map `[assets].files` to cargo-packager's `resources` field, placed in `Contents/Resources/`
- [ ] **Icon wiring**: Pass generated `.icns` path from Phase 3 into config
- [ ] **Entitlements**: Generate default hardened-runtime entitlements if not user-provided
- [ ] **Tests**: Verify Config construction, dry-run on macOS CI

### Phase 4.2: Windows Installer
- [ ] **Config mapping**: Map `ShipConfig.windows` to `cargo_packager::WindowsConfig` + `NsisConfig` or `WixConfig`
- [ ] **Package formats**: `PackageFormat::Nsis` (default) or `PackageFormat::Wix`
- [ ] **Signing config**: Map certificate path/thumbprint, timestamp URL, digest algorithm
- [ ] **Icon wiring**: Pass generated `.ico` path
- [ ] **Tests**: Verify Config construction

### Phase 4.3: Linux Packages
- [ ] **Config mapping**: Map `ShipConfig.linux` to `cargo_packager::DebianConfig` and `AppImageConfig`
- [ ] **Package formats**: `PackageFormat::Deb` and/or `PackageFormat::AppImage` based on `formats` field
- [ ] **Desktop file**: Provide `.desktop` file content via cargo-packager's config
- [ ] **Icon wiring**: Pass generated hicolor PNGs
- [ ] **Dependencies**: Map `linux.dependencies` to deb `depends` field
- [ ] **Tests**: Verify Config construction

### Phase 4.4: Signing & Notarization (macOS extras beyond cargo-packager)
- [ ] **Verify cargo-packager signing**: Check if cargo-packager's built-in MacOsConfig.signing_identity handles codesign correctly; if so, just wire the config field
- [ ] **Notarization**: If cargo-packager handles notarytool via MacOsConfig.notarization_credentials, wire the credentials; otherwise invoke notarytool directly
- [ ] **Windows signtool**: Check if cargo-packager's WindowsConfig handles signing; if not, invoke signtool after packaging
- [ ] **Credential sources**: Env vars → config file → skip with message

## Phase 5: WASM / Web Distribution
**Status**: Planned
**Goal**: Produce optimized, deployable WASM bundles. This is entirely cargo-ship — cargo-packager doesn't cover web targets.

- [ ] **Trunk integration**: Detect Trunk project (presence of `index.html` with trunk directives), invoke `trunk build --release`
- [ ] **Manual pipeline**: For non-Trunk projects: `cargo build --release --target wasm32-unknown-unknown` → `wasm-bindgen` → output directory
- [ ] **wasm-opt**: Invoke `wasm-opt -Oz` on the output `.wasm` file if `wasm-opt` is available
- [ ] **Size optimization hints**: Warn if Cargo profile doesn't set `opt-level = "z"`, `lto = true`, etc.
- [ ] **PWA manifest**: Generate `manifest.json` with name, icons (from Phase 3), display mode, theme color via minijinja template
- [ ] **Service worker**: Generate a basic cache-first service worker for offline support
- [ ] **Output directory**: Collect everything into `dist/web/`
- [ ] **Tests**: Verify manifest generation, service worker content

## Phase 6: Additional Linux Formats
**Status**: Planned
**Goal**: Formats beyond what cargo-packager provides.

### Phase 6.1: .rpm
- [ ] **cargo-generate-rpm integration**: Use as a library or invoke as CLI to produce `.rpm` from the compiled binary and assets
- [ ] **Config mapping**: Map version, dependencies, file permissions from Ship.toml
- [ ] **Tests**: Verify rpm spec/config construction

### Phase 6.2: Flatpak
- [ ] **Manifest generation**: Generate `flatpak.yml` via minijinja template with runtime, SDK, permissions, build commands
- [ ] **Default permissions**: Sensible defaults for GPU apps: `--share=ipc`, `--socket=wayland`, `--socket=fallback-x11`, `--device=dri`
- [ ] **flatpak-builder invocation**: Build the Flatpak from the generated manifest
- [ ] **Tests**: Verify manifest content

## Phase 7: CI Template Generation
**Status**: Planned
**Goal**: Generate platform-matrix CI workflows.

- [ ] **`cargo ship ci github`**: Generate `.github/workflows/release.yml` via minijinja — matrix of macOS/Windows/Linux runners, cargo install cargo-ship, cargo ship build, artifact upload to GitHub Releases
- [ ] **`cargo ship ci gitlab`**: Generate `.gitlab-ci.yml` equivalent
- [ ] **Secret documentation**: Generated workflows include comments listing which repository secrets to configure
- [ ] **Tests**: Verify generated YAML structure

## Phase 8: Library API & Builder Integration
**Status**: Planned
**Goal**: Build tools (like lumina-builder) can invoke packaging programmatically.

- [ ] **Public API**: `ShipPipeline::new(config: ShipConfig) -> ShipPipeline`
- [ ] **Build method**: `pipeline.build(target: Target) -> Result<Vec<PackageOutput>>`
- [ ] **Progress callbacks**: `pipeline.on_progress(|step, status| { ... })` for UI progress display
- [ ] **Dry run**: `pipeline.dry_run(target) -> Vec<PipelineStep>` — returns what would execute without running anything
- [ ] **Programmatic config**: `ShipConfig` can be constructed in code without reading any files
- [ ] **Tests**: Full pipeline dry-run verification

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

## Priority Order

Implementation order driven by practical value:

1. **Phase 1** (Config + CLI) — foundation, including hook config types
2. **Phase 1.5** (Pipeline Hooks) — hook executor infra, wired in as stages are built
3. **Phase 2** (Compilation + universal binaries) — first useful thing + first post-compile hook point
4. **Phase 3** (Icon generation) — needed for bundles to look right
5. **Phase 4.1** (macOS bundle via cargo-packager) — the first "it just works" moment + pre/post-bundle hooks
6. **Phase 4.3** (Linux packages via cargo-packager) — second dev platform
7. **Phase 4.2** (Windows installer via cargo-packager) — third platform
8. **Phase 4.4** (Signing + notarization) — needed for real distribution + post-sign hooks
9. **Phase 5** (WASM/PWA) — web distribution
10. **Phase 7** (CI templates) — high leverage, moderate effort
11. **Phase 6** (rpm, Flatpak) — Linux format breadth
12. **Phase 8** (Library API) — after CLI pipeline is proven
13. **Phase 9** (GUI) — after library API is stable, dog-food for Lumina stack

---

*This plan is a living document. Phases may be reordered based on user demand.*

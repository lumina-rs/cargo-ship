# lumina-package Implementation Plan

This document is the central source of truth for feature planning and implementation status.

## Design Decision: cargo-packager as Engine

The platform-specific bundling logic (creating .app structures, generating NSIS scripts, building .deb archives, DMG creation) is handled by [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) used as a library dependency. This avoids reimplementing thousands of lines of battle-tested, platform-specific code.

lumina-package adds value in three areas:
1. **Pipeline orchestration** — compile → icons → bundle → sign → notarize → package as one command
2. **Gap features** — universal binaries, icon generation, WASM/PWA, CI templates
3. **Config UX** — Lumina.toml as a single unified config that maps down to cargo-packager's Config

## Phase 1: Foundation & Config
**Status**: Planned
**Goal**: Parse configuration and establish the CLI skeleton.

- [ ] **CLI skeleton**: `clap` derive-based with subcommands: `init`, `build`, `compile`, `bundle`, `sign`, `notarize`, `package`, `ci`
- [ ] **Lumina.toml types**: `LuminaConfig` with sections: `PackageConfig`, `IconConfig`, `MacosConfig`, `WindowsConfig`, `LinuxConfig`, `WebConfig`, `AssetConfig`
- [ ] **Config parsing**: Read `Lumina.toml` (primary) or `[package.metadata.lumina]` from `Cargo.toml` (alternative)
- [ ] **Config mapping**: `LuminaConfig → cargo_packager::Config` conversion — maps Lumina.toml fields to cargo-packager's Config struct, MacOsConfig, WindowsConfig, etc.
- [ ] **Credential resolution**: Environment variables (`LUMINA_MACOS_SIGNING_IDENTITY`, `LUMINA_APPLE_ID`, etc.) override config file values for CI
- [ ] **`init` command**: Read `Cargo.toml`, generate `Lumina.toml` with inferred defaults (name, version, authors, identifier from package name)
- [ ] **Platform detection**: Detect host OS and available tools (`lipo`, `codesign`, `notarytool`, `signtool`, `trunk`, `wasm-opt`)
- [ ] **Error types**: `thiserror` enum: `ConfigError`, `CompileError`, `IconError`, `BundleError`, `SignError`, `WebError`
- [ ] **Tests**: Config parsing, TOML round-trip, config-to-cargo-packager mapping, credential override precedence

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
**Goal**: Wire Lumina.toml config into cargo-packager to produce platform bundles.

This phase is primarily **integration code** — constructing `cargo_packager::Config` from our config and calling `cargo_packager::package()`.

### Phase 4.1: macOS Bundle + DMG
- [ ] **Config mapping**: Map `LuminaConfig.macos` to `cargo_packager::MacOsConfig` (minimum_system_version, signing_identity, notarization_credentials, entitlements, category)
- [ ] **Package formats**: Request `PackageFormat::App` and `PackageFormat::Dmg`
- [ ] **Binary path**: Point cargo-packager at the universal binary (or single-arch) from Phase 2
- [ ] **Asset mapping**: Map `[assets].files` to cargo-packager's `resources` field, placed in `Contents/Resources/`
- [ ] **Icon wiring**: Pass generated `.icns` path from Phase 3 into config
- [ ] **Entitlements**: Generate default hardened-runtime entitlements if not user-provided
- [ ] **Tests**: Verify Config construction, dry-run on macOS CI

### Phase 4.2: Windows Installer
- [ ] **Config mapping**: Map `LuminaConfig.windows` to `cargo_packager::WindowsConfig` + `NsisConfig` or `WixConfig`
- [ ] **Package formats**: `PackageFormat::Nsis` (default) or `PackageFormat::Wix`
- [ ] **Signing config**: Map certificate path/thumbprint, timestamp URL, digest algorithm
- [ ] **Icon wiring**: Pass generated `.ico` path
- [ ] **Tests**: Verify Config construction

### Phase 4.3: Linux Packages
- [ ] **Config mapping**: Map `LuminaConfig.linux` to `cargo_packager::DebianConfig` and `AppImageConfig`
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
**Goal**: Produce optimized, deployable WASM bundles. This is entirely lumina-package — cargo-packager doesn't cover web targets.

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
- [ ] **Config mapping**: Map version, dependencies, file permissions from Lumina.toml
- [ ] **Tests**: Verify rpm spec/config construction

### Phase 6.2: Flatpak
- [ ] **Manifest generation**: Generate `flatpak.yml` via minijinja template with runtime, SDK, permissions, build commands
- [ ] **Default permissions**: Sensible defaults for GPU apps: `--share=ipc`, `--socket=wayland`, `--socket=fallback-x11`, `--device=dri`
- [ ] **flatpak-builder invocation**: Build the Flatpak from the generated manifest
- [ ] **Tests**: Verify manifest content

## Phase 7: CI Template Generation
**Status**: Planned
**Goal**: Generate platform-matrix CI workflows.

- [ ] **`lumina-package ci github`**: Generate `.github/workflows/release.yml` via minijinja — matrix of macOS/Windows/Linux runners, cargo install lumina-package, lumina-package build, artifact upload to GitHub Releases
- [ ] **`lumina-package ci gitlab`**: Generate `.gitlab-ci.yml` equivalent
- [ ] **Secret documentation**: Generated workflows include comments listing which repository secrets to configure
- [ ] **Tests**: Verify generated YAML structure

## Phase 8: Library API & Builder Integration
**Status**: Planned
**Goal**: lumina-builder can invoke packaging programmatically.

- [ ] **Public API**: `PackagePipeline::new(config: LuminaConfig) -> PackagePipeline`
- [ ] **Build method**: `pipeline.build(target: Target) -> Result<Vec<PackageOutput>>`
- [ ] **Progress callbacks**: `pipeline.on_progress(|step, status| { ... })` for UI progress display
- [ ] **Dry run**: `pipeline.dry_run(target) -> Vec<PipelineStep>` — returns what would execute without running anything
- [ ] **Programmatic config**: `LuminaConfig` can be constructed in code without reading any files
- [ ] **Tests**: Full pipeline dry-run verification

## Priority Order

Implementation order driven by practical value:

1. **Phase 1** (Config + CLI) — foundation
2. **Phase 2** (Compilation + universal binaries) — first useful thing
3. **Phase 3** (Icon generation) — needed for bundles to look right
4. **Phase 4.1** (macOS bundle via cargo-packager) — the first "it just works" moment
5. **Phase 4.3** (Linux packages via cargo-packager) — second dev platform
6. **Phase 4.2** (Windows installer via cargo-packager) — third platform
7. **Phase 4.4** (Signing + notarization) — needed for real distribution
8. **Phase 5** (WASM/PWA) — web distribution
9. **Phase 7** (CI templates) — high leverage, moderate effort
10. **Phase 6** (rpm, Flatpak) — Linux format breadth
11. **Phase 8** (Builder integration) — after lumina-builder exists

---

*This plan is a living document. Phases may be reordered based on user demand.*

# lumina-package Implementation Plan

This document is the central source of truth for feature planning and implementation status.

## Phase 1: Foundation & Config
**Status**: Planned
**Goal**: Parse configuration and establish the CLI skeleton.

- [ ] **CLI skeleton**: `clap` derive-based with subcommands: `init`, `build`, `compile`, `bundle`, `sign`, `notarize`, `package`
- [ ] **Config parsing**: Read `Lumina.toml` (standalone) or `[package.metadata.lumina]` (inline in `Cargo.toml`)
- [ ] **Config types**: `PackageConfig`, `MacosConfig`, `WindowsConfig`, `LinuxConfig`, `WebConfig`, `AssetConfig`, `IconConfig`
- [ ] **Config merging**: CLI flags override `Lumina.toml` overrides `Cargo.toml` metadata. Environment variables override all for CI credentials.
- [ ] **`init` command**: Generate `Lumina.toml` with defaults inferred from `Cargo.toml` (name, version, authors, description, license)
- [ ] **Platform detection**: Detect current OS and available tools (`codesign`, `lipo`, `signtool`, `dpkg-deb`, `rpmbuild`, `trunk`, `wasm-opt`)
- [ ] **Error types**: `thiserror` enum covering config errors, missing tools, build failures, signing failures
- [ ] **Tests**: Config parsing, merging precedence, init generation

## Phase 2: Compilation
**Status**: Planned
**Goal**: Invoke `cargo build` with correct target triples and profiles.

- [ ] **Single-target compile**: Run `cargo build --release --target <triple>` with configurable profile
- [ ] **macOS dual compile**: Build for both `aarch64-apple-darwin` and `x86_64-apple-darwin`
- [ ] **Universal binary**: Run `lipo -create` to merge both macOS architectures
- [ ] **Cross-compilation awareness**: Detect when targeting a platform other than the host; warn if cross-compile toolchain is missing
- [ ] **Cargo workspace support**: Handle both single-crate and workspace projects; `--package` flag for workspaces
- [ ] **Build output location**: Find the compiled binary in `target/<triple>/release/`
- [ ] **WASM compile**: Invoke `trunk build --release` or `cargo build --release --target wasm32-unknown-unknown` + `wasm-bindgen`
- [ ] **Tests**: Verify command construction (not actual compilation — mock process execution)

## Phase 3: Icon Generation
**Status**: Planned
**Goal**: One source PNG → all platform icon formats.

- [ ] **PNG resizing**: Resize source PNG to required sizes using the `image` crate (lanczos3 downscaling)
- [ ] **macOS .icns**: Generate iconset directory with all required sizes (16, 32, 64, 128, 256, 512, 1024 + @2x), then invoke `iconutil --convert icns` (macOS only) or use a pure-Rust icns writer
- [ ] **Windows .ico**: Generate multi-resolution .ico file (16, 32, 48, 256px) using `ico` crate or manual ICO format writing
- [ ] **Linux hicolor**: Generate PNGs at 16, 32, 48, 64, 128, 256, 512px for installation into hicolor icon theme
- [ ] **Web icons**: Generate 192px and 512px PNGs for PWA manifest, 32px favicon.ico
- [ ] **Passthrough**: If a pre-built `.icns`, `.ico`, or icon set is provided, use it directly instead of generating
- [ ] **Cache**: Hash the source PNG; only regenerate if the hash changes
- [ ] **Tests**: Verify output sizes, format correctness

## Phase 4: macOS Bundling, Signing & Distribution
**Status**: Planned
**Goal**: Produce signed, notarized `.app` bundles and `.dmg` disk images.

### Phase 4.1: .app Bundle
- [ ] **Directory structure**: Create `MyApp.app/Contents/{MacOS,Resources,_CodeSignature}` hierarchy
- [ ] **Info.plist generation**: Minijinja template with all required keys (`CFBundleIdentifier`, `CFBundleName`, `CFBundleVersion`, `CFBundleExecutable`, `LSMinimumSystemVersion`, `NSHighResolutionCapable`, etc.)
- [ ] **Entitlements.plist**: Generate default entitlements for hardened runtime; allow user-provided entitlements file
- [ ] **Binary placement**: Copy universal or single-arch binary into `MacOS/`
- [ ] **Icon placement**: Copy `.icns` into `Resources/`
- [ ] **Asset placement**: Copy configured assets into `Resources/`
- [ ] **Tests**: Verify bundle structure, Info.plist content

### Phase 4.2: Code Signing
- [ ] **codesign invocation**: Sign with `--force --options runtime --sign <identity> --entitlements <plist>`
- [ ] **Ad-hoc signing**: Support `signing_identity = "-"` for local testing without a Developer ID
- [ ] **Nested signing**: Sign frameworks/dylibs inside the bundle before signing the outer `.app`
- [ ] **Credential resolution**: `LUMINA_MACOS_SIGNING_IDENTITY` env var → `Lumina.toml` field → skip if neither
- [ ] **Verification**: Run `codesign --verify --deep --strict` after signing
- [ ] **Tests**: Verify command construction; integration test with ad-hoc signing on macOS CI

### Phase 4.3: Notarization
- [ ] **ZIP creation**: `ditto -c -k --keepParent` the signed `.app`
- [ ] **notarytool submit**: `xcrun notarytool submit --apple-id <id> --team-id <team> --password <pw> --wait`
- [ ] **Credential resolution**: From env vars (`LUMINA_APPLE_ID`, `LUMINA_APPLE_TEAM_ID`, `LUMINA_APPLE_PASSWORD`) or config
- [ ] **Stapling**: `xcrun stapler staple MyApp.app`
- [ ] **Error handling**: Parse notarytool JSON output; surface specific rejection reasons
- [ ] **Skip if unconfigured**: Notarization requires credentials; gracefully skip with a message if not provided

### Phase 4.4: DMG Creation
- [ ] **hdiutil**: `hdiutil create -volname <name> -srcfolder <app> -ov -format UDZO <output>.dmg`
- [ ] **DMG signing**: Sign the `.dmg` itself with `codesign`
- [ ] **Output naming**: `dist/MyApp-<version>-universal.dmg` (or `-arm64`/`-x64` for single-arch)

## Phase 5: Windows Bundling, Signing & Distribution
**Status**: Planned
**Goal**: Produce signed installers for Windows.

### Phase 5.1: NSIS Installer
- [ ] **NSIS script generation**: Minijinja template for NSIS `.nsi` script with: install directory, start menu shortcuts, uninstaller, file associations
- [ ] **makensis invocation**: Compile `.nsi` into `.exe` installer
- [ ] **Silent install support**: `/S` flag for enterprise deployment
- [ ] **Asset inclusion**: Bundle configured assets alongside the binary

### Phase 5.2: WiX MSI (Alternative)
- [ ] **WXS generation**: Minijinja template for WiX source file
- [ ] **WiX compilation**: `candle.exe` → `light.exe` pipeline
- [ ] **Feature tree**: Optional components (desktop shortcut, start menu entry)

### Phase 5.3: Code Signing
- [ ] **signtool invocation**: `signtool sign /fd SHA256 /tr <timestamp_url> /td SHA256 /f <cert> /p <password>`
- [ ] **Credential resolution**: `LUMINA_WINDOWS_CERTIFICATE` (base64-encoded .pfx) + `LUMINA_WINDOWS_CERT_PASSWORD` env vars
- [ ] **Certificate from file**: Also support `signing_certificate = "path/to/cert.pfx"` in config
- [ ] **Timestamp**: Always timestamp signatures (RFC 3161); default to `http://timestamp.digicert.com` if not configured
- [ ] **Sign both**: Sign the binary AND the installer

## Phase 6: Linux Packaging
**Status**: Planned
**Goal**: Produce .deb, .rpm, AppImage, and Flatpak packages.

### Phase 6.1: Common Linux Assets
- [ ] **.desktop file generation**: Minijinja template with `Name`, `Exec`, `Icon`, `Categories`, `Comment`
- [ ] **Icon installation**: Place generated PNGs at correct hicolor paths
- [ ] **Binary installation**: `/usr/bin/<name>`
- [ ] **Asset installation**: `/usr/share/<name>/`
- [ ] **Man page**: Optional, if a man page source is configured

### Phase 6.2: .deb Package
- [ ] **Control file generation**: Package name, version, architecture, maintainer, depends, description
- [ ] **Data tree**: Assemble FHS-compliant directory tree under `data/`
- [ ] **dpkg-deb invocation**: `dpkg-deb --build` to produce the `.deb`
- [ ] **Alternative**: Pure-Rust .deb creation (ar archive + tar.xz) for cross-platform building without `dpkg-deb`

### Phase 6.3: .rpm Package
- [ ] **Spec file generation**: Or use cargo-generate-rpm's library API if available
- [ ] **rpmbuild invocation**: Build the `.rpm` from the spec
- [ ] **Alternative**: Pure-Rust .rpm creation for cross-platform building

### Phase 6.4: AppImage
- [ ] **AppDir structure**: Create `MyApp.AppDir/` with `AppRun`, `.desktop`, icon, `usr/bin/`, `usr/lib/`
- [ ] **Shared library bundling**: Detect and copy required `.so` files (optional — AppImages can be static)
- [ ] **appimagetool invocation**: Pack AppDir into single `.AppImage` executable
- [ ] **Alternative**: Use `linuxdeploy` for automatic dependency resolution

### Phase 6.5: Flatpak
- [ ] **Manifest generation**: YAML manifest with runtime, SDK, permissions, build steps
- [ ] **flatpak-builder invocation**: Build the Flatpak from the manifest
- [ ] **Sandbox permissions**: Sensible defaults for a GPU-accelerated app (`--share=ipc`, `--socket=wayland`, `--socket=fallback-x11`, `--device=dri`)

## Phase 7: Web (WASM) Distribution
**Status**: Planned
**Goal**: Produce optimized, deployable WASM bundles.

- [ ] **Trunk integration**: Invoke `trunk build --release` with correct flags
- [ ] **Manual pipeline**: For projects not using Trunk: `cargo build --target wasm32-unknown-unknown` → `wasm-bindgen` → `wasm-opt -Oz`
- [ ] **Size optimization**: Set optimal Cargo profile (`opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`)
- [ ] **PWA generation**: Generate `manifest.json` with app name, icons, display mode, theme color
- [ ] **Service worker**: Generate a basic caching service worker for offline support
- [ ] **index.html template**: Minijinja template with loading screen, WASM initialization, manifest link
- [ ] **Asset hashing**: Content-hash filenames for cache busting
- [ ] **Gzip pre-compression**: Pre-compress `.wasm` and `.js` files for servers that support `Content-Encoding: gzip`

## Phase 8: CI & Automation
**Status**: Planned
**Goal**: First-class CI support with template generation.

- [ ] **`lumina-package ci github`**: Generate a GitHub Actions workflow file (`.github/workflows/release.yml`) that builds for all platforms
- [ ] **`lumina-package ci gitlab`**: Generate `.gitlab-ci.yml` equivalent
- [ ] **Matrix builds**: Template handles macOS (runs-on: macos-latest), Windows (runs-on: windows-latest), Linux (runs-on: ubuntu-latest)
- [ ] **Release upload**: Generated workflow uploads artifacts to GitHub Releases on tag push
- [ ] **Secret documentation**: Generated workflow includes comments documenting which secrets to set

## Phase 9: Builder Integration
**Status**: Planned
**Goal**: lumina-builder can invoke packaging directly.

- [ ] **Library API**: Expose `PackagePipeline::new(config).build(target)` for programmatic use
- [ ] **Progress callbacks**: `on_step(step_name, status)` for builder UI progress display
- [ ] **Dry run**: `PackagePipeline::new(config).dry_run(target)` returns the list of commands that would be executed
- [ ] **Config from builder**: lumina-builder generates `PackageConfig` from its project model; no file I/O needed

## Priority Order

The phases are numbered for reference but the implementation order is driven by practical value:

1. **Phase 1** (Config) — everything else depends on this
2. **Phase 2** (Compilation) — the first useful thing the tool can do
3. **Phase 4.1** (macOS .app bundle) — most Lumina development happens on macOS; this is the first "wow, it just works" moment
4. **Phase 3** (Icons) — needed for bundles to look right
5. **Phase 6.1–6.2** (Linux .desktop + .deb) — second most common development platform
6. **Phase 4.2–4.4** (macOS signing + DMG) — needed for real distribution
7. **Phase 5** (Windows) — third platform, but critical for reach
8. **Phase 6.3–6.5** (rpm, AppImage, Flatpak) — Linux format breadth
9. **Phase 7** (WASM) — web distribution
10. **Phase 8** (CI templates) — nice-to-have, high leverage
11. **Phase 9** (Builder integration) — after lumina-builder exists

---

*This plan is a living document. Phases may be reordered based on user demand.*

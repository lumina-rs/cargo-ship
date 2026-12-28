![cargo-ship — from cargo build to installed application](https://raw.githubusercontent.com/lumina-rs/cargo-ship/main/.github/splash.png)

**Every platform. One command.**

[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg)](LICENSE-MIT)
[![Rust Version](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](https://www.rust-lang.org/)

---

The hardest part of shipping a desktop application isn't writing the code — it's getting a properly packaged artifact into the user's hands. Every platform has its own bundle format, icon set, metadata, and signing flow. The [Rust GUI ecosystem has identified this as a systemic gap](https://epage.github.io/blog/2023/08/are-we-gui-build-yet/) — `cargo build` gives you a binary, but a binary is not an application.

`cargo ship` orchestrates the pipeline from `cargo build` to a distributable desktop package, both as a CLI (`cargo ship`) and as a Rust library (`cargo_ship`).

## What It Does

```
cargo ship build
    ↓
┌───────────────────────────────────────────────────────────┐
│  macOS:    MyApp.app, MyApp.dmg (universal via lipo)      │
│  Linux:    myapp.deb, myapp.rpm, MyApp.AppImage, pacman   │
│  Windows:  MyApp.exe (portable), NSIS / WiX MSI           │
│  Web:      target/ship/web/ (Trunk / wasm-bindgen + PWA)  │
└───────────────────────────────────────────────────────────┘
```

One configuration file (`Ship.toml`). One command. Platform-appropriate output.

## Built on cargo-packager

The bundling engine is [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) — extracted from Tauri's bundler, with support for macOS (`.app`, `.dmg`), Windows (NSIS, WiX MSI), and Linux (`.deb`, AppImage, pacman). We use it as a library, not a fork.

`cargo-ship` adds what `cargo-packager` doesn't cover:

| Feature | cargo-packager | cargo-ship |
|---------|---------------|------------|
| `.app`, `.dmg`, NSIS, MSI, `.deb`, AppImage, pacman | Yes | Yes (via cargo-packager) |
| Full pipeline (compile → icons → bundle → sign → package) | No (bundle only) | Yes |
| macOS universal binaries (`lipo`) | No | Yes |
| Icon generation from a single PNG (cached by SHA-256) | No | Yes (optional) |
| Pipeline hooks (`post-compile`, `pre-bundle`, `post-bundle`, `post-sign`, `post-package`) | No | Yes |
| Host capability preflight (`cargo ship doctor`) | No | Yes |
| Streaming subprocess output & cooperative cancellation | No | Yes |
| `Ship.toml` or `Cargo.toml` `[package.metadata.ship]` (strict kebab-case keys) | No | Yes |
| Programmatic library API for build tools | Bundler only | Yes |
| WASM / PWA target | No | Yes (Trunk or wasm-bindgen + PWA) |
| Portable Windows `.exe` (icon, manifest, version info) | No | Yes (`editpe` + `signtool`) |
| Linux `.rpm` (Fedora / RHEL / openSUSE) | No | Yes (pure Rust via `rpm`) |
| Flatpak | No | Planned |
| CI workflow template generation (`cargo ship ci github \| gitlab`) + Homebrew Cask | No | Yes |

If `cargo-packager` alone covers your needs, use it directly — it's excellent. `cargo-ship` wraps it to provide the full pipeline from source to distributable artifact.

## Platform Status

- **Linux (`.deb`, `.rpm`, AppImage, pacman):** verified end-to-end (pure-Rust `.deb` and `.rpm` packaging with zero external `dpkg`/`rpmbuild` tools, hicolor icons, `.desktop` entry with `StartupNotify=true`, `%license` notice files, `%config(noreplace)` config files, and AppImage with automatic `AppRun` `0755` permission fixup).
- **macOS (`.app`, `.dmg`, universal binary):** `.app` bundling (including spaced display names via `binary-name`, custom `Info.plist` fragments, `LSUIElement` background apps, and optional icons) verified end-to-end; `.dmg`, `lipo`, codesigning with automatic default hardened-runtime entitlements, Apple ID and App Store Connect API Key notarization, and GitHub Actions ephemeral keychain import + Homebrew Cask publishing are wired through `cargo-packager` and `cargo ship ci github`.
- **Windows (portable `.exe`, NSIS, WiX MSI):** portable `.exe` verified end-to-end on Windows (stages `<Product>.exe` under `target/ship/`, embeds multi-res `.ico`, PerMonitorV2 DPI-aware + UTF-8 manifest, and `VS_VERSION_INFO` in pure Rust via `editpe`, and supports `signtool.exe` / `.pfx` / custom `sign-command`). Host architecture (`x86_64` / `aarch64`) is auto-detected and overridable with `--target`. NSIS (`[windows.nsis]`) and WiX (`[windows.wix]`) config mapping and automatic `.ico` installer icon wiring are wired through `cargo-packager`.
- **Web (WASM / PWA):** implemented (`src/web/`) — auto-detects Trunk (`data-trunk` in `index.html`) or runs `cargo build --target wasm32-unknown-unknown` + `wasm-bindgen` + optional `wasm-opt -Oz`, copies web icons, writes `manifest.json`, and optionally emits a cache-first `sw.js`.

## Quick Start

```bash
cargo install cargo-ship-cli
# Optional MCP server binary (`cargo-ship-mcp`):
# cargo install cargo-ship-cli --features mcp
```

Check which targets your current machine can build:

```bash
cargo ship doctor
```

Initialize configuration in an existing Rust project:

```bash
cd my-app
cargo ship init
```

This creates a `Ship.toml` with defaults drawn from your `Cargo.toml`. A full example:

```toml
[package]
name = "My App"
# Compiled Cargo binary name when it differs from the display name
# (optional — inferred automatically from Cargo.toml when omitted)
binary-name = "my-app"
identifier = "com.example.my-app"
# Optional — inherited automatically from Cargo.toml when omitted
version = "0.1.0"
description = "A desktop application"
authors = ["Your Name"]
license = "MIT"
homepage = "https://example.com"
# Formats to produce. One list can span platforms — each build takes the
# formats its own platform can make.
formats = ["app", "dmg", "deb", "appimage"]
universal-binary = true

[build]
# Optional Cargo build knobs (omit [build] for `cargo build --release --bin <binary-name>`)
# package = "my-app-crate"            # Workspace member (`-p <package>`)
# example = "demo"                    # Build an `[[example]]` target (mutually exclusive with binary-name)
# profile = "dist"                    # Custom Cargo profile (`--profile <name>`, default: "release")
# features = ["metal", "audio"]       # Extra Cargo features (`--features ...`)
# no-default-features = false         # Disable crate default features
# all-features = false                # Enable all crate features

[icons]
# Optional: omit `source` to bundle without an icon (emits a warning).
# Provide one high-res PNG (1024x1024 recommended) to generate all sizes:
source = "assets/icon-1024.png"
# Optional: provide platform-specific icons to skip generation
# icns = "assets/icon.icns"
# ico = "assets/icon.ico"

[macos]
# Overrides package.formats for macOS builds
formats = ["app", "dmg"]
minimum-system-version = "12.0"
category = "public.app-category.developer-tools"
# Custom Info.plist fragment merged into the bundle's Info.plist (e.g. usage descriptions)
# info-plist = "assets/Info.extra.plist"
# Set LSUIElement = true for menu-bar / background apps
# background-app = false
# Custom entitlements plist (auto-generated with hardened-runtime defaults when signing without one)
# entitlements = "assets/entitlements.plist"
# Code signing & notarization (prefer SHIP_* env vars in CI; set identity to "-" for ad-hoc)
# signing-identity = "Developer ID Application: Name (TEAMID)"
# Apple ID notarization:
# apple-id = "you@example.com"
# team-id = "TEAMID"
# Or App Store Connect API Key notarization (recommended for CI):
# api-key-path = "keys/AuthKey_ABC123.p8"
# api-key-id = "ABC123"
# api-issuer = "00000000-0000-0000-0000-000000000000"

[macos.dmg]
# background = "assets/dmg-bg.png"
window-size = { width = 660, height = 400 }
app-position = { x = 180, y = 170 }
application-folder-position = { x = 480, y = 170 }

[windows]
# Overrides package.formats for Windows builds ("exe" = portable, "nsis", "wix")
formats = ["exe", "nsis"]
# certificate-path = "cert.pfx"       # prefer SHIP_WINDOWS_CERTIFICATE_PATH + SHIP_WINDOWS_CERTIFICATE_PASSWORD
# certificate-thumbprint = "..."      # prefer SHIP_WINDOWS_CERTIFICATE_THUMBPRINT
# timestamp-url = "http://timestamp.digicert.com"
# tsp = true                          # RFC 3161 timestamping (/tr + /td)
# digest-algorithm = "sha256"
# allow-downgrades = true
# sign-command = "osslsigncode sign %1"

# [windows.exe]
# embed-icon = true
# embed-manifest = true
# embed-version-info = true
# manifest = "assets/app.manifest"

# [windows.nsis]
# compression = "lzma"                # zlib, bzip2, lzma, off
# install-mode = "current-user"       # current-user, per-machine, both
# languages = ["English"]
# display-language-selector = false

# [windows.wix]
# languages = ["en-US"]
# fips-compliant = false

[linux]
# Overrides package.formats for Linux builds
formats = ["deb", "rpm", "appimage", "pacman"]
# Runtime dependencies, shared by the deb, pacman, and rpm formats
dependencies = ["libc6", "libgcc-s1"]
# Desktop entry category: a freedesktop name ("Development", "Graphics",
# "Utility", ...) or any category [macos] accepts
category = "Utility"
# Set false for CLI tools that should not appear in an application menu
# desktop-entry = true

# [linux.deb]
# section = "devel"
# priority = "optional"
# depends = ["libc6"]            # overrides [linux].dependencies for deb
# desktop-template = "assets/app.desktop"
# package-name = "my-app"

# [linux.rpm]
# package-name = "my-app"
# release = "1"                  # e.g. "1.fc41", "2.el9"
# epoch = 0
# summary = "A desktop application"
# vendor = "Your Org"
# group = "Applications/System"
# compression = "gzip"           # gzip (default) or none
# requires = ["glibc >= 2.34"]   # overrides [linux].dependencies for rpm
# provides = ["my-app-cli"]
# conflicts = ["my-app-legacy"]
# obsoletes = ["old-my-app"]
# recommends = ["xdg-utils"]
# suggests = ["bash-completion"]
# desktop-template = "assets/app.desktop"
# post-install-script = "update-desktop-database /usr/share/applications >/dev/null 2>&1 || :"
#
# [linux.rpm.files]
# "docs/guide.txt" = "/usr/share/doc/my-app/guide.txt"
#
# [linux.rpm.config-files]
# "etc/my-app.toml" = "/etc/my-app/config.toml"

# [linux.appimage]
# libs = ["libGL.so.1"]
# bins = ["/usr/bin/xdg-open"]
# excluded-libs = ["libnss3*"]

# [linux.pacman]
# depends = ["glibc"]            # overrides [linux].dependencies for pacman
# provides = ["my-app"]
# conflicts = ["my-app-git"]

[web]
# use-trunk = true               # auto-detected from index.html if omitted
optimize = true
# display-mode = "standalone"
# theme-color = "#1a1a1a"
# service-worker = true

[hooks]
# User-defined scripts at each pipeline stage
# post-compile = ["scripts/embed-version.sh"]
# pre-bundle = ["scripts/strip-binary.sh"]
# post-bundle = ["scripts/validate-app.sh"]
# post-sign = ["scripts/upload-dsym.sh"]
# post-package = ["scripts/notify-slack.sh"]

[assets]
# Additional files to include in the bundle
# files = ["assets/themes/*.theme.toml", "assets/fonts/"]
# Auto-bundle root LICENSE*, NOTICE*, and THIRD_PARTY_NOTICES* files (default: true)
# include-legal-notices = true

[[file-associations]]
extensions = ["myapp"]
mime-type = "application/x-my-app"
name = "My App Document"
description = "My App project file"
role = "editor"

[[deep-link-protocols]]
schemes = ["my-app"]
name = "My App URL"
role = "viewer"

[distribute.homebrew]
tap = "your-org/homebrew-tap"
# Optional overrides (defaults derived from package.binary-name / package.name)
token = "my-app"
cask-name = "My App"
commit-message = "Update {token} to {version}"
```

All keys are kebab-case and unknown keys are rejected (`deny_unknown_fields`), so typos fail loudly instead of being silently ignored.

Alternatively, keep everything in `Cargo.toml` under `[package.metadata.ship]` (or `[workspace.metadata.ship]` in a virtual workspace). `Ship.toml` takes precedence if both exist; otherwise `cargo-ship` inherits `name`, `version`, `description`, `authors`, `license`, and `homepage` from `[package]` (including `{ workspace = true }` inheritance) and infers `binary-name` when the display `name` differs:

```toml
[package]
name = "my-app"
version = "0.1.0"
description = "A desktop application"

[package.metadata.ship]
name = "My App"
identifier = "com.example.my-app"
formats = ["app", "dmg", "deb"]
universal-binary = true

[package.metadata.ship.linux]
category = "Utility"
```

## CLI Commands

```bash
cargo ship init                                # Scaffold Ship.toml from Cargo.toml
cargo ship doctor                              # Check host readiness for all platforms
cargo ship doctor --platform macos             # Check one platform
cargo ship dry-run                             # Preview stages and hooks without running
cargo ship build                               # Run the full pipeline for the host OS
cargo ship build --platform linux              # Target an explicit platform
cargo ship build --format app --no-universal --no-sign   # Fast local unsigned .app build
cargo ship build --profile dist --target aarch64-pc-windows-msvc --output-dir ./dist --checksums
cargo ship build -d path/to/crate -c Ship.toml # Explicit project dir / config path
cargo ship ci github                           # Generate .github/workflows/release.yml
cargo ship ci github --homebrew-tap org/homebrew-tap  # Include Homebrew Cask publish job
cargo ship ci gitlab                           # Generate .gitlab-ci.yml
cargo ship ci github --stdout                  # Preview workflow YAML without writing
```

## The Pipeline

```
compile ──▶ [post-compile] ──▶ icons ──▶ [pre-bundle] ──▶ bundle ──▶ [post-bundle] ──▶ sign ──▶ [post-sign] ──▶ package ──▶ [post-package]
```

1. **Compile:** Runs `cargo build --release --target <triple>` (and merges `aarch64-apple-darwin` + `x86_64-apple-darwin` via `lipo` when `universal-binary = true` on macOS). Output streams live through `PipelineEvent::Output`.
2. **Icons:** Generates platform icons from `[icons].source` (cached by SHA-256 in `<target-dir>/ship-icons/`), uses pre-built `.icns`/`.ico` passthroughs if provided, or emits a warning and bundles without an icon when unset.
   - **macOS:** `.icns` via `iconutil` (16–1024px + `@2x` variants), falling back to PNGs if `iconutil` is absent.
   - **Windows:** multi-resolution `.ico` (16, 32, 48, 256px).
   - **Linux:** hicolor PNGs (16, 32, 48, 64, 128, 256, 512px).
3. **Bundle / Sign / Package:** Maps `ShipConfig` to `cargo_packager::Config` and writes artifacts under `<target-dir>/ship/`. Standard root legal/notice files (`LICENSE*`, `NOTICE*`, `THIRD_PARTY_NOTICES*`) in `project_dir` are auto-discovered and bundled into desktop packages (deduplicated against `[assets].files`), copied alongside portable Windows `.exe` outputs, and copied into Web/PWA output directories before service-worker precaching (opt out with `[assets] include-legal-notices = false`). On macOS, `.app` bundle creation (`Stage::Bundle`, via `cargo-packager`), inside-out `codesign` + `notarytool` / `stapler` signing & notarization (`Stage::Sign`), and `.dmg` packaging + `.dmg` signing/notarization (`Stage::Package`, via `create-dmg` when installed or `hdiutil`) run as distinct stages so `post-bundle` and `post-sign` hooks fire at the exact documented boundaries.

## Pipeline Hooks

Hooks run via `sh -c` (Unix) or `cmd /C` (Windows), stream stdout/stderr live, enforce `[hooks].timeout` (default 300s), and abort the pipeline on non-zero exit. Each hook receives progressive environment variables (`SHIP_PACKAGE_NAME`, `SHIP_BINARY_NAME`, `SHIP_VERSION`, `SHIP_PLATFORM`, `SHIP_PROFILE`, `SHIP_TARGET_TRIPLE`, `SHIP_BINARY_PATH`, `SHIP_BUNDLE_PATH`, `SHIP_PACKAGE_PATH`). Platform tables override the cross-platform hooks for that stage:

```toml
[hooks]
post-compile = ["scripts/strip-binary.sh"]

[hooks.macos]
post-bundle = ["scripts/macos-fixup.sh"]

[hooks.windows]
post-bundle = ["scripts\\windows-fixup.ps1"]
```

## Library API

GUI tools and build orchestrators can embed `cargo_ship` directly without writing a `Ship.toml` (disable default features to avoid pulling `clap` / `env_logger`):

```toml
[dependencies]
cargo-ship = { package = "cargo-ship-cli", version = "0.2", default-features = false }
```

```rust,no_run
use cargo_ship::config::{Platform, ShipConfig};
use cargo_ship::pipeline::{CancelToken, PipelineEvent, ShipPipeline, preflight};

let config: ShipConfig = toml::from_str(
    r#"
    [package]
    name = "Order History"
    binary-name = "order-history"
    version = "0.1.0"
    identifier = "com.example.order-history"
    "#,
)?;

let host = Platform::host();
let report = preflight(host, Some(&config));
if !report.buildable {
    eprintln!("Cannot build: {}", report.summary_reason().unwrap_or_default());
    return Ok(());
}

let cancel = CancelToken::new();
let outputs = ShipPipeline::new(config)
    .project_dir("/path/to/order-history")
    .cancel_token(cancel)
    .on_progress(|event: PipelineEvent| println!("{event}"))
    .run(host)?;

for artifact in outputs {
    println!("{} ({}, {} bytes)", artifact.path.display(), artifact.format, artifact.size_bytes);
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

## CI Release Workflows & Credentials

Generate a complete multi-platform release workflow tailored to your `Ship.toml` or `[package.metadata.ship]`:

```bash
cargo ship ci github   # writes .github/workflows/release.yml
cargo ship ci gitlab   # writes .gitlab-ci.yml
```

Signing and notarization credentials should be supplied via environment variables rather than committed to config (env vars override config values, and `validate_config` warns if signing fields are set in config):

**macOS:**
- `SHIP_MACOS_SIGNING_IDENTITY`
- Apple ID notarization: `SHIP_APPLE_ID`, `SHIP_APPLE_TEAM_ID`, `SHIP_APPLE_PASSWORD`
- App Store Connect API Key notarization (recommended for CI): `SHIP_APPLE_API_KEY_PATH`, `SHIP_APPLE_API_KEY_ID`, `SHIP_APPLE_API_ISSUER`
- GitHub Actions ephemeral keychain & API key secrets (generated automatically by `cargo ship ci github`): `MACOS_CERTIFICATE_BASE64`, `MACOS_CERTIFICATE_PASSWORD`, `APPLE_API_KEY_BASE64`
- Homebrew Cask publishing (when `[distribute.homebrew]` or `--homebrew-tap` is set): `HOMEBREW_TAP_TOKEN`

All `SHIP_MACOS_*` and `SHIP_APPLE_*` environment variables apply even when `[macos]` is omitted from `Ship.toml`. Partial notarization credentials fail fast with a clear error (pass `--no-sign` to skip signing and notarization on local builds).

**Windows:**
- `SHIP_WINDOWS_CERTIFICATE_PATH`
- `SHIP_WINDOWS_CERTIFICATE_PASSWORD`
- `SHIP_WINDOWS_CERTIFICATE_THUMBPRINT`
- `SHIP_WINDOWS_TIMESTAMP_URL`
- `SHIP_WINDOWS_SIGN_COMMAND`

```yaml
jobs:
  package-macos:
    runs-on: macos-latest
    steps:
      - uses: actions/checkout@v4
      - run: cargo install cargo-ship-cli
      - run: cargo ship build --platform macos
    env:
      SHIP_MACOS_SIGNING_IDENTITY: ${{ secrets.MACOS_SIGNING_IDENTITY }}
      SHIP_APPLE_ID: ${{ secrets.APPLE_ID }}
      SHIP_APPLE_TEAM_ID: ${{ secrets.APPLE_TEAM_ID }}
      SHIP_APPLE_PASSWORD: ${{ secrets.APPLE_APP_PASSWORD }}

  package-linux:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: cargo install cargo-ship-cli
      - run: cargo ship build --platform linux
```

## Works With Everything

`cargo-ship` works with any Rust binary crate — egui, iced, Slint, Lumina, or a plain CLI tool. The pipeline has no UI framework lock-in.

## Architecture

```
cargo-ship
    │
    ├── src/config/        Ship.toml & Cargo.toml metadata types, associations, hooks & validation
    ├── src/ci/            GitHub Actions & GitLab CI release workflow generators
    ├── src/error.rs       Typed pipeline and configuration errors
    ├── src/process.rs     Streaming subprocess runner + CancelToken
    ├── src/preflight.rs   Host OS / rustup target / tool capability checks
    ├── src/compile.rs     cargo build orchestration, macOS universal binary (lipo)
    ├── src/icons.rs       Optional PNG → .icns / .ico / hicolor generation + SHA-256 cache
    ├── src/bundler/       ShipConfig → cargo-packager::Config mapping + packaging
    ├── src/linux/         Pure-Rust Linux `.rpm` packaging (`rpm` crate)
    ├── src/macos/         macOS stage separation: inside-out codesign, notarytool/stapler, and .dmg packaging
    ├── src/windows/       Portable Windows .exe, PE resource embedding (editpe) & signtool
    ├── src/web/           WASM/PWA pipeline (Trunk or wasm-bindgen, wasm-opt, manifest.json, sw.js)
    ├── src/hooks.rs       Stage-transition hook executor
    ├── src/init.rs        Ship.toml scaffolding from Cargo.toml
    ├── src/pipeline/      ShipPipeline orchestrator, events, dry_run, outputs
    ├── src/main.rs        CLI (`cargo ship build | dry-run | init | doctor | ci`)
    ├── src/bin/cargo_ship_mcp.rs  Optional MCP server binary (`cargo-ship-mcp`, `--features mcp`)
    └── src/mcp/           MCP server implementation (`--features mcp`)
```

## Contributing

Bug reports and feature requests are welcome without a patch — open an [issue](https://github.com/lumina-rs/cargo-ship/issues). See [CONTRIBUTING.md](CONTRIBUTING.md) for what makes a packaging bug reproducible, the design constraints every change must keep, and the checks CI runs.

## AI built, human stewarded

cargo-ship is written with AI, and stewarded by a person. Direction, architecture,
review, and the decision to merge anything are human, and someone who can say
why the code is there answers for it when it turns out to be wrong.

That is said here rather than left to be inferred from the commit history.
Judge it the way you would judge any dependency you are thinking of taking on:
read the source, run the tests, point it at the thing you actually need to
build. Where it falls short, [open an issue](https://github.com/lumina-rs/cargo-ship/issues)
and it gets fixed.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or
  <http://opensource.org/licenses/MIT>)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.

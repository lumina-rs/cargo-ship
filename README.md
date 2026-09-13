# cargo-ship

![cargo-ship — from cargo build to installed application](https://raw.githubusercontent.com/lumina-rs/cargo-ship/main/.github/splash.png)

**Every platform. One command.**

[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg)](LICENSE)

---

The hardest part of shipping a desktop application isn't writing the code — it's getting a signed, notarized, properly-packaged artifact into the user's hands. Every platform has its own bundle format, signing ceremony, and distribution channel. The [Rust GUI ecosystem has identified this as a systemic gap](https://epage.github.io/blog/2023/08/are-we-gui-build-yet/) — `cargo build` gives you a binary, but a binary is not an application.

`cargo ship` closes that gap.

## What It Does

```
cargo ship build
    ↓
┌─────────────────────────────────────────────────────┐
│  macOS:    MyApp.dmg (universal, signed, notarized) │
│  Windows:  MyApp-setup.exe (NSIS, signed)           │
│  Linux:    myapp.deb, MyApp.AppImage                │
│  Web:      dist/ (WASM, optimized, PWA-ready)       │
└─────────────────────────────────────────────────────┘
```

One configuration file. One command. Platform-appropriate output.

## Built on cargo-packager

The bundling engine is [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) — extracted from Tauri's bundler, battle-tested across 83 releases, with support for macOS (.app, .dmg), Windows (NSIS, MSI), and Linux (.deb, AppImage). We use it as a library, not a fork.

`cargo-ship` adds what cargo-packager doesn't cover:

| Feature | cargo-packager | cargo-ship |
|---------|---------------|------------|
| .app, .dmg, NSIS, MSI, .deb, AppImage | Yes | Yes (via cargo-packager) |
| macOS universal binaries (`lipo`) | No | Yes |
| Icon generation from single PNG | No | Yes |
| Full pipeline (compile → bundle → sign → distribute) | No (bundle only) | Yes |
| Pipeline hooks (post-compile, pre-bundle, etc.) | No | Yes |
| WASM / PWA targets | No | Yes |
| .rpm, Flatpak | No | Planned |
| CI workflow generation | No | Yes |
| Ship.toml unified config | No | Yes |
| Library API for build tools | N/A | Yes |

If cargo-packager alone covers your needs, use it directly — it's excellent. `cargo-ship` wraps it to provide the full pipeline from source to distributable artifact.

## Quick Start

```bash
cargo install cargo-ship-cli
```

Initialize configuration in an existing project:

```bash
cd my-app
cargo ship init
```

This creates a `Ship.toml` with sensible defaults drawn from your `Cargo.toml`:

```toml
[package]
name = "My App"
identifier = "com.example.my-app"
version = "0.1.0"
description = "A beautiful desktop application"
authors = ["Your Name"]
license = "MIT"
homepage = "https://example.com"
# Formats to produce. One list can span platforms — each build takes the
# formats its own platform can make.
formats = ["app", "dmg", "deb", "appimage"]
universal-binary = true

[icons]
# Provide one high-res source; cargo-ship generates all required sizes
source = "assets/icon-1024.png"
# Optional: provide platform-specific icons to skip generation
# icns = "assets/icon.icns"
# ico = "assets/icon.ico"

[macos]
minimum-system-version = "12.0"
category = "public.app-category.developer-tools"
# Code signing (omit to skip; set to "-" for ad-hoc signing)
# signing-identity = "Developer ID Application: Name (TEAMID)"
# apple-id = "you@example.com"
# team-id = "TEAMID"

[windows]
# installer = "nsis"  # or "wix"
# certificate-path = "cert.pfx"
# certificate-thumbprint = "..."
# timestamp-url = "http://timestamp.digicert.com"

[linux]
# Overrides package.formats for Linux builds
formats = ["deb", "appimage", "pacman"]
# Runtime dependencies, shared by the deb and pacman formats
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

# [linux.appimage]
# libs = ["libGL.so.1"]
# bins = ["/usr/bin/xdg-open"]
# excluded-libs = ["libnss3*"]

# [linux.pacman]
# depends = ["glibc"]            # overrides [linux].dependencies for pacman
# provides = ["my-app"]
# conflicts = ["my-app-git"]

[web]
# use-trunk = true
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
```

All keys are kebab-case.

Build for the current platform:

```bash
cargo ship build
```

Build for a specific target:

```bash
cargo ship build --target macos
cargo ship build --target windows
cargo ship build --target linux --format deb,appimage
cargo ship build --target web
```

## The Full Pipeline

`cargo ship build` runs every step. Individual steps can also be run on their own.

### macOS

| Step | Command | What it does |
|------|---------|-------------|
| **Compile** | `cargo ship compile --target macos` | `cargo build --release` for both `aarch64-apple-darwin` and `x86_64-apple-darwin` |
| **Universal** | `cargo ship universal` | `lipo -create` to merge both architectures into one binary |
| **Icons** | (automatic) | Generate `.icns` from source PNG if needed |
| **Bundle** | `cargo ship bundle --target macos` | Create `MyApp.app` via cargo-packager (Info.plist, icon, binary, assets) |
| **Sign** | `cargo ship sign --target macos` | `codesign` with hardened runtime and entitlements |
| **Notarize** | `cargo ship notarize` | Submit to Apple via `notarytool`, wait, staple ticket |
| **Package** | `cargo ship package --target macos` | Create `.dmg` via cargo-packager |

### Windows

| Step | Command | What it does |
|------|---------|-------------|
| **Compile** | `cargo ship compile --target windows` | `cargo build --release --target x86_64-pc-windows-msvc` |
| **Icons** | (automatic) | Generate `.ico` from source PNG if needed |
| **Bundle + Install** | `cargo ship bundle --target windows` | Generate NSIS `.exe` or WiX `.msi` via cargo-packager |
| **Sign** | `cargo ship sign --target windows` | `signtool` with SHA-256 and RFC 3161 timestamp |

### Linux

| Step | Command | What it does |
|------|---------|-------------|
| **Compile** | `cargo ship compile --target linux` | `cargo build --release` |
| **Icons** | (automatic) | Generate hicolor PNGs from source PNG |
| **Package** | `cargo ship package --target linux` | Build .deb, AppImage via cargo-packager |

### Web (WASM)

| Step | Command | What it does |
|------|---------|-------------|
| **Compile** | `cargo ship compile --target web` | `trunk build --release` or manual wasm-bindgen pipeline |
| **Optimize** | (automatic) | `wasm-opt -Oz`, asset hashing, gzip pre-compression |
| **PWA** | (automatic if configured) | Generate `manifest.json` and service worker |

## Pipeline Hooks

`cargo build` ends at the binary. Real apps need post-build processing. `cargo-ship` provides hooks at every pipeline stage:

```
compile ──▶ [post-compile] ──▶ icons ──▶ [pre-bundle] ──▶ bundle ──▶ [post-bundle] ──▶ sign ──▶ [post-sign] ──▶ package ──▶ [post-package]
```

Hooks receive context via environment variables (`SHIP_BINARY_PATH`, `SHIP_BUNDLE_PATH`, `SHIP_PLATFORM`, etc.) and abort the pipeline on non-zero exit. Platform-specific overrides are supported:

```toml
[hooks]
post-compile = ["scripts/strip-binary.sh"]

[hooks.macos]
post-bundle = ["scripts/macos-fixup.sh"]

[hooks.windows]
post-bundle = ["scripts\\windows-fixup.ps1"]
```

## Icon Generation

Provide one high-resolution PNG (1024x1024 recommended) and `cargo-ship` generates everything each platform needs:

- **macOS**: `.icns` with 16, 32, 64, 128, 256, 512, 1024px variants (plus @2x)
- **Windows**: `.ico` with 16, 32, 48, 256px variants
- **Linux**: PNGs at 16, 32, 48, 64, 128, 256, 512px installed in `hicolor` icon theme paths
- **Web**: 192px and 512px PNGs for PWA manifest, plus favicon

Generated icons are cached based on source PNG hash. Provide pre-built `.icns` or `.ico` files to skip generation.

## Asset Bundling

```toml
[assets]
files = [
    "assets/themes/*.theme.toml",   # Theme files
    "assets/fonts/Inter-*.ttf",     # Bundled fonts
    "assets/icons/app-icons.svg",   # Icon assets
]
```

Assets are placed in platform-appropriate locations:
- **macOS**: `MyApp.app/Contents/Resources/`
- **Windows**: alongside the executable
- **Linux**: `/usr/share/my-app/`
- **Web**: hashed filenames in `dist/`

## CI Integration

`cargo-ship` runs in CI without interactive prompts. Signing credentials come from environment variables:

```yaml
# GitHub Actions example
jobs:
  package-macos:
    runs-on: macos-latest
    steps:
      - uses: actions/checkout@v4
      - run: cargo install cargo-ship-cli
      - run: cargo ship build --target macos
    env:
      SHIP_MACOS_SIGNING_IDENTITY: ${{ secrets.MACOS_SIGNING_IDENTITY }}
      SHIP_APPLE_ID: ${{ secrets.APPLE_ID }}
      SHIP_APPLE_TEAM_ID: ${{ secrets.APPLE_TEAM_ID }}
      SHIP_APPLE_PASSWORD: ${{ secrets.APPLE_APP_PASSWORD }}

  package-windows:
    runs-on: windows-latest
    steps:
      - uses: actions/checkout@v4
      - run: cargo install cargo-ship-cli
      - run: cargo ship build --target windows
    env:
      SHIP_WINDOWS_CERTIFICATE: ${{ secrets.WINDOWS_CERT_BASE64 }}
      SHIP_WINDOWS_CERT_PASSWORD: ${{ secrets.WINDOWS_CERT_PASSWORD }}

  package-linux:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: cargo install cargo-ship-cli
      - run: cargo ship build --target linux
```

Generate these workflow files automatically:

```bash
cargo ship ci github   # Creates .github/workflows/release.yml
```

## Works With Everything

`cargo-ship` works with any Rust binary crate. If you're building with egui, iced, Slint, Lumina, or a CLI tool, it works the same way. The core pipeline is framework-agnostic.

## Architecture

```
cargo-ship
    │
    ├── config/         Ship.toml parsing → cargo-packager Config mapping
    ├── compile/        cargo build orchestration, universal binary (lipo)
    ├── icon/           PNG → .icns / .ico / hicolor (image crate)
    ├── bundle/         Delegates to cargo-packager for .app, NSIS, MSI, .deb, AppImage
    ├── sign/           macOS codesign + notarytool, Windows signtool
    ├── hooks/          Pipeline hook executor (post-compile, pre-bundle, etc.)
    ├── web/            WASM pipeline: trunk / wasm-bindgen / wasm-opt / PWA
    ├── ci/             CI workflow template generation
    └── pipeline/       Full build orchestration + library API
```

The key insight: cargo-packager handles the hardest platform-specific bundling logic (NSIS script generation, .deb archive construction, .app directory layout, DMG creation). We don't reimplement any of that. We orchestrate the full pipeline around it and fill the gaps it doesn't cover.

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

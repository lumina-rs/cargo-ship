# lumina-package

**From `cargo build` to installed application. Every platform. One command.**

[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg)](LICENSE)

---

The hardest part of shipping a desktop application isn't writing the code — it's getting a signed, notarized, properly-packaged artifact into the user's hands. Every platform has its own bundle format, signing ceremony, and distribution channel. The [Rust GUI ecosystem has identified this as a systemic gap](https://epage.github.io/blog/2023/08/are-we-gui-build-yet/) — `cargo build` gives you a binary, but a binary is not an application.

`lumina-package` closes that gap for Lumina apps (and any Rust GUI application).

## What It Does

```
lumina-package build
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

`lumina-package` adds what cargo-packager doesn't cover:

| Feature | cargo-packager | lumina-package |
|---------|---------------|----------------|
| .app, .dmg, NSIS, MSI, .deb, AppImage | Yes | Yes (via cargo-packager) |
| macOS universal binaries (`lipo`) | No | Yes |
| Icon generation from single PNG | No | Yes |
| Full pipeline (compile → bundle → sign → distribute) | No (bundle only) | Yes |
| WASM / PWA targets | No | Yes |
| .rpm, Flatpak | No | Planned |
| CI workflow generation | No | Yes |
| Lumina.toml unified config | No | Yes |
| Builder integration (library API) | N/A | Yes |

If cargo-packager alone covers your needs, use it directly — it's excellent. `lumina-package` wraps it to provide the full pipeline from source to distributable artifact.

## Quick Start

```bash
cargo install lumina-package
```

Initialize configuration in an existing project:

```bash
cd my-lumina-app
lumina-package init
```

This creates a `Lumina.toml` with sensible defaults drawn from your `Cargo.toml`:

```toml
[package]
name = "My App"
identifier = "com.example.my-app"
version = "0.1.0"
description = "A beautiful desktop application"
authors = ["Your Name"]
license = "MIT"
homepage = "https://example.com"

[icon]
# Provide one high-res source; lumina-package generates all required sizes
source = "assets/icon-1024.png"
# Optional: provide platform-specific icons to skip generation
# macos = "assets/icon.icns"
# windows = "assets/icon.ico"

[macos]
minimum_version = "12.0"
category = "public.app-category.developer-tools"
universal_binary = true
# Code signing (omit to skip; set to "-" for ad-hoc signing)
# signing_identity = "Developer ID Application: Name (TEAMID)"
# notarize = true
# apple_id = "you@example.com"
# team_id = "TEAMID"

[windows]
# installer = "nsis"  # or "msi"
# signing_certificate = "cert.pfx"
# timestamp_url = "http://timestamp.digicert.com"

[linux]
formats = ["deb", "appimage"]
desktop_category = "Utility"
# dependencies = ["libc6", "libgcc-s1"]

[web]
# Build tool — "trunk" or "manual"
tool = "trunk"
optimize = true
# pwa = true
# pwa_name = "My App"

[assets]
# Additional files to include in the bundle
# files = ["assets/themes/*.theme.toml", "assets/fonts/"]
```

Build for the current platform:

```bash
lumina-package build
```

Build for a specific target:

```bash
lumina-package build --target macos
lumina-package build --target windows
lumina-package build --target linux --format deb,appimage
lumina-package build --target web
```

## The Full Pipeline

`lumina-package build` runs every step. Individual steps can also be run on their own.

### macOS

| Step | Command | What it does |
|------|---------|-------------|
| **Compile** | `lumina-package compile --target macos` | `cargo build --release` for both `aarch64-apple-darwin` and `x86_64-apple-darwin` |
| **Universal** | `lumina-package universal` | `lipo -create` to merge both architectures into one binary |
| **Icons** | (automatic) | Generate `.icns` from source PNG if needed |
| **Bundle** | `lumina-package bundle --target macos` | Create `MyApp.app` via cargo-packager (Info.plist, icon, binary, assets) |
| **Sign** | `lumina-package sign --target macos` | `codesign` with hardened runtime and entitlements |
| **Notarize** | `lumina-package notarize` | Submit to Apple via `notarytool`, wait, staple ticket |
| **Package** | `lumina-package package --target macos` | Create `.dmg` via cargo-packager |

### Windows

| Step | Command | What it does |
|------|---------|-------------|
| **Compile** | `lumina-package compile --target windows` | `cargo build --release --target x86_64-pc-windows-msvc` |
| **Icons** | (automatic) | Generate `.ico` from source PNG if needed |
| **Bundle + Install** | `lumina-package bundle --target windows` | Generate NSIS `.exe` or WiX `.msi` via cargo-packager |
| **Sign** | `lumina-package sign --target windows` | `signtool` with SHA-256 and RFC 3161 timestamp |

### Linux

| Step | Command | What it does |
|------|---------|-------------|
| **Compile** | `lumina-package compile --target linux` | `cargo build --release` |
| **Icons** | (automatic) | Generate hicolor PNGs from source PNG |
| **Package** | `lumina-package package --target linux` | Build .deb, AppImage via cargo-packager |

### Web (WASM)

| Step | Command | What it does |
|------|---------|-------------|
| **Compile** | `lumina-package compile --target web` | `trunk build --release` or manual wasm-bindgen pipeline |
| **Optimize** | (automatic) | `wasm-opt -Oz`, asset hashing, gzip pre-compression |
| **PWA** | (automatic if configured) | Generate `manifest.json` and service worker |

## Icon Generation

Provide one high-resolution PNG (1024x1024 recommended) and `lumina-package` generates everything each platform needs:

- **macOS**: `.icns` with 16, 32, 64, 128, 256, 512, 1024px variants (plus @2x)
- **Windows**: `.ico` with 16, 32, 48, 256px variants
- **Linux**: PNGs at 16, 32, 48, 64, 128, 256, 512px installed in `hicolor` icon theme paths
- **Web**: 192px and 512px PNGs for PWA manifest, plus favicon

Generated icons are cached based on source PNG hash. Provide pre-built `.icns` or `.ico` files to skip generation.

## Asset Bundling

Lumina applications often include theme files, fonts, and icons:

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

`lumina-package` runs in CI without interactive prompts. Signing credentials come from environment variables:

```yaml
# GitHub Actions example
jobs:
  package-macos:
    runs-on: macos-latest
    steps:
      - uses: actions/checkout@v4
      - run: cargo install lumina-package
      - run: lumina-package build --target macos
    env:
      LUMINA_MACOS_SIGNING_IDENTITY: ${{ secrets.MACOS_SIGNING_IDENTITY }}
      LUMINA_APPLE_ID: ${{ secrets.APPLE_ID }}
      LUMINA_APPLE_TEAM_ID: ${{ secrets.APPLE_TEAM_ID }}
      LUMINA_APPLE_PASSWORD: ${{ secrets.APPLE_APP_PASSWORD }}

  package-windows:
    runs-on: windows-latest
    steps:
      - uses: actions/checkout@v4
      - run: cargo install lumina-package
      - run: lumina-package build --target windows
    env:
      LUMINA_WINDOWS_CERTIFICATE: ${{ secrets.WINDOWS_CERT_BASE64 }}
      LUMINA_WINDOWS_CERT_PASSWORD: ${{ secrets.WINDOWS_CERT_PASSWORD }}

  package-linux:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: cargo install lumina-package
      - run: lumina-package build --target linux
```

Generate these workflow files automatically:

```bash
lumina-package ci github   # Creates .github/workflows/release.yml
```

## Not Just for Lumina

`lumina-package` works with any Rust binary crate. If you're building with egui, iced, Slint, or a CLI tool, it works the same way. The Lumina-specific features (theme file bundling, builder integration) are additive — the core pipeline is framework-agnostic.

## Architecture

```
lumina-package
    │
    ├── config/         Lumina.toml parsing → cargo-packager Config mapping
    ├── compile/        cargo build orchestration, universal binary (lipo)
    ├── icon/           PNG → .icns / .ico / hicolor (image crate)
    ├── bundle/         Delegates to cargo-packager for .app, NSIS, MSI, .deb, AppImage
    ├── sign/           macOS codesign + notarytool, Windows signtool
    ├── web/            WASM pipeline: trunk / wasm-bindgen / wasm-opt / PWA
    ├── ci/             CI workflow template generation
    └── pipeline/       Full build orchestration + library API for lumina-builder
```

The key insight: cargo-packager handles the hardest platform-specific bundling logic (NSIS script generation, .deb archive construction, .app directory layout, DMG creation). We don't reimplement any of that. We orchestrate the full pipeline around it and fill the gaps it doesn't cover.

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

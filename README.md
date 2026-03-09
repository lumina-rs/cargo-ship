# lumina-package

**From `cargo build` to installed application. Every platform. One command.**

[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg)](LICENSE)

---

The hardest part of shipping a desktop application isn't writing the code — it's getting a signed, notarized, properly-packaged artifact into the user's hands. Every platform has its own bundle format, signing ceremony, and distribution channel. The [Rust GUI ecosystem has identified this as a systemic gap](https://epage.github.io/blog/2023/08/are-we-gui-build-yet/) — `cargo build` gives you a binary, but a binary is not an application.

`lumina-package` closes that gap for Lumina apps (and any Rust GUI application).

## What It Does

```
cargo build --release
    ↓
lumina-package
    ↓
┌─────────────────────────────────────────────────────┐
│  macOS:    MyApp.dmg (universal, signed, notarized) │
│  Windows:  MyApp-setup.exe (NSIS, signed)           │
│  Linux:    myapp.deb, myapp.rpm, MyApp.AppImage     │
│  Web:      dist/ (WASM, optimized, PWA-ready)       │
└─────────────────────────────────────────────────────┘
```

One configuration file. One command. Platform-appropriate output.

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
# Optional: provide a .icns or .ico directly to skip generation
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
# formats = ["deb", "rpm", "appimage", "flatpak"]
desktop_category = "Utility"
# dependencies = ["libc6", "libgcc-s1"]

[linux.flatpak]
runtime = "org.freedesktop.Platform//24.08"
# permissions = ["--share=ipc", "--socket=wayland", "--device=dri"]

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

Each platform has a multi-step pipeline. `lumina-package build` runs all applicable steps. Individual steps can also be run on their own.

### macOS

| Step | Command | What it does |
|------|---------|-------------|
| **Compile** | `lumina-package compile --target macos` | `cargo build --release` for both `aarch64-apple-darwin` and `x86_64-apple-darwin` |
| **Universal** | `lumina-package universal` | `lipo -create` to merge both architectures into one binary |
| **Bundle** | `lumina-package bundle --target macos` | Create `MyApp.app` with `Info.plist`, icon, and binary |
| **Sign** | `lumina-package sign --target macos` | `codesign` with hardened runtime and entitlements |
| **Notarize** | `lumina-package notarize` | Submit to Apple via `notarytool`, wait, staple ticket |
| **Package** | `lumina-package package --target macos` | Create `.dmg` disk image via `hdiutil` |

Result: `dist/MyApp-0.1.0-universal.dmg` — signed, notarized, ready to distribute.

### Windows

| Step | Command | What it does |
|------|---------|-------------|
| **Compile** | `lumina-package compile --target windows` | `cargo build --release --target x86_64-pc-windows-msvc` |
| **Bundle** | `lumina-package bundle --target windows` | Assemble binary + assets + icon into staging directory |
| **Installer** | `lumina-package installer` | Generate NSIS `.exe` or WiX `.msi` installer |
| **Sign** | `lumina-package sign --target windows` | `signtool` with SHA-256 and RFC 3161 timestamp |

Result: `dist/MyApp-0.1.0-setup.exe` — signed installer with proper uninstall support.

### Linux

| Step | Command | What it does |
|------|---------|-------------|
| **Compile** | `lumina-package compile --target linux` | `cargo build --release` |
| **Bundle** | `lumina-package bundle --target linux` | Stage binary + .desktop file + icons at correct FHS paths |
| **Package** | `lumina-package package --target linux` | Build .deb, .rpm, AppImage, Flatpak — whichever formats are configured |

Result: `dist/myapp_0.1.0_amd64.deb`, `dist/MyApp-0.1.0-x86_64.AppImage`, etc.

### Web (WASM)

| Step | Command | What it does |
|------|---------|-------------|
| **Compile** | `lumina-package compile --target web` | `trunk build --release` (or manual wasm-pack + wasm-opt) |
| **Optimize** | (automatic) | `wasm-opt -Oz`, asset hashing, gzip pre-compression |
| **PWA** | (automatic if configured) | Generate `manifest.json` and service worker |

Result: `dist/web/` — deployable static files.

## Asset Bundling

Lumina applications often include theme files, fonts, and icons. `lumina-package` handles these automatically:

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
- **Windows**: alongside the executable or in `%LOCALAPPDATA%`
- **Linux**: `/usr/share/my-app/`
- **Web**: hashed filenames in `dist/`

## Icon Generation

Provide one high-resolution PNG (1024x1024 recommended) and `lumina-package` generates everything each platform needs:

- **macOS**: `.icns` with 16, 32, 64, 128, 256, 512, 1024px variants (plus @2x)
- **Windows**: `.ico` with 16, 32, 48, 256px variants
- **Linux**: PNGs at 16, 32, 48, 64, 128, 256, 512px installed in `hicolor` icon theme paths
- **Web**: 192px and 512px PNGs for PWA manifest, plus favicon

## CI Integration

`lumina-package` is designed to run in CI without interactive prompts. Signing credentials come from environment variables:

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

## Not Just for Lumina

`lumina-package` reads standard Cargo.toml metadata and works with any Rust binary crate. If you're building with egui, iced, Slint, or even a CLI tool, it works the same way. The Lumina-specific features (theme file bundling, builder integration) are additive — the core packaging pipeline is framework-agnostic.

## Why Not cargo-packager?

[cargo-packager](https://github.com/crabnebula-dev/cargo-packager) (extracted from Tauri's bundler) covers similar ground. It's a reasonable choice. We built `lumina-package` because:

- **Full pipeline, not just bundling.** cargo-packager creates bundles but doesn't handle compilation, universal binaries, code signing, notarization, or WASM optimization. `lumina-package` runs the entire pipeline from source to distributable artifact.
- **One config file.** No separate signing scripts, no CI-specific workarounds, no manual `lipo` invocations. Everything is declared in `Lumina.toml`.
- **Icon generation built in.** One source PNG → all platform icon formats. No external tools needed.
- **WASM as a first-class target.** Web deployment isn't an afterthought — it's `lumina-package build --target web`.
- **Designed for AI workflows.** The config format is structured data with obvious semantics. An LLM can generate a valid `Lumina.toml` from a project description. lumina-builder can invoke the packaging library directly.

If cargo-packager already works for your project, use it. Both tools exist to solve the same real problem.

## Architecture

```
lumina-package (CLI)
    │
    ├── config/        Read Lumina.toml or Cargo.toml metadata
    ├── compile/       Invoke cargo build for target triples
    ├── icon/          Resize, convert PNG → .icns / .ico / hicolor PNGs
    ├── bundle/        Assemble platform bundle structures
    │   ├── macos      .app with Info.plist
    │   ├── windows    Staging directory with manifest
    │   ├── linux      FHS-compliant directory tree
    │   └── web        Static file directory
    ├── sign/          Platform code signing
    │   ├── macos      codesign + notarytool
    │   └── windows    signtool
    ├── package/       Final artifact creation
    │   ├── macos      .dmg via hdiutil
    │   ├── windows    .exe (NSIS) or .msi (WiX)
    │   ├── linux      .deb, .rpm, .AppImage, .flatpak
    │   └── web        wasm-opt, PWA manifest, service worker
    └── ci/            Environment variable credential resolution
```

Each module is independently usable as a library. lumina-builder calls into `bundle` and `package` directly for its "Export → Distribute" workflow.

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

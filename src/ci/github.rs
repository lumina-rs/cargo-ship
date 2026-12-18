//! GitHub Actions release workflow renderer (`.github/workflows/release.yml`).

use std::fmt::Write as _;

use super::WorkflowSpec;
use crate::config::Platform;

pub(crate) fn render(spec: &WorkflowSpec) -> String {
    let mut out = String::with_capacity(4096);

    write_header(&mut out, spec);

    out.push_str(
        r#"name: Release

on:
  push:
    tags:
      - "v*"
  workflow_dispatch:

permissions:
  contents: read

env:
  CARGO_TERM_COLOR: always

jobs:
  build:
    name: Build (${{ matrix.platform }})
    runs-on: ${{ matrix.os }}
    strategy:
      fail-fast: false
      matrix:
        include:
"#,
    );

    for &platform in &spec.platforms {
        let (name, os, targets) = match platform {
            Platform::Macos => ("macos", "macos-latest", spec.macos_targets()),
            Platform::Linux => ("linux", "ubuntu-latest", "x86_64-unknown-linux-gnu"),
            Platform::Windows => ("windows", "windows-latest", "x86_64-pc-windows-msvc"),
            Platform::Web => ("web", "ubuntu-latest", "wasm32-unknown-unknown"),
        };
        let _ = writeln!(out, "          - platform: {name}");
        let _ = writeln!(out, "            os: {os}");
        let _ = writeln!(out, "            targets: {targets}");
    }

    out.push_str(
        r#"    steps:
      - uses: actions/checkout@v5

      - uses: dtolnay/rust-toolchain@stable
        with:
          targets: ${{ matrix.targets }}

      - uses: Swatinem/rust-cache@v2
        with:
          cache-on-failure: true

      - name: Install cargo-ship
        run: "#,
    );
    out.push_str(&spec.install_cmd);
    out.push('\n');

    if spec.has(Platform::Web) {
        out.push_str(
            r#"
      - name: Install Web/WASM tools
        if: matrix.platform == 'web'
        run: |
"#,
        );
        if spec.web_use_trunk {
            out.push_str("          cargo install trunk --locked\n");
        } else {
            out.push_str("          cargo install wasm-bindgen-cli --locked\n");
        }
        if spec.web_optimize {
            out.push_str("          sudo apt-get update && sudo apt-get install -y binaryen\n");
        }
    }

    out.push_str(
        r#"
      - name: Build and package
        run: cargo ship build --platform ${{ matrix.platform }}
"#,
    );

    let has_env = spec.has(Platform::Macos)
        || spec.has(Platform::Windows)
        || (spec.has(Platform::Linux) && spec.linux_may_build_appimage);

    if has_env {
        out.push_str("        env:\n");
        if spec.has(Platform::Macos) {
            out.push_str(
                r#"          SHIP_MACOS_SIGNING_IDENTITY: ${{ secrets.MACOS_SIGNING_IDENTITY }}
          SHIP_APPLE_ID: ${{ secrets.APPLE_ID }}
          SHIP_APPLE_TEAM_ID: ${{ secrets.APPLE_TEAM_ID }}
          SHIP_APPLE_PASSWORD: ${{ secrets.APPLE_APP_PASSWORD }}
"#,
            );
        }
        if spec.has(Platform::Windows) {
            out.push_str(
                r#"          SHIP_WINDOWS_CERTIFICATE_PATH: ${{ secrets.WINDOWS_CERTIFICATE_PATH }}
          SHIP_WINDOWS_CERTIFICATE_PASSWORD: ${{ secrets.WINDOWS_CERTIFICATE_PASSWORD }}
          SHIP_WINDOWS_CERTIFICATE_THUMBPRINT: ${{ secrets.WINDOWS_CERTIFICATE_THUMBPRINT }}
          SHIP_WINDOWS_TIMESTAMP_URL: ${{ secrets.WINDOWS_TIMESTAMP_URL }}
          SHIP_WINDOWS_SIGN_COMMAND: ${{ secrets.WINDOWS_SIGN_COMMAND }}
"#,
            );
        }
        if spec.has(Platform::Linux) && spec.linux_may_build_appimage {
            out.push_str(
                r#"          # Allow appimagetool / linuxdeploy to run without FUSE on CI runners.
          APPIMAGE_EXTRACT_AND_RUN: "1"
"#,
            );
        }
    }

    let has_unix =
        spec.has(Platform::Macos) || spec.has(Platform::Linux) || spec.has(Platform::Web);
    if has_unix {
        out.push_str(
            r#"
      - name: Stage release artifacts (Unix)
        if: runner.os != 'Windows'
        shell: bash
        run: |
          set -euo pipefail
          mkdir -p ship-artifacts
          shopt -s nullglob
          case "${{ matrix.platform }}" in
"#,
        );
        if spec.has(Platform::Macos) {
            out.push_str(
                r#"            macos)
              for f in target/ship/*.dmg; do
                cp "$f" ship-artifacts/
              done
              for app in target/ship/*.app; do
                base="$(basename "$app" .app)"
                ditto -c -k --keepParent "$app" "ship-artifacts/${base}-macos.zip"
              done
              ;;
"#,
            );
        }
        if spec.has(Platform::Linux) {
            out.push_str(
                r#"            linux)
              for f in target/ship/*.deb target/ship/*.AppImage target/ship/*.pkg.tar.*; do
                cp "$f" ship-artifacts/
              done
              ;;
"#,
            );
        }
        if spec.has(Platform::Web) {
            let _ = writeln!(
                out,
                "            web)\n              tar -C target/ship/web -czf \"ship-artifacts/{}-web.tar.gz\" .\n              ;;",
                spec.app_slug
            );
        }
        out.push_str(
            r#"          esac
          if [ -z "$(ls -A ship-artifacts)" ]; then
            echo "error: no release artifacts staged in ship-artifacts/" >&2
            exit 1
          fi
"#,
        );
    }

    if spec.has(Platform::Windows) {
        out.push_str(
            r#"
      - name: Stage release artifacts (Windows)
        if: runner.os == 'Windows'
        shell: pwsh
        run: |
          New-Item -ItemType Directory -Force -Path ship-artifacts | Out-Null
          $files = Get-ChildItem -Path target/ship -File | Where-Object { $_.Extension -in '.exe', '.msi' }
          if (-not $files) {
            Write-Error "no release artifacts found in target/ship"
            exit 1
          }
          foreach ($f in $files) {
            Copy-Item $f.FullName -Destination ship-artifacts/
          }
"#,
        );
    }

    out.push_str(
        r#"
      - uses: actions/upload-artifact@v4
        with:
          name: ship-artifacts-${{ matrix.platform }}
          path: ship-artifacts/
          if-no-files-found: error

  release:
    name: Publish GitHub Release
    needs: [build]
    if: startsWith(github.ref, 'refs/tags/')
    runs-on: ubuntu-latest
    permissions:
      contents: write
    steps:
      - uses: actions/download-artifact@v4
        with:
          path: release-artifacts
          pattern: ship-artifacts-*
          merge-multiple: true

      - name: Generate SHA-256 checksums
        working-directory: release-artifacts
        run: sha256sum * > SHA256SUMS.txt

      - name: Create GitHub Release
        uses: softprops/action-gh-release@v2
        with:
          files: release-artifacts/*
          generate_release_notes: true
"#,
    );

    out
}

fn write_header(out: &mut String, spec: &WorkflowSpec) {
    out.push_str("# Release workflow generated by `cargo ship ci github`.\n");
    out.push_str("#\n");
    out.push_str("# Triggers on version tags (v*) or manual workflow_dispatch.\n");

    if spec.has(Platform::Macos) || spec.has(Platform::Windows) {
        out.push_str("#\n");
        out.push_str(
            "# Optional repository secrets for code signing and notarization\n\
             # (leave unset to publish unsigned artifacts):\n",
        );
        if spec.has(Platform::Macos) {
            out.push_str(
                "#\n\
                 # macOS (import your Developer ID .p12 certificate into a temporary\n\
                 # keychain before `cargo ship build` when signing on ephemeral runners):\n\
                 #   MACOS_SIGNING_IDENTITY  -> SHIP_MACOS_SIGNING_IDENTITY\n\
                 #   APPLE_ID                -> SHIP_APPLE_ID\n\
                 #   APPLE_TEAM_ID           -> SHIP_APPLE_TEAM_ID\n\
                 #   APPLE_APP_PASSWORD      -> SHIP_APPLE_PASSWORD\n",
            );
        }
        if spec.has(Platform::Windows) {
            out.push_str(
                "#\n\
                 # Windows (Authenticode / signtool / custom sign-command):\n\
                 #   WINDOWS_CERTIFICATE_PATH       -> SHIP_WINDOWS_CERTIFICATE_PATH\n\
                 #   WINDOWS_CERTIFICATE_PASSWORD   -> SHIP_WINDOWS_CERTIFICATE_PASSWORD\n\
                 #   WINDOWS_CERTIFICATE_THUMBPRINT -> SHIP_WINDOWS_CERTIFICATE_THUMBPRINT\n\
                 #   WINDOWS_TIMESTAMP_URL          -> SHIP_WINDOWS_TIMESTAMP_URL\n\
                 #   WINDOWS_SIGN_COMMAND           -> SHIP_WINDOWS_SIGN_COMMAND\n",
            );
        }
    }

    if spec.has(Platform::Linux) && spec.linux_includes_pacman {
        out.push_str(
            "#\n\
             # Note: pacman packages require `makepkg` (Arch Linux) — switch the Linux\n\
             # runner or container image if building `.pkg.tar.*` in CI.\n",
        );
    }

    out.push('\n');
}

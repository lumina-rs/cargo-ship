//! GitHub Actions release workflow renderer (`.github/workflows/release.yml`).

use std::fmt::Write as _;

use super::homebrew::escape_ruby_string;
use super::{ResolvedHomebrew, WorkflowSpec};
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

    if spec.has(Platform::Macos) {
        out.push_str(
            r#"    env:
      MACOS_CERTIFICATE_BASE64: ${{ secrets.MACOS_CERTIFICATE_BASE64 }}
      APPLE_API_KEY_BASE64: ${{ secrets.APPLE_API_KEY_BASE64 }}
"#,
        );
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

    if spec.has(Platform::Macos) {
        out.push_str(
            r#"
      - name: Import macOS signing certificate
        if: matrix.platform == 'macos' && env.MACOS_CERTIFICATE_BASE64 != ''
        shell: bash
        env:
          MACOS_CERTIFICATE_PASSWORD: ${{ secrets.MACOS_CERTIFICATE_PASSWORD }}
        run: |
          set -euo pipefail
          KEYCHAIN_PATH="$RUNNER_TEMP/cargo-ship-signing.keychain-db"
          CERT_PATH="$RUNNER_TEMP/cargo-ship-cert.p12"
          KEYCHAIN_PASSWORD="$(openssl rand -base64 32)"
          printf '%s' "$MACOS_CERTIFICATE_BASE64" | base64 --decode > "$CERT_PATH"
          security create-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH"
          security set-keychain-settings -lut 21600 "$KEYCHAIN_PATH"
          security unlock-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH"
          security import "$CERT_PATH" -P "$MACOS_CERTIFICATE_PASSWORD" -A -t cert -f pkcs12 -k "$KEYCHAIN_PATH"
          security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH"
          security list-keychains -d user -s "$KEYCHAIN_PATH" login.keychain-db
          rm -f "$CERT_PATH"

      - name: Write App Store Connect API key
        if: matrix.platform == 'macos' && env.APPLE_API_KEY_BASE64 != ''
        shell: bash
        run: |
          set -euo pipefail
          KEY_PATH="$RUNNER_TEMP/AuthKey.p8"
          printf '%s' "$APPLE_API_KEY_BASE64" | base64 --decode > "$KEY_PATH"
          chmod 600 "$KEY_PATH"
          echo "SHIP_APPLE_API_KEY_PATH=$KEY_PATH" >> "$GITHUB_ENV"
"#,
        );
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
          SHIP_APPLE_API_KEY_PATH: ${{ env.SHIP_APPLE_API_KEY_PATH || secrets.APPLE_API_KEY_PATH }}
          SHIP_APPLE_API_KEY_ID: ${{ secrets.APPLE_API_KEY_ID }}
          SHIP_APPLE_API_ISSUER: ${{ secrets.APPLE_API_ISSUER }}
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
              for f in target/ship/*.deb target/ship/*.rpm target/ship/*.AppImage target/ship/*.pkg.tar.*; do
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
"#,
    );

    if spec.has(Platform::Macos) {
        out.push_str(
            r#"
      - name: Clean up macOS signing keychain
        if: always() && matrix.platform == 'macos'
        shell: bash
        run: |
          security delete-keychain "$RUNNER_TEMP/cargo-ship-signing.keychain-db" 2>/dev/null || true
          rm -f "$RUNNER_TEMP/cargo-ship-cert.p12" "$RUNNER_TEMP/AuthKey.p8"
"#,
        );
    }

    out.push_str(
        r#"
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

    if let Some(ref hb) = spec.homebrew {
        write_homebrew_job(&mut out, hb);
    }

    out
}

fn write_homebrew_job(out: &mut String, hb: &ResolvedHomebrew) {
    let cask_name_escaped = escape_bash_heredoc(&escape_ruby_string(&hb.cask_name));
    let desc_line = hb.desc.as_deref().map(|d| {
        format!(
            "            desc \"{}\"\n",
            escape_bash_heredoc(&escape_ruby_string(d))
        )
    });
    let homepage_expr = match hb.homepage.as_deref() {
        Some(url) => escape_bash_heredoc(&escape_ruby_string(url)),
        None => "https://github.com/${GITHUB_REPOSITORY}".to_string(),
    };
    let app_bundle_escaped = escape_bash_heredoc(&escape_ruby_string(&hb.app_bundle));
    let commit_msg = render_commit_message_bash(&hb.commit_message, &hb.token);

    let _ = writeln!(
        out,
        r#"
  homebrew:
    name: Publish Homebrew Cask
    needs: [release]
    if: startsWith(github.ref, 'refs/tags/')
    runs-on: ubuntu-latest
    steps:
      - uses: actions/download-artifact@v4
        with:
          name: ship-artifacts-macos
          path: macos-artifacts

      - name: Checkout Homebrew tap
        uses: actions/checkout@v5
        with:
          repository: {tap}
          token: ${{{{ secrets.HOMEBREW_TAP_TOKEN }}}}
          path: homebrew-tap

      - name: Render and push Homebrew Cask
        shell: bash
        env:
          GITHUB_REPOSITORY: ${{{{ github.repository }}}}
          RELEASE_TAG: ${{{{ github.ref_name }}}}
        run: |
          set -euo pipefail
          VERSION="${{RELEASE_TAG#v}}"
          shopt -s nullglob
          DMGS=(macos-artifacts/*.dmg)
          if [ "${{#DMGS[@]}}" -ne 1 ]; then
            echo "error: expected exactly one .dmg artifact in macos-artifacts/, found ${{#DMGS[@]}}" >&2
            exit 1
          fi
          DMG_FILE="$(basename "${{DMGS[0]}}")"
          DMG_ASSET="${{DMG_FILE// /.}}"
          SHA256="$(sha256sum "${{DMGS[0]}}" | awk '{{print $1}}')"
          DMG_ENCODED="$(python3 -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1]))' "$DMG_ASSET")"
          DMG_URL="https://github.com/${{GITHUB_REPOSITORY}}/releases/download/${{RELEASE_TAG}}/${{DMG_ENCODED}}"
          mkdir -p homebrew-tap/Casks
          cat <<EOF > "homebrew-tap/Casks/{token}.rb"
          cask "{token}" do
            version "${{VERSION}}"
            sha256 "${{SHA256}}"

            url "${{DMG_URL}}"
            name "{cask_name_escaped}"
{desc_block}            homepage "{homepage_expr}"

            app "{app_bundle_escaped}"
          end
          EOF
          cd homebrew-tap
          git config user.name "github-actions[bot]"
          git config user.email "41898282+github-actions[bot]@users.noreply.github.com"
          git add "Casks/{token}.rb"
          if git diff --cached --quiet; then
            echo "Homebrew cask is already up to date."
            exit 0
          fi
          git commit -m "{commit_msg}"
          git push"#,
        tap = hb.tap,
        token = hb.token,
        desc_block = desc_line.as_deref().unwrap_or(""),
    );
}

/// Escape bash unquoted-heredoc special characters (`\`, `$`, `` ` ``) so a
/// pre-escaped Ruby string literal is emitted verbatim into the `.rb` file.
fn escape_bash_heredoc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '$' => out.push_str("\\$"),
            '`' => out.push_str("\\`"),
            c => out.push(c),
        }
    }
    out
}

/// Render a Homebrew tap commit message template into a bash double-quoted
/// argument string, expanding `{token}` statically and `{version}` to `${VERSION}`.
fn render_commit_message_bash(template: &str, token: &str) -> String {
    const VERSION_PLACEHOLDER: &str = "{version}";
    let with_token = template.replace("{token}", token);
    let mut out = String::with_capacity(with_token.len());
    let mut rest = with_token.as_str();
    while let Some(idx) = rest.find(VERSION_PLACEHOLDER) {
        if let Some(before) = rest.get(..idx) {
            out.push_str(&escape_bash_double_quoted(before));
        }
        out.push_str("${VERSION}");
        rest = rest.get(idx + VERSION_PLACEHOLDER.len()..).unwrap_or("");
    }
    out.push_str(&escape_bash_double_quoted(rest));
    out
}

fn escape_bash_double_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str("\\$"),
            '`' => out.push_str("\\`"),
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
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
                 # macOS (Developer ID certificate import + codesigning + notarization):\n\
                 #   MACOS_CERTIFICATE_BASE64   base64-encoded Developer ID .p12 (imported into ephemeral keychain)\n\
                 #   MACOS_CERTIFICATE_PASSWORD password for the .p12 certificate\n\
                 #   MACOS_SIGNING_IDENTITY     -> SHIP_MACOS_SIGNING_IDENTITY\n\
                 #   # Notarization via Apple ID:\n\
                 #   APPLE_ID                   -> SHIP_APPLE_ID\n\
                 #   APPLE_TEAM_ID              -> SHIP_APPLE_TEAM_ID\n\
                 #   APPLE_APP_PASSWORD         -> SHIP_APPLE_PASSWORD\n\
                 #   # Or notarization via App Store Connect API Key (recommended for CI):\n\
                 #   APPLE_API_KEY_BASE64       base64-encoded AuthKey_<ID>.p8 (or APPLE_API_KEY_PATH)\n\
                 #   APPLE_API_KEY_ID           -> SHIP_APPLE_API_KEY_ID\n\
                 #   APPLE_API_ISSUER           -> SHIP_APPLE_API_ISSUER\n",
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

    if let Some(ref hb) = spec.homebrew {
        let _ = writeln!(
            out,
            "#\n\
             # Homebrew Cask publishing ({}):\n\
             #   HOMEBREW_TAP_TOKEN         PAT with `contents: write` on {}",
            hb.tap, hb.tap
        );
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

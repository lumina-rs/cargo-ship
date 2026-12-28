use super::*;
use std::process::Command;

/// Parse `yaml` using Ruby's stdlib Psych parser (`/usr/bin/ruby -ryaml`) when
/// available on the host, failing the test if the generated YAML is invalid.
fn assert_valid_yaml(yaml: &str) {
    let mut cmd = Command::new("ruby");
    cmd.args([
        "-ryaml",
        "-e",
        "doc = YAML.safe_load(STDIN.read, aliases: true); raise 'not a mapping' unless doc.is_a?(Hash)",
    ])
    .stdin(std::process::Stdio::piped())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped());

    let Ok(mut child) = cmd.spawn() else {
        // Ruby not installed in this environment; skip external parser check.
        return;
    };

    use std::io::Write;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(yaml.as_bytes()).expect("write yaml stdin");
    }
    let output = child.wait_with_output().expect("wait for ruby");
    assert!(
        output.status.success(),
        "generated YAML failed to parse:\nstderr: {}\n---\n{yaml}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn provider_from_str_and_defaults() {
    assert_eq!("github".parse::<CiProvider>().unwrap(), CiProvider::GitHub);
    assert_eq!("gh".parse::<CiProvider>().unwrap(), CiProvider::GitHub);
    assert_eq!(
        "github-actions".parse::<CiProvider>().unwrap(),
        CiProvider::GitHub
    );
    assert_eq!("gitlab".parse::<CiProvider>().unwrap(), CiProvider::GitLab);
    assert_eq!("gl".parse::<CiProvider>().unwrap(), CiProvider::GitLab);
    assert_eq!(
        "gitlab-ci".parse::<CiProvider>().unwrap(),
        CiProvider::GitLab
    );
    assert!("circleci".parse::<CiProvider>().is_err());

    assert_eq!(
        CiProvider::GitHub.default_path(),
        ".github/workflows/release.yml"
    );
    assert_eq!(CiProvider::GitLab.default_path(), ".gitlab-ci.yml");
}

#[test]
fn infer_platforms_respects_config_formats_and_web() {
    assert_eq!(
        infer_platforms(None),
        vec![Platform::Macos, Platform::Linux, Platform::Windows]
    );

    // Restricting package.formats to macOS + Linux omits Windows (which would error at build time).
    let mac_linux: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"
formats = ["app", "dmg", "deb"]
"#,
    )
    .unwrap();
    assert_eq!(
        infer_platforms(Some(&mac_linux)),
        vec![Platform::Macos, Platform::Linux]
    );

    // Adding `[windows].formats` and `[web]` includes all four platforms.
    let all_four: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"
formats = ["app", "deb"]

[windows]
formats = ["exe"]

[web]
optimize = true
"#,
    )
    .unwrap();
    assert_eq!(
        infer_platforms(Some(&all_four)),
        vec![
            Platform::Macos,
            Platform::Linux,
            Platform::Windows,
            Platform::Web
        ]
    );
}

#[test]
fn github_default_workflow_is_valid_yaml_with_matrix_secrets_and_release() {
    let yaml = render_workflow(CiProvider::GitHub, None, &CiOptions::default()).unwrap();
    assert_valid_yaml(&yaml);

    // Trigger + least-privilege permissions.
    assert!(yaml.contains("tags:\n      - \"v*\""));
    assert!(yaml.contains("workflow_dispatch:"));
    assert!(yaml.contains("permissions:\n  contents: read"));
    assert!(yaml.contains("permissions:\n      contents: write"));

    // Runners & matrix.
    assert!(yaml.contains("os: macos-latest"));
    assert!(yaml.contains("os: ubuntu-latest"));
    assert!(yaml.contains("os: windows-latest"));
    assert!(yaml.contains("cargo install cargo-ship-cli --locked"));
    assert!(yaml.contains("cargo ship build --platform ${{ matrix.platform }}"));

    // Secret documentation + env wiring.
    for secret in [
        "MACOS_SIGNING_IDENTITY",
        "APPLE_ID",
        "APPLE_TEAM_ID",
        "APPLE_APP_PASSWORD",
        "WINDOWS_CERTIFICATE_PATH",
        "WINDOWS_CERTIFICATE_PASSWORD",
        "WINDOWS_CERTIFICATE_THUMBPRINT",
        "WINDOWS_TIMESTAMP_URL",
        "WINDOWS_SIGN_COMMAND",
    ] {
        assert!(yaml.contains(secret), "missing secret {secret} in:\n{yaml}");
    }

    // AppImage FUSE-free env + release upload + checksums + .app ditto zipping.
    assert!(yaml.contains("APPIMAGE_EXTRACT_AND_RUN: \"1\""));
    assert!(yaml.contains("ditto -c -k --keepParent"));
    assert!(yaml.contains("sha256sum * > SHA256SUMS.txt"));
    assert!(yaml.contains("softprops/action-gh-release@v2"));
    assert!(!yaml.contains("desktop-entry.hbs"));
}

#[test]
fn github_workflow_tailors_universal_binary_web_and_pinned_version() {
    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "Order History"
binary-name = "order-history"
version = "1.0.0"
universal-binary = true

[linux]
formats = ["deb", "pacman"]

[web]
use-trunk = false
optimize = false
"#,
    )
    .unwrap();

    let opts = CiOptions {
        cargo_ship_version: Some("0.1.1".into()),
        ..Default::default()
    };

    let yaml = render_workflow(CiProvider::GitHub, Some(&cfg), &opts).unwrap();
    assert_valid_yaml(&yaml);

    assert!(yaml.contains("targets: aarch64-apple-darwin,x86_64-apple-darwin"));
    assert!(yaml.contains("cargo install cargo-ship-cli --version 0.1.1 --locked"));
    assert!(yaml.contains("cargo install wasm-bindgen-cli --locked"));
    assert!(!yaml.contains("cargo install trunk"));
    assert!(!yaml.contains("binaryen"));
    assert!(yaml.contains("order-history-web.tar.gz"));
    // Linux formats only name deb + pacman (no AppImage).
    assert!(!yaml.contains("APPIMAGE_EXTRACT_AND_RUN"));
    assert!(yaml.contains("makepkg"));
}

#[test]
fn gitlab_default_workflow_is_valid_yaml_with_jobs_variables_and_release() {
    let yaml = render_workflow(CiProvider::GitLab, None, &CiOptions::default()).unwrap();
    assert_valid_yaml(&yaml);

    assert!(yaml.contains("stages:\n  - build\n  - release"));
    assert!(yaml.contains("$CI_COMMIT_TAG =~ /^v/"));
    assert!(yaml.contains("build:macos:"));
    assert!(yaml.contains("build:linux:"));
    assert!(yaml.contains("build:windows:"));
    assert!(yaml.contains("release:"));
    assert!(yaml.contains("cargo install cargo-ship-cli --locked"));
    assert!(yaml.contains("cargo ship build --platform linux"));
    assert!(yaml.contains("cargo ship build --platform macos"));
    assert!(yaml.contains("cargo ship build --platform windows"));
    assert!(yaml.contains("APPIMAGE_EXTRACT_AND_RUN: \"1\""));
    assert!(yaml.contains("SHIP_MACOS_SIGNING_IDENTITY"));
    assert!(yaml.contains("SHIP_WINDOWS_CERTIFICATE_PATH"));
    assert!(yaml.contains("release-cli create"));
    assert!(yaml.contains("SHA256SUMS.txt"));
}

#[test]
fn gitlab_workflow_tailors_universal_binary_web_and_single_platform() {
    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "My Cool App"
version = "0.2.0"
universal-binary = true

[web]
use-trunk = true
optimize = true
"#,
    )
    .unwrap();

    let yaml = render_workflow(CiProvider::GitLab, Some(&cfg), &CiOptions::default()).unwrap();
    assert_valid_yaml(&yaml);

    assert!(yaml.contains("rustup target add aarch64-apple-darwin x86_64-apple-darwin"));
    assert!(yaml.contains("build:web:"));
    assert!(yaml.contains("cargo install trunk --locked"));
    assert!(yaml.contains("binaryen"));
    assert!(yaml.contains("my-cool-app-web.tar.gz"));
    assert!(yaml.contains("packages/generic/my-cool-app/"));

    // Explicit platform filter omits macOS and Windows secrets and jobs.
    let linux_only = CiOptions {
        platforms: vec![Platform::Linux],
        ..Default::default()
    };
    let linux_yaml = render_workflow(CiProvider::GitLab, Some(&cfg), &linux_only).unwrap();
    assert_valid_yaml(&linux_yaml);
    assert!(linux_yaml.contains("build:linux:"));
    assert!(!linux_yaml.contains("build:macos:"));
    assert!(!linux_yaml.contains("build:windows:"));
    assert!(!linux_yaml.contains("SHIP_MACOS_SIGNING_IDENTITY"));
}

#[test]
fn write_workflow_creates_parents_refuses_overwrite_and_honors_force() {
    let dir = tempfile::tempdir().unwrap();
    let opts = CiOptions::default();

    let first = write_workflow(CiProvider::GitHub, dir.path(), None, &opts).unwrap();
    assert_eq!(
        first.output_path,
        dir.path().join(".github/workflows/release.yml")
    );
    assert!(first.output_path.is_file());
    assert_eq!(
        std::fs::read_to_string(&first.output_path).unwrap(),
        first.content
    );

    // Second write without --force must fail cleanly.
    let err = write_workflow(CiProvider::GitHub, dir.path(), None, &opts).unwrap_err();
    assert!(err.to_string().contains("already exists"));

    // With --force it overwrites.
    let forced = CiOptions {
        force: true,
        platforms: vec![Platform::Linux],
        ..Default::default()
    };
    let second = write_workflow(CiProvider::GitHub, dir.path(), None, &forced).unwrap();
    assert_eq!(second.platforms, vec![Platform::Linux]);
    assert!(!second.content.contains("macos-latest"));
}

#[test]
fn invalid_ship_version_is_rejected() {
    let mut opts = CiOptions {
        cargo_ship_version: Some("0.1.0; rm -rf /".into()),
        ..Default::default()
    };
    let err = render_workflow(CiProvider::GitHub, None, &opts).unwrap_err();
    assert!(err.to_string().contains("invalid cargo-ship version"));

    opts.cargo_ship_version = Some("--locked".into());
    assert!(render_workflow(CiProvider::GitLab, None, &opts).is_err());
}

/// Syntax-check rendered Ruby code via `/usr/bin/ruby -c` when Ruby is installed.
fn assert_valid_ruby(ruby_code: &str) {
    let mut cmd = Command::new("ruby");
    cmd.args(["-c", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let Ok(mut child) = cmd.spawn() else {
        return;
    };
    use std::io::Write;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(ruby_code.as_bytes())
            .expect("write ruby stdin");
    }
    let output = child.wait_with_output().expect("wait for ruby -c");
    assert!(
        output.status.success(),
        "generated Ruby cask failed syntax check:\nstderr: {}\n---\n{ruby_code}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn github_workflow_emits_macos_ephemeral_keychain_api_key_and_cleanup() {
    let yaml = render_workflow(CiProvider::GitHub, None, &CiOptions::default()).unwrap();
    assert_valid_yaml(&yaml);

    // Ephemeral keychain import + API key decode + always() cleanup.
    assert!(yaml.contains("MACOS_CERTIFICATE_BASE64: ${{ secrets.MACOS_CERTIFICATE_BASE64 }}"));
    assert!(yaml.contains("if: matrix.platform == 'macos' && env.MACOS_CERTIFICATE_BASE64 != ''"));
    assert!(yaml.contains("MACOS_CERTIFICATE_PASSWORD: ${{ secrets.MACOS_CERTIFICATE_PASSWORD }}"));
    assert!(yaml.contains("security create-keychain"));
    assert!(yaml.contains("security import"));
    assert!(yaml.contains("security set-key-partition-list"));
    assert!(yaml.contains("APPLE_API_KEY_BASE64: ${{ secrets.APPLE_API_KEY_BASE64 }}"));
    assert!(yaml.contains("if: matrix.platform == 'macos' && env.APPLE_API_KEY_BASE64 != ''"));
    assert!(yaml.contains("SHIP_APPLE_API_KEY_ID: ${{ secrets.APPLE_API_KEY_ID }}"));
    assert!(yaml.contains("SHIP_APPLE_API_ISSUER: ${{ secrets.APPLE_API_ISSUER }}"));
    assert!(yaml.contains("SHIP_APPLE_API_KEY_PATH:"));
    assert!(yaml.contains("if: always() && matrix.platform == 'macos'"));
    assert!(yaml.contains("security delete-keychain"));

    // Omitting macOS from platforms omits the keychain steps and secrets.
    let linux_only = CiOptions {
        platforms: vec![Platform::Linux],
        ..Default::default()
    };
    let linux_yaml = render_workflow(CiProvider::GitHub, None, &linux_only).unwrap();
    assert_valid_yaml(&linux_yaml);
    assert!(!linux_yaml.contains("MACOS_CERTIFICATE_BASE64"));
    assert!(!linux_yaml.contains("security create-keychain"));
}

#[test]
fn render_homebrew_cask_produces_valid_ruby_with_spaced_names_and_escaping() {
    let sha = "a".repeat(64);
    let spec = HomebrewCaskSpec::new(
        "order-history",
        "1.2.3",
        &sha,
        "https://github.com/acme/order-history/releases/download/v#{version}/Order.History_#{version}_aarch64.dmg",
        "Order History.app",
    )
    .name("Order \"History\" \\ #{evil}")
    .desc("Inspect $orders & #@vars safely")
    .homepage("https://example.com/order-history");

    let rb = render_homebrew_cask(&spec).expect("render cask");
    assert_valid_ruby(&rb);

    assert!(rb.contains("cask \"order-history\" do"));
    assert!(rb.contains("version \"1.2.3\""));
    assert!(rb.contains(&format!("sha256 \"{sha}\"")));
    // `#{version}` stays interpolated in URL, while `#{evil}` and `#@vars` are escaped.
    assert!(rb.contains("v#{version}/Order.History_#{version}_aarch64.dmg"));
    assert!(rb.contains("name \"Order \\\"History\\\" \\\\ \\#{evil}\""));
    assert!(rb.contains("desc \"Inspect $orders & \\#@vars safely\""));
    assert!(rb.contains("app \"Order History.app\""));

    // `:no_check` is supported; invalid sha256 / token / app bundle are rejected.
    let no_check = HomebrewCaskSpec::new(
        "demo",
        "0.1.0",
        ":no_check",
        "https://example.com/demo.dmg",
        "Demo.app",
    );
    let no_check_rb = render_homebrew_cask(&no_check).expect("render :no_check cask");
    assert_valid_ruby(&no_check_rb);
    assert!(no_check_rb.contains("sha256 :no_check"));

    let bad_sha = HomebrewCaskSpec::new("demo", "0.1.0", "not-hex", "https://x/d.dmg", "Demo.app");
    assert!(render_homebrew_cask(&bad_sha).is_err());

    let bad_token =
        HomebrewCaskSpec::new("Bad_Token", "0.1.0", &sha, "https://x/d.dmg", "Demo.app");
    assert!(render_homebrew_cask(&bad_token).is_err());

    let bad_app = HomebrewCaskSpec::new("demo", "0.1.0", &sha, "https://x/d.dmg", "Demo");
    assert!(render_homebrew_cask(&bad_app).is_err());
}

#[test]
fn homebrew_cask_spec_from_config_uses_distribute_homebrew_overrides() {
    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "Order History"
binary-name = "order-history"
version = "0.5.0"
description = "Inspect orders"
homepage = "https://example.com"

[distribute.homebrew]
tap = "acme/homebrew-tap"
token = "order-hist"
cask-name = "Order History Pro"
"#,
    )
    .unwrap();

    let sha = "0123456789abcdef".repeat(4);
    let spec = HomebrewCaskSpec::from_config(
        &cfg,
        "https://github.com/acme/order-history/releases/download/v#{version}/Order.History.dmg",
        &sha,
    );
    assert_eq!(spec.token, "order-hist");
    assert_eq!(spec.name, "Order History Pro");
    assert_eq!(spec.app_bundle, "Order History.app");
    let rb = render_homebrew_cask(&spec).unwrap();
    assert_valid_ruby(&rb);
}

#[test]
fn github_workflow_emits_homebrew_job_only_when_configured_and_dmg_produced() {
    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "Order History"
binary-name = "order-history"
version = "1.0.0"
description = "Order viewer"
homepage = "https://example.com/order-history"
formats = ["app", "dmg", "deb"]

[distribute.homebrew]
tap = "acme/homebrew-tap"
commit-message = "chore(cask): update {token} to {version}"
"#,
    )
    .unwrap();

    let yaml = render_workflow(CiProvider::GitHub, Some(&cfg), &CiOptions::default()).unwrap();
    assert_valid_yaml(&yaml);

    assert!(yaml.contains("HOMEBREW_TAP_TOKEN"));
    assert!(yaml.contains("homebrew:\n    name: Publish Homebrew Cask"));
    assert!(yaml.contains("needs: [release]"));
    assert!(yaml.contains("repository: acme/homebrew-tap"));
    assert!(yaml.contains("Casks/order-history.rb"));
    assert!(yaml.contains("cask \"order-history\" do"));
    assert!(yaml.contains("app \"Order History.app\""));
    assert!(yaml.contains("git commit -m \"chore(cask): update order-history to ${VERSION}\""));

    // `--homebrew-tap` CLI option overrides `[distribute.homebrew].tap`.
    let override_opts = CiOptions {
        homebrew_tap: Some("other-org/homebrew-tools".into()),
        ..Default::default()
    };
    let overridden = render_workflow(CiProvider::GitHub, Some(&cfg), &override_opts).unwrap();
    assert_valid_yaml(&overridden);
    assert!(overridden.contains("repository: other-org/homebrew-tools"));

    // When macOS only produces `.app` (no `.dmg`), the homebrew job is omitted.
    let app_only: ShipConfig = toml::from_str(
        r#"
[package]
name = "Order History"
version = "1.0.0"

[macos]
formats = ["app"]

[distribute.homebrew]
tap = "acme/homebrew-tap"
"#,
    )
    .unwrap();
    let no_dmg_yaml =
        render_workflow(CiProvider::GitHub, Some(&app_only), &CiOptions::default()).unwrap();
    assert_valid_yaml(&no_dmg_yaml);
    assert!(!no_dmg_yaml.contains("Publish Homebrew Cask"));

    // Invalid tap slug is rejected cleanly.
    let bad_opts = CiOptions {
        homebrew_tap: Some("not-a-valid-tap".into()),
        ..Default::default()
    };
    assert!(render_workflow(CiProvider::GitHub, None, &bad_opts).is_err());
}

#[test]
fn github_and_gitlab_workflows_stage_rpm_artifacts_without_appimage_env_when_rpm_only() {
    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "fedora-tool"
version = "1.0.0"

[linux]
formats = ["rpm"]
"#,
    )
    .unwrap();

    let opts = CiOptions {
        platforms: vec![Platform::Linux],
        ..Default::default()
    };

    let gh = render_workflow(CiProvider::GitHub, Some(&cfg), &opts).unwrap();
    assert_valid_yaml(&gh);
    assert!(gh.contains("target/ship/*.rpm"), "{gh}");
    assert!(!gh.contains("APPIMAGE_EXTRACT_AND_RUN"), "{gh}");

    let gl = render_workflow(CiProvider::GitLab, Some(&cfg), &opts).unwrap();
    assert_valid_yaml(&gl);
    assert!(gl.contains("target/ship/*.rpm"), "{gl}");
    assert!(!gl.contains("APPIMAGE_EXTRACT_AND_RUN"), "{gl}");
}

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

use super::*;

#[test]
fn artifact_size_bytes_returns_regular_file_length() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("app.dmg");
    fs::write(&file, vec![0u8; 1234]).unwrap();

    assert_eq!(artifact_size_bytes(&file).unwrap(), 1234);
}

#[test]
fn artifact_size_bytes_sums_nested_bundle_directory() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("Music Visualizer.app");
    let macos = app.join("Contents").join("MacOS");
    let resources = app.join("Contents").join("Resources");
    fs::create_dir_all(&macos).unwrap();
    fs::create_dir_all(&resources).unwrap();

    fs::write(app.join("Contents").join("Info.plist"), vec![0u8; 100]).unwrap();
    fs::write(macos.join("music-visualizer"), vec![0u8; 250]).unwrap();
    fs::write(resources.join("icon.icns"), vec![0u8; 50]).unwrap();

    assert_eq!(artifact_size_bytes(&app).unwrap(), 400);
}

#[cfg(unix)]
#[test]
fn dir_size_bytes_skips_symlinks_without_double_counting_or_looping() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let real_file = dir.path().join("binary");
    fs::write(&real_file, vec![0u8; 300]).unwrap();

    // Symlink to an existing file (must not double-count) and cyclic dir symlink.
    symlink(&real_file, dir.path().join("binary-link")).unwrap();
    symlink(dir.path(), dir.path().join("self-loop")).unwrap();

    assert_eq!(dir_size_bytes(dir.path()).unwrap(), 300);
}

#[test]
fn format_dry_run_and_package_output_display() {
    let steps = vec![
        PipelineStep {
            stage: Stage::Compile,
            description: "Compile with cargo build".into(),
            hooks_after: vec!["scripts/post.sh".into()],
        },
        PipelineStep {
            stage: Stage::Icons,
            description: "Generate icons".into(),
            hooks_after: Vec::new(),
        },
    ];
    let rendered = format_dry_run(Platform::Macos, &steps);
    assert_eq!(
        rendered,
        "Pipeline steps for macos:\n  Compiling — Compile with cargo build\n    hook: scripts/post.sh\n  Generating icons — Generate icons"
    );

    let output = PackageOutput {
        path: PathBuf::from("/tmp/App.dmg"),
        format: "Dmg".into(),
        platform: Platform::Macos,
        size_bytes: 2 * 1_048_576,
    };
    assert_eq!(output.to_string(), "/tmp/App.dmg (Dmg) — 2.0 MB");
}

#[test]
fn pipeline_overrides_update_dry_run_and_validate_formats() {
    let config: ShipConfig = toml::from_str(
        r#"
[package]
name = "Demo"
version = "1.0.0"
universal-binary = true
formats = ["app", "dmg"]
"#,
    )
    .unwrap();

    let pipeline = ShipPipeline::new(config)
        .formats(["app"])
        .no_universal(true)
        .no_sign(true)
        .profile("dist")
        .target("x86_64-apple-darwin")
        .output_dir("custom-out")
        .checksums(true);

    let steps = pipeline.dry_run(Platform::Macos);
    assert!(steps[0].description.contains("--profile dist"));
    assert!(
        steps[0]
            .description
            .contains("--target x86_64-apple-darwin")
    );
    assert!(!steps[0].description.contains("universal"));
    assert!(steps[2].description.contains("app"));
    assert!(!steps[2].description.contains("dmg"));
    assert!(steps[3].description.contains("--no-sign"));
    assert!(steps[4].description.contains("custom-out"));
    assert!(steps[4].description.contains("SHA256SUMS.txt"));

    // `--format` is rejected for Platform::Web.
    let err = pipeline.effective_config(Platform::Web).unwrap_err();
    assert!(err.to_string().contains("web"));
}

#[test]
fn write_checksums_hashes_files_and_bundle_dirs_deterministically() {
    let dir = tempfile::tempdir().unwrap();
    let out_dir = dir.path();

    let dmg = out_dir.join("Demo_1.0.0.dmg");
    fs::write(&dmg, b"dmg-payload").unwrap();

    let app = out_dir.join("Demo.app");
    fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    fs::write(app.join("Contents/Info.plist"), b"<plist/>").unwrap();
    fs::write(app.join("Contents/MacOS/demo"), b"elf-or-macho").unwrap();

    let inputs = vec![
        PackageOutput {
            path: dmg,
            format: "Dmg".into(),
            platform: Platform::Macos,
            size_bytes: 11,
        },
        PackageOutput {
            path: app,
            format: "App".into(),
            platform: Platform::Macos,
            size_bytes: 20,
        },
    ];

    let sums = write_checksums(out_dir, &inputs, Platform::Macos, &None).unwrap();
    assert_eq!(sums.path, out_dir.join("SHA256SUMS.txt"));
    assert_eq!(sums.format, "sha256sums");

    let text = fs::read_to_string(&sums.path).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "expected 3 checksummed files:\n{text}");
    assert!(lines[0].ends_with("  Demo.app/Contents/Info.plist"));
    assert!(lines[1].ends_with("  Demo.app/Contents/MacOS/demo"));
    assert!(lines[2].ends_with("  Demo_1.0.0.dmg"));

    // Verify exact SHA-256 of `b"dmg-payload"`.
    let mut hasher = Sha256::new();
    hasher.update(b"dmg-payload");
    let expected_hex = hex::encode(hasher.finalize());
    assert_eq!(lines[2], format!("{expected_hex}  Demo_1.0.0.dmg"));
}

#[test]
fn macos_dry_run_reflects_separated_app_sign_and_dmg_stages() {
    let signed_both: ShipConfig = toml::from_str(
        r#"
[package]
name = "Demo"
version = "1.0.0"

[macos]
formats = ["app", "dmg"]
signing-identity = "Developer ID Application: Acme"
api-key-path = "keys/AuthKey.p8"
api-key-id = "KEY123"
api-issuer = "00000000-0000-0000-0000-000000000001"

[hooks.macos]
post-bundle = ["scripts/add-helper.sh"]
post-sign = ["scripts/verify-sign.sh"]
post-package = ["scripts/upload.sh"]
"#,
    )
    .unwrap();

    let steps = ShipPipeline::new(signed_both.clone()).dry_run(Platform::Macos);
    assert_eq!(steps.len(), 5);
    assert!(
        steps[2].description.contains(".app"),
        "{}",
        steps[2].description
    );
    assert!(
        !steps[2].description.contains(".dmg"),
        "{}",
        steps[2].description
    );
    assert_eq!(steps[2].hooks_after, vec!["scripts/add-helper.sh"]);

    assert!(
        steps[3].description.contains("codesign"),
        "{}",
        steps[3].description
    );
    assert!(
        steps[3].description.contains("notarytool"),
        "{}",
        steps[3].description
    );
    assert_eq!(steps[3].hooks_after, vec!["scripts/verify-sign.sh"]);

    assert!(
        steps[4].description.contains(".dmg"),
        "{}",
        steps[4].description
    );
    assert!(
        steps[4].description.contains("signed + notarized"),
        "{}",
        steps[4].description
    );
    assert_eq!(steps[4].hooks_after, vec!["scripts/upload.sh"]);

    // `--no-sign` disables signing/notarization in both Sign and Package stages.
    let unsigned_steps = ShipPipeline::new(signed_both)
        .no_sign(true)
        .dry_run(Platform::Macos);
    assert!(unsigned_steps[3].description.contains("--no-sign"));
    assert!(unsigned_steps[4].description.contains(".dmg"));
    assert!(!unsigned_steps[4].description.contains("signed"));

    // `.dmg`-only builds an intermediate `.app` in Bundle and removes it in Package.
    let dmg_only: ShipConfig = toml::from_str(
        r#"
[package]
name = "Demo"
version = "1.0.0"

[macos]
formats = ["dmg"]
signing-identity = "-"
"#,
    )
    .unwrap();
    let dmg_steps = ShipPipeline::new(dmg_only).dry_run(Platform::Macos);
    assert!(
        dmg_steps[2].description.contains("intermediate"),
        "{}",
        dmg_steps[2].description
    );
    assert!(
        dmg_steps[3].description.contains("codesign"),
        "{}",
        dmg_steps[3].description
    );
    assert!(
        dmg_steps[4]
            .description
            .contains("removes intermediate .app"),
        "{}",
        dmg_steps[4].description
    );

    // `.app`-only skips `.dmg` creation in Package.
    let app_only: ShipConfig = toml::from_str(
        r#"
[package]
name = "Demo"
version = "1.0.0"

[macos]
formats = ["app"]
"#,
    )
    .unwrap();
    let app_steps = ShipPipeline::new(app_only).dry_run(Platform::Macos);
    assert!(app_steps[2].description.contains(".app"));
    assert!(app_steps[4].description.contains("Finalize macOS .app"));
    assert!(!app_steps[4].description.contains(".dmg"));
}

#[test]
fn pipeline_include_legal_notices_override_updates_effective_config() {
    let base: ShipConfig =
        toml::from_str("[package]\nname = \"demo\"\nversion = \"1.0.0\"\n").unwrap();
    let default_eff = ShipPipeline::new(base.clone())
        .effective_config(Platform::Macos)
        .unwrap();
    assert!(default_eff.include_legal_notices());

    let disabled_eff = ShipPipeline::new(base.clone())
        .include_legal_notices(false)
        .effective_config(Platform::Macos)
        .unwrap();
    assert!(!disabled_eff.include_legal_notices());

    let reenabled_eff = ShipPipeline::new(disabled_eff)
        .include_legal_notices(true)
        .effective_config(Platform::Web)
        .unwrap();
    assert!(reenabled_eff.include_legal_notices());
}

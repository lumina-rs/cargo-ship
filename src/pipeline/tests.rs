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

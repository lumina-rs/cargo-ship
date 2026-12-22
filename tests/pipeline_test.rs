//! Integration tests for the `cargo-ship` build and bundling pipeline.

use cargo_ship::config::{Platform, ShipConfig};
use cargo_ship::pipeline::ShipPipeline;

fn minimal_config() -> ShipConfig {
    toml::from_str(
        r#"
[package]
name = "test-app"
version = "0.1.0"
"#,
    )
    .expect("parse minimal config")
}

fn full_config() -> ShipConfig {
    toml::from_str(
        r#"
[package]
name = "my-app"
version = "1.0.0"
identifier = "com.example.my-app"
universal-binary = true
formats = ["app", "dmg"]

[hooks]
post-compile = ["scripts/version.sh"]
pre-bundle = ["scripts/strip.sh"]
post-bundle = ["scripts/validate.sh"]

[hooks.macos]
post-bundle = ["scripts/macos-fixup.sh"]
"#,
    )
    .expect("parse full config")
}

// -- Dry-run tests (no side effects) --

#[test]
fn dry_run_returns_all_stages() {
    let config = minimal_config();
    let pipeline = ShipPipeline::new(config);
    let steps = pipeline.dry_run(Platform::Macos);
    assert_eq!(steps.len(), 5);
    assert_eq!(steps[0].stage, cargo_ship::pipeline::Stage::Compile);
    assert_eq!(steps[1].stage, cargo_ship::pipeline::Stage::Icons);
    assert_eq!(steps[2].stage, cargo_ship::pipeline::Stage::Bundle);
    assert_eq!(steps[3].stage, cargo_ship::pipeline::Stage::Sign);
    assert_eq!(steps[4].stage, cargo_ship::pipeline::Stage::Package);
}

#[test]
fn dry_run_includes_hooks() {
    let config = full_config();
    let pipeline = ShipPipeline::new(config);
    let steps = pipeline.dry_run(Platform::Linux);

    // Compile stage should have post-compile hooks
    assert_eq!(steps[0].hooks_after, vec!["scripts/version.sh"]);
    // Bundle stage should have cross-platform post-bundle hooks (Linux, no override)
    assert_eq!(steps[2].hooks_after, vec!["scripts/validate.sh"]);
}

#[test]
fn dry_run_uses_platform_specific_hooks() {
    let config = full_config();
    let pipeline = ShipPipeline::new(config);
    let steps = pipeline.dry_run(Platform::Macos);

    // Bundle stage should have macOS-specific post-bundle hook
    assert_eq!(steps[2].hooks_after, vec!["scripts/macos-fixup.sh"]);
}

#[test]
fn dry_run_with_no_hooks() {
    let config = minimal_config();
    let pipeline = ShipPipeline::new(config);
    let steps = pipeline.dry_run(Platform::Windows);

    for step in &steps {
        assert!(step.hooks_after.is_empty());
    }
}

// -- Config loading integration tests --

#[test]
fn config_from_toml_string() {
    let toml_str = r#"
[package]
name = "integration-test"
version = "2.0.0"

[macos]
minimum-system-version = "13.0"
category = "public.app-category.utilities"
"#;
    let config: ShipConfig = toml::from_str(toml_str).expect("parse");
    let pipeline = ShipPipeline::new(config);
    let steps = pipeline.dry_run(Platform::Macos);
    assert_eq!(steps.len(), 5);
}

// -- Error propagation --

#[test]
fn pipeline_run_returns_compile_error_without_cargo_project() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config = minimal_config();
    let pipeline = ShipPipeline::new(config).project_dir(dir.path());
    // Running in a directory with no Cargo.toml should fail at compilation
    let result = pipeline.run(Platform::Macos);
    assert!(result.is_err(), "run() should fail without a Cargo project");
}

// -- Hook validation integration --

#[test]
fn validate_hooks_with_valid_scripts() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let scripts_dir = dir.path().join("scripts");
    std::fs::create_dir_all(&scripts_dir).expect("create scripts dir");
    std::fs::write(scripts_dir.join("build.sh"), "#!/bin/sh\necho ok").expect("write");

    let config: ShipConfig = toml::from_str(
        r#"
[package]
name = "test"
version = "0.1.0"

[hooks]
post-compile = ["scripts/build.sh"]
"#,
    )
    .expect("parse");

    let result = cargo_ship::config::validate_all_hook_paths(&config, dir.path());
    assert!(result.is_ok());
}

#[test]
fn validate_hooks_rejects_missing_script() {
    let dir = tempfile::tempdir().expect("create temp dir");

    let config: ShipConfig = toml::from_str(
        r#"
[package]
name = "test"
version = "0.1.0"

[hooks]
post-compile = ["scripts/nonexistent.sh"]
"#,
    )
    .expect("parse");

    let result = cargo_ship::config::validate_all_hook_paths(&config, dir.path());
    assert!(result.is_err());
}

// -- Streaming output, cancellation, optional icons, binary_name --

#[test]
fn pipeline_run_honors_cancel_token_before_compile() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let token = cargo_ship::pipeline::CancelToken::new();
    token.cancel();

    let err = ShipPipeline::new(minimal_config())
        .project_dir(dir.path())
        .cancel_token(token)
        .run(Platform::host())
        .expect_err("cancelled pipeline must fail");

    assert!(matches!(err, cargo_ship::error::ShipError::Cancelled));
}

#[test]
fn pipeline_streams_cargo_stderr_to_output_events() {
    use std::sync::{Arc, Mutex};

    let dir = tempfile::tempdir().expect("create temp dir");
    let lines: Arc<Mutex<Vec<(String, bool)>>> = Arc::new(Mutex::new(Vec::new()));
    let lines_cb = Arc::clone(&lines);

    // Linux's default format set includes AppImage, which requires an icon;
    // pick a format that builds without one so the test reaches compilation.
    let mut config = minimal_config();
    let mut linux = cargo_ship::config::LinuxConfig::default();
    linux.formats = vec!["deb".into()];
    config.linux = Some(linux);

    let err = ShipPipeline::new(config)
        .project_dir(dir.path())
        .on_progress(move |ev| {
            if let cargo_ship::pipeline::PipelineEvent::Output { line, is_stderr } = ev {
                lines_cb.lock().expect("lock").push((line, is_stderr));
            }
        })
        .run(Platform::host())
        .expect_err("missing Cargo.toml should fail");

    assert!(matches!(err, cargo_ship::error::ShipError::Compile { .. }));
    let captured = lines.lock().expect("lock");
    assert!(
        captured
            .iter()
            .any(|(line, is_stderr)| *is_stderr && line.contains("Cargo.toml")),
        "expected cargo's stderr line about Cargo.toml in PipelineEvent::Output, got: {captured:?}"
    );
}

#[test]
#[cfg(target_os = "macos")]
fn macos_app_builds_without_icon_and_with_spaced_display_name() {
    use std::sync::{Arc, Mutex};

    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path().canonicalize().expect("canonicalize temp dir");
    let root = root.as_path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"order-history\"\nversion = \"0.2.0\"\nedition = \"2024\"\n\n[workspace]\n",
    )
    .expect("write Cargo.toml");
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");

    let config: ShipConfig = toml::from_str(
        r#"
[package]
name = "Order History"
binary-name = "order-history"
version = "0.2.0"
identifier = "com.example.order-history"
formats = ["app"]
"#,
    )
    .expect("parse ShipConfig");

    let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let warnings_cb = Arc::clone(&warnings);
    let stderr_lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let stderr_cb = Arc::clone(&stderr_lines);

    let outputs = ShipPipeline::new(config)
        .project_dir(root)
        .on_progress(move |ev| match ev {
            cargo_ship::pipeline::PipelineEvent::Warning { message } => {
                warnings_cb.lock().expect("lock").push(message);
            }
            cargo_ship::pipeline::PipelineEvent::Output { line, is_stderr } if is_stderr => {
                stderr_cb.lock().expect("lock").push(line);
            }
            _ => {}
        })
        .run(Platform::Macos)
        .expect("iconless macOS .app with spaced display name should build");

    assert_eq!(outputs.len(), 1);
    let app_path = &outputs[0].path;
    assert!(
        app_path.ends_with("Order History.app"),
        "unexpected bundle path: {}",
        app_path.display()
    );
    assert!(
        app_path.join("Contents/MacOS/order-history").exists(),
        "expected compiled binary inside .app bundle"
    );
    assert!(
        !warnings.lock().expect("lock").is_empty(),
        "expected iconless warning"
    );
    assert!(
        stderr_lines
            .lock()
            .expect("lock")
            .iter()
            .any(|l| l.contains("Compiling") || l.contains("Finished")),
        "expected streamed cargo output lines"
    );
}

// -- Web/WASM + PWA pipeline integration tests --

#[test]
fn dry_run_web_describes_trunk_and_manual_modes() {
    let dir = tempfile::tempdir().expect("create temp dir");

    // Manual mode (no index.html) with service worker enabled.
    let manual_cfg: ShipConfig = toml::from_str(
        r##"
[package]
name = "Order History"
binary-name = "order-history"
version = "0.2.0"

[web]
service-worker = true
display-mode = "standalone"
theme-color = "#0f172a"
"##,
    )
    .expect("parse web config");

    let steps = ShipPipeline::new(manual_cfg)
        .project_dir(dir.path())
        .dry_run(Platform::Web);

    assert_eq!(steps.len(), 5);
    assert_eq!(steps[0].stage, cargo_ship::pipeline::Stage::Compile);
    assert!(steps[0].description.contains("wasm-bindgen"));
    assert!(steps[0].description.contains("wasm-opt"));
    assert_eq!(steps[1].stage, cargo_ship::pipeline::Stage::Icons);
    assert!(steps[1].description.contains("192x192"));
    assert_eq!(steps[2].stage, cargo_ship::pipeline::Stage::Bundle);
    assert!(steps[2].description.contains("manifest.json"));
    assert!(steps[2].description.contains("sw.js"));
    assert_eq!(steps[3].stage, cargo_ship::pipeline::Stage::Sign);
    assert!(
        steps[3]
            .description
            .to_ascii_lowercase()
            .contains("skipped")
    );
    assert_eq!(steps[4].stage, cargo_ship::pipeline::Stage::Package);
    assert!(steps[4].description.contains("ship"));
    assert!(steps[4].description.contains("web"));

    // Trunk mode auto-detected via index.html with data-trunk.
    std::fs::write(
        dir.path().join("index.html"),
        "<!DOCTYPE html><html><head><link data-trunk rel=\"rust\" /></head></html>",
    )
    .expect("write index.html");

    let trunk_cfg = minimal_config();
    let trunk_steps = ShipPipeline::new(trunk_cfg)
        .project_dir(dir.path())
        .dry_run(Platform::Web);
    assert!(trunk_steps[0].description.contains("trunk"));
    assert!(!trunk_steps[2].description.contains("sw.js"));
}

#[test]
fn pipeline_run_web_honors_cancel_token() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let token = cargo_ship::pipeline::CancelToken::new();
    token.cancel();

    // Even when package.formats names desktop formats, Platform::Web validation succeeds
    // and cancellation is observed before compilation starts.
    let err = ShipPipeline::new(full_config())
        .project_dir(dir.path())
        .cancel_token(token)
        .run(Platform::Web)
        .expect_err("cancelled web pipeline must fail");

    assert!(matches!(err, cargo_ship::error::ShipError::Cancelled));
}

// -- Cargo.toml [package.metadata.ship], associations, and CLI CI workflows --

#[test]
#[cfg(target_os = "macos")]
fn macos_app_from_cargo_metadata_emits_document_and_url_types_in_info_plist() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path().canonicalize().expect("canonicalize temp dir");
    let root = root.as_path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("Cargo.toml"),
        r#"[package]
name = "order-history"
version = "0.5.0"
edition = "2024"
description = "Order inspection tool"

[workspace]

[package.metadata.ship]
name = "Order History"
identifier = "com.example.order-history"
formats = ["app"]

[[package.metadata.ship.file-associations]]
extensions = ["ord"]
mime-type = "application/x-order-history"
name = "Order File"
role = "viewer"

[[package.metadata.ship.deep-link-protocols]]
schemes = ["order-history"]
name = "Order History URL"
role = "editor"
"#,
    )
    .expect("write Cargo.toml");
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");

    let config = ShipConfig::load_from_dir(root).expect("load [package.metadata.ship]");
    assert_eq!(config.package.name, "Order History");
    assert_eq!(config.package.binary_name(), "order-history");

    let outputs = ShipPipeline::new(config)
        .project_dir(root)
        .run(Platform::Macos)
        .expect("macOS .app from Cargo.toml metadata should build");

    assert_eq!(outputs.len(), 1);
    let plist_path = outputs[0].path.join("Contents/Info.plist");
    let plist_text = std::fs::read_to_string(&plist_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", plist_path.display()));

    assert!(
        plist_text.contains("CFBundleDocumentTypes"),
        "missing CFBundleDocumentTypes in Info.plist:\n{plist_text}"
    );
    assert!(
        plist_text.contains("<string>ord</string>"),
        "missing file extension in Info.plist:\n{plist_text}"
    );
    assert!(
        plist_text.contains("<string>Order File</string>"),
        "missing CFBundleTypeName in Info.plist:\n{plist_text}"
    );
    assert!(
        plist_text.contains("<string>Viewer</string>"),
        "missing CFBundleTypeRole in Info.plist:\n{plist_text}"
    );
    assert!(
        plist_text.contains("CFBundleURLTypes"),
        "missing CFBundleURLTypes in Info.plist:\n{plist_text}"
    );
    assert!(
        plist_text.contains("<string>order-history</string>"),
        "missing URL scheme in Info.plist:\n{plist_text}"
    );
    assert!(
        plist_text.contains("<string>Order History URL</string>"),
        "missing CFBundleURLName in Info.plist:\n{plist_text}"
    );
}

#[test]
#[cfg(feature = "cli")]
fn cli_ci_dry_run_and_doctor_work_with_cargo_metadata() {
    use std::process::Command;

    let bin = env!("CARGO_BIN_EXE_cargo-ship");
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    std::fs::write(
        root.join("Cargo.toml"),
        r#"[package]
name = "meta-cli-demo"
version = "0.3.0"
edition = "2024"

[workspace]

[package.metadata.ship]
name = "Meta CLI Demo"
identifier = "com.example.meta-cli-demo"
universal-binary = true
formats = ["app", "dmg", "deb"]

[package.metadata.ship.web]
use-trunk = true
"#,
    )
    .expect("write Cargo.toml");

    // 1. `cargo ship dry-run -d <root>` loads `[package.metadata.ship]` with no Ship.toml.
    let dry_run = Command::new(bin)
        .args(["ship", "dry-run", "-d"])
        .arg(root)
        .output()
        .expect("run cargo-ship dry-run");
    assert!(
        dry_run.status.success(),
        "dry-run failed: {}",
        String::from_utf8_lossy(&dry_run.stderr)
    );

    // 2. `cargo ship doctor -d <root>` loads `[package.metadata.ship]` without error.
    let doctor = Command::new(bin)
        .args(["ship", "doctor", "-d"])
        .arg(root)
        .output()
        .expect("run cargo-ship doctor");
    assert!(
        doctor.status.success(),
        "doctor failed: {}",
        String::from_utf8_lossy(&doctor.stderr)
    );

    // 3. `cargo ship ci github -d <root>` writes `.github/workflows/release.yml` tailored to metadata.
    let ci_gh = Command::new(bin)
        .args(["ship", "ci", "github", "-d"])
        .arg(root)
        .output()
        .expect("run cargo-ship ci github");
    assert!(
        ci_gh.status.success(),
        "ci github failed: {}",
        String::from_utf8_lossy(&ci_gh.stderr)
    );
    let gh_path = root.join(".github/workflows/release.yml");
    let gh_yaml = std::fs::read_to_string(&gh_path).expect("read release.yml");
    assert!(gh_yaml.contains("aarch64-apple-darwin,x86_64-apple-darwin"));
    assert!(gh_yaml.contains("meta-cli-demo-web.tar.gz"));
    // package.formats has only app/dmg/deb, so Windows was inferred out.
    assert!(!gh_yaml.contains("windows-latest"));

    // 4. Re-running without `--force` fails cleanly; with `--force --platforms linux` overwrites.
    let ci_dup = Command::new(bin)
        .args(["ship", "ci", "github", "-d"])
        .arg(root)
        .output()
        .expect("run duplicate ci github");
    assert!(!ci_dup.status.success());
    assert!(String::from_utf8_lossy(&ci_dup.stderr).contains("already exists"));

    let ci_force = Command::new(bin)
        .args([
            "ship",
            "ci",
            "github",
            "--force",
            "--platforms",
            "linux",
            "-d",
        ])
        .arg(root)
        .output()
        .expect("run forced ci github");
    assert!(ci_force.status.success());
    let forced_yaml = std::fs::read_to_string(&gh_path).expect("read overwritten release.yml");
    assert!(!forced_yaml.contains("macos-latest"));
    assert!(forced_yaml.contains("ubuntu-latest"));

    // 5. `cargo ship ci gitlab --stdout -d <root>` prints YAML without creating `.gitlab-ci.yml`.
    let ci_gl = Command::new(bin)
        .args(["ship", "ci", "gitlab", "--stdout", "-d"])
        .arg(root)
        .output()
        .expect("run ci gitlab --stdout");
    assert!(
        ci_gl.status.success(),
        "ci gitlab failed: {}",
        String::from_utf8_lossy(&ci_gl.stderr)
    );
    let gl_yaml = String::from_utf8_lossy(&ci_gl.stdout);
    assert!(gl_yaml.contains("build:macos:"));
    assert!(gl_yaml.contains("build:linux:"));
    assert!(gl_yaml.contains("build:web:"));
    assert!(!root.join(".gitlab-ci.yml").exists());

    // 6. `cargo ship dry-run` accepts build override flags and reflects them in output.
    let dry_override = Command::new(bin)
        .args([
            "ship",
            "dry-run",
            "--platform",
            "macos",
            "--format",
            "app",
            "--no-universal",
            "--no-sign",
            "--profile",
            "dist",
            "--target",
            "aarch64-apple-darwin",
            "--output-dir",
            "dist-out",
            "--checksums",
            "-d",
        ])
        .arg(root)
        .output()
        .expect("run cargo-ship dry-run with overrides");
    assert!(
        dry_override.status.success(),
        "dry-run with overrides failed: {}",
        String::from_utf8_lossy(&dry_override.stderr)
    );
    let dry_stdout = String::from_utf8_lossy(&dry_override.stdout);
    assert!(dry_stdout.contains("--profile dist"), "{dry_stdout}");
    assert!(
        dry_stdout.contains("--target aarch64-apple-darwin"),
        "{dry_stdout}"
    );
    assert!(dry_stdout.contains("--no-sign"), "{dry_stdout}");
    assert!(dry_stdout.contains("dist-out"), "{dry_stdout}");
    assert!(dry_stdout.contains("SHA256SUMS.txt"), "{dry_stdout}");

    // 7. `cargo ship ci github --homebrew-tap ... --stdout` emits the homebrew job.
    let ci_hb = Command::new(bin)
        .args([
            "ship",
            "ci",
            "github",
            "--homebrew-tap",
            "acme/homebrew-tap",
            "--stdout",
            "-d",
        ])
        .arg(root)
        .output()
        .expect("run ci github --homebrew-tap");
    assert!(
        ci_hb.status.success(),
        "ci github --homebrew-tap failed: {}",
        String::from_utf8_lossy(&ci_hb.stderr)
    );
    let hb_yaml = String::from_utf8_lossy(&ci_hb.stdout);
    assert!(hb_yaml.contains("Publish Homebrew Cask"));
    assert!(hb_yaml.contains("repository: acme/homebrew-tap"));
}

#[test]
#[cfg(target_os = "macos")]
fn macos_app_merges_info_plist_inherits_version_and_writes_checksums_to_custom_output_dir() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path().canonicalize().expect("canonicalize temp dir");
    let root = root.as_path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::create_dir_all(root.join("assets")).expect("create assets");
    std::fs::write(
        root.join("Cargo.toml"),
        r#"[package]
name = "plist-demo"
version = "0.7.0"
edition = "2024"

[workspace]
"#,
    )
    .expect("write Cargo.toml");
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");
    std::fs::write(
        root.join("assets/Info.extra.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>NSCameraUsageDescription</key>
    <string>Used for preview capture</string>
</dict>
</plist>
"#,
    )
    .expect("write extra Info.plist");

    // Standalone Ship.toml omitting version & binary-name.
    std::fs::write(
        root.join("Ship.toml"),
        r#"[package]
name = "Plist Demo"
identifier = "com.example.plist-demo"
universal-binary = true
formats = ["app", "dmg"]

[macos]
info-plist = "assets/Info.extra.plist"
background-app = true
"#,
    )
    .expect("write Ship.toml");

    let config = ShipConfig::load_from_dir(root).expect("load Ship.toml");
    assert_eq!(config.package.version, "0.7.0");
    assert_eq!(config.package.binary_name(), "plist-demo");

    let custom_out = root.join("custom-dist");
    let outputs = ShipPipeline::new(config)
        .project_dir(root)
        .formats(["app"])
        .no_universal(true)
        .no_sign(true)
        .output_dir(&custom_out)
        .checksums(true)
        .run(Platform::Macos)
        .expect("macOS .app with Info.plist extras, custom output-dir, and checksums");

    assert_eq!(
        outputs.len(),
        2,
        "expected .app + SHA256SUMS.txt: {outputs:?}"
    );
    let app_path = custom_out.join("Plist Demo.app");
    assert!(app_path.is_dir(), "expected .app at {}", app_path.display());

    let plist_text = std::fs::read_to_string(app_path.join("Contents/Info.plist"))
        .expect("read merged Info.plist");
    assert!(
        plist_text.contains("<key>NSCameraUsageDescription</key>"),
        "missing custom Info.plist key:\n{plist_text}"
    );
    assert!(
        plist_text.contains("<string>Used for preview capture</string>"),
        "missing custom Info.plist value:\n{plist_text}"
    );
    assert!(
        plist_text.contains("<key>LSUIElement</key>"),
        "missing LSUIElement from background-app:\n{plist_text}"
    );

    let sums_path = custom_out.join("SHA256SUMS.txt");
    let sums_text = std::fs::read_to_string(&sums_path).expect("read SHA256SUMS.txt");
    assert!(
        sums_text.contains("Plist Demo.app/Contents/Info.plist"),
        "expected Info.plist in SHA256SUMS.txt:\n{sums_text}"
    );
    assert!(
        sums_text.contains("Plist Demo.app/Contents/MacOS/plist-demo"),
        "expected binary in SHA256SUMS.txt:\n{sums_text}"
    );

    // Verify `shasum -a 256 -c SHA256SUMS.txt` validates every line cleanly.
    let verify = std::process::Command::new("shasum")
        .args(["-a", "256", "-c", "SHA256SUMS.txt"])
        .current_dir(&custom_out)
        .output()
        .expect("run shasum -c");
    assert!(
        verify.status.success(),
        "shasum -c failed:\nstdout: {}\nstderr: {}\nSHA256SUMS.txt:\n{sums_text}",
        String::from_utf8_lossy(&verify.stdout),
        String::from_utf8_lossy(&verify.stderr),
    );
}

#[test]
#[cfg(target_os = "macos")]
fn macos_stage_separation_hooks_fire_at_real_bundle_sign_and_package_boundaries() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path().canonicalize().expect("canonicalize temp dir");
    let root = root.as_path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"stage-demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n",
    )
    .expect("write Cargo.toml");
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");

    let log_file = root.join("hook-order.log");
    let log_str = log_file.display().to_string();

    // 1. Ad-hoc signed `.app` build: `post-bundle` modifies the unsigned `.app`
    // (adding a resource + a Mach-O helper binary), `Stage::Sign` signs the
    // modified bundle inside-out, `post-sign` verifies the signature, and
    // `post-package` receives `$SHIP_PACKAGE_PATH`.
    let signed_cfg: ShipConfig = toml::from_str(&format!(
        r#"
[package]
name = "Stage Demo"
binary-name = "stage-demo"
version = "0.1.0"
identifier = "com.example.stage-demo"

[macos]
formats = ["app"]
signing-identity = "-"

[hooks.macos]
post-bundle = [
    '''test -d "$SHIP_BUNDLE_PATH" && test ! -e "$SHIP_BUNDLE_PATH/Contents/_CodeSignature" && mkdir -p "$SHIP_BUNDLE_PATH/Contents/Resources" && echo injected > "$SHIP_BUNDLE_PATH/Contents/Resources/from-post-bundle.txt" && cp "$SHIP_BUNDLE_PATH/Contents/MacOS/stage-demo" "$SHIP_BUNDLE_PATH/Contents/MacOS/hook-helper" && echo "post-bundle:$SHIP_BUNDLE_PATH" >> "{log_str}"'''
]
post-sign = [
    '''test -f "$SHIP_BUNDLE_PATH/Contents/_CodeSignature/CodeResources" && codesign --verify --deep --strict "$SHIP_BUNDLE_PATH" && echo "post-sign:$SHIP_BUNDLE_PATH" >> "{log_str}"'''
]
post-package = [
    '''test -d "$SHIP_PACKAGE_PATH" && echo "post-package:$SHIP_PACKAGE_PATH" >> "{log_str}"'''
]
"#
    ))
    .expect("parse signed config");

    let out_signed = root.join("out-signed");
    let outputs = ShipPipeline::new(signed_cfg)
        .project_dir(root)
        .no_universal(true)
        .output_dir(&out_signed)
        .run(Platform::Macos)
        .expect("ad-hoc signed macOS .app with stage hooks should build");

    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].format, "App");
    let app_path = out_signed.join("Stage Demo.app");
    assert_eq!(outputs[0].path, app_path);
    assert!(
        app_path
            .join("Contents/Resources/from-post-bundle.txt")
            .is_file()
    );
    assert!(app_path.join("Contents/MacOS/hook-helper").is_file());

    let log_text = std::fs::read_to_string(&log_file).expect("read hook log");
    let lines: Vec<&str> = log_text.lines().collect();
    assert_eq!(
        lines,
        vec![
            format!("post-bundle:{}", app_path.display()),
            format!("post-sign:{}", app_path.display()),
            format!("post-package:{}", app_path.display()),
        ],
        "unexpected hook execution order/env:\n{log_text}"
    );

    // 2. `--no-sign` skips signing even when `signing-identity` is set.
    std::fs::remove_file(&log_file).expect("clear log");
    let no_sign_cfg: ShipConfig = toml::from_str(&format!(
        r#"
[package]
name = "Stage Demo"
binary-name = "stage-demo"
version = "0.1.0"
identifier = "com.example.stage-demo"

[macos]
formats = ["app"]
signing-identity = "-"

[hooks.macos]
post-bundle = ['''echo "post-bundle" >> "{log_str}"''']
post-sign = ['''test ! -e "$SHIP_BUNDLE_PATH/Contents/_CodeSignature" && echo "post-sign-unsigned" >> "{log_str}"''']
post-package = ['''echo "post-package" >> "{log_str}"''']
"#
    ))
    .expect("parse no-sign config");

    let out_unsigned = root.join("out-unsigned");
    let outputs_unsigned = ShipPipeline::new(no_sign_cfg)
        .project_dir(root)
        .no_universal(true)
        .no_sign(true)
        .output_dir(&out_unsigned)
        .run(Platform::Macos)
        .expect("--no-sign macOS .app should build without signing");
    assert_eq!(outputs_unsigned.len(), 1);
    let unsigned_log = std::fs::read_to_string(&log_file).expect("read unsigned log");
    assert_eq!(
        unsigned_log.lines().collect::<Vec<_>>(),
        vec!["post-bundle", "post-sign-unsigned", "post-package"]
    );
}

#[test]
#[cfg(target_os = "macos")]
fn macos_stage_separation_dmg_wraps_signed_app_after_post_sign_and_cleans_intermediate_app() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path().canonicalize().expect("canonicalize temp dir");
    let root = root.as_path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"dmg-stage-demo\"\nversion = \"0.2.0\"\nedition = \"2024\"\n\n[workspace]\n",
    )
    .expect("write Cargo.toml");
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");

    let log_file = root.join("dmg-hooks.log");
    let log_str = log_file.display().to_string();

    // 1. `[app, dmg]` with ad-hoc signing:
    //    - `post-bundle`: `.app` exists unsigned, no `.dmg` exists yet, injects a file.
    //    - `post-sign`: `.app` passes `codesign --verify --deep --strict`, STILL no `.dmg` exists yet.
    //    - `post-package`: `$SHIP_PACKAGE_PATH` is the signed `.dmg`.
    let out_both = root.join("out-both");
    let out_both_str = out_both.display().to_string();
    let both_cfg: ShipConfig = toml::from_str(&format!(
        r#"
[package]
name = "DMG Stage Demo"
binary-name = "dmg-stage-demo"
version = "0.2.0"
identifier = "com.example.dmg-stage-demo"

[macos]
formats = ["app", "dmg"]
signing-identity = "-"

[hooks.macos]
post-bundle = [
    '''test -d "$SHIP_BUNDLE_PATH" && test ! -e "$SHIP_BUNDLE_PATH/Contents/_CodeSignature" && ! ls "{out_both_str}"/*.dmg >/dev/null 2>&1 && mkdir -p "$SHIP_BUNDLE_PATH/Contents/Resources" && echo "sealed-before-dmg" > "$SHIP_BUNDLE_PATH/Contents/Resources/injected.txt" && echo "post-bundle" >> "{log_str}"'''
]
post-sign = [
    '''codesign --verify --deep --strict "$SHIP_BUNDLE_PATH" && ! ls "{out_both_str}"/*.dmg >/dev/null 2>&1 && echo "post-sign" >> "{log_str}"'''
]
post-package = [
    '''test -f "$SHIP_PACKAGE_PATH" && case "$SHIP_PACKAGE_PATH" in *.dmg) ;; *) exit 1 ;; esac && codesign --verify "$SHIP_PACKAGE_PATH" && echo "post-package:$SHIP_PACKAGE_PATH" >> "{log_str}"'''
]
"#
    ))
    .expect("parse [app, dmg] config");

    let outputs = ShipPipeline::new(both_cfg)
        .project_dir(root)
        .no_universal(true)
        .output_dir(&out_both)
        .run(Platform::Macos)
        .expect("[app, dmg] pipeline should succeed with separated stages");

    assert_eq!(outputs.len(), 2, "expected App + Dmg: {outputs:?}");
    assert_eq!(outputs[0].format, "App");
    assert_eq!(outputs[1].format, "Dmg");
    assert!(outputs[0].path.is_dir());
    assert!(outputs[1].path.is_file());
    assert!(outputs[1].size_bytes > 0);

    let log_text = std::fs::read_to_string(&log_file).expect("read dmg hook log");
    assert_eq!(
        log_text.lines().collect::<Vec<_>>(),
        vec![
            "post-bundle".to_string(),
            "post-sign".to_string(),
            format!("post-package:{}", outputs[1].path.display()),
        ]
    );

    // 2. `[dmg]`-only: `post-bundle` and `post-sign` still operate on the
    //    intermediate `.app` at `$SHIP_BUNDLE_PATH`, and `Stage::Package`
    //    removes the intermediate `.app` after wrapping it into the `.dmg`.
    std::fs::remove_file(&log_file).expect("clear log");
    let out_dmg_only = root.join("out-dmg-only");
    let out_dmg_str = out_dmg_only.display().to_string();
    let dmg_only_cfg: ShipConfig = toml::from_str(&format!(
        r#"
[package]
name = "DMG Stage Demo"
binary-name = "dmg-stage-demo"
version = "0.2.0"
identifier = "com.example.dmg-stage-demo"

[macos]
formats = ["dmg"]

[hooks.macos]
post-bundle = [
    '''test -d "$SHIP_BUNDLE_PATH" && ! ls "{out_dmg_str}"/*.dmg >/dev/null 2>&1 && echo "post-bundle" >> "{log_str}"'''
]
post-sign = [
    '''test -d "$SHIP_BUNDLE_PATH" && ! ls "{out_dmg_str}"/*.dmg >/dev/null 2>&1 && echo "post-sign" >> "{log_str}"'''
]
post-package = [
    '''test -f "$SHIP_PACKAGE_PATH" && test ! -e "$SHIP_BUNDLE_PATH" && echo "post-package" >> "{log_str}"'''
]
"#
    ))
    .expect("parse [dmg]-only config");

    let dmg_outputs = ShipPipeline::new(dmg_only_cfg)
        .project_dir(root)
        .no_universal(true)
        .no_sign(true)
        .output_dir(&out_dmg_only)
        .run(Platform::Macos)
        .expect("[dmg]-only pipeline should succeed and remove intermediate .app");

    assert_eq!(dmg_outputs.len(), 1, "expected Dmg only: {dmg_outputs:?}");
    assert_eq!(dmg_outputs[0].format, "Dmg");
    assert!(dmg_outputs[0].path.is_file());
    assert!(
        !out_dmg_only.join("DMG Stage Demo.app").exists(),
        "intermediate .app should be removed for [dmg]-only builds"
    );

    let dmg_log = std::fs::read_to_string(&log_file).expect("read dmg-only log");
    assert_eq!(
        dmg_log.lines().collect::<Vec<_>>(),
        vec!["post-bundle", "post-sign", "post-package"]
    );
}

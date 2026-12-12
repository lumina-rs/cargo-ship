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
    config.linux = Some(cargo_ship::config::LinuxConfig {
        formats: vec!["deb".into()],
        ..Default::default()
    });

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
    let root = dir.path();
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

#[test]
fn assemble_pwa_writes_manifest_service_worker_and_copies_icons() {
    let dist = tempfile::tempdir().expect("create dist dir");
    let icons_src = tempfile::tempdir().expect("create icons src dir");

    // Pre-populate compiled assets in dist_dir.
    std::fs::write(dist.path().join("index.html"), "<!DOCTYPE html>").expect("write index.html");
    std::fs::write(
        dist.path().join("order_history.js"),
        "export default function() {}",
    )
    .expect("write js");

    // Create two real web icons and one missing icon path to verify skipping.
    let icon_192 = icons_src.path().join("icon-192.png");
    let icon_512 = icons_src.path().join("icon-512.png");
    let missing_favicon = icons_src.path().join("favicon-32.png");
    std::fs::write(&icon_192, [1u8, 2, 3, 4]).expect("write icon-192");
    std::fs::write(&icon_512, [5u8, 6, 7, 8, 9, 10]).expect("write icon-512");

    let cfg: ShipConfig = toml::from_str(
        r##"
[package]
name = "Order History"
binary-name = "order-history"
version = "1.4.0"

[web]
display-mode = "standalone"
theme-color = "#112233"
service-worker = true
"##,
    )
    .expect("parse web config");

    let total_size = cargo_ship::web::assemble_pwa(
        &cfg,
        dist.path(),
        &[icon_192, icon_512, missing_favicon],
        &None,
    )
    .expect("assemble_pwa should succeed");

    assert!(dist.path().join("icon-192.png").is_file());
    assert!(dist.path().join("icon-512.png").is_file());
    assert!(!dist.path().join("favicon-32.png").exists());

    let manifest =
        std::fs::read_to_string(dist.path().join("manifest.json")).expect("read manifest.json");
    assert!(manifest.contains(r#""name": "Order History""#));
    assert!(manifest.contains(r#""short_name": "Order History""#));
    assert!(manifest.contains(r#""start_url": ".""#));
    assert!(manifest.contains(r#""display": "standalone""#));
    assert!(manifest.contains(r##""theme_color": "#112233""##));
    assert!(manifest.contains(r#""icon-192.png""#));
    assert!(manifest.contains(r#""icon-512.png""#));

    let sw = std::fs::read_to_string(dist.path().join("sw.js")).expect("read sw.js");
    assert!(sw.contains(r#"const CACHE_NAME = "order-history-v1.4.0";"#));
    assert!(sw.contains(r#""./index.html""#));
    assert!(sw.contains(r#""./manifest.json""#));
    assert!(sw.contains(r#""./order_history.js""#));
    assert!(sw.contains(r#""./icon-192.png""#));
    assert!(!sw.contains(r#""./sw.js""#));

    // Returned size must equal the sum of all files now in dist_dir.
    let expected_size: u64 = std::fs::read_dir(dist.path())
        .expect("read dist")
        .map(|e| e.expect("entry").metadata().expect("meta").len())
        .sum();
    assert_eq!(total_size, expected_size);
    assert!(total_size > 0);
}

#[test]
fn compile_workspace_member_with_custom_profile_and_features() {
    let dir = tempfile::tempdir().expect("create workspace temp dir");
    let root = dir.path();

    std::fs::create_dir_all(root.join("crates/app/src")).expect("create app src");
    std::fs::create_dir_all(root.join("crates/broken/src")).expect("create broken src");

    std::fs::write(
        root.join("Cargo.toml"),
        r#"[workspace]
members = ["crates/app", "crates/broken"]
resolver = "3"

[profile.release]
lto = "thin"
strip = "symbols"

[profile.dist]
inherits = "release"
opt-level = "s"
"#,
    )
    .expect("write workspace Cargo.toml");

    // Sibling member intentionally fails to compile so the test proves `-p app`
    // and `--bin app-bin` only compile the requested workspace target.
    std::fs::write(
        root.join("crates/broken/Cargo.toml"),
        "[package]\nname = \"broken\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("write broken Cargo.toml");
    std::fs::write(
        root.join("crates/broken/src/main.rs"),
        "compile_error!(\"sibling workspace crate must not be compiled\");\n",
    )
    .expect("write broken main.rs");

    std::fs::write(
        root.join("crates/app/Cargo.toml"),
        r#"[package]
name = "app"
version = "0.1.0"
edition = "2024"

[[bin]]
name = "app-bin"
path = "src/main.rs"

[[bin]]
name = "unused-helper"
path = "src/helper.rs"

[features]
default = []
shipped = []
"#,
    )
    .expect("write app Cargo.toml");
    std::fs::write(
        root.join("crates/app/src/main.rs"),
        r#"#[cfg(not(feature = "shipped"))]
compile_error!("shipped feature must be enabled");

fn main() {}
"#,
    )
    .expect("write app main.rs");
    std::fs::write(
        root.join("crates/app/src/helper.rs"),
        "compile_error!(\"unselected bin target must not be compiled\");\n",
    )
    .expect("write helper.rs");

    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "Workspace App"
binary-name = "app-bin"
version = "0.1.0"

[build]
package = "app"
profile = "dist"
features = ["shipped"]
"#,
    )
    .expect("parse Ship.toml");

    let out = cargo_ship::compile::compile(&cfg, Platform::host(), root, &None)
        .expect("workspace compile with custom profile and features should succeed");
    assert!(
        out.binary_path.is_file(),
        "expected compiled binary at {}",
        out.binary_path.display()
    );
    assert!(
        out.binary_path
            .components()
            .any(|c| c.as_os_str() == "dist"),
        "binary should live under the custom `dist` profile directory: {}",
        out.binary_path.display()
    );
}

#[test]
fn compile_example_target_with_no_default_features() {
    let dir = tempfile::tempdir().expect("create example temp dir");
    let root = dir.path();

    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::create_dir_all(root.join("examples")).expect("create examples");

    std::fs::write(
        root.join("Cargo.toml"),
        r#"[package]
name = "demo-lib"
version = "0.1.0"
edition = "2024"

[workspace]

[features]
default = ["bloat"]
bloat = []

[profile.release]
lto = "thin"
strip = "symbols"
"#,
    )
    .expect("write Cargo.toml");
    std::fs::write(root.join("src/lib.rs"), "pub fn answer() -> u32 { 42 }\n")
        .expect("write lib.rs");
    std::fs::write(
        root.join("examples/showcase.rs"),
        r#"#[cfg(feature = "bloat")]
compile_error!("no-default-features must disable default feature");

fn main() {
    let _ = demo_lib::answer();
}
"#,
    )
    .expect("write showcase.rs");

    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "Showcase Demo"
version = "0.1.0"
identifier = "com.example.showcase"

[build]
example = "showcase"
no-default-features = true
"#,
    )
    .expect("parse Ship.toml");

    let out = cargo_ship::compile::compile(&cfg, Platform::host(), root, &None)
        .expect("example compile with no-default-features should succeed");
    assert!(out.binary_path.is_file());
    assert_eq!(
        out.binary_path.parent().and_then(|p| p.file_name()),
        Some(std::ffi::OsStr::new("examples"))
    );

    let packager_cfg = cargo_ship::bundler::build_packager_config(
        &cfg,
        Platform::host(),
        &out.binary_path,
        &[],
        &out.target_triple,
        root,
    )
    .expect("bundler config for example should build");
    assert_eq!(
        packager_cfg.binaries_dir,
        out.binary_path.parent().map(std::path::Path::to_path_buf)
    );
    assert_eq!(packager_cfg.product_name, "Showcase Demo");
}

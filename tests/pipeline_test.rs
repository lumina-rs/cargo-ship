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

use super::*;

/// Minimal valid Ship.toml for testing.
const MINIMAL_TOML: &str = r#"
[package]
name = "test-app"
version = "0.1.0"
"#;

/// Full Ship.toml with all sections populated.
const FULL_TOML: &str = r##"
[package]
name = "my-app"
version = "1.2.3"
identifier = "com.example.my-app"
description = "A test application"
authors = ["Alice", "Bob"]
license = "MIT"
homepage = "https://example.com"
universal-binary = true
formats = ["app", "dmg"]

[icons]
source = "assets/icon.png"

[macos]
minimum-system-version = "12.0"
signing-identity = "Developer ID Application: Test (TEAM123)"
entitlements = "assets/entitlements.plist"
category = "public.app-category.developer-tools"
apple-id = "test@example.com"
team-id = "TEAM123"

[windows]
installer = "nsis"
certificate-path = "certs/cert.pfx"
timestamp-url = "http://timestamp.digicert.com"
digest-algorithm = "sha256"

[linux]
formats = ["deb", "appimage"]
dependencies = ["libgtk-3-0"]
category = "Development"

[web]
use-trunk = true
optimize = true
display-mode = "standalone"
theme-color = "#ffffff"
service-worker = true

[assets]
files = ["data/**/*", "LICENSE"]

[hooks]
post-compile = ["scripts/version.sh"]
pre-bundle = ["scripts/strip.sh"]
post-bundle = ["scripts/validate.sh"]
post-sign = ["scripts/dsym.sh"]
post-package = ["scripts/notify.sh"]
timeout = 600

[hooks.macos]
post-bundle = ["scripts/macos-fixup.sh"]
"##;

// -- Round-trip TOML parsing --

#[test]
fn parse_minimal_config() {
    let config: ShipConfig = toml::from_str(MINIMAL_TOML).expect("parse minimal TOML");
    assert_eq!(config.package.name, "test-app");
    assert_eq!(config.package.version, "0.1.0");
    assert!(config.macos.is_none());
    assert!(config.windows.is_none());
    assert!(config.linux.is_none());
    assert!(config.web.is_none());
    assert!(config.assets.is_none());
}

#[test]
fn parse_full_config() {
    let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse full TOML");
    assert_eq!(config.package.name, "my-app");
    assert_eq!(config.package.version, "1.2.3");
    assert_eq!(
        config.package.identifier.as_deref(),
        Some("com.example.my-app")
    );
    assert!(config.package.universal_binary);
    assert_eq!(config.package.formats, vec!["app", "dmg"]);

    let macos = config.macos.as_ref().expect("macos section");
    assert_eq!(macos.minimum_system_version.as_deref(), Some("12.0"));
    assert_eq!(
        macos.category.as_deref(),
        Some("public.app-category.developer-tools")
    );

    let linux = config.linux.as_ref().expect("linux section");
    assert_eq!(linux.formats, vec!["deb", "appimage"]);
    assert_eq!(linux.dependencies, vec!["libgtk-3-0"]);

    let web = config.web.as_ref().expect("web section");
    assert_eq!(web.use_trunk, Some(true));
    assert!(web.optimize);
    assert!(web.service_worker);
}

#[test]
fn round_trip_serialization() {
    let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse");
    let serialized = toml::to_string(&config).expect("serialize");
    let reparsed: ShipConfig = toml::from_str(&serialized).expect("reparse");
    assert_eq!(config.package.name, reparsed.package.name);
    assert_eq!(config.package.version, reparsed.package.version);
    assert_eq!(
        config.package.universal_binary,
        reparsed.package.universal_binary
    );
}

// -- Default values --

#[test]
fn default_values_applied() {
    let config: ShipConfig = toml::from_str(MINIMAL_TOML).expect("parse");
    assert!(!config.package.universal_binary);
    assert!(config.package.formats.is_empty());
    assert!(config.package.authors.is_empty());
    assert!(config.hooks.post_compile.is_empty());
    assert_eq!(config.hooks.timeout, 300); // default hook timeout
}

#[test]
fn custom_hook_timeout() {
    let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse");
    assert_eq!(config.hooks.timeout, 600);
}

#[test]
fn web_optimize_defaults_true() {
    let toml_str = r#"
[package]
name = "test"
version = "0.1.0"

[web]
"#;
    let config: ShipConfig = toml::from_str(toml_str).expect("parse");
    let web = config.web.expect("web section");
    assert!(web.optimize);
}

// -- Hook resolution --

#[test]
fn hook_resolution_cross_platform() {
    let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse");
    // Linux has no platform-specific overrides, so cross-platform hooks apply
    let hooks = config.hooks.resolve(HookStage::PostBundle, Platform::Linux);
    assert_eq!(hooks, &["scripts/validate.sh"]);
}

#[test]
fn hook_resolution_platform_override() {
    let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse");
    // macOS has a post-bundle override
    let hooks = config.hooks.resolve(HookStage::PostBundle, Platform::Macos);
    assert_eq!(hooks, &["scripts/macos-fixup.sh"]);
}

#[test]
fn hook_resolution_platform_no_override_falls_through() {
    let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse");
    // macOS has no post-compile override, so cross-platform applies
    let hooks = config
        .hooks
        .resolve(HookStage::PostCompile, Platform::Macos);
    assert_eq!(hooks, &["scripts/version.sh"]);
}

#[test]
fn hook_resolution_empty_platform_section() {
    let toml_str = r#"
[package]
name = "test"
version = "0.1.0"

[hooks]
post-compile = ["global.sh"]

[hooks.macos]
"#;
    let config: ShipConfig = toml::from_str(toml_str).expect("parse");
    // Empty platform section should fall through to cross-platform
    let hooks = config
        .hooks
        .resolve(HookStage::PostCompile, Platform::Macos);
    assert_eq!(hooks, &["global.sh"]);
}

// -- Credential warnings (C2) --

#[test]
fn warns_on_credentials_in_config() {
    let config: ShipConfig = toml::from_str(FULL_TOML).expect("parse");
    let warnings = validate_config(&config);
    // Should warn about signing_identity, apple_id, team_id, certificate_path
    assert!(warnings.len() >= 4);
    assert!(
        warnings
            .iter()
            .any(|w| w.message.contains("SHIP_MACOS_SIGNING_IDENTITY"))
    );
    assert!(warnings.iter().any(|w| w.message.contains("SHIP_APPLE_ID")));
    assert!(
        warnings
            .iter()
            .any(|w| w.message.contains("SHIP_APPLE_TEAM_ID"))
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.message.contains("SHIP_WINDOWS_CERTIFICATE_PATH"))
    );
}

#[test]
fn no_warnings_for_clean_config() {
    let config: ShipConfig = toml::from_str(MINIMAL_TOML).expect("parse");
    let warnings = validate_config(&config);
    assert!(warnings.is_empty());
}

// -- Hook path validation (H2) --

#[test]
fn validate_hook_path_rejects_absolute() {
    let project_root = std::env::temp_dir();
    let result = validate_hook_path(&project_root, "/usr/bin/evil");
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(err.contains("absolute path") || err.contains("hook"));
}

#[test]
fn validate_hook_path_rejects_traversal() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let inner = dir.path().join("project");
    std::fs::create_dir_all(&inner).expect("create project dir");

    // Create a file outside the project
    let outside = dir.path().join("evil.sh");
    std::fs::write(&outside, "#!/bin/sh\necho pwned").expect("write");

    let result = validate_hook_path(&inner, "../evil.sh");
    assert!(result.is_err());
}

#[test]
fn validate_hook_path_accepts_valid() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let scripts = dir.path().join("scripts");
    std::fs::create_dir_all(&scripts).expect("create scripts dir");
    let script = scripts.join("build.sh");
    std::fs::write(&script, "#!/bin/sh\necho ok").expect("write script");

    let result = validate_hook_path(dir.path(), "scripts/build.sh");
    assert!(result.is_ok());
}

// -- Platform as_str --

#[test]
fn platform_as_str() {
    assert_eq!(Platform::Macos.as_str(), "macos");
    assert_eq!(Platform::Windows.as_str(), "windows");
    assert_eq!(Platform::Linux.as_str(), "linux");
    assert_eq!(Platform::Web.as_str(), "web");
}

#[test]
fn platform_from_str_and_resolve() {
    for (input, expected) in [
        ("macos", Platform::Macos),
        ("MAC", Platform::Macos),
        ("darwin", Platform::Macos),
        ("windows", Platform::Windows),
        ("win", Platform::Windows),
        ("linux", Platform::Linux),
        ("web", Platform::Web),
        ("wasm", Platform::Web),
        ("  MacOS  ", Platform::Macos),
    ] {
        assert_eq!(input.parse::<Platform>().expect("parse platform"), expected);
        assert_eq!(
            Platform::resolve(Some(input)).expect("resolve platform"),
            expected
        );
    }
    assert_eq!(
        Platform::resolve(None).expect("default host"),
        Platform::host()
    );
    assert!("solaris".parse::<Platform>().is_err());
}

#[test]
fn ship_config_load_reads_and_reports_errors() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("Ship.toml");
    let err = ShipConfig::load(&missing).unwrap_err();
    assert!(err.to_string().contains("Ship.toml not found"));

    std::fs::write(&missing, MINIMAL_TOML).expect("write Ship.toml");
    let loaded = ShipConfig::load_from_dir(dir.path()).expect("load Ship.toml");
    assert_eq!(loaded.package.name, "test-app");
    assert_eq!(loaded.package.version, "0.1.0");

    std::fs::write(&missing, "not valid = [toml").expect("write invalid");
    let parse_err = ShipConfig::load(&missing).unwrap_err();
    assert!(parse_err.to_string().contains("failed to parse"));
}

#[test]
fn resolve_project_path_preserves_absolute_and_joins_relative() {
    let project = Path::new("/workspace/app");
    assert_eq!(
        resolve_project_path(project, Path::new("certs/cert.pfx")),
        PathBuf::from("/workspace/app/certs/cert.pfx")
    );
    let abs = std::env::temp_dir().join("cert.pfx");
    assert_eq!(resolve_project_path(project, &abs), abs);
}

// -- HookEnv --

#[test]
fn hook_env_base_vars() {
    let config: ShipConfig = toml::from_str(MINIMAL_TOML).expect("parse");
    let env = HookEnv::new(&config, Platform::Macos, "release");
    assert_eq!(env.vars.get("SHIP_PACKAGE_NAME").unwrap(), "test-app");
    assert_eq!(env.vars.get("SHIP_BINARY_NAME").unwrap(), "test-app");
    assert_eq!(env.vars.get("SHIP_VERSION").unwrap(), "0.1.0");
    assert_eq!(env.vars.get("SHIP_PLATFORM").unwrap(), "macos");
    assert_eq!(env.vars.get("SHIP_PROFILE").unwrap(), "release");
}

#[test]
fn binary_name_separates_display_name_from_cargo_binary() {
    let config: ShipConfig = toml::from_str(
        r#"
[package]
name = "Order History"
binary-name = "order-history"
version = "1.0.0"
"#,
    )
    .expect("parse");
    assert_eq!(config.package.name, "Order History");
    assert_eq!(config.package.binary_name(), "order-history");

    let env = HookEnv::new(&config, Platform::Linux, "release");
    assert_eq!(env.vars.get("SHIP_PACKAGE_NAME").unwrap(), "Order History");
    assert_eq!(env.vars.get("SHIP_BINARY_NAME").unwrap(), "order-history");
}

#[test]
fn binary_name_defaults_to_package_name() {
    let config: ShipConfig = toml::from_str(MINIMAL_TOML).expect("parse");
    assert_eq!(config.package.binary_name, None);
    assert_eq!(config.package.binary_name(), "test-app");
}

#[test]
fn build_config_parses_all_fields_and_resolves_profile_dirs() {
    let config: ShipConfig = toml::from_str(
        r#"
[package]
name = "Workspace App"
binary-name = "ws-app"
version = "0.1.0"

[build]
package = "ws-app-crate"
profile = "dist"
features = ["metal", "lumina/text"]
no-default-features = true
"#,
    )
    .expect("parse");

    assert!(config.validate_build().is_ok());
    assert_eq!(config.build.package(), Some("ws-app-crate"));
    assert_eq!(config.build.example(), None);
    assert_eq!(config.build.profile_name(), "dist");
    assert_eq!(config.build.target_profile_dir(), "dist");
    assert!(!config.build.is_dev_profile());
    assert_eq!(config.build.features, vec!["metal", "lumina/text"]);
    assert!(config.build.no_default_features);
    assert!(!config.build.all_features);
    assert_eq!(config.effective_binary_name(), "ws-app");
}

#[test]
fn build_config_dev_profile_maps_to_debug_target_dir() {
    let config: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"

[build]
profile = "dev"
"#,
    )
    .expect("parse");

    assert!(config.validate_build().is_ok());
    assert_eq!(config.build.profile_name(), "dev");
    assert_eq!(config.build.target_profile_dir(), "debug");
    assert!(config.build.is_dev_profile());
}

#[test]
fn build_config_example_sets_effective_binary_name_and_hook_env() {
    let config: ShipConfig = toml::from_str(
        r#"
[package]
name = "Music Visualizer"
version = "0.1.0"

[build]
example = "music_visualizer"
"#,
    )
    .expect("parse");

    assert!(config.validate_build().is_ok());
    assert_eq!(config.effective_binary_name(), "music_visualizer");

    let env = HookEnv::new(&config, Platform::Macos, config.build.profile_name());
    assert_eq!(
        env.vars.get("SHIP_PACKAGE_NAME").unwrap(),
        "Music Visualizer"
    );
    assert_eq!(
        env.vars.get("SHIP_BINARY_NAME").unwrap(),
        "music_visualizer"
    );
    assert_eq!(env.vars.get("SHIP_PROFILE").unwrap(), "release");
}

#[test]
fn validate_build_rejects_conflicting_and_invalid_settings() {
    let both_targets: ShipConfig = toml::from_str(
        r#"
[package]
name = "Music Visualizer"
binary-name = "music-visualizer"
version = "0.1.0"

[build]
example = "music_visualizer"
"#,
    )
    .expect("parse");
    assert!(
        both_targets
            .validate_build()
            .unwrap_err()
            .to_string()
            .contains("cannot both be set")
    );

    let debug_profile: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"

[build]
profile = "debug"
"#,
    )
    .expect("parse");
    assert!(
        debug_profile
            .validate_build()
            .unwrap_err()
            .to_string()
            .contains("use \"dev\"")
    );

    let all_plus_features: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"

[build]
all-features = true
features = ["foo"]
"#,
    )
    .expect("parse");
    assert!(
        all_plus_features
            .validate_build()
            .unwrap_err()
            .to_string()
            .contains("all-features")
    );

    let flag_injection: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"

[build]
package = "--manifest-path=/etc/passwd"
"#,
    )
    .expect("parse");
    assert!(flag_injection.validate_build().is_err());

    let bad_feature: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"

[build]
features = ["--release"]
"#,
    )
    .expect("parse");
    assert!(bad_feature.validate_build().is_err());
}

#[test]
fn hook_env_progressive_vars() {
    let config: ShipConfig = toml::from_str(MINIMAL_TOML).expect("parse");
    let env = HookEnv::new(&config, Platform::Linux, "debug")
        .with_target_triple("x86_64-unknown-linux-gnu")
        .with_binary_path(Path::new("/target/release/myapp"))
        .with_bundle_path(Path::new("/output/MyApp.app"))
        .with_package_path(Path::new("/output/MyApp.dmg"));
    assert_eq!(
        env.vars.get("SHIP_TARGET_TRIPLE").unwrap(),
        "x86_64-unknown-linux-gnu"
    );
    assert_eq!(
        env.vars.get("SHIP_BINARY_PATH").unwrap(),
        "/target/release/myapp"
    );
    assert_eq!(
        env.vars.get("SHIP_BUNDLE_PATH").unwrap(),
        "/output/MyApp.app"
    );
    assert_eq!(
        env.vars.get("SHIP_PACKAGE_PATH").unwrap(),
        "/output/MyApp.dmg"
    );
}

// -- Property-based tests (T3) --

proptest::proptest! {
    #[test]
    fn arbitrary_toml_doesnt_panic(s in "\\PC*") {
        // Parsing arbitrary strings should never panic
        let _ = toml::from_str::<ShipConfig>(&s);
    }

    #[test]
    fn valid_config_round_trips(
        name in "[a-z][a-z0-9-]{0,20}",
        version in "[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}",
    ) {
        let toml_str = format!(
            "[package]\nname = \"{name}\"\nversion = \"{version}\"\n"
        );
        let config: ShipConfig = toml::from_str(&toml_str).expect("parse generated TOML");
        assert_eq!(config.package.name, name);
        assert_eq!(config.package.version, version);

        let serialized = toml::to_string(&config).expect("serialize");
        let reparsed: ShipConfig = toml::from_str(&serialized).expect("reparse");
        assert_eq!(reparsed.package.name, name);
        assert_eq!(reparsed.package.version, version);
    }
}

#[test]
fn programmatic_defaults_match_serde_defaults() {
    assert!(LinuxConfig::default().desktop_entry);
    assert!(WebConfig::default().optimize);
    assert!(WindowsConfig::default().allow_downgrades);
    assert!(PortableExeConfig::default().embed_icon);
    assert!(PortableExeConfig::default().embed_manifest);
    assert!(PortableExeConfig::default().embed_version_info);

    let cfg = ShipConfig::new(PackageConfig::new("Demo", "1.0.0"));
    assert_eq!(cfg.package.name, "Demo");
    assert_eq!(cfg.package.version, "1.0.0");
    assert_eq!(cfg.hooks.timeout, 300);
}

// -- [package.metadata.ship] in Cargo.toml --

#[test]
fn load_from_cargo_toml_inherits_package_fields_and_infers_binary_name() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cargo_toml = dir.path().join("Cargo.toml");
    std::fs::write(
        &cargo_toml,
        r#"
[package]
name = "order-history"
version = "1.4.0"
description = "Inspect orders"
authors = ["Alice <alice@example.com>"]
license = "MIT OR Apache-2.0"
homepage = "https://example.com/orders"

[package.metadata.ship]
name = "Order History"
identifier = "com.example.order-history"
universal-binary = true
formats = ["app", "dmg", "deb"]

[package.metadata.ship.linux]
category = "Development"
dependencies = ["libc6"]

[[package.metadata.ship.file-associations]]
extensions = ["ord"]
mime-type = "application/x-order-history"
name = "Order File"
role = "viewer"

[[package.metadata.ship.deep-link-protocols]]
schemes = ["order-history"]
name = "Order History URL"
"#,
    )
    .expect("write Cargo.toml");

    // Both load_from_dir (no Ship.toml) and load(&cargo_toml) should read it.
    let cfg = ShipConfig::load_from_dir(dir.path()).expect("load from dir");
    let direct = ShipConfig::load(&cargo_toml).expect("load Cargo.toml directly");
    assert_eq!(cfg.package.name, "Order History");
    assert_eq!(direct.package.name, "Order History");
    assert_eq!(cfg.package.binary_name.as_deref(), Some("order-history"));
    assert_eq!(cfg.package.binary_name(), "order-history");
    assert_eq!(cfg.package.version, "1.4.0");
    assert_eq!(cfg.package.description.as_deref(), Some("Inspect orders"));
    assert_eq!(cfg.package.authors, vec!["Alice <alice@example.com>"]);
    assert_eq!(cfg.package.license.as_deref(), Some("MIT OR Apache-2.0"));
    assert_eq!(
        cfg.package.homepage.as_deref(),
        Some("https://example.com/orders")
    );
    assert_eq!(
        cfg.package.identifier.as_deref(),
        Some("com.example.order-history")
    );
    assert!(cfg.package.universal_binary);
    assert_eq!(cfg.package.formats, vec!["app", "dmg", "deb"]);

    let linux = cfg.linux.as_ref().expect("linux section");
    assert_eq!(linux.category.as_deref(), Some("Development"));
    assert_eq!(linux.dependencies, vec!["libc6"]);

    assert_eq!(cfg.file_associations.len(), 1);
    assert_eq!(cfg.file_associations[0].extensions, vec!["ord"]);
    assert_eq!(
        cfg.file_associations[0].mime_type.as_deref(),
        Some("application/x-order-history")
    );
    assert_eq!(cfg.file_associations[0].role, BundleTypeRole::Viewer);

    assert_eq!(cfg.deep_link_protocols.len(), 1);
    assert_eq!(cfg.deep_link_protocols[0].schemes, vec!["order-history"]);
    assert!(cfg.validate_associations().is_ok());
}

#[test]
fn load_from_cargo_toml_supports_workspace_inheritance_and_default_run() {
    let ws = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        ws.path().join("Cargo.toml"),
        r#"
[workspace]
members = ["app"]

[workspace.package]
version = "2.5.0"
description = "Workspace App"
authors = ["Workspace Team"]
license = "Apache-2.0"
homepage = "https://example.org"
"#,
    )
    .expect("write workspace Cargo.toml");

    let app_dir = ws.path().join("app");
    std::fs::create_dir_all(&app_dir).expect("mkdir app");
    std::fs::write(
        app_dir.join("Cargo.toml"),
        r#"
[package]
name = "my-app-cli"
default-run = "my-app"
version.workspace = true
description.workspace = true
authors.workspace = true
license.workspace = true
homepage.workspace = true

[package.metadata.ship]
identifier = "org.example.my-app"
"#,
    )
    .expect("write member Cargo.toml");

    let cfg = ShipConfig::load_from_dir(&app_dir).expect("load workspace member");
    assert_eq!(cfg.package.name, "my-app-cli");
    assert_eq!(cfg.package.binary_name.as_deref(), Some("my-app"));
    assert_eq!(cfg.package.version, "2.5.0");
    assert_eq!(cfg.package.description.as_deref(), Some("Workspace App"));
    assert_eq!(cfg.package.authors, vec!["Workspace Team"]);
    assert_eq!(cfg.package.license.as_deref(), Some("Apache-2.0"));
    assert_eq!(cfg.package.homepage.as_deref(), Some("https://example.org"));
}

#[test]
fn load_from_cargo_toml_supports_nested_package_table_and_rejects_duplicates() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cargo_toml = dir.path().join("Cargo.toml");

    std::fs::write(
        &cargo_toml,
        r#"
[package]
name = "demo"
version = "0.1.0"

[package.metadata.ship.package]
identifier = "com.example.demo"
formats = ["deb"]
"#,
    )
    .expect("write Cargo.toml");

    let cfg = ShipConfig::load_from_cargo_toml(&cargo_toml).expect("nested package table");
    assert_eq!(cfg.package.identifier.as_deref(), Some("com.example.demo"));
    assert_eq!(cfg.package.formats, vec!["deb"]);

    // Setting the same field both flat and nested must error instead of silently shadowing.
    std::fs::write(
        &cargo_toml,
        r#"
[package]
name = "demo"
version = "0.1.0"

[package.metadata.ship]
identifier = "com.example.flat"

[package.metadata.ship.package]
identifier = "com.example.nested"
"#,
    )
    .expect("write duplicate Cargo.toml");

    let err = ShipConfig::load_from_cargo_toml(&cargo_toml).unwrap_err();
    assert!(err.to_string().contains("identifier"));
}

#[test]
fn load_from_cargo_toml_supports_workspace_metadata_and_example_without_binary_conflict() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cargo_toml = dir.path().join("Cargo.toml");

    std::fs::write(
        &cargo_toml,
        r#"
[workspace]
members = ["crates/app"]

[workspace.package]
version = "0.9.0"

[workspace.metadata.ship]
name = "Showcase"
identifier = "com.example.showcase"

[workspace.metadata.ship.build]
package = "app"
example = "showcase_demo"
"#,
    )
    .expect("write virtual workspace Cargo.toml");

    let cfg = ShipConfig::load_from_dir(dir.path()).expect("load workspace.metadata.ship");
    assert_eq!(cfg.package.name, "Showcase");
    assert_eq!(cfg.package.version, "0.9.0");
    assert_eq!(cfg.package.binary_name, None);
    assert_eq!(cfg.build.example(), Some("showcase_demo"));
    assert!(cfg.validate_build().is_ok());
}

#[test]
fn ship_toml_takes_precedence_over_cargo_metadata_and_unknown_keys_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("Cargo.toml"),
        r#"
[package]
name = "from-cargo"
version = "0.1.0"

[package.metadata.ship]
name = "From Cargo Metadata"
"#,
    )
    .expect("write Cargo.toml");

    // Without Ship.toml, Cargo.toml metadata is loaded.
    let from_cargo = ShipConfig::load_from_dir(dir.path()).expect("load cargo metadata");
    assert_eq!(from_cargo.package.name, "From Cargo Metadata");

    // With Ship.toml present, Ship.toml wins.
    std::fs::write(
        dir.path().join("Ship.toml"),
        "[package]\nname = \"From Ship.toml\"\nversion = \"0.2.0\"\n",
    )
    .expect("write Ship.toml");
    let from_ship = ShipConfig::load_from_dir(dir.path()).expect("load Ship.toml");
    assert_eq!(from_ship.package.name, "From Ship.toml");

    // Unknown keys in [package.metadata.ship] fail loudly (deny_unknown_fields).
    let bad_dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        bad_dir.path().join("Cargo.toml"),
        r#"
[package]
name = "typo"
version = "0.1.0"

[package.metadata.ship]
universal_binary = true
"#,
    )
    .expect("write bad Cargo.toml");
    let err = ShipConfig::load_from_dir(bad_dir.path()).unwrap_err();
    assert!(
        err.to_string().contains("universal_binary"),
        "expected unknown field name in error: {err}"
    );

    // Optional loader returns None when neither Ship.toml nor metadata exists.
    let empty_dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        empty_dir.path().join("Cargo.toml"),
        "[package]\nname = \"plain\"\nversion = \"0.1.0\"\n",
    )
    .expect("write plain Cargo.toml");
    assert!(
        ShipConfig::load_optional_from_dir(empty_dir.path())
            .expect("optional load")
            .is_none()
    );
}

// -- File associations & deep-link protocols --

#[test]
fn associations_parse_round_trip_and_validate() {
    let toml_str = r#"
[package]
name = "DocEditor"
version = "1.0.0"

[[file-associations]]
extensions = ["md", "markdown"]
mime-type = "text/markdown"
name = "Markdown Document"
description = "Markdown source file"
role = "editor"

[[file-associations]]
mime-type = "inode/directory"

[[deep-link-protocols]]
schemes = ["doceditor", "doceditor+beta"]
name = "DocEditor Link"
role = "viewer"
"#;

    let cfg: ShipConfig = toml::from_str(toml_str).expect("parse associations");
    assert!(cfg.validate_associations().is_ok());
    assert_eq!(cfg.file_associations.len(), 2);
    assert_eq!(cfg.file_associations[0].extensions, vec!["md", "markdown"]);
    assert_eq!(
        cfg.file_associations[0].mime_type.as_deref(),
        Some("text/markdown")
    );
    assert_eq!(cfg.file_associations[0].role, BundleTypeRole::Editor);
    assert!(cfg.file_associations[1].extensions.is_empty());
    assert_eq!(cfg.deep_link_protocols.len(), 1);
    assert_eq!(cfg.deep_link_protocols[0].role, BundleTypeRole::Viewer);

    let serialized = toml::to_string(&cfg).expect("serialize");
    let reparsed: ShipConfig = toml::from_str(&serialized).expect("reparse");
    assert_eq!(reparsed.file_associations, cfg.file_associations);
    assert_eq!(reparsed.deep_link_protocols, cfg.deep_link_protocols);
}

#[test]
fn associations_validation_rejects_malformed_entries() {
    let cases = [
        (
            "[[file-associations]]\n",
            "at least one extension or a mime-type",
        ),
        (
            "[[file-associations]]\nextensions = [\".md\"]\n",
            "must not start with '.'",
        ),
        (
            "[[file-associations]]\nextensions = [\"md\"]\nmime-type = \"not-a-mime\"\n",
            "type/subtype",
        ),
        (
            "[[file-associations]]\nextensions = [\"md\"]\nmime-type = \"text/plain;evil\"\n",
            "must not contain whitespace, ';'",
        ),
        (
            "[[deep-link-protocols]]\nschemes = []\n",
            "at least one URL scheme",
        ),
        (
            "[[deep-link-protocols]]\nschemes = [\"myapp://\"]\n",
            "must not include \"://\"",
        ),
        (
            "[[deep-link-protocols]]\nschemes = [\"123bad\"]\n",
            "RFC 3986",
        ),
    ];

    for (snippet, expected_msg) in cases {
        let full = format!("[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n{snippet}");
        let cfg: ShipConfig = toml::from_str(&full).expect("parse case");
        let err = cfg.validate_associations().unwrap_err().to_string();
        assert!(
            err.contains(expected_msg),
            "snippet `{snippet}` expected error containing `{expected_msg}`, got: {err}"
        );
    }
}

// -- Standalone Ship.toml Cargo.toml inheritance & [distribute.homebrew] --

#[test]
fn standalone_ship_toml_inherits_version_and_binary_name_from_cargo_toml() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("mkdir src");
    std::fs::write(
        root.join("Cargo.toml"),
        r#"[package]
name = "order-history"
version = "1.8.0"
edition = "2024"

[workspace]
"#,
    )
    .expect("write Cargo.toml");
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");
    std::fs::write(
        root.join("Ship.toml"),
        r#"[package]
name = "Order History"
identifier = "com.example.order-history"
"#,
    )
    .expect("write Ship.toml");

    let cfg = ShipConfig::load_from_dir(root).expect("load Ship.toml with omitted version");
    assert_eq!(cfg.package.name, "Order History");
    assert_eq!(cfg.package.version, "1.8.0");
    assert_eq!(cfg.package.binary_name.as_deref(), Some("order-history"));
    assert_eq!(cfg.package.binary_name(), "order-history");
}

#[test]
fn standalone_ship_toml_inherits_workspace_version_and_default_run_and_errors_without_cargo() {
    let ws = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        ws.path().join("Cargo.toml"),
        r#"[workspace]
members = ["app"]

[workspace.package]
version = "3.2.1"
"#,
    )
    .expect("write workspace Cargo.toml");

    let app = ws.path().join("app");
    std::fs::create_dir_all(&app).expect("mkdir app");
    std::fs::write(
        app.join("Cargo.toml"),
        r#"[package]
name = "app-pkg"
default-run = "app-cli"
version.workspace = true
"#,
    )
    .expect("write member Cargo.toml");
    std::fs::write(app.join("Ship.toml"), "[package]\nname = \"My App\"\n")
        .expect("write Ship.toml");

    let cfg = ShipConfig::load_from_dir(&app).expect("load workspace member Ship.toml");
    assert_eq!(cfg.package.version, "3.2.1");
    assert_eq!(cfg.package.binary_name.as_deref(), Some("app-cli"));

    // Standalone Ship.toml without version and without Cargo.toml must fail clearly.
    let orphan = tempfile::tempdir().expect("tempdir");
    let orphan_ship = orphan.path().join("Ship.toml");
    std::fs::write(&orphan_ship, "[package]\nname = \"Orphan\"\n").expect("write orphan Ship.toml");
    let err = ShipConfig::load(&orphan_ship).unwrap_err();
    assert!(
        err.to_string().contains("package.version"),
        "expected missing package.version error, got: {err}"
    );
}

#[test]
fn distribute_homebrew_and_api_key_warnings_parse_and_validate() {
    let toml_str = r#"
[package]
name = "Order History"
version = "0.2.0"

[macos]
api-key-path = "keys/AuthKey.p8"
api-key-id = "KEY123"

[distribute.homebrew]
tap = "acme/homebrew-tap"
token = "order-history"
cask-name = "Order History"
commit-message = "chore(cask): bump {token} to {version}"
"#;

    let cfg: ShipConfig = toml::from_str(toml_str).expect("parse distribute.homebrew");
    let hb = cfg
        .distribute
        .as_ref()
        .and_then(|d| d.homebrew.as_ref())
        .expect("homebrew config");
    assert_eq!(hb.tap, "acme/homebrew-tap");
    assert_eq!(hb.token.as_deref(), Some("order-history"));
    assert_eq!(hb.cask_name.as_deref(), Some("Order History"));
    assert_eq!(
        hb.commit_message.as_deref(),
        Some("chore(cask): bump {token} to {version}")
    );

    let warnings = validate_config(&cfg);
    assert!(
        warnings
            .iter()
            .any(|w| w.message.contains("SHIP_APPLE_API_KEY_PATH"))
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.message.contains("SHIP_APPLE_API_KEY_ID"))
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.message.contains("Partial App Store Connect API key"))
    );

    // `[package.metadata.ship.distribute.homebrew]` also works.
    let dir = tempfile::tempdir().expect("tempdir");
    let cargo_toml = dir.path().join("Cargo.toml");
    std::fs::write(
        &cargo_toml,
        r#"
[package]
name = "order-history"
version = "0.2.0"

[package.metadata.ship]
name = "Order History"

[package.metadata.ship.distribute.homebrew]
tap = "acme/homebrew-tap"
"#,
    )
    .expect("write Cargo.toml");
    let from_cargo = ShipConfig::load_from_cargo_toml(&cargo_toml).expect("load metadata");
    assert_eq!(
        from_cargo
            .distribute
            .as_ref()
            .and_then(|d| d.homebrew.as_ref())
            .map(|h| h.tap.as_str()),
        Some("acme/homebrew-tap")
    );
}

#[test]
fn discover_legal_notice_files_finds_standard_regular_files_in_sorted_order() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("THIRD_PARTY_NOTICES.md"), "notices").unwrap();
    std::fs::write(dir.path().join("LICENSE-MIT"), "mit").unwrap();
    std::fs::write(dir.path().join("LICENSE-APACHE"), "apache").unwrap();
    std::fs::write(dir.path().join("NOTICE"), "notice").unwrap();
    // Non-matching files and directories named like legal files must be ignored.
    std::fs::write(dir.path().join("README.md"), "readme").unwrap();
    std::fs::create_dir(dir.path().join("LICENSE")).unwrap();

    let found = discover_legal_notice_files(dir.path());
    let names: Vec<&str> = found
        .iter()
        .map(|p| p.file_name().unwrap().to_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "LICENSE-APACHE",
            "LICENSE-MIT",
            "NOTICE",
            "THIRD_PARTY_NOTICES.md",
        ]
    );

    // Absent directory returns empty list rather than failing.
    assert!(discover_legal_notice_files(&dir.path().join("does-not-exist")).is_empty());
}

#[test]
fn discover_legal_notice_files_dedupes_explicit_asset_entries() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("THIRD_PARTY_NOTICES.md"), "notices").unwrap();
    std::fs::write(dir.path().join("LICENSE-MIT"), "mit").unwrap();
    std::fs::write(dir.path().join("NOTICE.txt"), "notice").unwrap();

    let explicit = vec![
        "THIRD_PARTY_NOTICES.md".to_string(),
        "./LICENSE-MIT".to_string(),
        "assets/logo.png".to_string(),
    ];
    let deduped = discover_legal_notice_files_deduped(dir.path(), &explicit);
    assert_eq!(deduped, vec![dir.path().join("NOTICE.txt")]);

    let explicit_windows_rel = vec![r".\THIRD_PARTY_NOTICES.md".to_string()];
    let deduped_win = discover_legal_notice_files_deduped(dir.path(), &explicit_windows_rel);
    let names_win: Vec<&str> = deduped_win
        .iter()
        .map(|p| p.file_name().unwrap().to_str().unwrap())
        .collect();
    assert_eq!(names_win, vec!["LICENSE-MIT", "NOTICE.txt"]);

    let abs_notice = dir
        .path()
        .join("THIRD_PARTY_NOTICES.md")
        .to_string_lossy()
        .into_owned();
    let deduped_abs = discover_legal_notice_files_deduped(dir.path(), &[abs_notice]);
    assert!(
        !deduped_abs
            .iter()
            .any(|p| p.file_name().and_then(|n| n.to_str()) == Some("THIRD_PARTY_NOTICES.md"))
    );
}

#[test]
fn assets_include_legal_notices_defaults_true_and_supports_opt_out() {
    let default_cfg: ShipConfig = toml::from_str(MINIMAL_TOML).expect("parse minimal");
    assert!(default_cfg.include_legal_notices());

    let implicit_assets: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"

[assets]
files = ["data/config.json"]
"#,
    )
    .expect("parse assets without include-legal-notices");
    assert!(implicit_assets.include_legal_notices());

    let opted_out: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"

[assets]
include-legal-notices = false
"#,
    )
    .expect("parse assets opt-out");
    assert!(!opted_out.include_legal_notices());
}

#[test]
fn rpm_config_round_trips_and_rejects_unknown_keys() {
    let toml_str = r#"
[package]
name = "My App"
binary-name = "my-app"
version = "1.2.3"
formats = ["app", "dmg", "deb", "rpm"]

[linux]
dependencies = ["glibc"]
category = "Development"

[linux.rpm]
package-name = "my-app"
release = "1.fc41"
epoch = 2
summary = "Short RPM summary"
group = "Development/Tools"
vendor = "Acme"
compression = "gzip"
requires = ["glibc >= 2.34"]
provides = ["my-app-cli"]
conflicts = ["my-app-legacy"]
obsoletes = ["old-my-app"]
recommends = ["xdg-utils"]
suggests = ["bash-completion"]
desktop-template = "assets/app.desktop"
pre-install-script = "echo pre"
post-install-script = "echo post"
pre-uninstall-script = "echo preun"
post-uninstall-script = "echo postun"

[linux.rpm.files]
"docs/guide.txt" = "/usr/share/doc/my-app/guide.txt"

[linux.rpm.config-files]
"etc/my-app.toml" = "/etc/my-app/config.toml"
"#;

    let cfg: ShipConfig = toml::from_str(toml_str).expect("parse full [linux.rpm] config");
    assert_eq!(
        cfg.formats_for(Platform::Linux).unwrap(),
        vec!["deb", "rpm"]
    );
    assert_eq!(
        cfg.formats_for(Platform::Macos).unwrap(),
        vec!["app", "dmg"]
    );

    let rpm = cfg
        .linux
        .as_ref()
        .and_then(|l| l.rpm.as_ref())
        .expect("[linux.rpm] parsed");
    assert_eq!(rpm.package_name.as_deref(), Some("my-app"));
    assert_eq!(rpm.release.as_deref(), Some("1.fc41"));
    assert_eq!(rpm.epoch, Some(2));
    assert_eq!(rpm.requires, vec!["glibc >= 2.34"]);
    assert_eq!(
        rpm.config_files.get("etc/my-app.toml").map(String::as_str),
        Some("/etc/my-app/config.toml")
    );

    // TOML round-trip preserves [linux.rpm].
    let serialized = toml::to_string(&cfg).expect("serialize ShipConfig");
    let reparsed: ShipConfig = toml::from_str(&serialized).expect("reparse ShipConfig");
    assert_eq!(
        reparsed.linux.unwrap().rpm.unwrap().release.as_deref(),
        Some("1.fc41")
    );

    // Unknown key under [linux.rpm] fails loudly (deny_unknown_fields).
    let bad = r#"
[package]
name = "demo"
version = "1.0.0"

[linux.rpm]
package_name = "demo"
"#;
    let err = toml::from_str::<ShipConfig>(bad).unwrap_err();
    assert!(err.to_string().contains("package_name"), "got: {err}");
}

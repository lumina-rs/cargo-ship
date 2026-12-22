use super::dmg::{build_create_dmg_args, build_hdiutil_args, dmg_filename, has_custom_dmg_layout};
use super::signing::{
    MacosNotarization, SignTarget, build_codesign_args, build_notarytool_log_args,
    build_notarytool_submit_args, build_stapler_args, collect_app_sign_targets, is_mach_o_file,
    parse_notarytool_output, resolve_signing_with,
};
use super::split_macos_formats;
use crate::config::{DmgConfig, DmgPosition, DmgSize, ShipConfig};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

#[test]
fn split_macos_formats_handles_default_app_dmg_and_both() {
    assert_eq!(split_macos_formats(&[]), (true, true));
    assert_eq!(split_macos_formats(&["app".into()]), (true, false));
    assert_eq!(split_macos_formats(&["dmg".into()]), (false, true));
    assert_eq!(
        split_macos_formats(&["app".into(), "dmg".into()]),
        (true, true)
    );
    assert_eq!(
        split_macos_formats(&["DMG".into(), "APP".into()]),
        (true, true)
    );
}

#[test]
fn dmg_filename_matches_cargo_packager_architecture_conventions() {
    assert_eq!(
        dmg_filename("Order History", "1.2.3", "aarch64-apple-darwin"),
        "Order History_1.2.3_aarch64.dmg"
    );
    assert_eq!(
        dmg_filename("Order History", "1.2.3", "x86_64-apple-darwin"),
        "Order History_1.2.3_x64.dmg"
    );
    assert_eq!(
        dmg_filename("Order History", "1.2.3", "universal-apple-darwin"),
        "Order History_1.2.3_universal.dmg"
    );
}

#[test]
fn resolve_signing_handles_env_precedence_no_sign_and_partial_errors() {
    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "Demo"
version = "1.0.0"

[macos]
signing-identity = "Developer ID Application: Config"
entitlements = "assets/entitlements.plist"
api-key-path = "keys/cfg.p8"
api-key-id = "CFGKEY"
api-issuer = "00000000-0000-0000-0000-000000000001"
"#,
    )
    .unwrap();

    // Config-only resolution.
    let resolved = resolve_signing_with(&cfg, Path::new("/proj"), false, |_| None).unwrap();
    assert!(resolved.is_configured());
    assert!(!resolved.is_ad_hoc());
    assert!(resolved.will_notarize());
    assert!(!resolved.needs_default_entitlements());
    assert_eq!(
        resolved.signing_identity.as_deref(),
        Some("Developer ID Application: Config")
    );
    assert_eq!(
        resolved.entitlements,
        Some(PathBuf::from("/proj/assets/entitlements.plist"))
    );
    assert_eq!(
        resolved.notarization,
        Some(MacosNotarization::ApiKey {
            key_path: PathBuf::from("/proj/keys/cfg.p8"),
            key_id: "CFGKEY".into(),
            issuer: "00000000-0000-0000-0000-000000000001".into(),
        })
    );

    // Env overrides config.
    let env: HashMap<&str, &str> = HashMap::from([
        ("SHIP_MACOS_SIGNING_IDENTITY", "-"),
        ("SHIP_APPLE_API_KEY_PATH", "/ci/env.p8"),
        ("SHIP_APPLE_API_KEY_ID", "ENVKEY"),
        (
            "SHIP_APPLE_API_ISSUER",
            "00000000-0000-0000-0000-000000000002",
        ),
    ]);
    let from_env = resolve_signing_with(&cfg, Path::new("/proj"), false, |k| {
        env.get(k).map(|v| (*v).to_string())
    })
    .unwrap();
    assert!(from_env.is_ad_hoc());
    assert!(!from_env.will_notarize());
    assert_eq!(
        from_env.notarization,
        Some(MacosNotarization::ApiKey {
            key_path: PathBuf::from("/ci/env.p8"),
            key_id: "ENVKEY".into(),
            issuer: "00000000-0000-0000-0000-000000000002".into(),
        })
    );

    // `--no-sign` clears everything.
    let unsigned = resolve_signing_with(&cfg, Path::new("/proj"), true, |k| {
        env.get(k).map(|v| (*v).to_string())
    })
    .unwrap();
    assert!(!unsigned.is_configured());
    assert!(unsigned.entitlements.is_none());
    assert!(unsigned.notarization.is_none());

    // Partial Apple ID credentials fail fast.
    let minimal: ShipConfig =
        toml::from_str("[package]\nname = \"Demo\"\nversion = \"1.0.0\"\n").unwrap();
    let partial: HashMap<&str, &str> = HashMap::from([("SHIP_APPLE_ID", "dev@example.com")]);
    let err = resolve_signing_with(&minimal, Path::new("/proj"), false, |k| {
        partial.get(k).map(|v| (*v).to_string())
    })
    .unwrap_err();
    assert!(err.to_string().contains("SHIP_APPLE_PASSWORD"));
}

#[test]
fn collect_app_sign_targets_orders_deepest_first_and_skips_non_mach_o_and_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("Demo.app");
    let macos_dir = app.join("Contents/MacOS");
    let resources_dir = app.join("Contents/Resources");
    let fw_versions = app.join("Contents/Frameworks/Foo.framework/Versions/A");
    fs::create_dir_all(&macos_dir).unwrap();
    fs::create_dir_all(&resources_dir).unwrap();
    fs::create_dir_all(&fw_versions).unwrap();

    // 64-bit little-endian Mach-O header (0xCFFAEDFE).
    let mach_o_64_le: [u8; 8] = [0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0x00, 0x00, 0x01];
    // Universal fat Mach-O header (0xCAFEBABE + nfat_arch = 2).
    let mach_o_fat: [u8; 8] = [0xca, 0xfe, 0xba, 0xbe, 0x00, 0x00, 0x00, 0x02];
    // Java `.class` header (0xCAFEBABE + minor=0, major=52 -> 0x00000034 = 52 > 32).
    let java_class: [u8; 8] = [0xca, 0xfe, 0xba, 0xbe, 0x00, 0x00, 0x00, 0x34];

    let main_bin = macos_dir.join("demo");
    let helper_bin = macos_dir.join("helper-from-hook");
    let fw_bin = fw_versions.join("Foo");
    let plist = app.join("Contents/Info.plist");
    let class_file = resources_dir.join("Test.class");
    let tiny_file = resources_dir.join("ok");

    fs::write(&main_bin, mach_o_fat).unwrap();
    fs::write(&helper_bin, mach_o_64_le).unwrap();
    fs::write(&fw_bin, mach_o_64_le).unwrap();
    fs::write(&plist, b"<plist/>").unwrap();
    fs::write(&class_file, java_class).unwrap();
    fs::write(&tiny_file, b"hi").unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(
            "A",
            app.join("Contents/Frameworks/Foo.framework/Versions/Current"),
        )
        .unwrap();
        symlink(&app, resources_dir.join("loop-back")).unwrap();
    }

    assert!(is_mach_o_file(&main_bin).unwrap());
    assert!(is_mach_o_file(&helper_bin).unwrap());
    assert!(!is_mach_o_file(&plist).unwrap());
    assert!(!is_mach_o_file(&class_file).unwrap());
    assert!(!is_mach_o_file(&tiny_file).unwrap());

    let targets = collect_app_sign_targets(&app).unwrap();
    let paths: Vec<&Path> = targets.iter().map(|t| t.path.as_path()).collect();

    // Non-Mach-O files must not appear.
    assert!(!paths.contains(&plist.as_path()));
    assert!(!paths.contains(&class_file.as_path()));
    assert!(!paths.contains(&tiny_file.as_path()));

    let fw_root = app.join("Contents/Frameworks/Foo.framework");
    let pos = |p: &Path| paths.iter().position(|x| *x == p).unwrap();

    // Deepest Mach-O inside framework signed before the framework bundle itself.
    assert!(pos(&fw_bin) < pos(&fw_root));
    // All inner Mach-O binaries and frameworks signed before the outer `.app`.
    assert!(pos(&fw_root) < pos(&app));
    assert!(pos(&main_bin) < pos(&app));
    assert!(pos(&helper_bin) < pos(&app));
    // Outer `.app` is always last.
    assert_eq!(
        targets.last(),
        Some(&SignTarget {
            path: app.clone(),
            is_native_binary: true,
        })
    );
    // Framework bundle itself is signed with `is_native_binary: false`.
    assert!(
        targets
            .iter()
            .any(|t| t.path == fw_root && !t.is_native_binary)
    );
}

#[test]
fn build_codesign_args_handles_dev_id_adhoc_and_dmg() {
    let dev_id = build_codesign_args(
        Path::new("/out/Demo.app"),
        "Developer ID Application: Acme (TEAM1)",
        Some(Path::new("/out/entitlements.plist")),
        true,
    );
    assert_eq!(
        dev_id,
        vec![
            OsString::from("--force"),
            OsString::from("--sign"),
            OsString::from("Developer ID Application: Acme (TEAM1)"),
            OsString::from("--entitlements"),
            OsString::from("/out/entitlements.plist"),
            OsString::from("--options"),
            OsString::from("runtime"),
            OsString::from("--timestamp"),
            OsString::from("/out/Demo.app"),
        ]
    );

    // Ad-hoc `-` omits `--timestamp` so offline signing succeeds.
    let adhoc = build_codesign_args(
        Path::new("/out/Demo.app"),
        "-",
        Some(Path::new("/out/entitlements.plist")),
        true,
    );
    assert!(!adhoc.contains(&OsString::from("--timestamp")));
    assert!(adhoc.contains(&OsString::from("--options")));
    assert!(adhoc.contains(&OsString::from("--entitlements")));

    // DMG signing (is_native_binary = false) omits `--options runtime` and `--entitlements`.
    let dmg = build_codesign_args(
        Path::new("/out/Demo_1.0.0_aarch64.dmg"),
        "Developer ID Application: Acme (TEAM1)",
        Some(Path::new("/out/entitlements.plist")),
        false,
    );
    assert!(!dmg.contains(&OsString::from("--options")));
    assert!(!dmg.contains(&OsString::from("--entitlements")));
    assert!(dmg.contains(&OsString::from("--timestamp")));
}

#[test]
fn notarytool_and_stapler_args_and_json_parsing() {
    let api_auth = MacosNotarization::ApiKey {
        key_path: PathBuf::from("/keys/AuthKey.p8"),
        key_id: "KEY123".into(),
        issuer: "ISSUER-UUID".into(),
    };
    let submit = build_notarytool_submit_args(Path::new("/tmp/Demo.zip"), &api_auth);
    assert_eq!(
        submit,
        vec![
            OsString::from("notarytool"),
            OsString::from("submit"),
            OsString::from("/tmp/Demo.zip"),
            OsString::from("--wait"),
            OsString::from("--output-format"),
            OsString::from("json"),
            OsString::from("--key"),
            OsString::from("/keys/AuthKey.p8"),
            OsString::from("--key-id"),
            OsString::from("KEY123"),
            OsString::from("--issuer"),
            OsString::from("ISSUER-UUID"),
        ]
    );

    let log = build_notarytool_log_args("sub-42", &api_auth);
    assert!(log.contains(&OsString::from("log")));
    assert!(log.contains(&OsString::from("sub-42")));

    let apple_id_auth = MacosNotarization::AppleId {
        apple_id: "dev@example.com".into(),
        password: "pw".into(),
        team_id: "TEAM123456".into(),
    };
    let submit_id = build_notarytool_submit_args(Path::new("/out/Demo.dmg"), &apple_id_auth);
    assert!(submit_id.contains(&OsString::from("--apple-id")));
    assert!(submit_id.contains(&OsString::from("--password")));
    assert!(submit_id.contains(&OsString::from("--team-id")));

    let staple = build_stapler_args(Path::new("/out/Demo.app"));
    assert_eq!(
        staple,
        vec![
            OsString::from("stapler"),
            OsString::from("staple"),
            OsString::from("-v"),
            OsString::from("/out/Demo.app"),
        ]
    );

    let ok = parse_notarytool_output(
        r#"{"id":"abc-123","status":"Accepted","message":"Processing complete"}"#,
    )
    .unwrap();
    assert_eq!(ok.id, "abc-123");
    assert_eq!(ok.status, "Accepted");

    assert!(parse_notarytool_output("not-json").is_err());
}

#[test]
fn dmg_command_args_for_hdiutil_and_create_dmg() {
    let hdi = build_hdiutil_args(
        "Order History",
        Path::new("/tmp/stage"),
        Path::new("/out/Order History_1.0.0_aarch64.dmg"),
    );
    assert_eq!(
        hdi,
        vec![
            OsString::from("create"),
            OsString::from("-volname"),
            OsString::from("Order History"),
            OsString::from("-srcfolder"),
            OsString::from("/tmp/stage"),
            OsString::from("-ov"),
            OsString::from("-format"),
            OsString::from("UDZO"),
            OsString::from("-imagekey"),
            OsString::from("zlib-level=9"),
            OsString::from("/out/Order History_1.0.0_aarch64.dmg"),
        ]
    );

    let dmg_cfg = DmgConfig {
        background: Some(PathBuf::from("assets/bg.png")),
        window_position: Some(DmgPosition::new(400, 200)),
        window_size: Some(DmgSize::new(660, 400)),
        app_position: Some(DmgPosition::new(180, 170)),
        application_folder_position: Some(DmgPosition::new(480, 170)),
    };

    let cdmg = build_create_dmg_args(
        "Order History",
        "Order History.app",
        Some(&dmg_cfg),
        Path::new("/proj"),
        Some(Path::new("/icons/app.icns")),
        true,
        Path::new("/out/Order History_1.0.0_aarch64.dmg"),
        Path::new("/tmp/stage"),
    );
    assert!(cdmg.contains(&OsString::from("--background")));
    assert!(cdmg.contains(&OsString::from("/proj/assets/bg.png")));
    assert!(cdmg.contains(&OsString::from("--volicon")));
    assert!(cdmg.contains(&OsString::from("/icons/app.icns")));
    assert!(cdmg.contains(&OsString::from("--window-pos")));
    assert!(cdmg.contains(&OsString::from("--skip-jenkins")));
    assert_eq!(cdmg.last(), Some(&OsString::from("/tmp/stage")));

    let mut ship: ShipConfig =
        toml::from_str("[package]\nname = \"Demo\"\nversion = \"1.0.0\"\n").unwrap();
    assert!(!has_custom_dmg_layout(&ship));
    ship.macos = Some(crate::config::MacosConfig {
        dmg: Some(dmg_cfg),
        ..Default::default()
    });
    assert!(has_custom_dmg_layout(&ship));
}

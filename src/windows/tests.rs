use super::portable::*;
use super::signing::*;
use crate::config::ShipConfig;
use std::fs;
use std::path::{Path, PathBuf};

#[test]
fn portable_filename_sanitizes_illegal_chars_and_reserved_names() {
    assert_eq!(
        portable_exe_filename("TaskFlow", "taskflow"),
        "TaskFlow.exe"
    );
    assert_eq!(
        portable_exe_filename("Order History", "order-history"),
        "Order History.exe"
    );
    assert_eq!(
        portable_exe_filename("my:app/2*?", "my-app"),
        "my app 2.exe"
    );
    assert_eq!(portable_exe_filename("CON", "con-tool"), "con-tool.exe");
    assert_eq!(portable_exe_filename("nul.txt", "my-tool"), "my-tool.exe");
    assert_eq!(portable_exe_filename("   ...", "fallback"), "fallback.exe");
    assert_eq!(
        portable_exe_filename("Already.exe", "already"),
        "Already.exe"
    );
}

#[test]
fn parse_windows_version_quad_handles_semver_and_build_meta() {
    assert_eq!(parse_windows_version_quad("1.2.3"), (1, 2, 3, 0));
    assert_eq!(parse_windows_version_quad("0.4.2-rc.1"), (0, 4, 2, 0));
    assert_eq!(parse_windows_version_quad("2.5.1+42"), (2, 5, 1, 42));
    assert_eq!(parse_windows_version_quad("1.2.3.4"), (1, 2, 3, 4));
    assert_eq!(parse_windows_version_quad("1.2"), (1, 2, 0, 0));
}

#[test]
fn default_manifest_contains_dpi_utf8_and_escaped_metadata() {
    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "TaskFlow"
binary-name = "taskflow"
version = "1.2.3"
identifier = "com.example.taskflow"
description = "Fast & <clean> tasks"
"#,
    )
    .unwrap();

    let xml = render_default_manifest(&cfg);
    assert!(xml.contains(r#"name="com.example.taskflow""#));
    assert!(xml.contains(r#"version="1.2.3.0""#));
    assert!(xml.contains("<description>Fast &amp; &lt;clean&gt; tasks</description>"));
    assert!(xml.contains("PerMonitorV2"));
    assert!(xml.contains("<activeCodePage"));
    assert!(xml.contains(r#"level="asInvoker""#));
}

#[test]
fn signtool_args_support_pfx_thumbprint_and_tsp() {
    let pfx = ResolvedWindowsSigning {
        sign_command: None,
        certificate_path: Some(PathBuf::from("certs/app.pfx")),
        certificate_password: Some("secret".into()),
        certificate_thumbprint: None,
        timestamp_url: Some("http://timestamp.digicert.com".into()),
        tsp: true,
        digest_algorithm: "sha256".into(),
    };
    let args =
        build_signtool_args(Path::new("target/ship/TaskFlow.exe"), "TaskFlow", &pfx).unwrap();
    assert_eq!(
        args,
        vec![
            "sign",
            "/fd",
            "sha256",
            "/f",
            "certs/app.pfx",
            "/p",
            "secret",
            "/d",
            "TaskFlow",
            "/tr",
            "http://timestamp.digicert.com",
            "/td",
            "sha256",
            "target/ship/TaskFlow.exe",
        ]
    );

    let thumb = ResolvedWindowsSigning {
        sign_command: None,
        certificate_path: None,
        certificate_password: None,
        certificate_thumbprint: Some("ABCDEF1234".into()),
        timestamp_url: Some("http://timestamp.digicert.com".into()),
        tsp: false,
        digest_algorithm: "sha256".into(),
    };
    let args = build_signtool_args(Path::new("app.exe"), "My App", &thumb).unwrap();
    assert_eq!(
        args,
        vec![
            "sign",
            "/fd",
            "sha256",
            "/sha1",
            "ABCDEF1234",
            "/d",
            "My App",
            "/t",
            "http://timestamp.digicert.com",
            "app.exe",
        ]
    );
}

#[test]
fn find_signtool_in_kits_dir_picks_newest_sdk_version() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("10.0.19041.0").join("x64");
    let new = dir.path().join("10.0.26100.0").join("x64");
    fs::create_dir_all(&old).unwrap();
    fs::create_dir_all(&new).unwrap();
    fs::write(old.join("signtool.exe"), b"").unwrap();
    fs::write(new.join("signtool.exe"), b"").unwrap();

    let found = find_signtool_in_kits_dir(dir.path(), "x64").unwrap();
    assert_eq!(found, new.join("signtool.exe"));
}

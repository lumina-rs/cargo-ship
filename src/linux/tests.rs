//! Unit tests for pure-Rust Linux `.rpm` packaging.

use super::rpm::{
    normalize_rpm_dest, package_rpm, parse_rpm_compression, parse_rpm_dependency,
    render_desktop_entry, rpm_arch_from_target, rpm_package_name, rpm_package_slug,
    rpm_version_from_semver, validate_rpm_config, validate_rpm_release,
};
use crate::config::ShipConfig;
use image::{ImageBuffer, Rgba};
use std::collections::BTreeMap;
use std::fs;

#[test]
fn semver_to_rpm_version_normalizes_prereleases_and_build_metadata() {
    assert_eq!(rpm_version_from_semver("1.2.3").unwrap(), "1.2.3");
    assert_eq!(
        rpm_version_from_semver("1.2.3-alpha.1").unwrap(),
        "1.2.3~alpha.1"
    );
    assert_eq!(
        rpm_version_from_semver("0.3.0-rc-2+build.42").unwrap(),
        "0.3.0~rc.2"
    );
    assert_eq!(rpm_version_from_semver("2.0.0+git123").unwrap(), "2.0.0");

    assert!(rpm_version_from_semver("").is_err());
    assert!(rpm_version_from_semver("1.0 0").is_err());
    assert!(rpm_version_from_semver("1.0-").is_err());
    assert!(rpm_version_from_semver("-alpha").is_err());
}

#[test]
fn rpm_arch_maps_standard_rust_triples() {
    assert_eq!(rpm_arch_from_target("x86_64-unknown-linux-gnu"), "x86_64");
    assert_eq!(rpm_arch_from_target("aarch64-unknown-linux-gnu"), "aarch64");
    assert_eq!(rpm_arch_from_target("i686-unknown-linux-gnu"), "i686");
    assert_eq!(
        rpm_arch_from_target("armv7-unknown-linux-gnueabihf"),
        "armv7hl"
    );
    assert_eq!(
        rpm_arch_from_target("riscv64gc-unknown-linux-gnu"),
        "riscv64"
    );
    assert_eq!(
        rpm_arch_from_target("powerpc64le-unknown-linux-gnu"),
        "ppc64le"
    );
    assert_eq!(rpm_arch_from_target("s390x-unknown-linux-gnu"), "s390x");
}

#[test]
fn rpm_package_name_sanitizes_spaces_and_honors_override() {
    assert_eq!(
        rpm_package_slug("Order History").as_deref(),
        Some("order-history")
    );
    assert_eq!(rpm_package_slug("my_app").as_deref(), Some("my_app"));

    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "Order History"
version = "1.0.0"

[linux.rpm]
package-name = "order-history-rpm"
"#,
    )
    .unwrap();
    assert_eq!(rpm_package_name(&cfg).unwrap(), "order-history-rpm");

    let bad: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "1.0.0"

[linux.rpm]
package-name = "bad name"
"#,
    )
    .unwrap();
    assert!(rpm_package_name(&bad).is_err());
}

#[test]
fn rpm_dependency_parser_handles_bare_versioned_and_rich_deps() {
    let bare = parse_rpm_dependency("requires", "glibc").unwrap();
    assert_eq!(bare.to_string(), "glibc");

    let ge = parse_rpm_dependency("requires", "glibc >= 2.34").unwrap();
    assert_eq!(ge.to_string(), "glibc >= 2.34");

    let compact = parse_rpm_dependency("requires", "pkgconfig(gtk4)>=4.10").unwrap();
    assert_eq!(compact.to_string(), "pkgconfig(gtk4) >= 4.10");

    let eq = parse_rpm_dependency("requires", "foo == 1.0").unwrap();
    assert_eq!(eq.to_string(), "foo = 1.0");

    let lt = parse_rpm_dependency("conflicts", "legacy < 2.0").unwrap();
    assert_eq!(lt.to_string(), "legacy < 2.0");

    let rich = parse_rpm_dependency("requires", "(libX11 or libwayland-client)").unwrap();
    assert_eq!(rich.to_string(), "(libX11 or libwayland-client)");

    assert!(parse_rpm_dependency("requires", "").is_err());
    assert!(parse_rpm_dependency("requires", "glibc >=").is_err());
    assert!(parse_rpm_dependency("requires", "glibc 2.34").is_err());
}

#[test]
fn release_compression_and_destination_validation_reject_bad_inputs() {
    assert_eq!(validate_rpm_release("1.fc41").unwrap(), "1.fc41");
    assert!(validate_rpm_release("1-2").is_err());
    assert!(validate_rpm_release("").is_err());

    assert_eq!(
        parse_rpm_compression("gzip").unwrap(),
        rpm::CompressionType::Gzip
    );
    assert_eq!(
        parse_rpm_compression("none").unwrap(),
        rpm::CompressionType::None
    );
    assert!(parse_rpm_compression("lz4").is_err());

    assert_eq!(
        normalize_rpm_dest("files", "usr/share/demo/readme.txt").unwrap(),
        "/usr/share/demo/readme.txt"
    );
    assert_eq!(
        normalize_rpm_dest("files", "/etc/demo/config.toml").unwrap(),
        "/etc/demo/config.toml"
    );
    assert!(normalize_rpm_dest("files", "/etc/../passwd").is_err());
    assert!(normalize_rpm_dest("files", "").is_err());
}

#[test]
fn desktop_entry_renders_startup_notify_categories_and_mime_types() {
    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "Order History"
binary-name = "order-history"
version = "1.0.0"
description = "Inspect recent orders"

[linux]
category = "Development"

[[file-associations]]
extensions = ["ord"]
mime-type = "application/x-order"

[[deep-link-protocols]]
schemes = ["orders"]
"#,
    )
    .unwrap();

    let rpm_cfg = cfg
        .linux
        .as_ref()
        .and_then(|l| l.rpm.clone())
        .unwrap_or_default();
    let rendered = render_desktop_entry(&cfg, &rpm_cfg, std::path::Path::new(".")).unwrap();

    assert!(rendered.contains("StartupNotify=true"), "{rendered}");
    assert!(rendered.contains("Categories=Development;"), "{rendered}");
    assert!(
        rendered.contains("Comment=Inspect recent orders"),
        "{rendered}"
    );
    assert!(rendered.contains("Exec=order-history %U"), "{rendered}");
    assert!(rendered.contains("Icon=order-history"), "{rendered}");
    assert!(rendered.contains("Name=Order History"), "{rendered}");
    assert!(
        rendered.contains("MimeType=application/x-order;x-scheme-handler/orders;"),
        "{rendered}"
    );
}

#[test]
fn validate_rpm_config_catches_invalid_settings_before_build() {
    let bad_rel: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "1.0.0"

[linux]
formats = ["rpm"]

[linux.rpm]
release = "1-bad"
"#,
    )
    .unwrap();
    assert!(validate_rpm_config(&bad_rel).is_err());

    let bad_dep: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "1.0.0"

[linux]
formats = ["rpm"]
dependencies = ["glibc >="]
"#,
    )
    .unwrap();
    assert!(validate_rpm_config(&bad_dep).is_err());
}

#[test]
fn package_rpm_produces_parseable_rpm_with_files_metadata_and_flags() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("assets/themes")).unwrap();
    fs::create_dir_all(root.join("etc")).unwrap();

    let bin = root.join("order-history");
    fs::write(&bin, b"#!/bin/sh\necho hi\n").unwrap();
    fs::write(root.join("LICENSE-MIT"), b"MIT License text\n").unwrap();
    fs::write(root.join("assets/themes/dark.toml"), b"name = 'dark'\n").unwrap();
    fs::write(root.join("etc/order-history.toml"), b"port = 8080\n").unwrap();

    let icon_path = root.join("icon_64x64.png");
    let img = ImageBuffer::from_pixel(64, 64, Rgba([20u8, 120, 240, 255]));
    img.save(&icon_path).unwrap();

    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "Order History"
binary-name = "order-history"
version = "0.4.0-rc.1"
description = "Order inspection tool\nSecond line of description."
authors = ["Jane Doe <jane@example.com>"]
license = "MIT"
homepage = "https://example.com/orders"

[assets]
files = ["assets/themes/*.toml"]

[linux]
formats = ["rpm"]
category = "Utility"

[linux.rpm]
release = "2.fc41"
epoch = 1
vendor = "Example Corp"
group = "Applications/System"
requires = ["glibc >= 2.34", "mesa-libGL"]
provides = ["order-history-tool = 0.4.0"]
conflicts = ["legacy-orders < 1.0"]
obsoletes = ["old-orders"]
recommends = ["xdg-utils"]
suggests = ["bash-completion"]
post-install-script = "update-desktop-database /usr/share/applications >/dev/null 2>&1 || :"

[linux.rpm.config-files]
"etc/order-history.toml" = "/etc/order-history/config.toml"
"#,
    )
    .unwrap();

    let out_dir = root.join("out");
    let rpm_path = package_rpm(
        &cfg,
        &bin,
        &[icon_path],
        "x86_64-unknown-linux-gnu",
        root,
        Some(&out_dir),
        &None,
    )
    .expect("package_rpm should succeed");

    assert_eq!(
        rpm_path.file_name().and_then(|n| n.to_str()),
        Some("order-history-0.4.0~rc.1-2.fc41.x86_64.rpm")
    );

    let pkg = rpm::Package::open(&rpm_path).expect("rpm::Package::open should parse built RPM");
    assert_eq!(pkg.metadata.get_name().unwrap(), "order-history");
    assert_eq!(pkg.metadata.get_version().unwrap(), "0.4.0~rc.1");
    assert_eq!(pkg.metadata.get_release().unwrap(), "2.fc41");
    assert_eq!(pkg.metadata.get_epoch().unwrap(), 1);
    assert_eq!(pkg.metadata.get_arch().unwrap(), "x86_64");
    assert_eq!(pkg.metadata.get_license().unwrap(), "MIT");
    assert_eq!(pkg.metadata.get_summary().unwrap(), "Order inspection tool");
    assert_eq!(
        pkg.metadata.get_url().unwrap(),
        "https://example.com/orders"
    );
    assert_eq!(pkg.metadata.get_vendor().unwrap(), "Example Corp");
    assert_eq!(
        pkg.metadata.get_packager().unwrap(),
        "Jane Doe <jane@example.com>"
    );
    assert_eq!(pkg.metadata.get_group().unwrap(), "Applications/System");

    let requires: Vec<String> = pkg
        .metadata
        .get_requires()
        .unwrap()
        .into_iter()
        .map(|d| d.to_string())
        .collect();
    assert!(
        requires.iter().any(|d| d == "glibc >= 2.34"),
        "{requires:?}"
    );
    assert!(requires.iter().any(|d| d == "mesa-libGL"), "{requires:?}");

    let provides: Vec<String> = pkg
        .metadata
        .get_provides()
        .unwrap()
        .into_iter()
        .map(|d| d.to_string())
        .collect();
    assert!(
        provides.iter().any(|d| d == "order-history-tool = 0.4.0"),
        "{provides:?}"
    );

    let conflicts: Vec<String> = pkg
        .metadata
        .get_conflicts()
        .unwrap()
        .into_iter()
        .map(|d| d.to_string())
        .collect();
    assert!(
        conflicts.iter().any(|d| d == "legacy-orders < 1.0"),
        "{conflicts:?}"
    );

    let obsoletes: Vec<String> = pkg
        .metadata
        .get_obsoletes()
        .unwrap()
        .into_iter()
        .map(|d| d.to_string())
        .collect();
    assert!(obsoletes.iter().any(|d| d == "old-orders"), "{obsoletes:?}");

    let recommends: Vec<String> = pkg
        .metadata
        .get_recommends()
        .unwrap()
        .into_iter()
        .map(|d| d.to_string())
        .collect();
    assert!(
        recommends.iter().any(|d| d == "xdg-utils"),
        "{recommends:?}"
    );

    let suggests: Vec<String> = pkg
        .metadata
        .get_suggests()
        .unwrap()
        .into_iter()
        .map(|d| d.to_string())
        .collect();
    assert!(
        suggests.iter().any(|d| d == "bash-completion"),
        "{suggests:?}"
    );

    assert!(
        pkg.metadata
            .get_post_install_script()
            .unwrap()
            .script
            .contains("update-desktop-database")
    );

    // Verify file entries, permissions, flags, and extracted payload contents.
    let mut entries_by_path = BTreeMap::new();
    for entry in pkg.metadata.get_file_entries().unwrap() {
        entries_by_path.insert(entry.path().display().to_string(), entry);
    }

    let bin_entry = entries_by_path
        .get("/usr/bin/order-history")
        .expect("binary missing");
    assert_eq!(bin_entry.mode().permissions(), 0o755);

    let desktop_entry = entries_by_path
        .get("/usr/share/applications/order-history.desktop")
        .expect("desktop entry missing");
    assert_eq!(desktop_entry.mode().permissions(), 0o644);

    assert!(entries_by_path.contains_key("/usr/share/icons/hicolor/64x64/apps/order-history.png"));
    assert!(entries_by_path.contains_key("/usr/lib/order-history/assets/themes/dark.toml"));

    let license_entry = entries_by_path
        .get("/usr/share/licenses/order-history/LICENSE-MIT")
        .expect("license missing");
    assert!(license_entry.flags().contains(rpm::FileFlags::LICENSE));

    let config_entry = entries_by_path
        .get("/etc/order-history/config.toml")
        .expect("config file missing");
    assert!(config_entry.flags().contains(rpm::FileFlags::CONFIG));
    assert!(config_entry.flags().contains(rpm::FileFlags::NOREPLACE));

    // Verify payload decompression & exact contents.
    let mut contents = BTreeMap::new();
    for file_res in pkg.files().unwrap() {
        let file = file_res.unwrap();
        if let Some(bytes) = file.content() {
            contents.insert(file.metadata.path().display().to_string(), bytes.to_vec());
        }
    }
    assert_eq!(
        contents.get("/usr/bin/order-history").map(Vec::as_slice),
        Some(b"#!/bin/sh\necho hi\n".as_slice())
    );
    let desktop_text = String::from_utf8(
        contents
            .get("/usr/share/applications/order-history.desktop")
            .cloned()
            .unwrap(),
    )
    .unwrap();
    assert!(desktop_text.contains("StartupNotify=true"));
    assert!(desktop_text.contains("Categories=Utility;"));
}

#[test]
fn package_rpm_supports_custom_desktop_template_uncompressed_payload_and_extra_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("templates")).unwrap();
    fs::create_dir_all(root.join("extra-docs/sub")).unwrap();

    let bin = root.join("custom-cli");
    fs::write(&bin, b"binary-bytes").unwrap();
    fs::write(
        root.join("templates/custom.desktop"),
        "[Desktop Entry]\nName={{name}}\nExec={{exec}}\nX-Custom=yes\n",
    )
    .unwrap();
    fs::write(root.join("extra-docs/README.txt"), b"hello docs").unwrap();
    fs::write(root.join("extra-docs/sub/guide.txt"), b"nested guide").unwrap();

    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "Custom CLI"
binary-name = "custom-cli"
version = "1.0.0"

[linux]
formats = ["rpm"]

[linux.rpm]
compression = "none"
desktop-template = "templates/custom.desktop"

[linux.rpm.files]
"extra-docs" = "/usr/share/doc/custom-cli"
"#,
    )
    .unwrap();

    let out_dir = root.join("out");
    let rpm_path = package_rpm(
        &cfg,
        &bin,
        &[],
        "aarch64-unknown-linux-gnu",
        root,
        Some(&out_dir),
        &None,
    )
    .expect("uncompressed aarch64 rpm should build");

    assert_eq!(
        rpm_path.file_name().and_then(|n| n.to_str()),
        Some("custom-cli-1.0.0-1.aarch64.rpm")
    );

    let pkg = rpm::Package::open(&rpm_path).unwrap();
    assert_eq!(pkg.metadata.get_arch().unwrap(), "aarch64");
    assert_eq!(pkg.metadata.get_license().unwrap(), "Unspecified");

    let mut contents = BTreeMap::new();
    for file_res in pkg.files().unwrap() {
        let file = file_res.unwrap();
        if let Some(bytes) = file.content() {
            contents.insert(file.metadata.path().display().to_string(), bytes.to_vec());
        }
    }

    let desktop = String::from_utf8(
        contents
            .get("/usr/share/applications/custom-cli.desktop")
            .cloned()
            .unwrap(),
    )
    .unwrap();
    assert!(desktop.contains("X-Custom=yes"), "{desktop}");
    assert!(desktop.contains("Name=Custom CLI"), "{desktop}");
    assert_eq!(
        contents
            .get("/usr/share/doc/custom-cli/README.txt")
            .map(Vec::as_slice),
        Some(b"hello docs".as_slice())
    );
    assert_eq!(
        contents
            .get("/usr/share/doc/custom-cli/sub/guide.txt")
            .map(Vec::as_slice),
        Some(b"nested guide".as_slice())
    );
}

#[test]
fn package_rpm_honors_legal_notice_opt_out_and_directory_assets() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("assets/fonts")).unwrap();

    let bin = root.join("font-app");
    fs::write(&bin, b"elf-stub").unwrap();
    fs::write(root.join("LICENSE-MIT"), b"MIT").unwrap();
    fs::write(root.join("assets/fonts/Inter.woff2"), b"woff2-data").unwrap();

    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "font-app"
version = "1.0.0"

[assets]
files = ["assets/fonts"]
include-legal-notices = false

[linux]
formats = ["rpm"]
desktop-entry = false
"#,
    )
    .unwrap();

    let out_dir = root.join("out");
    let rpm_path = package_rpm(
        &cfg,
        &bin,
        &[],
        "x86_64-unknown-linux-gnu",
        root,
        Some(&out_dir),
        &None,
    )
    .expect("rpm with directory asset and legal opt-out should build");

    let pkg = rpm::Package::open(&rpm_path).unwrap();
    let paths: Vec<String> = pkg
        .metadata
        .get_file_entries()
        .unwrap()
        .into_iter()
        .map(|e| e.path().display().to_string())
        .collect();

    assert!(
        paths
            .iter()
            .any(|p| p == "/usr/lib/font-app/fonts/Inter.woff2"),
        "expected directory asset under /usr/lib/font-app/fonts/: {paths:?}"
    );
    assert!(
        !paths.iter().any(|p| p.contains("LICENSE-MIT")),
        "include-legal-notices = false must omit LICENSE-MIT: {paths:?}"
    );
}

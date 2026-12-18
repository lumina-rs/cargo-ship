use super::linux_fixups::*;
use super::*;
use std::collections::HashMap;

#[test]
fn parse_known_formats() {
    assert!(matches!(
        parse_format("app"),
        Ok(cargo_packager::PackageFormat::App)
    ));
    assert!(matches!(
        parse_format("dmg"),
        Ok(cargo_packager::PackageFormat::Dmg)
    ));
    assert!(matches!(
        parse_format("nsis"),
        Ok(cargo_packager::PackageFormat::Nsis)
    ));
    assert!(matches!(
        parse_format("deb"),
        Ok(cargo_packager::PackageFormat::Deb)
    ));
    assert!(matches!(
        parse_format("appimage"),
        Ok(cargo_packager::PackageFormat::AppImage)
    ));
    assert!(parse_format("unknown").is_err());
}

#[test]
fn category_mapping() {
    assert!(parse_category("public.app-category.developer-tools").is_some());
    assert!(parse_category("DeveloperTool").is_some());
    assert!(parse_category("not-a-real-category").is_none());
}

/// The keys cargo-packager's own template sets, which ours must keep.
#[test]
fn default_desktop_template_keeps_upstream_keys() {
    for key in [
        "Categories={{categories}}",
        "Comment={{comment}}",
        "Exec={{exec}} {{exec_arg}}",
        "Icon={{icon}}",
        "Name={{name}}",
        "Terminal=false",
        "Type=Application",
        "MimeType={{mime_type}}",
    ] {
        assert!(
            DESKTOP_ENTRY_TEMPLATE.contains(key),
            "default template dropped `{key}`"
        );
    }
}

/// The one key cargo-ship adds, and the reason this template exists.
#[test]
fn default_desktop_template_declares_startup_notify() {
    assert!(DESKTOP_ENTRY_TEMPLATE.contains("\nStartupNotify=true\n"));
}

/// A hardcoded WM class would be wrong for any app that sets its own
/// application id; the entry name and the default id already agree.
#[test]
fn default_desktop_template_sets_no_wm_class() {
    assert!(!DESKTOP_ENTRY_TEMPLATE.contains("StartupWMClass"));
}

fn linux_config(generate_desktop_entry: bool) -> cargo_packager::Config {
    let mut config = cargo_packager::Config::default();
    let mut linux = cargo_packager::config::LinuxConfig::default();
    linux.generate_desktop_entry = generate_desktop_entry;
    config.linux = Some(linux);
    config.deb = Some(cargo_packager::config::DebianConfig::default());
    config
}

#[test]
fn default_template_wanted_for_a_linux_entry() {
    assert!(needs_default_desktop_template(&linux_config(true)));
}

#[test]
fn default_template_skipped_when_no_entry_is_generated() {
    assert!(!needs_default_desktop_template(&linux_config(false)));
}

#[test]
fn default_template_never_overrides_a_custom_one() {
    let mut config = linux_config(true);
    if let Some(deb) = config.deb.as_mut() {
        deb.desktop_template = Some(PathBuf::from("/tmp/mine.hbs"));
    }
    assert!(!needs_default_desktop_template(&config));
}

/// macOS and Windows builds never populate `linux`, so nothing is written.
#[test]
fn default_template_skipped_off_linux() {
    assert!(!needs_default_desktop_template(
        &cargo_packager::Config::default()
    ));
}

#[test]
fn applying_the_template_writes_it_and_points_deb_at_it() {
    let dir = std::env::temp_dir().join(format!(
        "cargo-ship-desktop-template-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let mut config = linux_config(true);
    apply_default_desktop_template(&mut config, &dir).unwrap();

    let path = config
        .deb
        .as_ref()
        .and_then(|deb| deb.desktop_template.clone())
        .expect("deb template path");
    assert_eq!(path, dir.join("desktop-entry.hbs"));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        DESKTOP_ENTRY_TEMPLATE
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn build_config_minimal() {
    let ship_config: ShipConfig = toml::from_str(
        r#"
[package]
name = "test-app"
version = "1.0.0"
identifier = "com.example.test"
"#,
    )
    .unwrap();

    let binary_path = Path::new("/tmp/target/release/test-app");
    let result = build_packager_config(
        &ship_config,
        Platform::Macos,
        binary_path,
        &[],
        "aarch64-apple-darwin",
        Path::new("/tmp/project"),
    );
    assert!(result.is_ok());
    let cfg = result.unwrap();
    assert_eq!(cfg.product_name, "test-app");
    assert_eq!(cfg.version, "1.0.0");
    assert_eq!(cfg.identifier.as_deref(), Some("com.example.test"));
    assert!(cfg.macos.is_some());
}

#[test]
fn build_config_separates_display_name_and_binary_name() {
    let ship_config: ShipConfig = toml::from_str(
        r#"
[package]
name = "Order History"
binary-name = "order-history"
version = "1.0.0"
identifier = "com.example.order-history"
"#,
    )
    .unwrap();

    let binary_path = Path::new("/tmp/target/release/order-history");
    let cfg = build_packager_config(
        &ship_config,
        Platform::Linux,
        binary_path,
        &[],
        "x86_64-unknown-linux-gnu",
        Path::new("/tmp/project"),
    )
    .unwrap();

    assert_eq!(cfg.product_name, "Order History");
    assert_eq!(cfg.binaries.len(), 1);
    assert_eq!(cfg.binaries[0].path, Path::new("order-history"));
    assert_eq!(
        cfg.deb.as_ref().and_then(|d| d.package_name.as_deref()),
        Some("order-history")
    );
    assert!(cfg.icons.is_none());
}

#[test]
fn build_windows_config_maps_nsis_wix_signing_and_ico() {
    let ship_config: ShipConfig = toml::from_str(
        r#"
[package]
name = "TaskFlow"
binary-name = "taskflow"
version = "1.2.0"
identifier = "com.example.taskflow"

[windows]
formats = ["exe", "nsis", "wix"]
certificate-thumbprint = "DEADBEEF"
timestamp-url = "http://timestamp.digicert.com"
tsp = true
digest-algorithm = "sha256"
allow-downgrades = false

[windows.nsis]
compression = "lzma"
install-mode = "per-machine"
languages = ["English", "German"]
display-language-selector = true
appdata-paths = ["$LOCALAPPDATA/$PUBLISHER/$PRODUCTNAME"]

[windows.wix]
languages = ["en-US", "de-DE"]
fips-compliant = true
"#,
    )
    .unwrap();

    assert!(validate_for(&ship_config, Platform::Windows).is_ok());

    let ico = PathBuf::from("/tmp/ship-icons/icon.ico");
    let cfg = build_packager_config(
        &ship_config,
        Platform::Windows,
        Path::new("/tmp/target/x86_64-pc-windows-msvc/release/taskflow.exe"),
        std::slice::from_ref(&ico),
        "x86_64-pc-windows-msvc",
        Path::new("/tmp/project"),
    )
    .unwrap();

    // `"exe"` is handled outside cargo-packager, so only Nsis + Wix reach packager.
    assert_eq!(
        cfg.formats,
        Some(vec![
            cargo_packager::PackageFormat::Nsis,
            cargo_packager::PackageFormat::Wix,
        ])
    );

    let win = cfg.windows.expect("windows config");
    assert_eq!(win.certificate_thumbprint.as_deref(), Some("DEADBEEF"));
    assert_eq!(
        win.timestamp_url.as_deref(),
        Some("http://timestamp.digicert.com")
    );
    assert!(win.tsp);
    assert!(!win.allow_downgrades);
    assert_eq!(win.digest_algorithm.as_deref(), Some("sha256"));

    let nsis = cfg.nsis.expect("nsis config");
    assert_eq!(
        nsis.compression,
        Some(cargo_packager::config::NsisCompression::Lzma)
    );
    assert_eq!(
        nsis.install_mode,
        cargo_packager::config::NSISInstallerMode::PerMachine
    );
    assert_eq!(
        nsis.languages,
        Some(vec!["English".to_string(), "German".to_string()])
    );
    assert!(nsis.display_language_selector);
    assert_eq!(nsis.installer_icon, Some(ico));
    assert_eq!(
        nsis.appdata_paths,
        Some(vec!["$LOCALAPPDATA/$PUBLISHER/$PRODUCTNAME".to_string()])
    );

    let wix = cfg.wix.expect("wix config");
    assert!(wix.fips_compliant);
    assert_eq!(wix.languages.as_ref().map(Vec::len), Some(2));
}

#[test]
fn validate_for_rejects_bad_windows_nsis_options_and_accepts_exe() {
    let exe_only: ShipConfig = toml::from_str(
        r#"
[package]
name = "TaskFlow"
version = "0.1.0"
formats = ["exe"]
"#,
    )
    .unwrap();
    assert!(validate_for(&exe_only, Platform::Windows).is_ok());

    let bad_comp: ShipConfig = toml::from_str(
        r#"
[package]
name = "TaskFlow"
version = "0.1.0"

[windows]
formats = ["nsis"]

[windows.nsis]
compression = "gzip"
"#,
    )
    .unwrap();
    let err = validate_for(&bad_comp, Platform::Windows).unwrap_err();
    assert!(err.to_string().contains("compression"));

    let bad_mode: ShipConfig = toml::from_str(
        r#"
[package]
name = "TaskFlow"
version = "0.1.0"

[windows]
formats = ["nsis"]

[windows.nsis]
install-mode = "everybody"
"#,
    )
    .unwrap();
    let err = validate_for(&bad_mode, Platform::Windows).unwrap_err();
    assert!(err.to_string().contains("install-mode"));
}

#[test]
fn formats_for_windows_supports_windows_formats_and_legacy_installer() {
    let with_installer: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"

[windows]
installer = "wix"
"#,
    )
    .unwrap();
    assert_eq!(
        with_installer.formats_for(Platform::Windows).unwrap(),
        vec!["wix"]
    );

    let with_formats: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"
formats = ["dmg", "deb"]

[windows]
formats = ["exe", "nsis"]
"#,
    )
    .unwrap();
    assert_eq!(
        with_formats.formats_for(Platform::Windows).unwrap(),
        vec!["exe", "nsis"]
    );
}

#[test]
fn validate_for_rejects_appimage_without_icon_and_allows_deb_or_pacman() {
    let appimage_no_icon: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"

[linux]
formats = ["appimage"]
"#,
    )
    .unwrap();
    let err = validate_for(&appimage_no_icon, Platform::Linux).unwrap_err();
    assert!(
        err.to_string().contains("[icons].source"),
        "unexpected error: {err}"
    );

    // Empty Linux formats select cargo-packager's default (which includes AppImage).
    let default_no_icon: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"
"#,
    )
    .unwrap();
    assert!(validate_for(&default_no_icon, Platform::Linux).is_err());

    // `.deb` and `pacman` remain valid without an icon.
    let deb_no_icon: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"

[linux]
formats = ["deb", "pacman"]
"#,
    )
    .unwrap();
    assert!(validate_for(&deb_no_icon, Platform::Linux).is_ok());

    // AppImage passes validation once `[icons].source` is set.
    let appimage_with_icon: ShipConfig = toml::from_str(
        r#"
[package]
name = "demo"
version = "0.1.0"

[icons]
source = "assets/icon.png"

[linux]
formats = ["appimage"]
"#,
    )
    .unwrap();
    assert!(validate_for(&appimage_with_icon, Platform::Linux).is_ok());
}

#[test]
fn needs_appimage_matches_linux_appimage_and_defaults_only() {
    let default_cfg = cargo_packager::Config::default();
    assert!(needs_appimage(&default_cfg, Platform::Linux));
    assert!(!needs_appimage(&default_cfg, Platform::Macos));
    assert!(!needs_appimage(&default_cfg, Platform::Windows));

    let mut deb_only = cargo_packager::Config::default();
    deb_only.formats = Some(vec![cargo_packager::PackageFormat::Deb]);
    assert!(!needs_appimage(&deb_only, Platform::Linux));

    let mut appimage = cargo_packager::Config::default();
    appimage.formats = Some(vec![
        cargo_packager::PackageFormat::Deb,
        cargo_packager::PackageFormat::AppImage,
    ]);
    assert!(needs_appimage(&appimage, Platform::Linux));
}

#[test]
fn appimage_apprun_fixup_stages_plugin_and_fixes_permissions() {
    // linuxdeploy splits plugin names on the first hyphen.
    assert!(!APPIMAGE_APPRUN_FIXUP_PLUGIN_NAME.contains('-'));
    let dir = tempfile::tempdir().unwrap();
    let tools_dir = dir.path().join("AppImage");
    std::fs::create_dir_all(&tools_dir).unwrap();

    let cached_apprun = tools_dir.join("AppRun-x86_64");
    std::fs::write(&cached_apprun, b"#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cached_apprun, std::fs::Permissions::from_mode(0o764)).unwrap();
    }

    let mut cfg = cargo_packager::Config::default();
    let mut appimage_cfg = cargo_packager::config::AppImageConfig::default();
    appimage_cfg.linuxdeploy_plugins = Some(HashMap::from([(
        "custom".to_string(),
        "https://example.com/plugin.sh".to_string(),
    )]));
    cfg.appimage = Some(appimage_cfg);

    apply_appimage_apprun_fixup(&mut cfg, &tools_dir).unwrap();

    let plugins = cfg
        .appimage
        .as_ref()
        .and_then(|a| a.linuxdeploy_plugins.as_ref())
        .expect("plugins map");
    assert_eq!(
        plugins.get("custom").map(String::as_str),
        Some("https://example.com/plugin.sh")
    );
    assert_eq!(
        plugins
            .get(APPIMAGE_APPRUN_FIXUP_PLUGIN_NAME)
            .map(String::as_str),
        Some("")
    );

    let plugin_path = tools_dir.join(format!(
        "linuxdeploy-plugin-{APPIMAGE_APPRUN_FIXUP_PLUGIN_NAME}.sh"
    ));
    assert!(plugin_path.is_file());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let cached_mode = std::fs::metadata(&cached_apprun)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(cached_mode, 0o755);

        let plugin_mode = std::fs::metadata(&plugin_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(plugin_mode, 0o755);

        // Verify linuxdeploy protocol queries and AppDir/AppRun chmod behavior.
        let api = std::process::Command::new(&plugin_path)
            .arg("--plugin-api-version")
            .output()
            .unwrap();
        assert!(api.status.success());
        assert_eq!(String::from_utf8_lossy(&api.stdout).trim(), "0");

        let kind = std::process::Command::new(&plugin_path)
            .arg("--plugin-type")
            .output()
            .unwrap();
        assert!(kind.status.success());
        assert_eq!(String::from_utf8_lossy(&kind.stdout).trim(), "input");

        let appdir = dir.path().join("demo.AppDir");
        std::fs::create_dir_all(&appdir).unwrap();
        let appdir_apprun = appdir.join("AppRun");
        std::fs::write(&appdir_apprun, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&appdir_apprun, std::fs::Permissions::from_mode(0o744)).unwrap();

        let run = std::process::Command::new(&plugin_path)
            .args(["--appdir", appdir.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(run.status.success());
        let fixed_mode = std::fs::metadata(&appdir_apprun)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(fixed_mode, 0o755);
    }
}

#[test]
fn build_packager_config_maps_file_associations_and_deep_link_protocols() {
    let ship_config: ShipConfig = toml::from_str(
        r#"
[package]
name = "NotePad"
binary-name = "notepad"
version = "1.0.0"
identifier = "com.example.notepad"

[linux]
formats = ["deb"]
category = "Utility"

[[file-associations]]
extensions = ["md", "txt"]
mime-type = "text/markdown"
name = "Markdown"
description = "Markdown Document"
role = "editor"

[[file-associations]]
mime-type = "inode/directory"

[[deep-link-protocols]]
schemes = ["notepad", "notepad-dev"]
name = "NotePad URI"
role = "viewer"
"#,
    )
    .unwrap();

    assert!(validate_for(&ship_config, Platform::Linux).is_ok());
    assert!(validate_for(&ship_config, Platform::Macos).is_ok());
    assert!(validate_for(&ship_config, Platform::Windows).is_ok());

    // Linux receives both file associations (including the MIME-only one) and protocols.
    let linux_cfg = build_packager_config(
        &ship_config,
        Platform::Linux,
        Path::new("/tmp/target/release/notepad"),
        &[],
        "x86_64-unknown-linux-gnu",
        Path::new("/tmp/project"),
    )
    .unwrap();
    let linux_assocs = linux_cfg
        .file_associations
        .expect("linux file_associations");
    assert_eq!(linux_assocs.len(), 2);
    assert_eq!(linux_assocs[0].extensions, vec!["md", "txt"]);
    assert_eq!(linux_assocs[0].mime_type.as_deref(), Some("text/markdown"));
    assert_eq!(
        linux_assocs[1].mime_type.as_deref(),
        Some("inode/directory")
    );
    let linux_protos = linux_cfg
        .deep_link_protocols
        .expect("linux deep_link_protocols");
    assert_eq!(linux_protos.len(), 1);
    assert_eq!(linux_protos[0].schemes, vec!["notepad", "notepad-dev"]);

    // macOS filters out the extension-less MIME-only association so cargo-packager never panics.
    let macos_cfg = build_packager_config(
        &ship_config,
        Platform::Macos,
        Path::new("/tmp/target/release/notepad"),
        &[],
        "aarch64-apple-darwin",
        Path::new("/tmp/project"),
    )
    .unwrap();
    let macos_assocs = macos_cfg
        .file_associations
        .expect("macos file_associations");
    assert_eq!(macos_assocs.len(), 1);
    assert_eq!(macos_assocs[0].extensions, vec!["md", "txt"]);
    assert_eq!(macos_assocs[0].name.as_deref(), Some("Markdown"));
    assert_eq!(
        macos_assocs[0].role,
        cargo_packager::config::BundleTypeRole::Editor
    );
    let macos_protos = macos_cfg
        .deep_link_protocols
        .expect("macos deep_link_protocols");
    assert_eq!(
        macos_protos[0].role,
        cargo_packager::config::BundleTypeRole::Viewer
    );
}

#[test]
fn default_desktop_template_terminates_mime_type_list_with_semicolon() {
    assert!(DESKTOP_ENTRY_TEMPLATE.contains("\nMimeType={{mime_type}};\n"));
}

#[test]
#[cfg(target_os = "linux")]
fn deb_desktop_entry_renders_mime_types_and_deep_link_schemes_with_trailing_semicolon() {
    use std::io::Read;

    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let dummy_bin = bin_dir.join("note-app");
    std::fs::write(&dummy_bin, b"#!/bin/sh\nexit 0\n").unwrap();

    let cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "Note App"
binary-name = "note-app"
version = "0.4.0"
identifier = "com.example.note-app"

[linux]
formats = ["deb"]
category = "Utility"

[[file-associations]]
extensions = ["md"]
mime-type = "text/markdown"

[[file-associations]]
mime-type = "text/plain"

[[deep-link-protocols]]
schemes = ["noteapp", "noteapp-dev"]
"#,
    )
    .unwrap();

    let out = bundle(
        &cfg,
        Platform::Linux,
        &dummy_bin,
        &[],
        "x86_64-unknown-linux-gnu",
        dir.path(),
        &None,
    )
    .expect("pure-Rust .deb bundle should succeed on any host");
    assert_eq!(out.artifacts.len(), 1);

    let deb_file = std::fs::File::open(&out.artifacts[0]).expect("open .deb");
    let mut archive = ar::Archive::new(deb_file);
    let mut desktop_entry = None;

    while let Some(entry) = archive.next_entry() {
        let mut entry = entry.expect("ar entry");
        let name = String::from_utf8_lossy(entry.header().identifier()).into_owned();
        if name == "data.tar.gz" {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).expect("read data.tar.gz");
            let gz = flate2::read::GzDecoder::new(bytes.as_slice());
            let mut tar = tar::Archive::new(gz);
            for tar_entry in tar.entries().expect("tar entries") {
                let mut tar_entry = tar_entry.expect("tar entry");
                let path = tar_entry.path().expect("path").display().to_string();
                if path.ends_with(".desktop") {
                    let mut text = String::new();
                    tar_entry.read_to_string(&mut text).expect("read desktop");
                    desktop_entry = Some(text);
                }
            }
        }
    }

    let desktop = desktop_entry.expect(".desktop entry inside .deb");
    assert!(
        desktop.contains("StartupNotify=true"),
        "missing StartupNotify:\n{desktop}"
    );
    assert!(
        desktop.contains("Exec=note-app %U"),
        "expected %U exec arg for deep-link protocols:\n{desktop}"
    );
    assert!(
        desktop.contains(
            "MimeType=text/markdown;text/plain;x-scheme-handler/noteapp;x-scheme-handler/noteapp-dev;"
        ),
        "expected trailing-semicolon MimeType list:\n{desktop}"
    );
}

#[test]
fn macos_formats_and_dmg_config_map_and_validate() {
    let ship_config: ShipConfig = toml::from_str(
        r#"
[package]
name = "Studio"
binary-name = "studio"
version = "1.0.0"
identifier = "com.example.studio"
formats = ["deb", "exe"]

[macos]
formats = ["app", "dmg"]
minimum-system-version = "13.0"

[macos.dmg]
background = "assets/dmg-bg.png"
window-position = { x = 400, y = 200 }
window-size = { width = 660, height = 400 }
app-position = { x = 180, y = 170 }
application-folder-position = { x = 480, y = 170 }
"#,
    )
    .unwrap();

    // `[macos].formats` overrides `package.formats` (which had no macOS formats).
    assert_eq!(
        ship_config.formats_for(Platform::Macos).unwrap(),
        vec!["app", "dmg"]
    );
    assert!(validate_for(&ship_config, Platform::Macos).is_ok());

    let cfg = build_packager_config(
        &ship_config,
        Platform::Macos,
        Path::new("/tmp/target/release/studio"),
        &[],
        "aarch64-apple-darwin",
        Path::new("/tmp/project"),
    )
    .unwrap();

    assert_eq!(
        cfg.formats,
        Some(vec![
            cargo_packager::PackageFormat::App,
            cargo_packager::PackageFormat::Dmg,
        ])
    );

    let dmg = cfg.dmg.expect("dmg config mapped");
    assert_eq!(
        dmg.background,
        Some(PathBuf::from("/tmp/project/assets/dmg-bg.png"))
    );
    assert_eq!(
        dmg.window_position,
        Some(cargo_packager::config::Position { x: 400, y: 200 })
    );
    assert_eq!(
        dmg.window_size,
        Some(cargo_packager::config::Size {
            width: 660,
            height: 400
        })
    );
    assert_eq!(
        dmg.app_position,
        Some(cargo_packager::config::Position { x: 180, y: 170 })
    );
    assert_eq!(
        dmg.app_folder_position,
        Some(cargo_packager::config::Position { x: 480, y: 170 })
    );

    // Foreign format under `[macos].formats` is rejected.
    let bad_fmt: ShipConfig = toml::from_str(
        r#"
[package]
name = "Studio"
version = "1.0.0"

[macos]
formats = ["app", "deb"]
"#,
    )
    .unwrap();
    assert!(validate_for(&bad_fmt, Platform::Macos).is_err());

    // Zero-sized DMG window is rejected fail-fast.
    let zero_dmg: ShipConfig = toml::from_str(
        r#"
[package]
name = "Studio"
version = "1.0.0"

[macos.dmg]
window-size = { width = 0, height = 400 }
"#,
    )
    .unwrap();
    let err = validate_for(&zero_dmg, Platform::Macos).unwrap_err();
    assert!(err.to_string().contains("non-zero"), "got: {err}");
}

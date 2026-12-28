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
        &BundleOptions::default(),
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

#[test]
fn build_macos_config_resolves_env_vars_even_when_macos_section_omitted() {
    use super::packager_config::build_macos_config_with;
    use cargo_packager::config::MacOsNotarizationCredentials;
    use std::ffi::OsString;

    let ship_config: ShipConfig = toml::from_str(
        r#"
[package]
name = "Studio"
version = "1.0.0"
"#,
    )
    .unwrap();
    assert!(ship_config.macos.is_none());

    let env_map: HashMap<&str, &str> = HashMap::from([
        (
            "SHIP_MACOS_SIGNING_IDENTITY",
            "Developer ID Application: Acme (TEAM99)",
        ),
        ("SHIP_APPLE_ID", "release@acme.dev"),
        ("SHIP_APPLE_TEAM_ID", "TEAM99"),
        ("SHIP_APPLE_PASSWORD", "app-specific-pw"),
    ]);

    let macos = build_macos_config_with(&ship_config, Path::new("/proj"), false, |k| {
        env_map.get(k).map(|v| (*v).to_string())
    })
    .expect("env vars must resolve when [macos] is omitted");

    assert_eq!(
        macos.signing_identity.as_deref(),
        Some("Developer ID Application: Acme (TEAM99)")
    );
    match macos.notarization_credentials {
        Some(MacOsNotarizationCredentials::AppleId {
            apple_id,
            password,
            team_id,
        }) => {
            assert_eq!(apple_id, OsString::from("release@acme.dev"));
            assert_eq!(password, OsString::from("app-specific-pw"));
            assert_eq!(team_id, OsString::from("TEAM99"));
        }
        other => panic!("expected AppleId credentials, got {other:?}"),
    }
}

#[test]
fn build_macos_config_supports_api_key_notarization_env_precedence_and_info_plist() {
    use super::packager_config::build_macos_config_with;
    use cargo_packager::config::MacOsNotarizationCredentials;
    use std::ffi::OsString;

    let ship_config: ShipConfig = toml::from_str(
        r#"
[package]
name = "Studio"
version = "1.0.0"

[macos]
minimum-system-version = "13.0"
info-plist = "assets/Info.extra.plist"
background-app = true
entitlements = "assets/entitlements.plist"
api-key-path = "keys/AuthKey_CFG.p8"
api-key-id = "CFGKEY1234"
api-issuer = "00000000-0000-0000-0000-000000000001"
apple-id = "ignored-when-api-key-set@example.com"
"#,
    )
    .unwrap();

    // Config-only resolution resolves relative paths against project_dir.
    let from_cfg =
        build_macos_config_with(&ship_config, Path::new("/proj"), false, |_| None).unwrap();
    assert_eq!(
        from_cfg.info_plist_path,
        Some(PathBuf::from("/proj/assets/Info.extra.plist"))
    );
    assert!(from_cfg.background_app);
    assert_eq!(
        from_cfg.entitlements.as_deref(),
        Some("/proj/assets/entitlements.plist")
    );
    match from_cfg.notarization_credentials {
        Some(MacOsNotarizationCredentials::ApiKey {
            issuer,
            key_id,
            key_path,
        }) => {
            assert_eq!(
                issuer,
                OsString::from("00000000-0000-0000-0000-000000000001")
            );
            assert_eq!(key_id, OsString::from("CFGKEY1234"));
            assert_eq!(key_path, PathBuf::from("/proj/keys/AuthKey_CFG.p8"));
        }
        other => panic!("expected ApiKey credentials, got {other:?}"),
    }

    // Env vars take precedence over config.
    let env_map: HashMap<&str, &str> = HashMap::from([
        ("SHIP_APPLE_API_KEY_PATH", "/runner/AuthKey_ENV.p8"),
        ("SHIP_APPLE_API_KEY_ID", "ENVKEY5678"),
        (
            "SHIP_APPLE_API_ISSUER",
            "00000000-0000-0000-0000-000000000002",
        ),
    ]);
    let from_env = build_macos_config_with(&ship_config, Path::new("/proj"), false, |k| {
        env_map.get(k).map(|v| (*v).to_string())
    })
    .unwrap();
    match from_env.notarization_credentials {
        Some(MacOsNotarizationCredentials::ApiKey {
            issuer,
            key_id,
            key_path,
        }) => {
            assert_eq!(
                issuer,
                OsString::from("00000000-0000-0000-0000-000000000002")
            );
            assert_eq!(key_id, OsString::from("ENVKEY5678"));
            assert_eq!(key_path, PathBuf::from("/runner/AuthKey_ENV.p8"));
        }
        other => panic!("expected env ApiKey override, got {other:?}"),
    }

    // `--no-sign` preserves Info.plist/background-app but strips signing/notarization/entitlements.
    let unsigned = build_macos_config_with(&ship_config, Path::new("/proj"), true, |k| {
        env_map.get(k).map(|v| (*v).to_string())
    })
    .unwrap();
    assert_eq!(
        unsigned.info_plist_path,
        Some(PathBuf::from("/proj/assets/Info.extra.plist"))
    );
    assert!(unsigned.background_app);
    assert!(unsigned.signing_identity.is_none());
    assert!(unsigned.notarization_credentials.is_none());
    assert!(unsigned.entitlements.is_none());
}

#[test]
fn build_macos_config_rejects_partial_notarization_credentials_unless_no_sign() {
    use super::packager_config::build_macos_config_with;

    let minimal: ShipConfig =
        toml::from_str("[package]\nname = \"demo\"\nversion = \"1.0.0\"\n").unwrap();

    // Partial API key (missing issuer).
    let partial_api: HashMap<&str, &str> = HashMap::from([
        ("SHIP_APPLE_API_KEY_PATH", "/tmp/AuthKey.p8"),
        ("SHIP_APPLE_API_KEY_ID", "ABC123"),
    ]);
    let err = build_macos_config_with(&minimal, Path::new("/proj"), false, |k| {
        partial_api.get(k).map(|v| (*v).to_string())
    })
    .unwrap_err();
    assert!(
        err.to_string().contains("SHIP_APPLE_API_ISSUER"),
        "expected missing issuer in error: {err}"
    );

    // Partial Apple ID (missing password and team ID).
    let partial_id: HashMap<&str, &str> = HashMap::from([("SHIP_APPLE_ID", "dev@example.com")]);
    let err = build_macos_config_with(&minimal, Path::new("/proj"), false, |k| {
        partial_id.get(k).map(|v| (*v).to_string())
    })
    .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("SHIP_APPLE_PASSWORD"), "got: {msg}");
    assert!(msg.contains("SHIP_APPLE_TEAM_ID"), "got: {msg}");

    // `--no-sign` bypasses partial credential errors cleanly.
    assert!(
        build_macos_config_with(&minimal, Path::new("/proj"), true, |k| {
            partial_api.get(k).map(|v| (*v).to_string())
        })
        .is_ok()
    );
}

#[test]
fn default_macos_entitlements_applies_only_when_signed_without_user_file() {
    use super::macos_fixups::*;

    let mut unsigned = cargo_packager::Config::default();
    unsigned.macos = Some(cargo_packager::config::MacOsConfig::default());
    assert!(!needs_default_macos_entitlements(&unsigned));

    let mut custom = cargo_packager::Config::default();
    let mut custom_macos = cargo_packager::config::MacOsConfig::default();
    custom_macos.signing_identity = Some("Developer ID Application: Test".into());
    custom_macos.entitlements = Some("/path/to/custom.plist".into());
    custom.macos = Some(custom_macos);
    assert!(!needs_default_macos_entitlements(&custom));

    let mut signed = cargo_packager::Config::default();
    let mut signed_macos = cargo_packager::config::MacOsConfig::default();
    signed_macos.signing_identity = Some("Developer ID Application: Test".into());
    signed.macos = Some(signed_macos);
    assert!(needs_default_macos_entitlements(&signed));

    let dir = tempfile::tempdir().unwrap();
    apply_default_macos_entitlements(&mut signed, dir.path()).unwrap();
    let written = PathBuf::from(
        signed
            .macos
            .as_ref()
            .and_then(|m| m.entitlements.as_ref())
            .expect("default entitlements path"),
    );
    assert_eq!(written, dir.path().join("default-entitlements.plist"));
    let text = std::fs::read_to_string(&written).unwrap();
    assert_eq!(text, DEFAULT_HARDENED_RUNTIME_ENTITLEMENTS);
    assert!(text.contains("com.apple.security.cs.allow-jit"));

    // On macOS, verify the generated XML plist passes Apple's `plutil -lint`.
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("plutil")
            .args(["-lint", "-s"])
            .arg(&written)
            .status()
            .expect("run plutil");
        assert!(
            status.success(),
            "default entitlements plist failed plutil -lint"
        );
    }
}

#[test]
fn bundle_options_output_dir_and_no_sign_override_windows_packager_config() {
    let ship_config: ShipConfig = toml::from_str(
        r#"
[package]
name = "Studio"
version = "1.0.0"

[windows]
formats = ["nsis"]
certificate-thumbprint = "DEADBEEF"
timestamp-url = "http://timestamp.digicert.com"
"#,
    )
    .unwrap();

    let opts = BundleOptions {
        out_dir: Some(PathBuf::from("/custom/out")),
        no_sign: true,
    };
    let cfg = build_packager_config_with_options(
        &ship_config,
        Platform::Windows,
        Path::new("/tmp/target/release/studio.exe"),
        &[],
        "aarch64-pc-windows-msvc",
        Path::new("/proj"),
        &opts,
    )
    .unwrap();
    assert_eq!(cfg.out_dir, PathBuf::from("/custom/out"));
    assert_eq!(
        cfg.target_triple.as_deref(),
        Some("aarch64-pc-windows-msvc")
    );
    let win = cfg.windows.expect("windows config");
    assert!(win.certificate_thumbprint.is_none());
    assert!(win.timestamp_url.is_none());
    assert!(win.sign_command.is_none());
}

#[test]
fn prepare_macos_bundle_stage_config_strips_signing_and_limits_to_app() {
    let ship_config: ShipConfig = toml::from_str(
        r#"
[package]
name = "Studio"
binary-name = "studio"
version = "1.0.0"
identifier = "com.example.studio"

[macos]
formats = ["dmg"]
minimum-system-version = "13.0"
info-plist = "assets/Info.extra.plist"
background-app = true
signing-identity = "Developer ID Application: Acme"
entitlements = "assets/entitlements.plist"
api-key-path = "keys/AuthKey.p8"
api-key-id = "ABC123"
api-issuer = "00000000-0000-0000-0000-000000000001"
"#,
    )
    .unwrap();

    let mut cfg = build_packager_config(
        &ship_config,
        Platform::Macos,
        Path::new("/tmp/target/release/studio"),
        &[],
        "aarch64-apple-darwin",
        Path::new("/proj"),
    )
    .unwrap();

    assert_eq!(cfg.formats, Some(vec![cargo_packager::PackageFormat::Dmg]));
    assert!(cfg.macos.as_ref().unwrap().signing_identity.is_some());
    assert!(
        cfg.macos
            .as_ref()
            .unwrap()
            .notarization_credentials
            .is_some()
    );

    prepare_macos_bundle_stage_config(&mut cfg);

    assert_eq!(cfg.formats, Some(vec![cargo_packager::PackageFormat::App]));
    let macos = cfg.macos.expect("macos config preserved");
    assert!(macos.signing_identity.is_none());
    assert!(macos.notarization_credentials.is_none());
    assert!(macos.entitlements.is_none());
    // Non-signing metadata must survive intact for `.app` generation.
    assert_eq!(macos.minimum_system_version.as_deref(), Some("13.0"));
    assert_eq!(
        macos.info_plist_path,
        Some(PathBuf::from("/proj/assets/Info.extra.plist"))
    );
    assert!(macos.background_app);
}

#[test]
fn build_packager_config_bundles_and_dedupes_discovered_legal_notices() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("THIRD_PARTY_NOTICES.md"), "notices").unwrap();
    std::fs::write(dir.path().join("LICENSE-MIT"), "mit").unwrap();
    std::fs::write(dir.path().join("NOTICE"), "notice").unwrap();
    std::fs::create_dir(dir.path().join("LICENSE")).unwrap();

    // Auto-discovery populates resources when [assets] is omitted.
    let base_cfg: ShipConfig = toml::from_str(
        r#"
[package]
name = "NoticeApp"
binary-name = "notice-app"
version = "1.0.0"
identifier = "com.example.notice-app"
"#,
    )
    .unwrap();

    let cfg = build_packager_config_with_options(
        &base_cfg,
        Platform::Macos,
        Path::new("/tmp/target/release/notice-app"),
        &[],
        "aarch64-apple-darwin",
        dir.path(),
        &BundleOptions::default(),
    )
    .unwrap();

    let targets: Vec<String> = cfg
        .resources
        .expect("discovered legal notices should populate resources")
        .into_iter()
        .map(|r| match r {
            cargo_packager::config::Resource::Mapped { src, target } => {
                assert_eq!(PathBuf::from(&src), dir.path().join(&target));
                target.to_string_lossy().into_owned()
            }
            other => panic!("expected Mapped, got {other:?}"),
        })
        .collect();
    assert_eq!(
        targets,
        vec!["LICENSE-MIT", "NOTICE", "THIRD_PARTY_NOTICES.md"]
    );

    // Explicit [assets].files listing THIRD_PARTY_NOTICES.md or ./LICENSE-MIT must deduplicate.
    let mut with_explicit = base_cfg.clone();
    with_explicit.assets = Some(crate::config::AssetConfig {
        files: vec![
            "THIRD_PARTY_NOTICES.md".to_string(),
            "./LICENSE-MIT".to_string(),
        ],
        ..Default::default()
    });

    let dedup_cfg = build_packager_config_with_options(
        &with_explicit,
        Platform::Linux,
        Path::new("/tmp/target/release/notice-app"),
        &[],
        "x86_64-unknown-linux-gnu",
        dir.path(),
        &BundleOptions::default(),
    )
    .unwrap();

    let dedup_targets: Vec<String> = dedup_cfg
        .resources
        .expect("merged resources")
        .into_iter()
        .map(|r| match r {
            cargo_packager::config::Resource::Mapped { target, .. } => {
                target.to_string_lossy().into_owned()
            }
            cargo_packager::config::Resource::Single(s) => s,
            other => panic!("unexpected Resource variant: {other:?}"),
        })
        .collect();
    assert_eq!(
        dedup_targets,
        vec!["THIRD_PARTY_NOTICES.md", "LICENSE-MIT", "NOTICE"]
    );

    // Opting out omits auto-discovered legal files.
    let mut opted_out = base_cfg;
    opted_out.assets = Some(crate::config::AssetConfig {
        include_legal_notices: false,
        ..Default::default()
    });

    let opted_out_cfg = build_packager_config_with_options(
        &opted_out,
        Platform::Macos,
        Path::new("/tmp/target/release/notice-app"),
        &[],
        "aarch64-apple-darwin",
        dir.path(),
        &BundleOptions::default(),
    )
    .unwrap();
    assert!(opted_out_cfg.resources.is_none());
}

#[test]
fn linux_rpm_validates_without_icon_and_strips_rpm_from_packager_config() {
    let rpm_only: ShipConfig = toml::from_str(
        r#"
[package]
name = "Rpm Tool"
binary-name = "rpm-tool"
version = "1.0.0"

[linux]
formats = ["rpm"]
"#,
    )
    .unwrap();

    // RPM does not require an icon (unlike AppImage).
    assert!(validate_for(&rpm_only, Platform::Linux).is_ok());

    // Combined deb + rpm passes only Deb to cargo-packager.
    let deb_and_rpm: ShipConfig = toml::from_str(
        r#"
[package]
name = "Rpm Tool"
binary-name = "rpm-tool"
version = "1.0.0"

[linux]
formats = ["deb", "rpm"]
"#,
    )
    .unwrap();
    assert!(validate_for(&deb_and_rpm, Platform::Linux).is_ok());

    let cfg = build_packager_config(
        &deb_and_rpm,
        Platform::Linux,
        Path::new("/tmp/target/release/rpm-tool"),
        &[],
        "x86_64-unknown-linux-gnu",
        Path::new("/tmp/project"),
    )
    .unwrap();
    assert_eq!(cfg.formats, Some(vec![cargo_packager::PackageFormat::Deb]));

    // Invalid [linux.rpm] settings fail fast in validate_for before compilation.
    let bad_rpm: ShipConfig = toml::from_str(
        r#"
[package]
name = "Rpm Tool"
binary-name = "rpm-tool"
version = "1.0.0"

[linux]
formats = ["rpm"]

[linux.rpm]
compression = "bzip99"
"#,
    )
    .unwrap();
    let err = validate_for(&bad_rpm, Platform::Linux).unwrap_err();
    assert!(err.to_string().contains("compression"), "got: {err}");
}

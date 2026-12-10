//! End-to-end Windows packaging tests.
//!
//! These build a real fixture crate and run the full `ShipPipeline` for
//! `Platform::Windows`, then parse the produced portable `.exe` back with
//! `editpe` to verify embedded PE resources (icon, manifest, version info) and
//! execute the binary to confirm the Windows loader launches it cleanly.

#![cfg(target_os = "windows")]

use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use cargo_ship::config::{Platform, ShipConfig};
use cargo_ship::pipeline::{PackageOutput, PipelineEvent, ShipPipeline};

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new(crate_name: &str, display_name: &str, with_icon: bool, ship_toml_extra: &str) -> Self {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();

        std::fs::create_dir_all(root.join("src")).expect("create src");
        std::fs::create_dir_all(root.join("assets")).expect("create assets");

        std::fs::write(
            root.join("Cargo.toml"),
            format!(
                "[package]\n\
                 name = \"{crate_name}\"\n\
                 version = \"0.3.1\"\n\
                 edition = \"2024\"\n\
                 \n\
                 [workspace]\n"
            ),
        )
        .expect("write Cargo.toml");

        std::fs::write(
            root.join("src/main.rs"),
            "fn main() { println!(\"cargo-ship-windows-ok\"); }\n",
        )
        .expect("write main.rs");

        let icons_section = if with_icon {
            std::fs::write(root.join("assets/icon.png"), solid_png(256)).expect("write icon");
            "[icons]\nsource = \"assets/icon.png\"\n\n"
        } else {
            ""
        };

        std::fs::write(
            root.join("Ship.toml"),
            format!(
                "[package]\n\
                 name = \"{display_name}\"\n\
                 binary-name = \"{crate_name}\"\n\
                 version = \"0.3.1\"\n\
                 identifier = \"com.example.{crate_name}\"\n\
                 description = \"A cargo-ship Windows smoke test app\"\n\
                 authors = [\"Test Author\"]\n\
                 homepage = \"https://example.com\"\n\
                 \n\
                 {icons_section}{ship_toml_extra}"
            ),
        )
        .expect("write Ship.toml");

        Self { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn config(&self) -> ShipConfig {
        let text = std::fs::read_to_string(self.path().join("Ship.toml")).expect("read Ship.toml");
        toml::from_str(&text).expect("parse Ship.toml")
    }

    fn ship(&self) -> Result<(Vec<PackageOutput>, Vec<String>), cargo_ship::error::ShipError> {
        let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let warnings_cb = Arc::clone(&warnings);
        let outputs = ShipPipeline::new(self.config())
            .project_dir(self.path())
            .on_progress(move |ev| {
                if let PipelineEvent::Warning { message } = ev {
                    warnings_cb.lock().expect("lock").push(message);
                }
            })
            .run(Platform::Windows)?;
        let recorded = warnings.lock().expect("lock").clone();
        Ok((outputs, recorded))
    }
}

/// Minimal solid-colour PNG, written by hand so tests need no binary fixture.
fn solid_png(size: u32) -> Vec<u8> {
    use std::io::Write;

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(
            &u32::try_from(data.len())
                .expect("chunk fits u32")
                .to_be_bytes(),
        );
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc = crc_update(0xffff_ffff, kind);
        crc = crc_update(crc, data);
        out.extend_from_slice(&(crc ^ 0xffff_ffff).to_be_bytes());
        out
    }

    let mut scanline = vec![0u8];
    for _ in 0..size {
        scanline.extend_from_slice(&[64, 140, 230]);
    }
    let raw: Vec<u8> = scanline.repeat(size as usize);

    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&raw).expect("deflate");
    let compressed = encoder.finish().expect("finish deflate");

    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&chunk(b"IHDR", &ihdr));
    png.extend_from_slice(&chunk(b"IDAT", &compressed));
    png.extend_from_slice(&chunk(b"IEND", &[]));
    png
}

fn crc_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    crc
}

#[test]
fn portable_exe_embeds_icon_manifest_version_and_executes() {
    let fixture = Fixture::new(
        "order-history",
        "Order History",
        true,
        "[windows]\nformats = [\"exe\"]\n",
    );

    let (outputs, warnings) = fixture
        .ship()
        .expect("portable .exe pipeline should succeed");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert_eq!(outputs.len(), 1, "expected exactly one artifact");

    let out = &outputs[0];
    assert_eq!(out.format, "exe");
    assert_eq!(out.platform, Platform::Windows);
    assert!(out.size_bytes > 0);
    assert!(
        out.path.ends_with("Order History.exe"),
        "expected display-named portable exe, got {}",
        out.path.display()
    );

    // Parse the staged PE executable back and inspect embedded resources.
    let image = editpe::Image::parse_file(&out.path).expect("parse portable .exe as PE");
    let resources = image
        .resource_directory()
        .expect("PE resource directory should exist");

    let icon = resources
        .get_main_icon()
        .expect("read main icon")
        .expect("main icon should be embedded");
    assert!(
        !icon.is_empty(),
        "embedded icon payload should be non-empty"
    );

    let manifest = resources
        .get_manifest()
        .expect("read manifest")
        .expect("default manifest should be embedded");
    assert!(manifest.contains("com.example.order-history"));
    assert!(manifest.contains("0.3.1.0"));
    assert!(manifest.contains("PerMonitorV2"));
    assert!(manifest.contains("UTF-8"));
    assert!(manifest.contains(r#"level="asInvoker""#));

    let ver = resources
        .get_version_info()
        .expect("read version info")
        .expect("VS_VERSION_INFO should be embedded");
    let strings = &ver.strings[0].strings;
    assert_eq!(
        strings.get("ProductName").map(String::as_str),
        Some("Order History")
    );
    assert_eq!(
        strings.get("ProductVersion").map(String::as_str),
        Some("0.3.1")
    );
    assert_eq!(
        strings.get("FileVersion").map(String::as_str),
        Some("0.3.1.0")
    );
    assert_eq!(
        strings.get("InternalName").map(String::as_str),
        Some("order-history")
    );
    assert_eq!(
        strings.get("OriginalFilename").map(String::as_str),
        Some("Order History.exe")
    );
    assert_eq!(
        strings.get("CompanyName").map(String::as_str),
        Some("Test Author")
    );

    // Execute the modified PE binary to prove Windows' loader & SxS accept it.
    let run = Command::new(&out.path)
        .output()
        .expect("launch portable .exe");
    assert!(
        run.status.success(),
        "portable .exe exited with {:?}: stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "cargo-ship-windows-ok"
    );
}

#[test]
fn portable_exe_without_icon_warns_and_runs() {
    let fixture = Fixture::new("ship-noicon-win", "NoIconApp", false, "");

    let mut config = fixture.config();
    config.package.formats = vec!["exe".into()];

    let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let warnings_cb = Arc::clone(&warnings);
    let outputs = ShipPipeline::new(config)
        .project_dir(fixture.path())
        .on_progress(move |ev| {
            if let PipelineEvent::Warning { message } = ev {
                warnings_cb.lock().expect("lock").push(message);
            }
        })
        .run(Platform::Windows)
        .expect("iconless portable .exe should build");

    assert_eq!(outputs.len(), 1);
    assert!(
        !warnings.lock().expect("lock").is_empty(),
        "expected missing-icon warning"
    );

    let image = editpe::Image::parse_file(&outputs[0].path).expect("parse PE");
    let resources = image.resource_directory().expect("resource dir");
    assert!(resources.get_main_icon().expect("icon check").is_none());
    assert!(resources.get_manifest().expect("manifest check").is_some());

    let run = Command::new(&outputs[0].path)
        .output()
        .expect("launch iconless portable .exe");
    assert!(run.status.success());
}

#[test]
fn portable_exe_supports_custom_manifest_and_opt_out_flags() {
    let fixture = Fixture::new(
        "ship-custom-win",
        "CustomWin",
        true,
        "[windows]\n\
         formats = [\"exe\"]\n\
         \n\
         [windows.exe]\n\
         embed-icon = false\n\
         embed-version-info = false\n\
         manifest = \"assets/custom.manifest\"\n",
    );

    let custom_manifest = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="com.example.custom-marker" version="1.0.0.0" processorArchitecture="*"/>
</assembly>
"#;
    std::fs::write(
        fixture.path().join("assets/custom.manifest"),
        custom_manifest,
    )
    .expect("write custom manifest");

    let (outputs, _) = fixture.ship().expect("custom portable .exe should build");
    assert_eq!(outputs.len(), 1);

    let image = editpe::Image::parse_file(&outputs[0].path).expect("parse PE");
    let resources = image.resource_directory().expect("resource dir");
    assert!(resources.get_main_icon().expect("icon").is_none());
    assert!(resources.get_version_info().expect("ver").is_none());
    let embedded = resources
        .get_manifest()
        .expect("manifest")
        .expect("custom manifest should be embedded");
    assert!(embedded.contains("com.example.custom-marker"));

    let run = Command::new(&outputs[0].path)
        .output()
        .expect("launch custom manifest portable .exe");
    assert!(run.status.success());
}

#[test]
fn windows_config_errors_are_rejected_before_compile() {
    let fixture = Fixture::new(
        "ship-badwin",
        "BadWin",
        false,
        "[windows]\nformats = [\"exe\", \"dmg\"]\n",
    );

    let err = fixture
        .ship()
        .expect_err("foreign format under [windows].formats should fail fast");
    assert!(err.to_string().contains("which windows cannot produce"));
}

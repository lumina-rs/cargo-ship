//! End-to-end Linux packaging tests.
//!
//! These build a real fixture crate and run the full pipeline, then read the
//! generated `.deb` back to check what actually landed in it. cargo-packager
//! builds Debian archives in pure Rust (`ar` + `tar` + `flate2`), so this
//! needs no `dpkg` on the host — only a working `cargo` and the
//! `x86_64-unknown-linux-gnu` target.

#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use cargo_ship::config::{Platform, ShipConfig};
use cargo_ship::pipeline::ShipPipeline;

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

/// A throwaway Rust project with a Ship.toml, built in a temp directory.
struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    /// Create a fixture crate named `name` with the given `Ship.toml` body
    /// appended after the `[package]` and `[icons]` sections.
    fn new(name: &str, ship_toml_extra: &str) -> Self {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();

        std::fs::create_dir_all(root.join("src")).expect("create src");
        std::fs::create_dir_all(root.join("assets")).expect("create assets");

        // `[workspace]` keeps the fixture from being absorbed into any
        // workspace above the temp directory.
        std::fs::write(
            root.join("Cargo.toml"),
            format!(
                "[package]\n\
                 name = \"{name}\"\n\
                 version = \"0.3.1\"\n\
                 edition = \"2024\"\n\
                 \n\
                 [workspace]\n"
            ),
        )
        .expect("write Cargo.toml");

        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");
        std::fs::write(root.join("assets/icon.png"), solid_png(512)).expect("write icon");

        std::fs::write(
            root.join("Ship.toml"),
            format!(
                "[package]\n\
                 name = \"{name}\"\n\
                 version = \"0.3.1\"\n\
                 identifier = \"com.example.{name}\"\n\
                 description = \"A cargo-ship smoke test app\"\n\
                 authors = [\"Test Author\"]\n\
                 homepage = \"https://example.com\"\n\
                 \n\
                 [icons]\n\
                 source = \"assets/icon.png\"\n\
                 \n\
                 {ship_toml_extra}"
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

    /// Run the full pipeline for Linux, returning the artifact paths.
    fn ship(&self) -> Result<Vec<PathBuf>, cargo_ship::error::ShipError> {
        let outputs = ShipPipeline::new(self.config())
            .project_dir(self.path())
            .run(Platform::Linux)?;
        Ok(outputs.into_iter().map(|o| o.path).collect())
    }
}

/// A minimal solid-colour PNG, `size` x `size`, written by hand so the test
/// needs no image fixture on disk.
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
        let mut crc = crc_table_digest(kind);
        crc = crc_update(crc, data);
        out.extend_from_slice(&(crc ^ 0xffff_ffff).to_be_bytes());
        out
    }

    // One filter byte (0 = None) then RGB triples, per scanline.
    let mut scanline = vec![0u8]; // filter: None
    for _ in 0..size {
        scanline.extend_from_slice(&[230, 120, 40]);
    }
    let raw: Vec<u8> = scanline.repeat(size as usize);

    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&raw).expect("deflate");
    let compressed = encoder.finish().expect("finish deflate");

    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit, truecolour RGB

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&chunk(b"IHDR", &ihdr));
    png.extend_from_slice(&chunk(b"IDAT", &compressed));
    png.extend_from_slice(&chunk(b"IEND", &[]));
    png
}

fn crc_table_digest(seed: &[u8]) -> u32 {
    crc_update(0xffff_ffff, seed)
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

// ---------------------------------------------------------------------------
// Reading the generated .deb
// ---------------------------------------------------------------------------

/// The parts of a `.deb` this test cares about.
struct Deb {
    /// Every path in `data.tar.gz`, normalised without a leading "./".
    data_paths: Vec<String>,
    /// Contents of `control`.
    control: String,
    /// Contents of each file in `data.tar.gz`, keyed by normalised path.
    data_files: BTreeMap<String, Vec<u8>>,
}

impl Deb {
    fn read(path: &Path) -> Self {
        let file = std::fs::File::open(path).expect("open .deb");
        let mut archive = ar::Archive::new(file);

        let mut control = String::new();
        let mut data_paths = Vec::new();
        let mut data_files = BTreeMap::new();

        while let Some(entry) = archive.next_entry() {
            let mut entry = entry.expect("read ar entry");
            let name = String::from_utf8_lossy(entry.header().identifier()).into_owned();

            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).expect("read ar member");

            match name.as_str() {
                "control.tar.gz" => {
                    for (path, contents) in read_tar_gz(&bytes) {
                        if path == "control" {
                            control = String::from_utf8_lossy(&contents).into_owned();
                        }
                    }
                }
                "data.tar.gz" => {
                    for (path, contents) in read_tar_gz(&bytes) {
                        data_paths.push(path.clone());
                        data_files.insert(path, contents);
                    }
                }
                _ => {}
            }
        }

        Self {
            data_paths,
            control,
            data_files,
        }
    }

    fn has(&self, path: &str) -> bool {
        self.data_paths.iter().any(|p| p == path)
    }

    fn text(&self, path: &str) -> String {
        let bytes = self
            .data_files
            .get(path)
            .unwrap_or_else(|| panic!("{path} not in .deb; has: {:?}", self.data_paths));
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Read a gzipped tar into (normalised path, contents) pairs, skipping
/// directory entries.
fn read_tar_gz(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let decoder = flate2::read::GzDecoder::new(bytes);
    let mut archive = tar::Archive::new(decoder);
    let mut out = Vec::new();

    for entry in archive.entries().expect("tar entries") {
        let mut entry = entry.expect("tar entry");
        if entry.header().entry_type().is_dir() {
            continue;
        }
        let path = entry.path().expect("entry path").display().to_string();
        let path = path.strip_prefix("./").unwrap_or(&path).to_string();

        let mut contents = Vec::new();
        entry.read_to_end(&mut contents).expect("read tar entry");
        out.push((path, contents));
    }

    out
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn deb_contains_binary_desktop_entry_and_icons() {
    let fixture = Fixture::new(
        "ship-deb-demo",
        "[linux]\n\
         formats = [\"deb\"]\n\
         dependencies = [\"libc6\", \"libgcc-s1\"]\n\
         category = \"Development\"\n\
         \n\
         [linux.deb]\n\
         section = \"devel\"\n\
         priority = \"optional\"\n",
    );

    let artifacts = fixture.ship().expect("pipeline should produce a .deb");
    assert_eq!(artifacts.len(), 1, "expected exactly one artifact");

    let deb_path = &artifacts[0];
    assert_eq!(
        deb_path.extension().and_then(|e| e.to_str()),
        Some("deb"),
        "artifact should be a .deb, got {}",
        deb_path.display()
    );

    let deb = Deb::read(deb_path);

    // The binary itself.
    assert!(
        deb.has("usr/bin/ship-deb-demo"),
        "binary missing; .deb contains: {:?}",
        deb.data_paths
    );

    // The desktop entry, generated by default.
    assert!(
        deb.has("usr/share/applications/ship-deb-demo.desktop"),
        "desktop entry missing; .deb contains: {:?}",
        deb.data_paths
    );

    // Icons, generated from the single source PNG, at every hicolor size.
    for size in [16, 32, 48, 64, 128, 256, 512] {
        let path = format!("usr/share/icons/hicolor/{size}x{size}/apps/ship-deb-demo.png");
        assert!(
            deb.has(&path),
            "icon missing at {path}; .deb contains: {:?}",
            deb.data_paths
        );
    }
}

#[test]
fn deb_control_carries_dependencies_and_metadata() {
    let fixture = Fixture::new(
        "ship-control-demo",
        "[linux]\n\
         formats = [\"deb\"]\n\
         dependencies = [\"libc6\", \"libgcc-s1\"]\n\
         category = \"Development\"\n\
         \n\
         [linux.deb]\n\
         section = \"devel\"\n\
         priority = \"optional\"\n",
    );

    let artifacts = fixture.ship().expect("pipeline should produce a .deb");
    let deb = Deb::read(&artifacts[0]);
    let control = &deb.control;

    // [linux].dependencies -> Depends. This was silently dropped before the
    // Linux config was wired through, producing a package that declared no
    // dependencies at all.
    assert!(
        control.contains("Depends: libc6, libgcc-s1"),
        "Depends missing from control file:\n{control}"
    );

    // [linux.deb] options.
    assert!(
        control.contains("Section: devel"),
        "Section missing from control file:\n{control}"
    );
    assert!(
        control.contains("Priority: optional"),
        "Priority missing from control file:\n{control}"
    );

    // [package] metadata.
    assert!(
        control.contains("Package: ship-control-demo"),
        "Package name missing from control file:\n{control}"
    );
    assert!(
        control.contains("Version: 0.3.1"),
        "Version missing from control file:\n{control}"
    );
    assert!(
        control.contains("Maintainer: Test Author"),
        "Maintainer missing from control file:\n{control}"
    );
    assert!(
        control.contains("Homepage: https://example.com"),
        "Homepage missing from control file:\n{control}"
    );
}

#[test]
fn desktop_entry_carries_freedesktop_category() {
    let fixture = Fixture::new(
        "ship-category-demo",
        "[linux]\n\
         formats = [\"deb\"]\n\
         category = \"Development\"\n",
    );

    let artifacts = fixture.ship().expect("pipeline should produce a .deb");
    let deb = Deb::read(&artifacts[0]);
    let desktop = deb.text("usr/share/applications/ship-category-demo.desktop");

    // [linux].category reaches the desktop entry without needing a [macos]
    // section to borrow a category from.
    assert!(
        desktop.contains("Categories=Development;"),
        "expected Categories=Development; in desktop entry:\n{desktop}"
    );
    assert!(
        desktop.contains("Name=ship-category-demo"),
        "expected Name in desktop entry:\n{desktop}"
    );
    assert!(
        desktop.contains("Icon=ship-category-demo"),
        "expected Icon in desktop entry:\n{desktop}"
    );
}

#[test]
fn desktop_entry_declares_startup_notify() {
    let fixture = Fixture::new(
        "ship-startup-notify-demo",
        "[linux]\n\
         formats = [\"deb\"]\n",
    );

    let artifacts = fixture.ship().expect("pipeline should produce a .deb");
    let deb = Deb::read(&artifacts[0]);
    let desktop = deb.text("usr/share/applications/ship-startup-notify-demo.desktop");

    // Without this key the desktop hands the application no startup token, so
    // the window it opens is judged by a timing heuristic and lands unfocused
    // or behind the active window. cargo-packager's own template omits it.
    assert!(
        desktop.contains("StartupNotify=true"),
        "expected StartupNotify=true in desktop entry:\n{desktop}"
    );

    // The keys inherited from cargo-packager's template must survive ours.
    assert!(
        desktop.contains("Type=Application"),
        "expected Type=Application in desktop entry:\n{desktop}"
    );
    assert!(
        desktop.contains("Terminal=false"),
        "expected Terminal=false in desktop entry:\n{desktop}"
    );
}

#[test]
fn desktop_entry_can_be_suppressed_for_cli_tools() {
    let fixture = Fixture::new(
        "ship-cli-demo",
        "[linux]\n\
         formats = [\"deb\"]\n\
         desktop-entry = false\n",
    );

    let artifacts = fixture.ship().expect("pipeline should produce a .deb");
    let deb = Deb::read(&artifacts[0]);

    assert!(
        deb.has("usr/bin/ship-cli-demo"),
        "binary should still be packaged; .deb contains: {:?}",
        deb.data_paths
    );
    assert!(
        !deb.has("usr/share/applications/ship-cli-demo.desktop"),
        "desktop entry should be suppressed; .deb contains: {:?}",
        deb.data_paths
    );
}

#[test]
fn pacman_pkgbuild_carries_package_relationships() {
    let fixture = Fixture::new(
        "ship-pacman-demo",
        "[linux]\n\
         formats = [\"pacman\"]\n\
         dependencies = [\"glibc\"]\n\
         category = \"Utility\"\n\
         \n\
         [linux.pacman]\n\
         provides = [\"ship-pacman-demo\"]\n\
         conflicts = [\"ship-pacman-demo-git\"]\n",
    );

    let artifacts = fixture
        .ship()
        .expect("pipeline should produce a pacman package");
    assert_eq!(artifacts.len(), 1, "expected exactly one artifact");

    // cargo-packager emits the source tarball alongside a PKGBUILD.
    let pkgbuild = artifacts[0]
        .parent()
        .expect("artifact has a parent dir")
        .join("PKGBUILD");
    let text = std::fs::read_to_string(&pkgbuild)
        .unwrap_or_else(|e| panic!("read {}: {e}", pkgbuild.display()));

    // [linux].dependencies is shared with pacman when [linux.pacman] does not
    // override it.
    assert!(
        text.contains("depends=(glibc)"),
        "depends missing from PKGBUILD:\n{text}"
    );
    assert!(
        text.contains("provides=(ship-pacman-demo)"),
        "provides missing from PKGBUILD:\n{text}"
    );
    assert!(
        text.contains("conflicts=(ship-pacman-demo-git)"),
        "conflicts missing from PKGBUILD:\n{text}"
    );
}

// ---------------------------------------------------------------------------
// Config errors, rejected before anything is compiled
// ---------------------------------------------------------------------------

#[test]
fn package_formats_naming_no_linux_format_is_rejected() {
    let fixture = Fixture::new("ship-badformat-demo", "");

    let mut config = fixture.config();
    config.package.formats = vec!["app".into(), "dmg".into()];

    let err = ShipPipeline::new(config)
        .project_dir(fixture.path())
        .run(Platform::Linux)
        .expect_err("a macOS-only format list should not silently build nothing");

    let message = err.to_string();
    assert!(
        message.contains("names no format linux can produce"),
        "unhelpful error: {message}"
    );
    assert!(
        message.contains("deb, appimage, pacman"),
        "error should list the valid formats: {message}"
    );
}

#[test]
fn linux_formats_naming_a_foreign_format_is_rejected() {
    let fixture = Fixture::new(
        "ship-foreignformat-demo",
        "[linux]\nformats = [\"deb\", \"dmg\"]\n",
    );

    let err = fixture
        .ship()
        .expect_err("[linux] formats should reject a macOS format");

    let message = err.to_string();
    assert!(
        message.contains("which linux cannot produce"),
        "unhelpful error: {message}"
    );
}

#[test]
fn unknown_category_is_rejected() {
    let fixture = Fixture::new(
        "ship-badcategory-demo",
        "[linux]\nformats = [\"deb\"]\ncategory = \"Developmnet\"\n",
    );

    let err = fixture
        .ship()
        .expect_err("a typo'd category should not be ignored");

    let message = err.to_string();
    assert!(
        message.contains("unknown category"),
        "unhelpful error: {message}"
    );
    assert!(
        message.contains("Developmnet"),
        "error should quote the offending value: {message}"
    );
}

#[test]
fn deb_from_cargo_metadata_emits_desktop_mime_types_and_deep_links() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();

    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("Cargo.toml"),
        r#"[package]
name = "ship-meta-demo"
version = "0.4.0"
edition = "2024"
description = "Loaded from Cargo.toml metadata"

[workspace]

[package.metadata.ship]
identifier = "com.example.ship-meta-demo"

[package.metadata.ship.linux]
formats = ["deb"]
category = "Utility"

[[package.metadata.ship.file-associations]]
extensions = ["md"]
mime-type = "text/markdown"

[[package.metadata.ship.deep-link-protocols]]
schemes = ["ship-meta"]
"#,
    )
    .expect("write Cargo.toml");
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");

    let config = ShipConfig::load_from_dir(root).expect("load [package.metadata.ship]");
    let outputs = ShipPipeline::new(config)
        .project_dir(root)
        .run(Platform::Linux)
        .expect("pipeline should produce a .deb from Cargo.toml metadata");
    assert_eq!(outputs.len(), 1);

    let deb = Deb::read(&outputs[0].path);
    let desktop = deb.text("usr/share/applications/ship-meta-demo.desktop");
    assert!(
        desktop.contains("StartupNotify=true"),
        "missing StartupNotify:\n{desktop}"
    );
    assert!(
        desktop.contains("Exec=ship-meta-demo %U"),
        "missing %U exec arg:\n{desktop}"
    );
    assert!(
        desktop.contains("MimeType=text/markdown;x-scheme-handler/ship-meta;"),
        "missing MimeType line:\n{desktop}"
    );
}

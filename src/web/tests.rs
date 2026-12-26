use super::pwa::*;
use super::*;

fn parse_config(toml_str: &str) -> ShipConfig {
    toml::from_str(toml_str).expect("valid ShipConfig TOML")
}

/// Minimal RFC 8259 JSON syntax validator for testing generated JSON
/// without adding `serde_json` as a dependency.
fn assert_valid_json(input: &str) {
    struct Parser<'a> {
        bytes: &'a [u8],
        pos: usize,
    }

    impl<'a> Parser<'a> {
        fn skip_ws(&mut self) {
            while let Some(&b) = self.bytes.get(self.pos) {
                if matches!(b, b' ' | b'\n' | b'\r' | b'\t') {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }

        fn parse_value(&mut self) -> Result<(), String> {
            self.skip_ws();
            match self.bytes.get(self.pos).copied() {
                Some(b'{') => self.parse_object(),
                Some(b'[') => self.parse_array(),
                Some(b'"') => self.parse_string(),
                Some(b't') => self.expect_literal(b"true"),
                Some(b'f') => self.expect_literal(b"false"),
                Some(b'n') => self.expect_literal(b"null"),
                Some(b) => Err(format!("unexpected byte {:?} at {}", b as char, self.pos)),
                None => Err("unexpected EOF".into()),
            }
        }

        fn expect_literal(&mut self, lit: &[u8]) -> Result<(), String> {
            if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
                self.pos += lit.len();
                Ok(())
            } else {
                Err(format!("expected literal at {}", self.pos))
            }
        }

        fn parse_string(&mut self) -> Result<(), String> {
            if self.bytes.get(self.pos) != Some(&b'"') {
                return Err(format!("expected '\"' at {}", self.pos));
            }
            self.pos += 1;
            while let Some(&b) = self.bytes.get(self.pos) {
                self.pos += 1;
                match b {
                    b'"' => return Ok(()),
                    b'\\' => match self.bytes.get(self.pos).copied() {
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                            self.pos += 1;
                        }
                        Some(b'u') => {
                            self.pos += 1;
                            for _ in 0..4 {
                                match self.bytes.get(self.pos).copied() {
                                    Some(h) if h.is_ascii_hexdigit() => self.pos += 1,
                                    _ => {
                                        return Err(format!(
                                            "invalid unicode escape at {}",
                                            self.pos
                                        ));
                                    }
                                }
                            }
                        }
                        _ => return Err(format!("invalid escape at {}", self.pos)),
                    },
                    0x00..=0x1F => {
                        return Err(format!("unescaped control char 0x{b:02x} at {}", self.pos));
                    }
                    _ => {}
                }
            }
            Err("unterminated string".into())
        }

        fn parse_object(&mut self) -> Result<(), String> {
            self.pos += 1; // '{'
            self.skip_ws();
            if self.bytes.get(self.pos) == Some(&b'}') {
                self.pos += 1;
                return Ok(());
            }
            loop {
                self.skip_ws();
                self.parse_string()?;
                self.skip_ws();
                if self.bytes.get(self.pos) != Some(&b':') {
                    return Err(format!("expected ':' at {}", self.pos));
                }
                self.pos += 1;
                self.parse_value()?;
                self.skip_ws();
                match self.bytes.get(self.pos) {
                    Some(&b',') => self.pos += 1,
                    Some(&b'}') => {
                        self.pos += 1;
                        return Ok(());
                    }
                    _ => return Err(format!("expected ',' or '}}' at {}", self.pos)),
                }
            }
        }

        fn parse_array(&mut self) -> Result<(), String> {
            self.pos += 1; // '['
            self.skip_ws();
            if self.bytes.get(self.pos) == Some(&b']') {
                self.pos += 1;
                return Ok(());
            }
            loop {
                self.parse_value()?;
                self.skip_ws();
                match self.bytes.get(self.pos) {
                    Some(&b',') => self.pos += 1,
                    Some(&b']') => {
                        self.pos += 1;
                        return Ok(());
                    }
                    _ => return Err(format!("expected ',' or ']' at {}", self.pos)),
                }
            }
        }
    }

    let mut p = Parser {
        bytes: input.as_bytes(),
        pos: 0,
    };
    p.parse_value()
        .unwrap_or_else(|e| panic!("invalid JSON: {e}\n{input}"));
    p.skip_ws();
    assert_eq!(p.pos, p.bytes.len(), "trailing bytes after JSON:\n{input}");
}

#[test]
fn detect_mode_respects_explicit_use_trunk_setting() {
    let dir = tempfile::tempdir().unwrap();
    let trunk_true = WebConfig {
        use_trunk: Some(true),
        optimize: true,
        display_mode: None,
        theme_color: None,
        service_worker: false,
    };
    let trunk_false = WebConfig {
        use_trunk: Some(false),
        optimize: true,
        display_mode: None,
        theme_color: None,
        service_worker: false,
    };

    // Explicit true wins even without index.html.
    assert_eq!(
        detect_mode(dir.path(), Some(&trunk_true)),
        WebBuildMode::Trunk
    );

    // Explicit false wins even when index.html has data-trunk.
    fs::write(
        dir.path().join("index.html"),
        "<html><head><link data-trunk rel=\"rust\" /></head></html>",
    )
    .unwrap();
    assert_eq!(
        detect_mode(dir.path(), Some(&trunk_false)),
        WebBuildMode::Manual
    );
}

#[test]
fn detect_mode_auto_detects_data_trunk_case_insensitively() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(detect_mode(dir.path(), None), WebBuildMode::Manual);

    // Plain index.html without data-trunk stays Manual.
    fs::write(
        dir.path().join("index.html"),
        "<!DOCTYPE html><html><body>Hello</body></html>",
    )
    .unwrap();
    assert_eq!(detect_mode(dir.path(), None), WebBuildMode::Manual);

    // Mixed-case DATA-TRUNK triggers Trunk mode.
    fs::write(
        dir.path().join("index.html"),
        "<!DOCTYPE html><link DATA-TRUNK rel=\"rust\" />",
    )
    .unwrap();
    assert_eq!(detect_mode(dir.path(), None), WebBuildMode::Trunk);
}

#[test]
fn wasm_stem_converts_hyphens_to_underscores() {
    assert_eq!(wasm_stem("order-history"), "order_history");
    assert_eq!(wasm_stem("simple"), "simple");
    assert_eq!(wasm_stem("a-b-c"), "a_b_c");
}

#[test]
fn render_manifest_json_escapes_and_handles_optional_fields() {
    let cfg = parse_config(
        r##"
[package]
name = "Order \"History\" \\ Tool"
version = "1.2.3"
description = "Line 1\nLine 2\tTab"

[web]
display-mode = "fullscreen"
theme-color = "#1e293b"
"##,
    );

    let with_icons = render_manifest_json(
        &cfg,
        &[("icon-192.png", "192x192"), ("icon-512.png", "512x512")],
    );
    assert_valid_json(&with_icons);
    assert!(with_icons.contains(r#""name": "Order \"History\" \\ Tool""#));
    assert!(with_icons.contains(r#""description": "Line 1\nLine 2\tTab""#));
    assert!(with_icons.contains(r#""start_url": ".""#));
    assert!(with_icons.contains(r#""display": "fullscreen""#));
    assert!(with_icons.contains(r##""theme_color": "#1e293b""##));
    assert!(with_icons.contains(r##""background_color": "#1e293b""##));
    assert!(with_icons.contains(r#""src": "icon-192.png""#));
    assert!(with_icons.contains(r#""sizes": "512x512""#));

    // Without icons or web section, defaults to standalone and empty icons array.
    let minimal = parse_config(
        r#"
[package]
name = "example-app"
version = "0.1.0"
"#,
    );
    let without_icons = render_manifest_json(&minimal, &[]);
    assert_valid_json(&without_icons);
    assert!(without_icons.contains(r#""display": "standalone""#));
    assert!(without_icons.contains(r#""icons": []"#));
    assert!(!without_icons.contains("theme_color"));
    assert!(!without_icons.contains("background_color"));
}

#[test]
fn render_service_worker_uses_cache_name_and_sorted_assets() {
    let assets = vec![
        "./order_history_bg.wasm".to_string(),
        "./index.html".to_string(),
        "./manifest.json".to_string(),
        "./index.html".to_string(),
    ];
    let sw = render_service_worker("order-history-v1.0.0", &assets);
    assert!(sw.contains(r#"const CACHE_NAME = "order-history-v1.0.0";"#));

    let pos_root = sw.find(r#""./""#).expect("root entry");
    let pos_index = sw.find(r#""./index.html""#).expect("index entry");
    let pos_manifest = sw.find(r#""./manifest.json""#).expect("manifest entry");
    let pos_wasm = sw.find(r#""./order_history_bg.wasm""#).expect("wasm entry");
    assert!(pos_root < pos_index);
    assert!(pos_index < pos_manifest);
    assert!(pos_manifest < pos_wasm);
    // Duplicate "./index.html" should be deduplicated.
    assert_eq!(sw.matches(r#""./index.html""#).count(), 1);
}

#[test]
fn has_wasm_size_profile_checks_opt_level_z_and_s() {
    assert!(has_wasm_size_profile(
        "[package]\nname = \"demo\"\n\n[profile.release]\nopt-level = \"z\"\n",
        "release",
    ));
    assert!(has_wasm_size_profile(
        "[package]\nname = \"demo\"\n\n[profile.release]\nopt-level = \"s\"\n",
        "release",
    ));
    assert!(has_wasm_size_profile(
        "[package]\nname = \"demo\"\n\n[profile.release]\nopt-level = \"s\"\n\n[profile.dist]\ninherits = \"release\"\n",
        "dist",
    ));
    assert!(!has_wasm_size_profile(
        "[package]\nname = \"demo\"\n\n[profile.release]\nopt-level = 3\n",
        "release",
    ));
    assert!(!has_wasm_size_profile(
        "[package]\nname = \"demo\"\n",
        "release",
    ));
    assert!(!has_wasm_size_profile("not valid toml {{{", "release"));
}

#[test]
fn trunk_build_args_maps_profile_example_and_features() {
    let cfg = parse_config(
        r#"
[package]
name = "Demo"
version = "0.1.0"

[build]
profile = "dist"
example = "web_demo"
no-default-features = true
features = ["webgl", "audio"]
"#,
    );
    let args: Vec<String> = trunk_build_args(&cfg, Path::new("/tmp/dist"))
        .into_iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args,
        vec![
            "build",
            "--cargo-profile",
            "dist",
            "--dist",
            "/tmp/dist",
            "--example",
            "web_demo",
            "--no-default-features",
            "--features",
            "webgl,audio",
        ]
    );

    let dev_cfg = parse_config(
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[build]\nprofile = \"dev\"\n",
    );
    let dev_args: Vec<String> = trunk_build_args(&dev_cfg, Path::new("/tmp/dist"))
        .into_iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(dev_args, vec!["build", "--dist", "/tmp/dist"]);
}

#[test]
fn compile_web_respects_pre_cancelled_token() {
    let cfg = parse_config("[package]\nname = \"demo\"\nversion = \"0.1.0\"\n");
    let token = CancelToken::new();
    token.cancel();

    let err = compile_web(&cfg, Path::new("."), None, &None, Some(&token)).unwrap_err();
    assert!(matches!(err, ShipError::Cancelled));
}

#[test]
fn assemble_pwa_writes_manifest_service_worker_and_copies_icons() {
    let project_dir = tempfile::tempdir().expect("create project dir");
    let dist = tempfile::tempdir().expect("create dist dir");
    let icons_src = tempfile::tempdir().expect("create icons src dir");

    std::fs::write(dist.path().join("index.html"), "<!DOCTYPE html>").expect("write index.html");
    std::fs::write(
        dist.path().join("order_history.js"),
        "export default function() {}",
    )
    .expect("write js");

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

    let total_size = assemble_pwa(
        &cfg,
        project_dir.path(),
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

    let expected_size: u64 = std::fs::read_dir(dist.path())
        .expect("read dist")
        .map(|e| e.expect("entry").metadata().expect("meta").len())
        .sum();
    assert_eq!(total_size, expected_size);
    assert!(total_size > 0);
}

#[test]
fn assemble_pwa_copies_legal_notices_without_clobbering_trunk_files() {
    let project_dir = tempfile::tempdir().expect("project dir");
    let dist = tempfile::tempdir().expect("dist dir");

    std::fs::write(
        project_dir.path().join("THIRD_PARTY_NOTICES.md"),
        "root third-party notices",
    )
    .unwrap();
    std::fs::write(project_dir.path().join("LICENSE-MIT"), "root MIT license").unwrap();
    // Pre-existing file placed in dist_dir by Trunk must be preserved.
    std::fs::write(dist.path().join("LICENSE-MIT"), "trunk customized license").unwrap();
    std::fs::write(dist.path().join("index.html"), "<!DOCTYPE html>").unwrap();

    let cfg = parse_config(
        r#"
[package]
name = "WebNotices"
binary-name = "web-notices"
version = "0.2.0"

[web]
service-worker = true
"#,
    );

    let size = assemble_pwa(&cfg, project_dir.path(), dist.path(), &[], &None)
        .expect("assemble_pwa should succeed");

    assert_eq!(
        std::fs::read_to_string(dist.path().join("THIRD_PARTY_NOTICES.md")).unwrap(),
        "root third-party notices"
    );
    assert_eq!(
        std::fs::read_to_string(dist.path().join("LICENSE-MIT")).unwrap(),
        "trunk customized license"
    );

    let sw = std::fs::read_to_string(dist.path().join("sw.js")).unwrap();
    assert!(sw.contains(r#""./THIRD_PARTY_NOTICES.md""#));
    assert!(sw.contains(r#""./LICENSE-MIT""#));
    assert!(size > 0);

    // Opting out skips copying root legal notices.
    let dist_opt_out = tempfile::tempdir().expect("dist opt-out");
    std::fs::write(dist_opt_out.path().join("index.html"), "<!DOCTYPE html>").unwrap();
    let mut cfg_opt_out = cfg;
    cfg_opt_out.assets = Some(crate::config::AssetConfig {
        include_legal_notices: false,
        ..Default::default()
    });

    assemble_pwa(
        &cfg_opt_out,
        project_dir.path(),
        dist_opt_out.path(),
        &[],
        &None,
    )
    .expect("assemble_pwa opt-out should succeed");
    assert!(!dist_opt_out.path().join("THIRD_PARTY_NOTICES.md").exists());
    assert!(!dist_opt_out.path().join("LICENSE-MIT").exists());
}

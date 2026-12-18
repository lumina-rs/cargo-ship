//! Checks that the `Ship.toml` examples in the documentation actually parse.
//!
//! Ship.toml keys are kebab-case and unknown keys are ignored rather than
//! rejected, so a snake_case example in the README does not fail loudly — it
//! produces a config where those settings silently do nothing. This test
//! parses every documented example so that drift is caught here instead.

use cargo_ship::config::ShipConfig;

/// Extract fenced ```toml blocks that look like a Ship.toml (they declare a
/// `[package]` table with a `name`).
fn ship_toml_examples(markdown: &str) -> Vec<(usize, String)> {
    let mut examples = Vec::new();
    let mut lines = markdown.lines().enumerate();

    while let Some((idx, line)) = lines.next() {
        if line.trim() != "```toml" {
            continue;
        }

        let mut block = String::new();
        for (_, line) in lines.by_ref() {
            if line.trim() == "```" {
                break;
            }
            block.push_str(line);
            block.push('\n');
        }

        if block.contains("[package]") && block.contains("name") {
            // Line number of the opening fence, 1-indexed, for the failure
            // message.
            examples.push((idx + 1, block));
        }
    }

    examples
}

#[test]
fn readme_ship_toml_examples_parse() {
    let readme = include_str!("../README.md");
    let examples = ship_toml_examples(readme);

    assert!(
        !examples.is_empty(),
        "found no Ship.toml example in README.md — has the example been removed \
         or the fence language changed?"
    );

    let mut ship_count = 0usize;
    let mut cargo_meta_count = 0usize;

    for (line, block) in examples {
        if block.contains("[package.metadata.ship") {
            let dir = tempfile::tempdir().expect("create temp dir");
            let cargo_toml = dir.path().join("Cargo.toml");
            std::fs::write(&cargo_toml, &block).expect("write Cargo.toml");
            if let Err(e) = ShipConfig::load_from_cargo_toml(&cargo_toml) {
                panic!(
                    "README.md [package.metadata.ship] example at line {line} does not parse: {e}\n\n{block}"
                );
            }
            cargo_meta_count += 1;
        } else {
            if let Err(e) = toml::from_str::<ShipConfig>(&block) {
                panic!("README.md Ship.toml example at line {line} does not parse: {e}\n\n{block}");
            }
            ship_count += 1;
        }
    }

    assert!(
        ship_count >= 1,
        "expected at least one Ship.toml example in README.md"
    );
    assert!(
        cargo_meta_count >= 1,
        "expected at least one [package.metadata.ship] example in README.md"
    );
}

#[test]
fn generated_ship_toml_parses() {
    // `cargo ship init` writes a Ship.toml; it must be one we can read back.
    let dir = tempfile::tempdir().expect("create temp dir");
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"init-demo\"\nversion = \"2.1.0\"\ndescription = \"Demo\"\n",
    )
    .expect("write Cargo.toml");

    let result = cargo_ship::init::init_ship_toml(dir.path()).expect("init should succeed");

    let text = std::fs::read_to_string(&result.ship_toml_path).expect("read generated Ship.toml");
    let config: ShipConfig = toml::from_str(&text)
        .unwrap_or_else(|e| panic!("generated Ship.toml does not parse: {e}\n\n{text}"));

    assert_eq!(config.package.name, "init-demo");
    assert_eq!(config.package.version, "2.1.0");
}

#[test]
fn misspelled_key_is_rejected_rather_than_ignored() {
    // A key that lands nowhere is the worst failure mode for a config file:
    // the build succeeds and quietly ignores the setting. Ship.toml keys are
    // kebab-case, so the snake_case spelling below is a typo, and it must be
    // reported rather than dropped.
    let snake = r#"
[package]
name = "demo"
version = "1.0.0"

[macos]
minimum_system_version = "12.0"
"#;

    let err = toml::from_str::<ShipConfig>(snake)
        .expect_err("a key that matches no field must not be silently ignored");

    let message = err.to_string();
    assert!(
        message.contains("minimum_system_version"),
        "error should name the offending key: {message}"
    );
}

#[test]
fn unknown_table_is_rejected() {
    // Same for a whole section: `[icon]` is not `[icons]`, and silently
    // dropping it would mean no icons and no explanation.
    let wrong = r#"
[package]
name = "demo"
version = "1.0.0"

[icon]
source = "assets/icon.png"
"#;

    let err = toml::from_str::<ShipConfig>(wrong)
        .expect_err("an unknown table must not be silently ignored");

    assert!(
        err.to_string().contains("icon"),
        "error should name the offending table: {err}"
    );
}

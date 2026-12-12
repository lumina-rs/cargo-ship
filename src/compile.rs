//! Compilation stage — invokes `cargo build` and handles universal binaries.

use crate::config::{Platform, ShipConfig};
use crate::error::ShipError;
use crate::pipeline::PipelineEvent;
use crate::process::{CancelToken, ProgressCallback, RunOutcome, run_streaming};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Result of the compilation stage.
#[derive(Debug, Clone)]
pub struct CompileOutput {
    /// Path to the final binary (after lipo if universal).
    pub binary_path: PathBuf,
    /// Target triple used (or "universal-apple-darwin" for lipo'd binaries).
    pub target_triple: String,
}

/// The default macOS target triple for the current host.
fn host_macos_triple() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64-apple-darwin"
    } else {
        "x86_64-apple-darwin"
    }
}

/// The default Linux target triple for the current host.
fn host_linux_triple() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64-unknown-linux-gnu"
    } else {
        "x86_64-unknown-linux-gnu"
    }
}

/// Get the single-arch target triple for a platform.
pub(crate) fn target_triple(platform: Platform) -> &'static str {
    match platform {
        Platform::Macos => host_macos_triple(),
        Platform::Windows => "x86_64-pc-windows-msvc",
        Platform::Linux => host_linux_triple(),
        Platform::Web => "wasm32-unknown-unknown",
    }
}

/// Target triples required to compile for `platform`.
pub(crate) fn target_triples(platform: Platform, universal_binary: bool) -> Vec<&'static str> {
    if platform == Platform::Macos && universal_binary {
        vec!["aarch64-apple-darwin", "x86_64-apple-darwin"]
    } else {
        vec![target_triple(platform)]
    }
}

/// Binary filename produced by Cargo for `triple`.
pub(crate) fn binary_filename(binary_name: &str, triple: &str) -> String {
    if triple.contains("windows") && !binary_name.ends_with(".exe") {
        format!("{binary_name}.exe")
    } else {
        binary_name.to_string()
    }
}

/// Find the enclosing Cargo workspace root for `project_dir`, if `project_dir`
/// is a workspace member rather than a standalone crate or workspace root.
fn enclosing_workspace_root(project_dir: &Path) -> Option<PathBuf> {
    let local_manifest = project_dir.join("Cargo.toml");
    let local_contents = std::fs::read_to_string(&local_manifest).ok()?;
    let local_doc = local_contents.parse::<toml::Table>().ok()?;
    if local_doc.contains_key("workspace") {
        return None;
    }

    let mut dir = project_dir.parent();
    while let Some(parent) = dir {
        let candidate = parent.join("Cargo.toml");
        if candidate.is_file()
            && let Ok(contents) = std::fs::read_to_string(&candidate)
            && let Ok(doc) = contents.parse::<toml::Table>()
            && doc.contains_key("workspace")
        {
            return Some(parent.to_path_buf());
        }
        dir = parent.parent();
    }

    None
}

/// Where cargo writes build artifacts for `project_dir`.
///
/// `CARGO_TARGET_DIR` relocates cargo's output, so looking only in
/// `<project>/target` would miss the binary entirely for anyone who sets it.
/// For workspace members, Cargo writes into the enclosing workspace root's
/// `target/` directory. Note cargo also honours `build.target-dir` in
/// `.cargo/config.toml`, which is not read here.
pub(crate) fn target_dir(project_dir: &Path) -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => enclosing_workspace_root(project_dir)
            .unwrap_or_else(|| project_dir.to_path_buf())
            .join("target"),
    }
}

/// Build the argument list passed to `cargo` for `config` and `triple`.
///
/// When `include_bin_target` is `true` and `[build].example` is unset, passes
/// `--bin <binary-name>` so multi-binary crates and workspaces only compile
/// the target executable. Manual WASM builds pass `false` because WebAssembly
/// crates are commonly `cdylib` libraries rather than `[[bin]]` targets.
pub(crate) fn cargo_build_args(
    config: &ShipConfig,
    triple: &str,
    include_bin_target: bool,
) -> Vec<String> {
    let mut args = vec!["build".to_string()];

    let profile = config.build.profile_name();
    if profile == "release" {
        args.push("--release".to_string());
    } else {
        args.push("--profile".to_string());
        args.push(profile.to_string());
    }

    args.push("--target".to_string());
    args.push(triple.to_string());

    if let Some(pkg) = config.build.package() {
        args.push("-p".to_string());
        args.push(pkg.to_string());
    }

    if let Some(example) = config.build.example() {
        args.push("--example".to_string());
        args.push(example.to_string());
    } else if include_bin_target {
        args.push("--bin".to_string());
        args.push(config.package.binary_name().to_string());
    }

    if config.build.no_default_features {
        args.push("--no-default-features".to_string());
    }
    if config.build.all_features {
        args.push("--all-features".to_string());
    }
    if !config.build.features.is_empty() {
        let joined: Vec<&str> = config.build.features.iter().map(|s| s.trim()).collect();
        args.push("--features".to_string());
        args.push(joined.join(","));
    }

    args
}

/// Expected path of the compiled native binary for `config` and `triple`.
pub(crate) fn expected_binary_path(
    config: &ShipConfig,
    triple: &str,
    project_dir: &Path,
) -> PathBuf {
    let mut dir = target_dir(project_dir)
        .join(triple)
        .join(config.build.target_profile_dir());
    if config.build.example().is_some() {
        dir = dir.join("examples");
    }
    dir.join(binary_filename(config.effective_binary_name(), triple))
}

/// Run the compilation stage.
pub fn compile(
    config: &ShipConfig,
    platform: Platform,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
) -> Result<CompileOutput, ShipError> {
    compile_with_cancel(config, platform, project_dir, progress, None)
}

/// Run the compilation stage with optional cooperative cancellation.
pub fn compile_with_cancel(
    config: &ShipConfig,
    platform: Platform,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<CompileOutput, ShipError> {
    if let Some(tok) = cancel {
        tok.check()?;
    }

    config.validate_build()?;
    warn_on_unoptimized_profile(config, project_dir, progress);

    if platform == Platform::Macos && config.package.universal_binary {
        compile_universal(config, project_dir, progress, cancel)
    } else {
        let triple = target_triple(platform);
        let binary_path = compile_single(config, triple, project_dir, progress, cancel)?;
        Ok(CompileOutput {
            binary_path,
            target_triple: triple.to_string(),
        })
    }
}

/// Compile for a single target triple. Returns path to the binary.
fn compile_single(
    config: &ShipConfig,
    triple: &str,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<PathBuf, ShipError> {
    emit(progress, &format!("Compiling for {triple}"));

    let args = cargo_build_args(config, triple, true);
    let mut cmd = Command::new("cargo");
    cmd.args(&args).current_dir(project_dir);

    match run_streaming(
        &mut cmd,
        progress,
        cancel,
        None,
        Some(project_dir.to_path_buf()),
    )? {
        RunOutcome::Cancelled => return Err(ShipError::Cancelled),
        RunOutcome::TimedOut => {
            return Err(ShipError::Compile {
                message: format!("cargo build timed out for target {triple}"),
                exit_code: None,
            });
        }
        RunOutcome::Exited(outcome) if !outcome.success => {
            let detail = if outcome.stderr_tail.is_empty() {
                format!("cargo build failed for target {triple}")
            } else {
                format!(
                    "cargo build failed for target {triple}:\n{}",
                    outcome.stderr_tail
                )
            };
            return Err(ShipError::Compile {
                message: detail,
                exit_code: outcome.exit_code,
            });
        }
        RunOutcome::Exited(_) => {}
    }

    let binary_path = expected_binary_path(config, triple, project_dir);

    if !binary_path.exists() {
        return Err(ShipError::Compile {
            message: format!("expected binary not found at {}", binary_path.display()),
            exit_code: None,
        });
    }

    Ok(binary_path)
}

/// Compile for both macOS architectures and merge with `lipo`.
fn compile_universal(
    config: &ShipConfig,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<CompileOutput, ShipError> {
    let arm64 = compile_single(
        config,
        "aarch64-apple-darwin",
        project_dir,
        progress,
        cancel,
    )?;
    if let Some(tok) = cancel {
        tok.check()?;
    }
    let x86 = compile_single(config, "x86_64-apple-darwin", project_dir, progress, cancel)?;
    if let Some(tok) = cancel {
        tok.check()?;
    }

    let universal_dir = target_dir(project_dir)
        .join("universal-apple-darwin")
        .join(config.build.target_profile_dir());
    std::fs::create_dir_all(&universal_dir).map_err(|e| ShipError::Io {
        path: Some(universal_dir.clone()),
        source: e,
    })?;
    let universal_path = universal_dir.join(config.effective_binary_name());

    emit(progress, "Creating universal binary with lipo");

    let lipo_path = which::which("lipo").map_err(|_| ShipError::ToolNotFound {
        tool: "lipo".into(),
        hint: "lipo is part of Xcode Command Line Tools: xcode-select --install".into(),
    })?;

    let mut cmd = Command::new(lipo_path);
    cmd.args(["-create", "-output"])
        .arg(&universal_path)
        .arg(&arm64)
        .arg(&x86);

    match run_streaming(&mut cmd, progress, cancel, None, None)? {
        RunOutcome::Cancelled => return Err(ShipError::Cancelled),
        RunOutcome::TimedOut => {
            return Err(ShipError::Compile {
                message: "lipo -create timed out".into(),
                exit_code: None,
            });
        }
        RunOutcome::Exited(outcome) if !outcome.success => {
            return Err(ShipError::Compile {
                message: if outcome.stderr_tail.is_empty() {
                    "lipo -create failed".into()
                } else {
                    format!("lipo -create failed:\n{}", outcome.stderr_tail)
                },
                exit_code: outcome.exit_code,
            });
        }
        RunOutcome::Exited(_) => {}
    }

    Ok(CompileOutput {
        binary_path: universal_path,
        target_triple: "universal-apple-darwin".to_string(),
    })
}

fn emit(progress: &Option<ProgressCallback>, msg: &str) {
    if let Some(cb) = progress {
        cb(PipelineEvent::Output {
            line: msg.to_string(),
            is_stderr: false,
        });
    }
}

fn emit_warning(progress: &Option<ProgressCallback>, msg: &str) {
    if let Some(cb) = progress {
        cb(PipelineEvent::Warning {
            message: msg.to_string(),
        });
    }
}

/// Inspect `project_dir/Cargo.toml` (falling back to an enclosing workspace
/// root if the member manifest omits `[profile.<name>]`) and emit a non-fatal
/// warning when LTO or symbol stripping is not enabled on non-`dev` profiles.
fn warn_on_unoptimized_profile(
    config: &ShipConfig,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
) {
    if config.build.is_dev_profile() {
        return;
    }
    let profile = config.build.profile_name();
    let Some(contents) = read_effective_profile_manifest(project_dir, profile) else {
        return;
    };
    if let Some(warning) = profile_warning(&contents, profile) {
        emit_warning(progress, &warning);
    }
}

/// Read the `Cargo.toml` whose `[profile.<profile>]` Cargo will apply for
/// `project_dir`: `project_dir/Cargo.toml` if it defines `[profile.<profile>]`
/// or is itself a workspace root, otherwise the nearest enclosing `[workspace]`
/// manifest.
pub(crate) fn read_effective_profile_manifest(project_dir: &Path, profile: &str) -> Option<String> {
    let local_path = project_dir.join("Cargo.toml");
    let local_contents = std::fs::read_to_string(&local_path).ok()?;
    let local_doc = local_contents.parse::<toml::Table>().ok()?;
    let local_has_profile = local_doc
        .get("profile")
        .and_then(toml::Value::as_table)
        .and_then(|p| p.get(profile))
        .is_some();
    if local_has_profile || local_doc.contains_key("workspace") {
        return Some(local_contents);
    }

    if let Some(ws_root) = enclosing_workspace_root(project_dir)
        && let Ok(contents) = std::fs::read_to_string(ws_root.join("Cargo.toml"))
    {
        return Some(contents);
    }

    Some(local_contents)
}

/// Look up a key in `[profile.<profile>]`, walking `inherits = "<parent>"`
/// chains up to 4 levels deep (preventing cycles).
pub(crate) fn resolve_profile_value<'a>(
    doc: &'a toml::Table,
    profile: &str,
    key: &str,
) -> Option<&'a toml::Value> {
    let profiles = doc.get("profile").and_then(toml::Value::as_table)?;
    let mut current = profile;
    for _ in 0..4 {
        let table = profiles.get(current).and_then(toml::Value::as_table)?;
        if let Some(val) = table.get(key) {
            return Some(val);
        }
        current = table.get("inherits").and_then(toml::Value::as_str)?;
    }
    None
}

/// Return a non-fatal warning message if `[profile.<profile>]` (following
/// `inherits`) in `cargo_toml` does not enable LTO or symbol stripping.
fn profile_warning(cargo_toml: &str, profile: &str) -> Option<String> {
    let doc = cargo_toml.parse::<toml::Table>().ok()?;

    let has_lto = resolve_profile_value(&doc, profile, "lto").is_some_and(|v| match v {
        toml::Value::Boolean(b) => *b,
        toml::Value::String(s) => matches!(s.as_str(), "thin" | "fat"),
        _ => false,
    });

    let has_strip = resolve_profile_value(&doc, profile, "strip").is_some_and(|v| match v {
        toml::Value::Boolean(b) => *b,
        toml::Value::String(s) => s == "symbols",
        _ => false,
    });

    match (has_lto, has_strip) {
        (true, true) => None,
        (false, false) => Some(format!(
            "Cargo.toml [profile.{profile}] does not enable LTO or symbol stripping \
             (lto = \"fat\"/\"thin\", strip = \"symbols\") — binaries may be much larger than necessary"
        )),
        (false, true) => Some(format!(
            "Cargo.toml [profile.{profile}] does not enable LTO \
             (lto = \"fat\" or \"thin\") — binaries may be larger than necessary"
        )),
        (true, false) => Some(format!(
            "Cargo.toml [profile.{profile}] does not strip symbols \
             (strip = \"symbols\") — binaries may include multi-MB symbol tables"
        )),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn binary_filename_appends_exe_on_windows_only() {
        assert_eq!(
            binary_filename("order-history", "x86_64-pc-windows-msvc"),
            "order-history.exe"
        );
        assert_eq!(
            binary_filename("order-history.exe", "x86_64-pc-windows-msvc"),
            "order-history.exe"
        );
        assert_eq!(
            binary_filename("order-history", "aarch64-apple-darwin"),
            "order-history"
        );
        assert_eq!(
            binary_filename("order-history", "x86_64-unknown-linux-gnu"),
            "order-history"
        );
    }

    #[test]
    fn target_triples_universal_macos_lists_both_arches() {
        assert_eq!(
            target_triples(Platform::Macos, true),
            vec!["aarch64-apple-darwin", "x86_64-apple-darwin"]
        );
        assert_eq!(target_triples(Platform::Macos, false).len(), 1);
        assert_eq!(
            target_triples(Platform::Web, false),
            vec!["wasm32-unknown-unknown"]
        );
    }

    #[test]
    fn compile_with_pre_cancelled_token_returns_cancelled() {
        let config: ShipConfig =
            toml::from_str("[package]\nname = \"demo\"\nversion = \"0.1.0\"\n").unwrap();
        let token = CancelToken::new();
        token.cancel();
        let err = compile_with_cancel(
            &config,
            Platform::host(),
            Path::new("."),
            &None,
            Some(&token),
        )
        .unwrap_err();
        assert!(matches!(err, ShipError::Cancelled));
    }

    #[test]
    fn release_profile_warning_detects_missing_lto_and_strip() {
        let bare = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";
        let msg = profile_warning(bare, "release").unwrap();
        assert!(msg.contains("LTO") && msg.contains("strip"));

        let only_panic = "[package]\nname = \"demo\"\n[profile.release]\npanic = \"abort\"\n";
        let msg = profile_warning(only_panic, "release").unwrap();
        assert!(msg.contains("LTO") && msg.contains("strip"));

        let only_lto = "[package]\nname = \"demo\"\n[profile.release]\nlto = \"thin\"\n";
        let msg = profile_warning(only_lto, "release").unwrap();
        assert!(msg.contains("strip") && !msg.contains("LTO"));

        let only_strip = "[package]\nname = \"demo\"\n[profile.release]\nstrip = true\n";
        let msg = profile_warning(only_strip, "release").unwrap();
        assert!(msg.contains("LTO") && !msg.contains("strip"));

        let lto_off =
            "[package]\nname = \"demo\"\n[profile.release]\nlto = \"off\"\nstrip = \"none\"\n";
        assert!(profile_warning(lto_off, "release").is_some());

        let complete_strings =
            "[package]\nname = \"demo\"\n[profile.release]\nlto = \"fat\"\nstrip = \"symbols\"\n";
        assert!(profile_warning(complete_strings, "release").is_none());

        let complete_bools =
            "[package]\nname = \"demo\"\n[profile.release]\nlto = true\nstrip = true\n";
        assert!(profile_warning(complete_bools, "release").is_none());
    }

    #[test]
    fn profile_warning_follows_inherits_chain() {
        let inherited = r#"
[package]
name = "demo"
version = "0.1.0"

[profile.release]
lto = "fat"
strip = "symbols"

[profile.dist]
inherits = "release"
opt-level = "s"
"#;
        assert!(profile_warning(inherited, "dist").is_none());

        let missing_strip = r#"
[package]
name = "demo"
version = "0.1.0"

[profile.release]
lto = "fat"

[profile.dist]
inherits = "release"
"#;
        let msg = profile_warning(missing_strip, "dist").unwrap();
        assert!(msg.contains("[profile.dist]") && msg.contains("strip"));
    }

    #[test]
    fn read_effective_profile_manifest_falls_back_to_workspace_root() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"app\"]\n[profile.release]\nlto = \"fat\"\nstrip = \"symbols\"\n",
        )
        .unwrap();
        let app_dir = ws.path().join("app");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::write(
            app_dir.join("Cargo.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();

        let contents = read_effective_profile_manifest(&app_dir, "release").unwrap();
        assert!(profile_warning(&contents, "release").is_none());
        assert_eq!(
            enclosing_workspace_root(&app_dir),
            Some(ws.path().to_path_buf())
        );
    }

    #[test]
    fn cargo_build_args_covers_default_workspace_example_profile_and_features() {
        let default_cfg: ShipConfig = toml::from_str(
            "[package]\nname = \"My App\"\nbinary-name = \"my-app\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        assert_eq!(
            cargo_build_args(&default_cfg, "aarch64-apple-darwin", true),
            vec![
                "build",
                "--release",
                "--target",
                "aarch64-apple-darwin",
                "--bin",
                "my-app",
            ]
        );
        assert_eq!(
            cargo_build_args(&default_cfg, "wasm32-unknown-unknown", false),
            vec!["build", "--release", "--target", "wasm32-unknown-unknown"]
        );

        let workspace_cfg: ShipConfig = toml::from_str(
            r#"
[package]
name = "My App"
binary-name = "my-app"
version = "0.1.0"

[build]
package = "app-crate"
profile = "dist"
no-default-features = true
features = ["metal", "lumina/text"]
"#,
        )
        .unwrap();
        assert_eq!(
            cargo_build_args(&workspace_cfg, "x86_64-unknown-linux-gnu", true),
            vec![
                "build",
                "--profile",
                "dist",
                "--target",
                "x86_64-unknown-linux-gnu",
                "-p",
                "app-crate",
                "--bin",
                "my-app",
                "--no-default-features",
                "--features",
                "metal,lumina/text",
            ]
        );

        let example_cfg: ShipConfig = toml::from_str(
            r#"
[package]
name = "Music Visualizer"
version = "0.1.0"

[build]
example = "music_visualizer"
all-features = true
"#,
        )
        .unwrap();
        assert_eq!(
            cargo_build_args(&example_cfg, "aarch64-apple-darwin", true),
            vec![
                "build",
                "--release",
                "--target",
                "aarch64-apple-darwin",
                "--example",
                "music_visualizer",
                "--all-features",
            ]
        );
    }

    #[test]
    fn expected_binary_path_handles_profile_and_example_subdirs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let example_cfg: ShipConfig = toml::from_str(
            "[package]\nname = \"Demo\"\nversion = \"0.1.0\"\n[build]\nexample = \"music_visualizer\"\n",
        )
        .unwrap();
        assert_eq!(
            expected_binary_path(&example_cfg, "aarch64-apple-darwin", root),
            target_dir(root)
                .join("aarch64-apple-darwin")
                .join("release")
                .join("examples")
                .join("music_visualizer")
        );
        assert_eq!(
            expected_binary_path(&example_cfg, "x86_64-pc-windows-msvc", root),
            target_dir(root)
                .join("x86_64-pc-windows-msvc")
                .join("release")
                .join("examples")
                .join("music_visualizer.exe")
        );

        let dev_cfg: ShipConfig = toml::from_str(
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[build]\nprofile = \"dev\"\n",
        )
        .unwrap();
        assert_eq!(
            expected_binary_path(&dev_cfg, "aarch64-apple-darwin", root),
            target_dir(root)
                .join("aarch64-apple-darwin")
                .join("debug")
                .join("demo")
        );

        let custom_cfg: ShipConfig = toml::from_str(
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[build]\nprofile = \"dist\"\n",
        )
        .unwrap();
        assert_eq!(
            expected_binary_path(&custom_cfg, "aarch64-apple-darwin", root),
            target_dir(root)
                .join("aarch64-apple-darwin")
                .join("dist")
                .join("demo")
        );
    }
}

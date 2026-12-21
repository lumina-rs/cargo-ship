//! Compilation stage — invokes `cargo build` and handles universal binaries.

use crate::config::{Platform, ShipConfig};
use crate::error::ShipError;
use crate::process::{
    CancelToken, ProgressCallback, emit_output, emit_warning, run_checked, suppress_console_window,
};
use crate::tool_env::{tool_command, which_tool};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Subset of `cargo metadata --no-deps --format-version 1` JSON used by `cargo-ship`.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct CargoMetadata {
    /// Resolved Cargo target directory (honors `CARGO_TARGET_DIR` and `.cargo/config.toml`).
    pub target_directory: PathBuf,
    /// Packages in the workspace/crate.
    #[serde(default)]
    pub packages: Vec<CargoMetadataPackage>,
}

/// Subset of a package entry from `cargo metadata --no-deps --format-version 1`.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct CargoMetadataPackage {
    /// Cargo package name.
    pub name: String,
    /// Cargo package version (already workspace-inherited by Cargo).
    pub version: String,
    /// Absolute path to this package's `Cargo.toml`.
    pub manifest_path: PathBuf,
    /// Optional `package.default-run` binary name.
    pub default_run: Option<String>,
    /// Targets declared in this package.
    #[serde(default)]
    pub targets: Vec<CargoMetadataTarget>,
}

/// Subset of a target entry from `cargo metadata --no-deps --format-version 1`.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct CargoMetadataTarget {
    /// Target name.
    pub name: String,
    /// Target kinds (e.g. `["bin"]`, `["lib"]`, `["example"]`).
    #[serde(default)]
    pub kind: Vec<String>,
}

/// Query `cargo metadata --no-deps --format-version 1` for `project_dir`.
///
/// Returns `None` if `project_dir/Cargo.toml` does not exist, `cargo` cannot
/// be executed, or the manifest cannot be queried (e.g. incomplete stub
/// manifests in unit tests), allowing callers to fall back gracefully.
pub(crate) fn query_cargo_metadata(project_dir: &Path) -> Option<CargoMetadata> {
    let manifest = project_dir.join("Cargo.toml");
    if !manifest.is_file() {
        return None;
    }

    let mut cmd = tool_command("cargo");
    cmd.args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(project_dir);
    suppress_console_window(&mut cmd);

    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }

    serde_json::from_slice(&output.stdout).ok()
}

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

/// The default Windows target triple for the current host.
fn host_windows_triple() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64-pc-windows-msvc"
    } else {
        "x86_64-pc-windows-msvc"
    }
}

/// Get the single-arch target triple for a platform.
pub(crate) fn target_triple(platform: Platform) -> &'static str {
    match platform {
        Platform::Macos => host_macos_triple(),
        Platform::Windows => host_windows_triple(),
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
/// Resolution order matches Cargo itself:
/// 1. `CARGO_TARGET_DIR` environment variable when set and non-empty.
/// 2. `cargo metadata --no-deps --format-version 1` `target_directory`, which
///    accurately honors `.cargo/config.toml` `build.target-dir` and workspace
///    roots.
/// 3. Fallback: enclosing workspace root's `target/` (or `<project_dir>/target`)
///    when `Cargo.toml` is absent or `cargo metadata` cannot run.
pub(crate) fn target_dir(project_dir: &Path) -> PathBuf {
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }

    if let Some(meta) = query_cargo_metadata(project_dir)
        && !meta.target_directory.as_os_str().is_empty()
    {
        return meta.target_directory;
    }

    enclosing_workspace_root(project_dir)
        .unwrap_or_else(|| project_dir.to_path_buf())
        .join("target")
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

/// Validate an explicit target triple override before passing it to `cargo`.
pub(crate) fn validate_target_triple(triple: &str) -> Result<&str, ShipError> {
    let trimmed = triple.trim();
    if trimmed.is_empty() {
        return Err(ShipError::Config {
            message: "--target must not be empty".into(),
        });
    }
    if trimmed.starts_with('-')
        || trimmed.chars().any(char::is_whitespace)
        || trimmed.contains('/')
        || trimmed.contains('\\')
    {
        return Err(ShipError::Config {
            message: format!(
                "invalid target triple \"{triple}\" (must not contain whitespace, path separators, or start with '-')"
            ),
        });
    }
    Ok(trimmed)
}

/// Run the compilation stage with optional target override and cooperative cancellation.
pub(crate) fn compile(
    config: &ShipConfig,
    platform: Platform,
    project_dir: &Path,
    target_override: Option<&str>,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<CompileOutput, ShipError> {
    if let Some(tok) = cancel {
        tok.check()?;
    }

    config.validate_build()?;
    let target_override = match target_override {
        Some(raw) => Some(validate_target_triple(raw)?),
        None => None,
    };
    warn_on_unoptimized_profile(config, project_dir, progress);

    if let Some(triple) = target_override {
        let binary_path = compile_single(config, triple, project_dir, progress, cancel)?;
        Ok(CompileOutput {
            binary_path,
            target_triple: triple.to_string(),
        })
    } else if platform == Platform::Macos && config.package.universal_binary {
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
    emit_output(progress, format!("Compiling for {triple}"));

    let args = cargo_build_args(config, triple, true);
    let mut cmd = tool_command("cargo");
    cmd.args(&args).current_dir(project_dir);

    run_checked(
        &mut cmd,
        &format!("cargo build for target {triple}"),
        progress,
        cancel,
        Some(project_dir.to_path_buf()),
        |message, exit_code| ShipError::Compile { message, exit_code },
    )?;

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

    emit_output(progress, "Creating universal binary with lipo");

    let lipo_path = which_tool("lipo").ok_or_else(|| ShipError::ToolNotFound {
        tool: "lipo".into(),
        hint: "lipo is part of Xcode Command Line Tools: xcode-select --install".into(),
    })?;

    let mut cmd = tool_command(lipo_path);
    cmd.args(["-create", "-output"])
        .arg(&universal_path)
        .arg(&arm64)
        .arg(&x86);

    run_checked(
        &mut cmd,
        "lipo -create",
        progress,
        cancel,
        None,
        |message, exit_code| ShipError::Compile { message, exit_code },
    )?;

    Ok(CompileOutput {
        binary_path: universal_path,
        target_triple: "universal-apple-darwin".to_string(),
    })
}

/// Return a non-fatal warning message if `project_dir`'s effective `Cargo.toml`
/// release profile omits LTO, symbol stripping, or size optimization (`"z"`/`"s"`).
/// Returns `None` for dev profiles, missing manifests, or already-lean profiles.
pub fn release_profile_warning(project_dir: &Path, config: Option<&ShipConfig>) -> Option<String> {
    let profile = match config {
        Some(cfg) if cfg.build.is_dev_profile() => return None,
        Some(cfg) => cfg.build.profile_name(),
        None => "release",
    };
    let contents = read_effective_profile_manifest(project_dir, profile)?;
    profile_warning(&contents, profile)
}

/// Inspect `project_dir/Cargo.toml` (falling back to an enclosing workspace
/// root if the member manifest omits `[profile.<name>]`) and emit a non-fatal
/// warning when LTO, symbol stripping, or size optimization is not enabled on
/// non-`dev` profiles.
fn warn_on_unoptimized_profile(
    config: &ShipConfig,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
) {
    if let Some(warning) = release_profile_warning(project_dir, Some(config)) {
        emit_warning(progress, warning);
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

/// Returns `true` if `doc` configures `[profile.<profile>]` (following
/// `inherits`) with `opt-level = "z"` or `opt-level = "s"`.
pub(crate) fn has_size_opt_level(doc: &toml::Table, profile: &str) -> bool {
    matches!(
        resolve_profile_value(doc, profile, "opt-level").and_then(toml::Value::as_str),
        Some("z" | "s")
    )
}

/// Return a non-fatal warning message if `[profile.<profile>]` (following
/// `inherits`) in `cargo_toml` does not enable LTO, symbol stripping, or
/// size optimization (`opt-level = "z"` or `"s"`).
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

    let has_size_opt = has_size_opt_level(&doc, profile);

    let mut missing = Vec::new();
    if !has_lto {
        missing.push("LTO (lto = \"fat\"/\"thin\")");
    }
    if !has_strip {
        missing.push("symbol stripping (strip = \"symbols\")");
    }
    if !has_size_opt {
        missing.push("size optimization (opt-level = \"z\" or \"s\")");
    }

    if missing.is_empty() {
        None
    } else {
        Some(format!(
            "Cargo.toml [profile.{profile}] does not enable {} — binaries may be much larger than necessary",
            missing.join(", ")
        ))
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
        let err = compile(
            &config,
            Platform::host(),
            Path::new("."),
            None,
            &None,
            Some(&token),
        )
        .unwrap_err();
        assert!(matches!(err, ShipError::Cancelled));
    }

    #[test]
    fn release_profile_warning_detects_missing_lto_strip_and_opt_level() {
        let bare = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";
        let msg = profile_warning(bare, "release").unwrap();
        assert!(msg.contains("LTO") && msg.contains("strip") && msg.contains("opt-level"));

        let only_panic = "[package]\nname = \"demo\"\n[profile.release]\npanic = \"abort\"\n";
        let msg = profile_warning(only_panic, "release").unwrap();
        assert!(msg.contains("LTO") && msg.contains("strip") && msg.contains("opt-level"));

        let only_lto_and_opt =
            "[package]\nname = \"demo\"\n[profile.release]\nlto = \"thin\"\nopt-level = \"z\"\n";
        let msg = profile_warning(only_lto_and_opt, "release").unwrap();
        assert!(msg.contains("strip") && !msg.contains("LTO") && !msg.contains("opt-level"));

        let only_strip_and_opt =
            "[package]\nname = \"demo\"\n[profile.release]\nstrip = true\nopt-level = \"s\"\n";
        let msg = profile_warning(only_strip_and_opt, "release").unwrap();
        assert!(msg.contains("LTO") && !msg.contains("strip") && !msg.contains("opt-level"));

        let only_lto_and_strip =
            "[package]\nname = \"demo\"\n[profile.release]\nlto = \"fat\"\nstrip = \"symbols\"\n";
        let msg = profile_warning(only_lto_and_strip, "release").unwrap();
        assert!(msg.contains("opt-level") && !msg.contains("LTO") && !msg.contains("strip"));

        let lto_off = "[package]\nname = \"demo\"\n[profile.release]\nlto = \"off\"\nstrip = \"none\"\nopt-level = 3\n";
        assert!(profile_warning(lto_off, "release").is_some());

        let complete_strings = "[package]\nname = \"demo\"\n[profile.release]\nlto = \"fat\"\nstrip = \"symbols\"\nopt-level = \"z\"\n";
        assert!(profile_warning(complete_strings, "release").is_none());

        let complete_bools = "[package]\nname = \"demo\"\n[profile.release]\nlto = true\nstrip = true\nopt-level = \"s\"\n";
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
            "[workspace]\nmembers = [\"app\"]\n[profile.release]\nlto = \"fat\"\nstrip = \"symbols\"\nopt-level = \"z\"\n",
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

    #[test]
    fn compile_workspace_member_with_custom_profile_and_features() {
        let dir = tempfile::tempdir().expect("create workspace temp dir");
        let root = dir.path();

        std::fs::create_dir_all(root.join("crates/app/src")).expect("create app src");
        std::fs::create_dir_all(root.join("crates/broken/src")).expect("create broken src");

        std::fs::write(
            root.join("Cargo.toml"),
            r#"[workspace]
members = ["crates/app", "crates/broken"]
resolver = "3"

[profile.release]
lto = "thin"
strip = "symbols"

[profile.dist]
inherits = "release"
opt-level = "s"
"#,
        )
        .expect("write workspace Cargo.toml");

        std::fs::write(
            root.join("crates/broken/Cargo.toml"),
            "[package]\nname = \"broken\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .expect("write broken Cargo.toml");
        std::fs::write(
            root.join("crates/broken/src/main.rs"),
            "compile_error!(\"sibling workspace crate must not be compiled\");\n",
        )
        .expect("write broken main.rs");

        std::fs::write(
            root.join("crates/app/Cargo.toml"),
            r#"[package]
name = "app"
version = "0.1.0"
edition = "2024"

[[bin]]
name = "app-bin"
path = "src/main.rs"

[[bin]]
name = "unused-helper"
path = "src/helper.rs"

[features]
default = []
shipped = []
"#,
        )
        .expect("write app Cargo.toml");
        std::fs::write(
            root.join("crates/app/src/main.rs"),
            r#"#[cfg(not(feature = "shipped"))]
compile_error!("shipped feature must be enabled");

fn main() {}
"#,
        )
        .expect("write app main.rs");
        std::fs::write(
            root.join("crates/app/src/helper.rs"),
            "compile_error!(\"unselected bin target must not be compiled\");\n",
        )
        .expect("write helper.rs");

        let cfg: ShipConfig = toml::from_str(
            r#"
[package]
name = "Workspace App"
binary-name = "app-bin"
version = "0.1.0"

[build]
package = "app"
profile = "dist"
features = ["shipped"]
"#,
        )
        .expect("parse Ship.toml");

        let out = compile(&cfg, Platform::host(), root, None, &None, None)
            .expect("workspace compile with custom profile and features should succeed");
        assert!(
            out.binary_path.is_file(),
            "expected compiled binary at {}",
            out.binary_path.display()
        );
        assert!(
            out.binary_path
                .components()
                .any(|c| c.as_os_str() == "dist"),
            "binary should live under the custom `dist` profile directory: {}",
            out.binary_path.display()
        );
    }

    #[test]
    fn compile_example_target_with_no_default_features() {
        let dir = tempfile::tempdir().expect("create example temp dir");
        let root = dir.path();

        std::fs::create_dir_all(root.join("src")).expect("create src");
        std::fs::create_dir_all(root.join("examples")).expect("create examples");

        std::fs::write(
            root.join("Cargo.toml"),
            r#"[package]
name = "demo-lib"
version = "0.1.0"
edition = "2024"

[workspace]

[features]
default = ["bloat"]
bloat = []

[profile.release]
lto = "thin"
strip = "symbols"
"#,
        )
        .expect("write Cargo.toml");
        std::fs::write(root.join("src/lib.rs"), "pub fn answer() -> u32 { 42 }\n")
            .expect("write lib.rs");
        std::fs::write(
            root.join("examples/showcase.rs"),
            r#"#[cfg(feature = "bloat")]
compile_error!("no-default-features must disable default feature");

fn main() {
    let _ = demo_lib::answer();
}
"#,
        )
        .expect("write showcase.rs");

        let cfg: ShipConfig = toml::from_str(
            r#"
[package]
name = "Showcase Demo"
version = "0.1.0"
identifier = "com.example.showcase"

[build]
example = "showcase"
no-default-features = true
"#,
        )
        .expect("parse Ship.toml");

        let out = compile(&cfg, Platform::host(), root, None, &None, None)
            .expect("example compile with no-default-features should succeed");
        assert!(out.binary_path.is_file());
        assert_eq!(
            out.binary_path.parent().and_then(|p| p.file_name()),
            Some(std::ffi::OsStr::new("examples"))
        );

        let packager_cfg = crate::bundler::build_packager_config(
            &cfg,
            Platform::host(),
            &out.binary_path,
            &[],
            &out.target_triple,
            root,
        )
        .expect("bundler config for example should build");
        assert_eq!(
            packager_cfg.binaries_dir,
            out.binary_path.parent().map(std::path::Path::to_path_buf)
        );
        assert_eq!(packager_cfg.product_name, "Showcase Demo");
    }

    #[test]
    fn target_dir_honors_cargo_config_toml_build_target_dir() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        std::fs::create_dir_all(root.join(".cargo")).expect("mkdir .cargo");
        std::fs::create_dir_all(root.join("src")).expect("mkdir src");
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"custom-target-demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n",
        )
        .expect("write Cargo.toml");
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");
        std::fs::write(
            root.join(".cargo/config.toml"),
            "[build]\ntarget-dir = \"custom-target\"\n",
        )
        .expect("write .cargo/config.toml");

        let resolved = target_dir(root);
        let expected = std::fs::canonicalize(root)
            .unwrap_or_else(|_| root.to_path_buf())
            .join("custom-target");
        let resolved_canon = resolved
            .parent()
            .and_then(|p| std::fs::canonicalize(p).ok())
            .map(|p| p.join("custom-target"))
            .unwrap_or(resolved);
        assert_eq!(resolved_canon, expected);
    }

    #[test]
    fn windows_target_triple_matches_host_arch_and_validates_target_overrides() {
        let win = target_triple(Platform::Windows);
        if cfg!(target_arch = "aarch64") {
            assert_eq!(win, "aarch64-pc-windows-msvc");
        } else {
            assert_eq!(win, "x86_64-pc-windows-msvc");
        }

        assert_eq!(
            validate_target_triple("aarch64-pc-windows-msvc").unwrap(),
            "aarch64-pc-windows-msvc"
        );
        assert!(validate_target_triple("").is_err());
        assert!(validate_target_triple("   ").is_err());
        assert!(validate_target_triple("--release").is_err());
        assert!(validate_target_triple("x86_64/evil").is_err());
    }
}

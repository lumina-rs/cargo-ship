//! Web/WASM compilation and PWA bundle assembly.
//!
//! Supports two build modes for [`Platform::Web`](crate::config::Platform::Web):
//! - [`WebBuildMode::Trunk`]: delegates compilation and asset bundling to
//!   `trunk build --release --dist <out_dir>`.
//! - [`WebBuildMode::Manual`]: runs `cargo build --release --target wasm32-unknown-unknown`,
//!   generates JS glue via `wasm-bindgen --target web`, optionally runs `wasm-opt -Oz`,
//!   and ensures an `index.html` entrypoint exists.
//!
//! After compilation, [`assemble_pwa`] copies generated web icons, writes a
//! `manifest.json`, optionally generates a cache-first service worker (`sw.js`),
//! and returns the recursive bundle size in bytes.

mod pwa;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

pub(crate) use pwa::assemble_pwa;

use crate::compile;
use crate::config::{ShipConfig, WebConfig};
use crate::error::ShipError;
use crate::process::{CancelToken, ProgressCallback, emit_output, emit_warning, run_checked};
use crate::tool_env::{tool_command, which_tool};
use std::fs;
use std::path::{Path, PathBuf};

/// Target triple used for WebAssembly builds.
pub(crate) const WASM_TARGET_TRIPLE: &str = "wasm32-unknown-unknown";

/// Strategy used to compile a Rust crate to WebAssembly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WebBuildMode {
    /// Delegate compilation and HTML/asset processing to `trunk`.
    Trunk,
    /// Run `cargo build`, `wasm-bindgen`, and optional `wasm-opt` directly.
    Manual,
}

/// Output of the Web/WASM compilation stage.
#[derive(Debug, Clone)]
pub(crate) struct WebCompileOutput {
    /// Directory containing the compiled web assets (`.wasm`, `.js`, `index.html`).
    pub dist_dir: PathBuf,
    /// Build mode that produced this bundle.
    #[allow(dead_code)]
    pub mode: WebBuildMode,
}

/// Detect whether the project should be built with Trunk or the manual
/// `cargo` + `wasm-bindgen` pipeline.
///
/// Explicit `[web].use-trunk` settings take precedence. When unset, returns
/// [`WebBuildMode::Trunk`] if `project_dir/index.html` exists and contains a
/// `data-trunk` directive (case-insensitive), otherwise [`WebBuildMode::Manual`].
pub(crate) fn detect_mode(project_dir: &Path, web: Option<&WebConfig>) -> WebBuildMode {
    if let Some(use_trunk) = web.and_then(|w| w.use_trunk) {
        return if use_trunk {
            WebBuildMode::Trunk
        } else {
            WebBuildMode::Manual
        };
    }

    let index_html = project_dir.join("index.html");
    if let Ok(contents) = fs::read_to_string(&index_html)
        && is_trunk_html(&contents)
    {
        return WebBuildMode::Trunk;
    }

    WebBuildMode::Manual
}

/// Output directory where the Web/WASM distribution bundle is written:
/// `<out_dir>/web` when `out_dir_override` is set, otherwise `<target-dir>/ship/web`.
pub(crate) fn output_dir(project_dir: &Path, out_dir_override: Option<&Path>) -> PathBuf {
    out_dir_override
        .map(|d| d.join("web"))
        .unwrap_or_else(|| compile::target_dir(project_dir).join("ship").join("web"))
}

/// Compile the project for WebAssembly into `<out_dir>/web` (or `<target-dir>/ship/web`).
///
/// Honors cooperative cancellation via `cancel`, streams subprocess stdout/stderr
/// through `progress`, and emits non-fatal warnings when `Cargo.toml` lacks a
/// size-oriented release profile or when `wasm-opt` is unavailable.
pub(crate) fn compile_web(
    config: &ShipConfig,
    project_dir: &Path,
    out_dir_override: Option<&Path>,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<WebCompileOutput, ShipError> {
    if let Some(tok) = cancel {
        tok.check()?;
    }

    config.validate_build()?;

    if !config.build.is_dev_profile() {
        let profile = config.build.profile_name();
        if let Some(contents) = compile::read_effective_profile_manifest(project_dir, profile)
            && !has_wasm_size_profile(&contents, profile)
        {
            emit_warning(
                progress,
                format!(
                    "Cargo.toml does not set [profile.{profile}] opt-level = \"z\" or \"s\" — \
                     WASM bundles may be larger than necessary"
                ),
            );
        }
    }

    let mode = detect_mode(project_dir, config.web.as_ref());
    let out_dir = output_dir(project_dir, out_dir_override);

    match mode {
        WebBuildMode::Trunk => compile_with_trunk(config, project_dir, &out_dir, progress, cancel)?,
        WebBuildMode::Manual => compile_manual(config, project_dir, &out_dir, progress, cancel)?,
    }

    Ok(WebCompileOutput {
        dist_dir: out_dir,
        mode,
    })
}

fn trunk_build_args(config: &ShipConfig, dist_arg: &Path) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec!["build".into()];

    let profile = config.build.profile_name();
    if profile == "release" {
        args.push("--release".into());
    } else if profile != "dev" {
        args.push("--cargo-profile".into());
        args.push(profile.into());
    }

    args.push("--dist".into());
    args.push(dist_arg.as_os_str().to_os_string());

    if let Some(example) = config.build.example() {
        args.push("--example".into());
        args.push(example.into());
    }
    if config.build.no_default_features {
        args.push("--no-default-features".into());
    }
    if config.build.all_features {
        args.push("--all-features".into());
    }
    if !config.build.features.is_empty() {
        let joined: Vec<&str> = config.build.features.iter().map(|s| s.trim()).collect();
        args.push("--features".into());
        args.push(joined.join(",").into());
    }

    args
}

fn compile_with_trunk(
    config: &ShipConfig,
    project_dir: &Path,
    out_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<(), ShipError> {
    let trunk_path = which_tool("trunk").ok_or_else(|| ShipError::ToolNotFound {
        tool: "trunk".into(),
        hint: "Install Trunk: cargo install trunk".into(),
    })?;

    if config.build.package().is_some() {
        emit_warning(
            progress,
            "[build].package is ignored when building with Trunk — \
             point Trunk at a workspace member via <link data-trunk rel=\"rust\" href=\"...\"> in index.html",
        );
    }

    prepare_clean_dir(out_dir)?;
    let dist_arg = absolutize(out_dir);

    emit_output(progress, "Building WASM bundle with trunk");

    let args = trunk_build_args(config, &dist_arg);
    let mut cmd = tool_command(trunk_path);
    cmd.args(&args).current_dir(project_dir);

    run_checked(
        &mut cmd,
        "trunk build",
        progress,
        cancel,
        Some(project_dir.to_path_buf()),
        |message, _| ShipError::Web { message },
    )
}

fn compile_manual(
    config: &ShipConfig,
    project_dir: &Path,
    out_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<(), ShipError> {
    emit_output(progress, format!("Compiling for {WASM_TARGET_TRIPLE}"));

    let cargo_args = compile::cargo_build_args(config, WASM_TARGET_TRIPLE, false);
    let mut cargo_cmd = tool_command("cargo");
    cargo_cmd.args(&cargo_args).current_dir(project_dir);

    run_checked(
        &mut cargo_cmd,
        &format!("cargo build for target {WASM_TARGET_TRIPLE}"),
        progress,
        cancel,
        Some(project_dir.to_path_buf()),
        |message, exit_code| ShipError::Compile { message, exit_code },
    )?;

    if let Some(tok) = cancel {
        tok.check()?;
    }

    let stem = wasm_stem(config.effective_binary_name());
    let mut wasm_dir = compile::target_dir(project_dir)
        .join(WASM_TARGET_TRIPLE)
        .join(config.build.target_profile_dir());
    if config.build.example().is_some() {
        wasm_dir = wasm_dir.join("examples");
    }
    let wasm_path = wasm_dir.join(format!("{stem}.wasm"));

    if !wasm_path.is_file() {
        return Err(ShipError::Compile {
            message: format!("expected WASM binary not found at {}", wasm_path.display()),
            exit_code: None,
        });
    }

    let bindgen_path = which_tool("wasm-bindgen").ok_or_else(|| ShipError::ToolNotFound {
        tool: "wasm-bindgen".into(),
        hint: "Install wasm-bindgen-cli: cargo install wasm-bindgen-cli".into(),
    })?;

    prepare_clean_dir(out_dir)?;

    emit_output(progress, "Generating JS bindings with wasm-bindgen");

    let mut bindgen_cmd = tool_command(bindgen_path);
    bindgen_cmd
        .args(["--target", "web", "--out-dir"])
        .arg(out_dir)
        .arg(&wasm_path);

    run_checked(
        &mut bindgen_cmd,
        "wasm-bindgen",
        progress,
        cancel,
        Some(out_dir.to_path_buf()),
        |message, _| ShipError::Web { message },
    )?;

    if let Some(tok) = cancel {
        tok.check()?;
    }

    let optimize = config.web.as_ref().is_none_or(|w| w.optimize);
    if optimize {
        run_wasm_opt(out_dir, &stem, progress, cancel)?;
    }

    if let Some(tok) = cancel {
        tok.check()?;
    }

    write_or_copy_index_html(config, project_dir, out_dir, &stem, progress)
}

fn run_wasm_opt(
    out_dir: &Path,
    stem: &str,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<(), ShipError> {
    let bg_wasm = out_dir.join(format!("{stem}_bg.wasm"));
    if let Some(wasm_opt_path) = which_tool("wasm-opt") {
        if bg_wasm.is_file() {
            emit_output(progress, "Optimizing WASM binary with wasm-opt -Oz");
            let mut opt_cmd = tool_command(wasm_opt_path);
            // Stripped Rust WASM binaries (strip = "symbols") drop the
            // `target_features` custom section; pass Rust's default wasm32
            // features explicitly so wasm-opt validates them.
            opt_cmd
                .args([
                    "-Oz",
                    "--enable-bulk-memory",
                    "--enable-nontrapping-float-to-int",
                    "--enable-sign-ext",
                    "--enable-mutable-globals",
                    "-o",
                ])
                .arg(&bg_wasm)
                .arg(&bg_wasm);

            run_checked(
                &mut opt_cmd,
                "wasm-opt",
                progress,
                cancel,
                Some(bg_wasm.clone()),
                |message, _| ShipError::Web { message },
            )?;
        }
    } else {
        emit_warning(
            progress,
            "wasm-opt not found — skipping WASM size optimization \
             (install binaryen for smaller bundles)",
        );
    }
    Ok(())
}

fn write_or_copy_index_html(
    config: &ShipConfig,
    project_dir: &Path,
    out_dir: &Path,
    stem: &str,
    progress: &Option<ProgressCallback>,
) -> Result<(), ShipError> {
    let src_index = project_dir.join("index.html");
    let dst_index = out_dir.join("index.html");
    let copy_existing = src_index.is_file()
        && fs::read_to_string(&src_index)
            .map(|c| !is_trunk_html(&c))
            .unwrap_or(false);

    if copy_existing {
        fs::copy(&src_index, &dst_index).map_err(|e| ShipError::Io {
            path: Some(dst_index),
            source: e,
        })?;
        emit_output(progress, "Copied project index.html");
    } else {
        let html = pwa::render_minimal_index_html(config, stem);
        fs::write(&dst_index, html).map_err(|e| ShipError::Io {
            path: Some(dst_index),
            source: e,
        })?;
        emit_output(progress, "Generated minimal index.html");
    }

    Ok(())
}

fn prepare_clean_dir(dir: &Path) -> Result<(), ShipError> {
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|e| ShipError::Io {
            path: Some(dir.to_path_buf()),
            source: e,
        })?;
    }
    fs::create_dir_all(dir).map_err(|e| ShipError::Io {
        path: Some(dir.to_path_buf()),
        source: e,
    })
}

fn absolutize(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

/// Convert a Cargo binary name to its compiled `.wasm` filename stem.
pub(crate) fn wasm_stem(binary_name: &str) -> String {
    binary_name.replace('-', "_")
}

/// Returns `true` if `html` contains a Trunk directive (`data-trunk`, case-insensitive).
fn is_trunk_html(html: &str) -> bool {
    html.to_ascii_lowercase().contains("data-trunk")
}

/// Returns `true` if `cargo_toml` configures `[profile.<profile>]` (following
/// `inherits`) with `opt-level = "z"` or `opt-level = "s"`.
fn has_wasm_size_profile(cargo_toml: &str, profile: &str) -> bool {
    cargo_toml
        .parse::<toml::Table>()
        .is_ok_and(|doc| compile::has_size_opt_level(&doc, profile))
}

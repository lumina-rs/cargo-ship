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

/// Where cargo writes build artifacts for `project_dir`.
///
/// `CARGO_TARGET_DIR` relocates cargo's output, so looking only in
/// `<project>/target` would miss the binary entirely for anyone who sets it.
/// Note cargo also honours `build.target-dir` in `.cargo/config.toml`, which
/// is not read here.
pub(crate) fn target_dir(project_dir: &Path) -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => project_dir.join("target"),
    }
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

    let binary_name = config.package.binary_name();

    if platform == Platform::Macos && config.package.universal_binary {
        compile_universal(binary_name, project_dir, progress, cancel)
    } else {
        let triple = target_triple(platform);
        let binary_path = compile_single(binary_name, triple, project_dir, progress, cancel)?;
        Ok(CompileOutput {
            binary_path,
            target_triple: triple.to_string(),
        })
    }
}

/// Compile for a single target triple. Returns path to the binary.
fn compile_single(
    binary_name: &str,
    triple: &str,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<PathBuf, ShipError> {
    emit(progress, &format!("Compiling for {triple}"));

    let mut cmd = Command::new("cargo");
    cmd.args(["build", "--release", "--target", triple])
        .current_dir(project_dir);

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

    let binary_path = target_dir(project_dir)
        .join(triple)
        .join("release")
        .join(binary_filename(binary_name, triple));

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
    binary_name: &str,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<CompileOutput, ShipError> {
    let arm64 = compile_single(
        binary_name,
        "aarch64-apple-darwin",
        project_dir,
        progress,
        cancel,
    )?;
    if let Some(tok) = cancel {
        tok.check()?;
    }
    let x86 = compile_single(
        binary_name,
        "x86_64-apple-darwin",
        project_dir,
        progress,
        cancel,
    )?;
    if let Some(tok) = cancel {
        tok.check()?;
    }

    let universal_dir = target_dir(project_dir)
        .join("universal-apple-darwin")
        .join("release");
    std::fs::create_dir_all(&universal_dir).map_err(|e| ShipError::Io {
        path: Some(universal_dir.clone()),
        source: e,
    })?;
    let universal_path = universal_dir.join(binary_name);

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
}

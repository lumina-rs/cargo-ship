//! Compilation stage — invokes `cargo build` and handles universal binaries.

use crate::config::{Platform, ShipConfig};
use crate::error::ShipError;
use crate::pipeline::PipelineEvent;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

/// Result of the compilation stage.
#[derive(Debug, Clone)]
pub struct CompileOutput {
    /// Path to the final binary (after lipo if universal).
    pub binary_path: PathBuf,
    /// Target triple used (or "universal" for lipo'd binaries).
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

/// Get the target triple for a platform (single-arch).
fn target_triple(platform: Platform) -> &'static str {
    match platform {
        Platform::Macos => host_macos_triple(),
        Platform::Windows => "x86_64-pc-windows-msvc",
        Platform::Linux => "x86_64-unknown-linux-gnu",
        Platform::Web => "wasm32-unknown-unknown",
    }
}

/// Where cargo writes build artifacts for `project_dir`.
///
/// `CARGO_TARGET_DIR` relocates cargo's output, so looking only in
/// `<project>/target` would miss the binary entirely for anyone who sets it.
/// Note cargo also honours `build.target-dir` in `.cargo/config.toml`, which
/// is not read here.
fn target_dir(project_dir: &Path) -> PathBuf {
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
    progress: &Option<Arc<dyn Fn(PipelineEvent) + Send + Sync>>,
) -> Result<CompileOutput, ShipError> {
    let binary_name = &config.package.name;

    if platform == Platform::Macos && config.package.universal_binary {
        compile_universal(binary_name, project_dir, progress)
    } else {
        let triple = target_triple(platform);
        let binary_path = compile_single(binary_name, triple, project_dir, progress)?;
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
    progress: &Option<Arc<dyn Fn(PipelineEvent) + Send + Sync>>,
) -> Result<PathBuf, ShipError> {
    emit(progress, &format!("Compiling for {triple}"));

    let status = Command::new("cargo")
        .args(["build", "--release", "--target", triple])
        .current_dir(project_dir)
        .status()
        .map_err(|e| ShipError::Io {
            path: Some(project_dir.to_path_buf()),
            source: e,
        })?;

    if !status.success() {
        return Err(ShipError::Compile {
            message: format!("cargo build failed for target {triple}"),
            exit_code: status.code(),
        });
    }

    let binary_path = target_dir(project_dir)
        .join(triple)
        .join("release")
        .join(binary_name);

    if !binary_path.exists() {
        return Err(ShipError::Compile {
            message: format!(
                "expected binary not found at {}",
                binary_path.display()
            ),
            exit_code: None,
        });
    }

    Ok(binary_path)
}

/// Compile for both macOS architectures and merge with `lipo`.
fn compile_universal(
    binary_name: &str,
    project_dir: &Path,
    progress: &Option<Arc<dyn Fn(PipelineEvent) + Send + Sync>>,
) -> Result<CompileOutput, ShipError> {
    let arm64 = compile_single(binary_name, "aarch64-apple-darwin", project_dir, progress)?;
    let x86 = compile_single(binary_name, "x86_64-apple-darwin", project_dir, progress)?;

    // Create output path for the universal binary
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

    let status = Command::new(lipo_path)
        .args([
            "-create",
            "-output",
        ])
        .arg(&universal_path)
        .arg(&arm64)
        .arg(&x86)
        .status()
        .map_err(|e| ShipError::Io {
            path: None,
            source: e,
        })?;

    if !status.success() {
        return Err(ShipError::Compile {
            message: "lipo -create failed".into(),
            exit_code: status.code(),
        });
    }

    Ok(CompileOutput {
        binary_path: universal_path,
        target_triple: "universal-apple-darwin".to_string(),
    })
}

fn emit(progress: &Option<Arc<dyn Fn(PipelineEvent) + Send + Sync>>, msg: &str) {
    if let Some(cb) = progress {
        cb(PipelineEvent::Output {
            line: msg.to_string(),
            is_stderr: false,
        });
    }
}

//! macOS `.dmg` disk image creation from an existing (signed) `.app` bundle.
//!
//! Runs in `Stage::Package` after `post-bundle` hooks, `Stage::Sign`, and
//! `post-sign` hooks have completed on the `.app` bundle. Uses `create-dmg`
//! when installed on `PATH` (for custom `[macos.dmg]` Finder window layouts)
//! and macOS's built-in `hdiutil` otherwise.

use crate::config::{DmgConfig, ShipConfig, resolve_project_path};
use crate::error::ShipError;
use crate::process::{CancelToken, ProgressCallback, emit_output, emit_warning, run_checked};
use crate::tool_env::{tool_command, which_tool};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Returns `true` when `[macos.dmg]` specifies any custom Finder window layout
/// options (`background`, `window-position`, `window-size`, `app-position`,
/// `application-folder-position`).
pub(crate) fn has_custom_dmg_layout(config: &ShipConfig) -> bool {
    config
        .macos
        .as_ref()
        .and_then(|m| m.dmg.as_ref())
        .is_some_and(|dmg| {
            dmg.background.is_some()
                || dmg.window_position.is_some()
                || dmg.window_size.is_some()
                || dmg.app_position.is_some()
                || dmg.application_folder_position.is_some()
        })
}

/// Compute the `.dmg` output filename matching `cargo-packager`'s convention:
/// `<product_name>_<version>_<arch>.dmg` (mapping `x86_64` → `x64`).
pub(crate) fn dmg_filename(product_name: &str, version: &str, target_triple: &str) -> String {
    let arch = if target_triple.starts_with("x86_64") {
        "x64"
    } else if target_triple.starts_with("aarch64") {
        "aarch64"
    } else if target_triple.starts_with("universal") {
        "universal"
    } else if target_triple.starts_with("arm") {
        "arm"
    } else if target_triple.starts_with('i') {
        "x86"
    } else {
        target_triple.split('-').next().unwrap_or(target_triple)
    };
    format!("{product_name}_{version}_{arch}.dmg")
}

/// Build the argument vector for `hdiutil create` producing a compressed UDZO
/// disk image from `staging_dir`.
pub(super) fn build_hdiutil_args(
    volname: &str,
    staging_dir: &Path,
    dmg_path: &Path,
) -> Vec<OsString> {
    vec![
        OsString::from("create"),
        OsString::from("-volname"),
        OsString::from(volname),
        OsString::from("-srcfolder"),
        staging_dir.as_os_str().to_os_string(),
        OsString::from("-ov"),
        OsString::from("-format"),
        OsString::from("UDZO"),
        OsString::from("-imagekey"),
        OsString::from("zlib-level=9"),
        dmg_path.as_os_str().to_os_string(),
    ]
}

/// Build the argument vector for `create-dmg` wrapping `staging_dir` (which
/// contains `<app_bundle_name>`) into `dmg_path`.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_create_dmg_args(
    volname: &str,
    app_bundle_name: &str,
    dmg_cfg: Option<&DmgConfig>,
    project_dir: &Path,
    volicon: Option<&Path>,
    ci_mode: bool,
    dmg_path: &Path,
    staging_dir: &Path,
) -> Vec<OsString> {
    let app_x = dmg_cfg
        .and_then(|d| d.app_position)
        .map(|p| p.x)
        .unwrap_or(180)
        .to_string();
    let app_y = dmg_cfg
        .and_then(|d| d.app_position)
        .map(|p| p.y)
        .unwrap_or(170)
        .to_string();
    let folder_x = dmg_cfg
        .and_then(|d| d.application_folder_position)
        .map(|p| p.x)
        .unwrap_or(480)
        .to_string();
    let folder_y = dmg_cfg
        .and_then(|d| d.application_folder_position)
        .map(|p| p.y)
        .unwrap_or(170)
        .to_string();
    let win_w = dmg_cfg
        .and_then(|d| d.window_size)
        .map(|s| s.width)
        .unwrap_or(600)
        .to_string();
    let win_h = dmg_cfg
        .and_then(|d| d.window_size)
        .map(|s| s.height)
        .unwrap_or(400)
        .to_string();

    let mut args = vec![
        OsString::from("--volname"),
        OsString::from(volname),
        OsString::from("--icon"),
        OsString::from(app_bundle_name),
        OsString::from(app_x),
        OsString::from(app_y),
        OsString::from("--app-drop-link"),
        OsString::from(folder_x),
        OsString::from(folder_y),
        OsString::from("--window-size"),
        OsString::from(win_w),
        OsString::from(win_h),
        OsString::from("--hide-extension"),
        OsString::from(app_bundle_name),
    ];

    if let Some(pos) = dmg_cfg.and_then(|d| d.window_position) {
        args.push(OsString::from("--window-pos"));
        args.push(OsString::from(pos.x.to_string()));
        args.push(OsString::from(pos.y.to_string()));
    }

    if let Some(bg) = dmg_cfg.and_then(|d| d.background.as_ref()) {
        args.push(OsString::from("--background"));
        args.push(resolve_project_path(project_dir, bg).into_os_string());
    }

    if let Some(icon) = volicon {
        args.push(OsString::from("--volicon"));
        args.push(icon.as_os_str().to_os_string());
    }

    if ci_mode {
        args.push(OsString::from("--skip-jenkins"));
    }

    args.push(dmg_path.as_os_str().to_os_string());
    args.push(staging_dir.as_os_str().to_os_string());
    args
}

/// Package an existing (signed) macOS `.app` bundle into a `.dmg` disk image
/// under `out_dir`.
///
/// Uses `create-dmg` when installed on `PATH` (honoring `[macos.dmg]` layout
/// settings), otherwise creates a compressed drag-to-Applications UDZO `.dmg`
/// directly with `hdiutil`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_dmg(
    config: &ShipConfig,
    app_bundle_path: &Path,
    target_triple: &str,
    icon_paths: &[PathBuf],
    project_dir: &Path,
    out_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<PathBuf, ShipError> {
    if let Some(tok) = cancel {
        tok.check()?;
    }

    if !app_bundle_path.is_dir() {
        return Err(ShipError::Bundle {
            message: format!(
                "cannot create .dmg: expected .app bundle directory at {}",
                app_bundle_path.display()
            ),
        });
    }

    fs::create_dir_all(out_dir).map_err(|source| ShipError::Io {
        path: Some(out_dir.to_path_buf()),
        source,
    })?;

    let dmg_name = dmg_filename(&config.package.name, &config.package.version, target_triple);
    let dmg_path = out_dir.join(&dmg_name);
    if dmg_path.exists() {
        fs::remove_file(&dmg_path).map_err(|source| ShipError::Io {
            path: Some(dmg_path.clone()),
            source,
        })?;
    }

    let app_bundle_name = app_bundle_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(String::from)
        .unwrap_or_else(|| format!("{}.app", config.package.name));

    let staging = StagingDir::create()?;
    let staged_app = staging.path.join(&app_bundle_name);

    // Use `ditto` so symlinks inside `.framework`s, executable permissions,
    // extended attributes, and stapled notarization tickets survive verbatim.
    emit_output(
        progress,
        format!("Staging {} for DMG creation", app_bundle_path.display()),
    );
    let mut ditto = tool_command("ditto");
    ditto.arg(app_bundle_path).arg(&staged_app);
    run_checked(
        &mut ditto,
        "ditto",
        progress,
        cancel,
        Some(app_bundle_path.to_path_buf()),
        |message, _| ShipError::Bundle { message },
    )?;

    let dmg_cfg = config.macos.as_ref().and_then(|m| m.dmg.as_ref());
    let volicon = icon_paths.iter().find(|p| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("icns"))
    });

    if let Some(create_dmg_bin) = which_tool("create-dmg") {
        let ci_mode = std::env::var_os("CI").is_some_and(|v| v == "true");
        let args = build_create_dmg_args(
            &config.package.name,
            &app_bundle_name,
            dmg_cfg,
            project_dir,
            volicon.map(PathBuf::as_path),
            ci_mode,
            &dmg_path,
            &staging.path,
        );
        emit_output(
            progress,
            format!("Creating {} with create-dmg", dmg_path.display()),
        );
        let mut cmd = tool_command(create_dmg_bin);
        cmd.args(&args);
        run_checked(
            &mut cmd,
            "create-dmg",
            progress,
            cancel,
            Some(dmg_path.clone()),
            |message, _| ShipError::Bundle { message },
        )?;
        return Ok(dmg_path);
    }

    if has_custom_dmg_layout(config) {
        emit_warning(
            progress,
            "`create-dmg` not found on PATH — creating a standard drag-to-Applications .dmg with `hdiutil` (install `create-dmg` via `brew install create-dmg` to apply [macos.dmg] Finder window layout options)",
        );
    }

    create_applications_symlink(&staging.path)?;

    let args = build_hdiutil_args(&config.package.name, &staging.path, &dmg_path);
    emit_output(
        progress,
        format!("Creating {} with hdiutil", dmg_path.display()),
    );
    let mut cmd = tool_command("hdiutil");
    cmd.args(&args);
    run_checked(
        &mut cmd,
        "hdiutil create",
        progress,
        cancel,
        Some(dmg_path.clone()),
        |message, _| ShipError::Bundle { message },
    )?;

    Ok(dmg_path)
}

fn create_applications_symlink(staging_dir: &Path) -> Result<(), ShipError> {
    let link_path = staging_dir.join("Applications");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/Applications", &link_path).map_err(|source| {
            ShipError::Io {
                path: Some(link_path),
                source,
            }
        })?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = link_path;
        Err(ShipError::Bundle {
            message: "macOS .dmg creation is only supported on macOS".into(),
        })
    }
}

/// RAII temporary staging directory cleaned up automatically on drop.
struct StagingDir {
    path: PathBuf,
}

impl StagingDir {
    fn create() -> Result<Self, ShipError> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "cargo-ship-dmg-staging-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).map_err(|source| ShipError::Io {
            path: Some(path.clone()),
            source,
        })?;
        Ok(Self { path })
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

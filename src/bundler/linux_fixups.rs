//! Linux packaging workarounds applied before invoking `cargo-packager`.
//!
//! Covers two upstream `cargo-packager` gaps:
//! - Default `.desktop` template adding `StartupNotify=true`.
//! - `linuxdeploy` input plugin fixing `AppDir/AppRun` permissions to `0755`.

use crate::config::Platform;
use crate::error::ShipError;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// `cargo-ship`'s default `.desktop` entry template.
///
/// cargo-packager's own default omits `StartupNotify`, and without that key a
/// launcher does not hand the application a startup token — winit's
/// `startup_notify` documentation names the key as the precondition for
/// delivery. An application that reads the token still opens unfocused or
/// behind the active window, because the desktop has nothing to distinguish it
/// from a window that raised itself and falls back to a timing heuristic.
///
/// Everything else matches cargo-packager's template, so overriding it changes
/// only this one key. The variables are the ones cargo-packager binds:
/// `categories`, `comment`, `exec`, `exec_arg`, `icon`, `name`, `mime_type`.
///
/// There is deliberately no `StartupWMClass`. The entry is written as
/// `{binary}.desktop`, and a toolkit's default application id is normally the
/// binary name too, so the two already agree; a hardcoded value would only
/// help an application that overrides its id, and would then be wrong for
/// every application that does not.
pub(super) const DESKTOP_ENTRY_TEMPLATE: &str = r#"[Desktop Entry]
Categories={{categories}}
{{#if comment}}
Comment={{comment}}
{{/if}}
Exec={{exec}} {{exec_arg}}
{{#if icon}}
Icon={{icon}}
{{/if}}
Name={{name}}
StartupNotify=true
Terminal=false
Type=Application
{{#if mime_type}}
MimeType={{mime_type}};
{{/if}}
"#;

/// Whether `cargo-ship` should supply [`DESKTOP_ENTRY_TEMPLATE`] for this build.
///
/// Only when a desktop entry is actually being generated and the project has
/// not supplied a template of its own — a custom template is the author's
/// business, including whatever it says about `StartupNotify`.
pub(super) fn needs_default_desktop_template(config: &cargo_packager::Config) -> bool {
    let generating = config
        .linux
        .as_ref()
        .is_some_and(|linux| linux.generate_desktop_entry);
    let has_custom = config
        .deb
        .as_ref()
        .is_some_and(|deb| deb.desktop_template.is_some());
    generating && !has_custom
}

/// Write [`DESKTOP_ENTRY_TEMPLATE`] beside the build output and point the
/// Debian config at it. AppImage and pacman read the same field, so one write
/// covers every Linux format.
pub(super) fn apply_default_desktop_template(
    config: &mut cargo_packager::Config,
    out_dir: &Path,
) -> Result<(), ShipError> {
    let path = out_dir.join("desktop-entry.hbs");
    std::fs::write(&path, DESKTOP_ENTRY_TEMPLATE).map_err(|e| ShipError::Io {
        path: Some(path.clone()),
        source: e,
    })?;
    if let Some(deb) = config.deb.as_mut() {
        deb.desktop_template = Some(path);
    }
    Ok(())
}

/// Name of `cargo-ship`'s bundled `linuxdeploy` input plugin that repairs
/// `AppDir/AppRun` permissions before `appimagetool` runs.
///
/// Must contain no hyphens: `linuxdeploy` treats the first hyphen after
/// `linuxdeploy-plugin-` as an arch/variant separator and truncates the plugin
/// name there.
pub(super) const APPIMAGE_APPRUN_FIXUP_PLUGIN_NAME: &str = "cargoship";

/// `linuxdeploy` input plugin that ensures `AppDir/AppRun` is `0755`.
///
/// cargo-packager 0.11 caches `AppRun-<arch>` with mode `0764` (copied into
/// `AppDir/AppRun` as `0744` under a `0022` umask), which newer `appimagetool`
/// builds reject because group/other execute bits are missing. Running this as
/// a `linuxdeploy` input plugin fixes `AppDir/AppRun` right before
/// `--output appimage` invokes `appimagetool` — including on a fresh machine
/// with an empty cache or a restrictive umask.
const APPIMAGE_APPRUN_FIXUP_PLUGIN: &str = r#"#!/usr/bin/env sh
set -eu
case "${1:-}" in
  --plugin-api-version) echo "0"; exit 0 ;;
  --plugin-type) echo "input"; exit 0 ;;
esac
appdir=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --appdir)
      if [ "$#" -lt 2 ]; then
        break
      fi
      appdir="$2"
      shift 2
      ;;
    --appdir=*)
      appdir="${1#--appdir=}"
      shift
      ;;
    *)
      shift
      ;;
  esac
done
if [ -n "$appdir" ] && [ -e "$appdir/AppRun" ]; then
  chmod 0755 "$appdir/AppRun"
fi
"#;

/// Whether `cargo_packager::package` will build a Linux AppImage for `config`.
pub(super) fn needs_appimage(config: &cargo_packager::Config, platform: Platform) -> bool {
    if platform != Platform::Linux {
        return false;
    }
    match config.formats.as_deref() {
        // `None` selects cargo-packager's Linux platform default (Deb, AppImage, Pacman).
        None => true,
        Some(formats) => formats.iter().any(|f| {
            matches!(
                f,
                cargo_packager::PackageFormat::AppImage
                    | cargo_packager::PackageFormat::Default
                    | cargo_packager::PackageFormat::All
            )
        }),
    }
}

/// Directory where cargo-packager caches AppImage tools (`<cache>/.cargo-packager/AppImage`).
///
/// Matches `cargo_packager::package::context::Context::new`: `dirs::cache_dir()`
/// (on Linux: `$XDG_CACHE_HOME` if absolute, else `$HOME/.cache`) falling back
/// to `out_dir`.
pub(super) fn appimage_tools_dir(out_dir: &Path) -> PathBuf {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(|h| PathBuf::from(h).join(".cache"))
        })
        .unwrap_or_else(|| out_dir.to_path_buf());
    cache.join(".cargo-packager").join("AppImage")
}

#[cfg(unix)]
fn set_mode_0755(path: &Path) -> Result<(), ShipError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(|e| {
        ShipError::Io {
            path: Some(path.to_path_buf()),
            source: e,
        }
    })
}

#[cfg(not(unix))]
fn set_mode_0755(_path: &Path) -> Result<(), ShipError> {
    Ok(())
}

/// Stage `cargo-ship`'s `AppRun` permission-fixup plugin into `tools_dir` and
/// register it with `config.appimage` so `appimagetool` never rejects `AppRun`.
///
/// Pre-populating the plugin file in `tools_dir` causes cargo-packager to skip
/// downloading its (empty) URL and pass `--plugin cargoship` directly
/// to `linuxdeploy`. Any already-cached `AppRun-*` files in `tools_dir` are
/// also bumped to `0755`.
pub(super) fn apply_appimage_apprun_fixup(
    config: &mut cargo_packager::Config,
    tools_dir: &Path,
) -> Result<(), ShipError> {
    std::fs::create_dir_all(tools_dir).map_err(|e| ShipError::Io {
        path: Some(tools_dir.to_path_buf()),
        source: e,
    })?;

    let plugin_path = tools_dir.join(format!(
        "linuxdeploy-plugin-{APPIMAGE_APPRUN_FIXUP_PLUGIN_NAME}.sh"
    ));
    std::fs::write(&plugin_path, APPIMAGE_APPRUN_FIXUP_PLUGIN).map_err(|e| ShipError::Io {
        path: Some(plugin_path.clone()),
        source: e,
    })?;
    set_mode_0755(&plugin_path)?;

    if let Ok(entries) = std::fs::read_dir(tools_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let is_apprun = entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("AppRun-"));
            if is_apprun && path.is_file() {
                set_mode_0755(&path)?;
            }
        }
    }

    let appimage = config
        .appimage
        .get_or_insert_with(cargo_packager::config::AppImageConfig::default);
    let plugins = appimage
        .linuxdeploy_plugins
        .get_or_insert_with(HashMap::new);
    plugins
        .entry(APPIMAGE_APPRUN_FIXUP_PLUGIN_NAME.to_string())
        .or_default();

    Ok(())
}

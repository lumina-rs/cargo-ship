//! Portable Windows `.exe` staging and PE resource embedding (`editpe`).

use std::fs;
use std::path::{Path, PathBuf};

use editpe::types::{FixedFileInfo, VersionU16, VersionU32};
use editpe::{Image, VersionInfo, VersionStringTable};

use crate::compile;
use crate::config::{PortableExeConfig, ShipConfig, copy_legal_notice_files, resolve_project_path};
use crate::error::ShipError;
use crate::process::{ProgressCallback, emit_output};

/// Windows reserved DOS device basenames that cannot be used as file stems.
const RESERVED_WINDOWS_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Compute the output filename (e.g. `"TaskFlow.exe"`) for a portable Windows
/// executable from the display `name` and fallback Cargo `binary_name`.
pub(super) fn portable_exe_filename(name: &str, binary_name: &str) -> String {
    let base = sanitize_windows_stem(name)
        .or_else(|| sanitize_windows_stem(binary_name))
        .unwrap_or_else(|| "app".to_string());

    if base.to_ascii_lowercase().ends_with(".exe") {
        base
    } else {
        format!("{base}.exe")
    }
}

/// Sanitize a string into a safe Windows file stem, returning `None` if nothing
/// usable remains or the stem collides with a reserved DOS device name.
fn sanitize_windows_stem(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;

    for ch in raw.chars() {
        let forbidden = matches!(
            ch,
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0'..='\x1f'
        );
        if forbidden || ch.is_whitespace() {
            if !out.is_empty() && !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }

    let trimmed = out.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        return None;
    }

    // Windows treats reserved names with any extension (e.g. `CON.exe`) as devices.
    let stem_before_dot = trimmed.split('.').next().unwrap_or(trimmed);
    if RESERVED_WINDOWS_NAMES
        .iter()
        .any(|r| r.eq_ignore_ascii_case(stem_before_dot))
    {
        return None;
    }

    Some(trimmed.to_string())
}

/// Parse a semver-like version string (`"1.2.3"`, `"0.4.0-rc.1"`, `"1.2.3+45"`)
/// into a 4-component Windows numeric version quad `(major, minor, patch, build)`.
pub(super) fn parse_windows_version_quad(version: &str) -> (u16, u16, u16, u16) {
    let (core, build_meta) = match version.split_once('+') {
        Some((c, b)) => (c, Some(b)),
        None => (version, None),
    };
    let core = core.split('-').next().unwrap_or(core);
    let mut parts = core.split('.');

    let parse_u16 = |s: Option<&str>| -> u16 {
        s.and_then(|p| p.trim().parse::<u32>().ok())
            .map(|n| u16::try_from(n).unwrap_or(u16::MAX))
            .unwrap_or(0)
    };

    let major = parse_u16(parts.next());
    let minor = parse_u16(parts.next());
    let patch = parse_u16(parts.next());
    let build = parts
        .next()
        .and_then(|p| p.trim().parse::<u32>().ok())
        .or_else(|| build_meta.and_then(|b| b.trim().parse::<u32>().ok()))
        .map(|n| u16::try_from(n).unwrap_or(u16::MAX))
        .unwrap_or(0);

    (major, minor, patch, build)
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Sanitize a string into a valid Windows SxS `<assemblyIdentity name="...">` token
/// (ASCII alphanumerics, `.`, `-`, `_`).
fn assembly_identity_name(config: &ShipConfig) -> String {
    let raw = config
        .package
        .identifier
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| config.effective_binary_name());

    let sanitized: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = sanitized.trim_matches(['.', '-']);
    if trimmed.is_empty() {
        "lumina.app".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Render `cargo-ship`'s default Windows application manifest:
/// - `asInvoker` UAC execution level (no spurious elevation prompt)
/// - `PerMonitorV2` DPI awareness (crisp GPU/UI rendering on HiDPI monitors)
/// - `UTF-8` active code page
/// - Common Controls v6 dependency (modern native dialogs)
pub(super) fn render_default_manifest(config: &ShipConfig) -> String {
    let (maj, min, pat, bld) = parse_windows_version_quad(&config.package.version);
    let version = format!("{maj}.{min}.{pat}.{bld}");
    let identity = xml_escape(&assembly_identity_name(config));
    let description = xml_escape(
        config
            .package
            .description
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&config.package.name),
    );

    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="{identity}" version="{version}" processorArchitecture="*"/>
  <description>{description}</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    </windowsSettings>
  </application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>
"#
    )
}

fn build_version_info(config: &ShipConfig, output_filename: &str) -> VersionInfo {
    let (maj, min, pat, bld) = parse_windows_version_quad(&config.package.version);
    let version_u32 = VersionU32 {
        major: (u32::from(maj) << 16) | u32::from(min),
        minor: (u32::from(pat) << 16) | u32::from(bld),
    };

    let fixed = FixedFileInfo {
        file_version: version_u32,
        product_version: version_u32,
        ..FixedFileInfo::default()
    };

    let mut table = VersionStringTable {
        key: "040904b0".to_string(),
        strings: Default::default(),
    };
    table
        .strings
        .insert("ProductName".into(), config.package.name.clone());
    table
        .strings
        .insert("ProductVersion".into(), config.package.version.clone());
    table
        .strings
        .insert("FileVersion".into(), format!("{maj}.{min}.{pat}.{bld}"));
    table.strings.insert(
        "FileDescription".into(),
        config
            .package
            .description
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| config.package.name.clone()),
    );
    table.strings.insert(
        "InternalName".into(),
        config.effective_binary_name().to_string(),
    );
    table
        .strings
        .insert("OriginalFilename".into(), output_filename.to_string());
    if !config.package.authors.is_empty() {
        table
            .strings
            .insert("CompanyName".into(), config.package.authors.join(", "));
    }

    VersionInfo {
        info: fixed,
        strings: vec![table],
        vars: vec![VersionU16 {
            major: 0x0409,
            minor: 0x04b0,
        }],
    }
}

/// Stage the compiled Windows binary as a standalone portable `.exe` under
/// `out_dir` (or `<target-dir>/ship/` when `None`) and embed icon, manifest,
/// and version metadata.
pub(crate) fn package_portable_exe(
    config: &ShipConfig,
    binary_path: &Path,
    icon_paths: &[PathBuf],
    project_dir: &Path,
    out_dir_override: Option<&Path>,
    progress: &Option<ProgressCallback>,
) -> Result<PathBuf, ShipError> {
    let out_dir = out_dir_override
        .map(Path::to_path_buf)
        .unwrap_or_else(|| compile::target_dir(project_dir).join("ship"));
    fs::create_dir_all(&out_dir).map_err(|e| ShipError::Io {
        path: Some(out_dir.clone()),
        source: e,
    })?;

    let filename = portable_exe_filename(&config.package.name, config.effective_binary_name());
    let dest_path = out_dir.join(&filename);

    emit_output(
        progress,
        format!("Staging portable executable at {}", dest_path.display()),
    );

    fs::copy(binary_path, &dest_path).map_err(|e| ShipError::Io {
        path: Some(dest_path.clone()),
        source: e,
    })?;

    let exe_cfg = config
        .windows
        .as_ref()
        .and_then(|w| w.exe.clone())
        .unwrap_or_default();

    embed_pe_resources(
        config,
        &exe_cfg,
        &dest_path,
        &filename,
        icon_paths,
        project_dir,
        progress,
    )?;

    if config.include_legal_notices() {
        copy_legal_notice_files(project_dir, &out_dir, true, progress)?;
    }

    Ok(dest_path)
}

fn embed_pe_resources(
    config: &ShipConfig,
    exe_cfg: &PortableExeConfig,
    exe_path: &Path,
    output_filename: &str,
    icon_paths: &[PathBuf],
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
) -> Result<(), ShipError> {
    let ico_path = icon_paths
        .iter()
        .find(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("ico"))
        })
        .filter(|_| exe_cfg.embed_icon);

    if ico_path.is_none() && !exe_cfg.embed_manifest && !exe_cfg.embed_version_info {
        return Ok(());
    }

    let mut image = Image::parse_file(exe_path).map_err(|e| ShipError::Bundle {
        message: format!("failed to parse PE executable {}: {e}", exe_path.display()),
    })?;
    let mut resources = image.resource_directory().cloned().unwrap_or_default();
    let mut modified = false;

    if let Some(ico) = ico_path {
        let ico_bytes = fs::read(ico).map_err(|e| ShipError::Io {
            path: Some(ico.clone()),
            source: e,
        })?;
        resources
            .remove_main_icon()
            .map_err(|e| ShipError::Bundle {
                message: format!("failed to clear existing PE icon: {e}"),
            })?;
        resources
            .set_main_icon(ico_bytes)
            .map_err(|e| ShipError::Bundle {
                message: format!("failed to embed Windows icon {}: {e}", ico.display()),
            })?;
        emit_output(
            progress,
            format!("Embedded Windows icon from {}", ico.display()),
        );
        modified = true;
    }

    if exe_cfg.embed_manifest {
        if let Some(ref custom_path) = exe_cfg.manifest {
            let resolved = resolve_project_path(project_dir, custom_path);
            let manifest_xml = fs::read_to_string(&resolved).map_err(|e| ShipError::Io {
                path: Some(resolved.clone()),
                source: e,
            })?;
            resources
                .set_manifest(&manifest_xml)
                .map_err(|e| ShipError::Bundle {
                    message: format!(
                        "failed to embed custom manifest {}: {e}",
                        resolved.display()
                    ),
                })?;
            emit_output(
                progress,
                format!(
                    "Embedded custom Windows manifest from {}",
                    resolved.display()
                ),
            );
            modified = true;
        } else {
            let existing = resources.get_manifest().map_err(|e| ShipError::Bundle {
                message: format!("failed to inspect existing PE manifest: {e}"),
            })?;
            if existing.is_none() {
                let manifest_xml = render_default_manifest(config);
                resources
                    .set_manifest(&manifest_xml)
                    .map_err(|e| ShipError::Bundle {
                        message: format!("failed to embed default Windows manifest: {e}"),
                    })?;
                emit_output(
                    progress,
                    "Embedded default PerMonitorV2 DPI-aware Windows manifest",
                );
                modified = true;
            }
        }
    }

    if exe_cfg.embed_version_info {
        let existing_ver = resources
            .get_version_info()
            .map_err(|e| ShipError::Bundle {
                message: format!("failed to inspect existing PE version info: {e}"),
            })?;
        if existing_ver.is_none() {
            let ver = build_version_info(config, output_filename);
            resources
                .set_version_info(&ver)
                .map_err(|e| ShipError::Bundle {
                    message: format!("failed to embed Windows version info: {e}"),
                })?;
            emit_output(progress, "Embedded Windows VS_VERSION_INFO metadata");
            modified = true;
        }
    }

    if modified {
        image
            .set_resource_directory(resources)
            .map_err(|e| ShipError::Bundle {
                message: format!(
                    "failed to update PE resource section in {}: {e}",
                    exe_path.display()
                ),
            })?;
        image.write_file(exe_path).map_err(|e| ShipError::Bundle {
            message: format!(
                "failed to write updated PE executable {}: {e}",
                exe_path.display()
            ),
        })?;
    }

    Ok(())
}

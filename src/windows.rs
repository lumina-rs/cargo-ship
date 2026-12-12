//! Windows-specific distribution support: portable `.exe` packaging, PE
//! resource embedding (icon, manifest, version info), and Authenticode signing.
//!
//! Unlike NSIS and WiX installers (delegated to `cargo-packager`), a portable
//! `.exe` needs no installer runtime or external packager downloads: the
//! compiled release binary is staged into `<target-dir>/ship/`, enriched with
//! `.ico` / application manifest / `VS_VERSION_INFO` resources in pure Rust
//! via `editpe`, and optionally Authenticode-signed with `signtool.exe` or a
//! custom signing command.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use editpe::types::{FixedFileInfo, VersionU16, VersionU32};
use editpe::{Image, VersionInfo, VersionStringTable};

use crate::compile;
use crate::config::{PortableExeConfig, ShipConfig, WindowsConfig};
use crate::error::ShipError;
use crate::pipeline::PipelineEvent;
use crate::process::{CancelToken, ProgressCallback, RunOutcome, run_streaming};

/// Windows reserved DOS device basenames that cannot be used as file stems.
const RESERVED_WINDOWS_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Compute the output filename (e.g. `"TaskFlow.exe"`) for a portable Windows
/// executable from the display `name` and fallback Cargo `binary_name`.
pub fn portable_exe_filename(name: &str, binary_name: &str) -> String {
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
pub fn parse_windows_version_quad(version: &str) -> (u16, u16, u16, u16) {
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

/// Format an XML-safe text value for an embedded Windows manifest.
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

/// Render cargo-ship's default Windows application manifest:
/// - `asInvoker` UAC execution level (no spurious elevation prompt)
/// - `PerMonitorV2` DPI awareness (crisp GPU/UI rendering on HiDPI monitors)
/// - `UTF-8` active code page
/// - Common Controls v6 dependency (modern native dialogs)
pub fn render_default_manifest(config: &ShipConfig) -> String {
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

/// Build a Windows `VS_VERSION_INFO` resource from `ShipConfig` metadata.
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
/// `<target-dir>/ship/` and embed icon, manifest, and version metadata.
pub fn package_portable_exe(
    config: &ShipConfig,
    binary_path: &Path,
    icon_paths: &[PathBuf],
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
) -> Result<PathBuf, ShipError> {
    let out_dir = compile::target_dir(project_dir).join("ship");
    fs::create_dir_all(&out_dir).map_err(|e| ShipError::Io {
        path: Some(out_dir.clone()),
        source: e,
    })?;

    let filename = portable_exe_filename(&config.package.name, config.effective_binary_name());
    let dest_path = out_dir.join(&filename);

    emit(
        progress,
        &format!("Staging portable executable at {}", dest_path.display()),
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

    Ok(dest_path)
}

/// Embed icon, application manifest, and version info resources into a Windows
/// PE executable in place.
pub fn embed_pe_resources(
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
        emit(
            progress,
            &format!("Embedded Windows icon from {}", ico.display()),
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
            emit(
                progress,
                &format!(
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
                emit(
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
            emit(progress, "Embedded Windows VS_VERSION_INFO metadata");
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

// ---------------------------------------------------------------------------
// Authenticode code signing (signtool.exe + custom sign commands)
// ---------------------------------------------------------------------------

/// Resolved Windows signing configuration combining `Ship.toml` and `SHIP_WINDOWS_*` env vars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedWindowsSigning {
    /// Custom signing command containing `%1` placeholder.
    pub sign_command: Option<String>,
    /// Path to a `.pfx` / `.p12` certificate file.
    pub certificate_path: Option<PathBuf>,
    /// Optional password for `certificate_path` (from `SHIP_WINDOWS_CERTIFICATE_PASSWORD` only).
    pub certificate_password: Option<String>,
    /// Certificate thumbprint in the Windows certificate store.
    pub certificate_thumbprint: Option<String>,
    /// Timestamp server URL.
    pub timestamp_url: Option<String>,
    /// Use RFC 3161 TSP (`/tr` + `/td`) instead of `/t`.
    pub tsp: bool,
    /// Digest algorithm (defaults to `"sha256"`).
    pub digest_algorithm: String,
}

impl ResolvedWindowsSigning {
    /// Returns `true` if any signing credential or custom sign command is configured.
    pub fn is_configured(&self) -> bool {
        self.sign_command.is_some()
            || self.certificate_path.is_some()
            || self.certificate_thumbprint.is_some()
    }

    /// Returns `true` if signing will invoke `signtool.exe` (i.e. a certificate is configured
    /// without a custom `sign_command`).
    pub fn uses_signtool(&self) -> bool {
        self.sign_command.is_none()
            && (self.certificate_path.is_some() || self.certificate_thumbprint.is_some())
    }

    /// Returns `true` if signing relies on `certificate_path` (`.pfx`) which `cargo-packager`
    /// does not handle natively during NSIS/WiX bundling.
    pub fn uses_certificate_path_only(&self) -> bool {
        self.sign_command.is_none()
            && self.certificate_thumbprint.is_none()
            && self.certificate_path.is_some()
    }
}

/// Resolve effective Windows signing configuration, giving `SHIP_WINDOWS_*`
/// environment variables precedence over `Ship.toml` values.
pub fn resolve_signing(
    windows: Option<&WindowsConfig>,
    project_dir: &Path,
) -> ResolvedWindowsSigning {
    let env_non_empty = |key: &str| {
        std::env::var(key)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };

    let sign_command = env_non_empty("SHIP_WINDOWS_SIGN_COMMAND")
        .or_else(|| windows.and_then(|w| w.sign_command.clone()));

    let certificate_path = env_non_empty("SHIP_WINDOWS_CERTIFICATE_PATH")
        .map(PathBuf::from)
        .or_else(|| windows.and_then(|w| w.certificate_path.clone()))
        .map(|p| resolve_project_path(project_dir, &p));

    let certificate_password = env_non_empty("SHIP_WINDOWS_CERTIFICATE_PASSWORD");

    let certificate_thumbprint = env_non_empty("SHIP_WINDOWS_CERTIFICATE_THUMBPRINT")
        .or_else(|| windows.and_then(|w| w.certificate_thumbprint.clone()));

    let timestamp_url = env_non_empty("SHIP_WINDOWS_TIMESTAMP_URL")
        .or_else(|| windows.and_then(|w| w.timestamp_url.clone()));

    let tsp = windows.is_some_and(|w| w.tsp);

    let digest_algorithm = windows
        .and_then(|w| w.digest_algorithm.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "sha256".to_string());

    ResolvedWindowsSigning {
        sign_command,
        certificate_path,
        certificate_password,
        certificate_thumbprint,
        timestamp_url,
        tsp,
        digest_algorithm,
    }
}

/// Build the argument vector for `signtool.exe`.
///
/// Separated from subprocess spawning so argument construction is unit-testable
/// on every platform without needing a certificate.
pub fn build_signtool_args(
    artifact_path: &Path,
    product_name: &str,
    signing: &ResolvedWindowsSigning,
) -> Result<Vec<String>, ShipError> {
    let mut args = vec![
        "sign".to_string(),
        "/fd".to_string(),
        signing.digest_algorithm.clone(),
    ];

    if let Some(ref cert_path) = signing.certificate_path {
        args.push("/f".to_string());
        args.push(cert_path.to_string_lossy().into_owned());
        if let Some(ref password) = signing.certificate_password {
            args.push("/p".to_string());
            args.push(password.clone());
        }
    } else if let Some(ref thumbprint) = signing.certificate_thumbprint {
        args.push("/sha1".to_string());
        args.push(thumbprint.clone());
    } else {
        return Err(ShipError::Sign {
            message: "no Windows signing certificate path or thumbprint configured".into(),
        });
    }

    args.push("/d".to_string());
    args.push(product_name.to_string());

    if let Some(ref ts_url) = signing.timestamp_url {
        if signing.tsp {
            args.push("/tr".to_string());
            args.push(ts_url.clone());
            args.push("/td".to_string());
            args.push(signing.digest_algorithm.clone());
        } else {
            args.push("/t".to_string());
            args.push(ts_url.clone());
        }
    }

    args.push(artifact_path.to_string_lossy().into_owned());
    Ok(args)
}

/// Locate `signtool.exe` on `PATH` or inside an installed Windows 10/11 SDK
/// directory (`%ProgramFiles(x86)%\Windows Kits\10\bin\<version>\<arch>\signtool.exe`).
pub fn find_signtool() -> Option<PathBuf> {
    if let Ok(found) = which::which("signtool").or_else(|_| which::which("signtool.exe")) {
        return Some(found);
    }

    let arch_dir = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86") {
        "x86"
    } else {
        "x64"
    };

    let roots: Vec<PathBuf> = [
        std::env::var_os("ProgramFiles(x86)"),
        std::env::var_os("ProgramFiles"),
    ]
    .into_iter()
    .flatten()
    .map(|base| {
        PathBuf::from(base)
            .join("Windows Kits")
            .join("10")
            .join("bin")
    })
    .collect();

    for kits_bin in roots {
        if let Some(found) = find_signtool_in_kits_dir(&kits_bin, arch_dir) {
            return Some(found);
        }
    }

    None
}

fn find_signtool_in_kits_dir(kits_bin: &Path, arch_dir: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(kits_bin).ok()?;
    let mut versions: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    // Newest SDK version first.
    versions.sort();
    versions.reverse();

    for ver_dir in versions {
        let candidate = ver_dir.join(arch_dir).join("signtool.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let direct = kits_bin.join(arch_dir).join("signtool.exe");
    direct.is_file().then_some(direct)
}

/// Sign a Windows artifact (`.exe` or `.msi`) using either a custom sign
/// command or `signtool.exe`.
pub fn sign_artifact(
    artifact_path: &Path,
    product_name: &str,
    signing: &ResolvedWindowsSigning,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<(), ShipError> {
    if !signing.is_configured() {
        return Ok(());
    }
    if let Some(tok) = cancel {
        tok.check()?;
    }

    if let Some(ref custom) = signing.sign_command {
        emit(
            progress,
            &format!(
                "Signing {} with custom sign command",
                artifact_path.display()
            ),
        );
        let mut parts = custom.split_whitespace();
        let Some(program) = parts.next() else {
            return Err(ShipError::Sign {
                message: "windows sign-command cannot be empty".into(),
            });
        };
        let mut cmd = Command::new(program);
        for part in parts {
            if part == "%1" {
                cmd.arg(artifact_path);
            } else {
                cmd.arg(part);
            }
        }
        return run_signing_command(&mut cmd, "custom sign command", progress, cancel);
    }

    let signtool = find_signtool().ok_or_else(|| ShipError::ToolNotFound {
        tool: "signtool".into(),
        hint: "Install the Windows 10/11 SDK or set [windows].sign-command".into(),
    })?;

    if let Some(ref cert_path) = signing.certificate_path
        && !cert_path.exists()
    {
        return Err(ShipError::Sign {
            message: format!("signing certificate not found at {}", cert_path.display()),
        });
    }

    let args = build_signtool_args(artifact_path, product_name, signing)?;
    emit(
        progress,
        &format!("Signing {} with signtool.exe", artifact_path.display()),
    );

    let mut cmd = Command::new(signtool);
    cmd.args(&args);
    run_signing_command(&mut cmd, "signtool.exe", progress, cancel)
}

fn run_signing_command(
    cmd: &mut Command,
    label: &str,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<(), ShipError> {
    match run_streaming(cmd, progress, cancel, None, None)? {
        RunOutcome::Cancelled => Err(ShipError::Cancelled),
        RunOutcome::TimedOut => Err(ShipError::Sign {
            message: format!("{label} timed out"),
        }),
        RunOutcome::Exited(outcome) if !outcome.success => Err(ShipError::Sign {
            message: if outcome.stderr_tail.is_empty() {
                format!("{label} failed with exit code {:?}", outcome.exit_code)
            } else {
                format!("{label} failed:\n{}", outcome.stderr_tail)
            },
        }),
        RunOutcome::Exited(_) => Ok(()),
    }
}

fn resolve_project_path(project_dir: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        project_dir.join(path)
    }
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
    fn portable_filename_sanitizes_illegal_chars_and_reserved_names() {
        assert_eq!(
            portable_exe_filename("TaskFlow", "taskflow"),
            "TaskFlow.exe"
        );
        assert_eq!(
            portable_exe_filename("Order History", "order-history"),
            "Order History.exe"
        );
        assert_eq!(
            portable_exe_filename("my:app/2*?", "my-app"),
            "my app 2.exe"
        );
        assert_eq!(portable_exe_filename("CON", "con-tool"), "con-tool.exe");
        assert_eq!(portable_exe_filename("nul.txt", "my-tool"), "my-tool.exe");
        assert_eq!(portable_exe_filename("   ...", "fallback"), "fallback.exe");
        assert_eq!(
            portable_exe_filename("Already.exe", "already"),
            "Already.exe"
        );
    }

    #[test]
    fn parse_windows_version_quad_handles_semver_and_build_meta() {
        assert_eq!(parse_windows_version_quad("1.2.3"), (1, 2, 3, 0));
        assert_eq!(parse_windows_version_quad("0.4.2-rc.1"), (0, 4, 2, 0));
        assert_eq!(parse_windows_version_quad("2.5.1+42"), (2, 5, 1, 42));
        assert_eq!(parse_windows_version_quad("1.2.3.4"), (1, 2, 3, 4));
        assert_eq!(parse_windows_version_quad("1.2"), (1, 2, 0, 0));
    }

    #[test]
    fn default_manifest_contains_dpi_utf8_and_escaped_metadata() {
        let cfg: ShipConfig = toml::from_str(
            r#"
[package]
name = "TaskFlow"
binary-name = "taskflow"
version = "1.2.3"
identifier = "com.example.taskflow"
description = "Fast & <clean> tasks"
"#,
        )
        .unwrap();

        let xml = render_default_manifest(&cfg);
        assert!(xml.contains(r#"name="com.example.taskflow""#));
        assert!(xml.contains(r#"version="1.2.3.0""#));
        assert!(xml.contains("<description>Fast &amp; &lt;clean&gt; tasks</description>"));
        assert!(xml.contains("PerMonitorV2"));
        assert!(xml.contains("<activeCodePage"));
        assert!(xml.contains(r#"level="asInvoker""#));
    }

    #[test]
    fn signtool_args_support_pfx_thumbprint_and_tsp() {
        let pfx = ResolvedWindowsSigning {
            sign_command: None,
            certificate_path: Some(PathBuf::from("certs/app.pfx")),
            certificate_password: Some("secret".into()),
            certificate_thumbprint: None,
            timestamp_url: Some("http://timestamp.digicert.com".into()),
            tsp: true,
            digest_algorithm: "sha256".into(),
        };
        let args =
            build_signtool_args(Path::new("target/ship/TaskFlow.exe"), "TaskFlow", &pfx).unwrap();
        assert_eq!(
            args,
            vec![
                "sign",
                "/fd",
                "sha256",
                "/f",
                "certs/app.pfx",
                "/p",
                "secret",
                "/d",
                "TaskFlow",
                "/tr",
                "http://timestamp.digicert.com",
                "/td",
                "sha256",
                "target/ship/TaskFlow.exe",
            ]
        );

        let thumb = ResolvedWindowsSigning {
            sign_command: None,
            certificate_path: None,
            certificate_password: None,
            certificate_thumbprint: Some("ABCDEF1234".into()),
            timestamp_url: Some("http://timestamp.digicert.com".into()),
            tsp: false,
            digest_algorithm: "sha256".into(),
        };
        let args = build_signtool_args(Path::new("app.exe"), "My App", &thumb).unwrap();
        assert_eq!(
            args,
            vec![
                "sign",
                "/fd",
                "sha256",
                "/sha1",
                "ABCDEF1234",
                "/d",
                "My App",
                "/t",
                "http://timestamp.digicert.com",
                "app.exe",
            ]
        );
    }

    #[test]
    fn find_signtool_in_kits_dir_picks_newest_sdk_version() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("10.0.19041.0").join("x64");
        let new = dir.path().join("10.0.26100.0").join("x64");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(old.join("signtool.exe"), b"").unwrap();
        fs::write(new.join("signtool.exe"), b"").unwrap();

        let found = find_signtool_in_kits_dir(dir.path(), "x64").unwrap();
        assert_eq!(found, new.join("signtool.exe"));
    }
}

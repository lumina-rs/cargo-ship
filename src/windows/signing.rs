//! Authenticode code signing (`signtool.exe` and custom sign commands).

use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{WindowsConfig, env_non_empty, resolve_project_path};
use crate::error::ShipError;
use crate::process::{CancelToken, ProgressCallback, emit_output, run_checked};
use crate::tool_env::{tool_command, which_tool};

/// Resolved Windows signing configuration combining `Ship.toml` and `SHIP_WINDOWS_*` env vars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedWindowsSigning {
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
    pub(crate) fn is_configured(&self) -> bool {
        self.sign_command.is_some()
            || self.certificate_path.is_some()
            || self.certificate_thumbprint.is_some()
    }

    /// Returns `true` if signing will invoke `signtool.exe` (i.e. a certificate is configured
    /// without a custom `sign_command`).
    pub(crate) fn uses_signtool(&self) -> bool {
        self.sign_command.is_none()
            && (self.certificate_path.is_some() || self.certificate_thumbprint.is_some())
    }

    /// Returns `true` if signing relies on `certificate_path` (`.pfx`) which `cargo-packager`
    /// does not handle natively during NSIS/WiX bundling.
    pub(crate) fn uses_certificate_path_only(&self) -> bool {
        self.sign_command.is_none()
            && self.certificate_thumbprint.is_none()
            && self.certificate_path.is_some()
    }
}

/// Resolve effective Windows signing configuration, giving `SHIP_WINDOWS_*`
/// environment variables precedence over `Ship.toml` values.
pub(crate) fn resolve_signing(
    windows: Option<&WindowsConfig>,
    project_dir: &Path,
) -> ResolvedWindowsSigning {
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
pub(super) fn build_signtool_args(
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
pub(crate) fn find_signtool() -> Option<PathBuf> {
    if let Some(found) = which_tool("signtool").or_else(|| which_tool("signtool.exe")) {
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

pub(super) fn find_signtool_in_kits_dir(kits_bin: &Path, arch_dir: &str) -> Option<PathBuf> {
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
pub(crate) fn sign_artifact(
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
        emit_output(
            progress,
            format!(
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
        let mut cmd = tool_command(program);
        for part in parts {
            if part == "%1" {
                cmd.arg(artifact_path);
            } else {
                cmd.arg(part);
            }
        }
        return run_checked(
            &mut cmd,
            "custom sign command",
            progress,
            cancel,
            None,
            |message, _| ShipError::Sign { message },
        );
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
    emit_output(
        progress,
        format!("Signing {} with signtool.exe", artifact_path.display()),
    );

    let mut cmd = tool_command(signtool);
    cmd.args(&args);
    run_checked(
        &mut cmd,
        "signtool.exe",
        progress,
        cancel,
        None,
        |message, _| ShipError::Sign { message },
    )
}

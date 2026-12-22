//! macOS code signing (`codesign`), notarization (`xcrun notarytool`), and
//! stapling (`xcrun stapler`).
//!
//! Runs in `Stage::Sign` (for the `.app` bundle, after `post-bundle` hooks) and
//! in `Stage::Package` (for the `.dmg` disk image, after wrapping the signed `.app`).

use crate::bundler::DEFAULT_HARDENED_RUNTIME_ENTITLEMENTS;
use crate::config::{MacosConfig, ShipConfig, env_non_empty, resolve_project_path};
use crate::error::ShipError;
use crate::process::{
    CancelToken, ProgressCallback, RunOutcome, emit_output, emit_warning, run_checked,
    run_streaming, suppress_console_window,
};
use crate::tool_env::tool_command;
use serde::Deserialize;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Poll interval while waiting on `xcrun notarytool submit --wait`.
const NOTARY_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Resolved macOS notarization credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MacosNotarization {
    /// App Store Connect API Key (`xcrun notarytool --key ... --key-id ... --issuer ...`).
    ApiKey {
        /// Path to the `.p8` private key file.
        key_path: PathBuf,
        /// App Store Connect API Key ID.
        key_id: String,
        /// App Store Connect Issuer UUID.
        issuer: String,
    },
    /// Apple ID + app-specific password (`xcrun notarytool --apple-id ... --password ... --team-id ...`).
    AppleId {
        /// Apple ID email address.
        apple_id: String,
        /// App-specific password (from `SHIP_APPLE_PASSWORD`).
        password: String,
        /// 10-character Apple Developer Team ID.
        team_id: String,
    },
}

impl MacosNotarization {
    /// Convert into `cargo-packager`'s `MacOsNotarizationCredentials` representation.
    pub(crate) fn to_packager_credentials(
        &self,
    ) -> cargo_packager::config::MacOsNotarizationCredentials {
        match self {
            Self::ApiKey {
                key_path,
                key_id,
                issuer,
            } => cargo_packager::config::MacOsNotarizationCredentials::ApiKey {
                issuer: OsString::from(issuer),
                key_id: OsString::from(key_id),
                key_path: key_path.clone(),
            },
            Self::AppleId {
                apple_id,
                password,
                team_id,
            } => cargo_packager::config::MacOsNotarizationCredentials::AppleId {
                apple_id: OsString::from(apple_id),
                password: OsString::from(password),
                team_id: OsString::from(team_id),
            },
        }
    }
}

/// Resolved macOS signing and notarization configuration combining `Ship.toml`
/// with `SHIP_MACOS_*` / `SHIP_APPLE_*` environment variables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ResolvedMacosSigning {
    /// Signing identity name (or `"-"` for ad-hoc signing).
    pub signing_identity: Option<String>,
    /// User-supplied entitlements plist path, resolved relative to `project_dir`.
    pub entitlements: Option<PathBuf>,
    /// Optional notarization credentials (App Store Connect API Key or Apple ID).
    pub notarization: Option<MacosNotarization>,
}

impl ResolvedMacosSigning {
    /// Returns `true` when a signing identity is configured.
    pub(crate) fn is_configured(&self) -> bool {
        self.signing_identity.is_some()
    }

    /// Returns `true` when signing uses ad-hoc identity `"-"`.
    pub(crate) fn is_ad_hoc(&self) -> bool {
        self.signing_identity.as_deref() == Some("-")
    }

    /// Returns `true` when both a non-ad-hoc signing identity and notarization
    /// credentials are configured.
    pub(crate) fn will_notarize(&self) -> bool {
        self.signing_identity.is_some() && !self.is_ad_hoc() && self.notarization.is_some()
    }

    /// Returns `true` when signing is enabled and no custom entitlements plist
    /// was supplied by the user.
    pub(crate) fn needs_default_entitlements(&self) -> bool {
        self.signing_identity.is_some() && self.entitlements.is_none()
    }
}

/// Resolve macOS signing and notarization settings against the live environment.
pub(crate) fn resolve_signing(
    config: &ShipConfig,
    project_dir: &Path,
    no_sign: bool,
) -> Result<ResolvedMacosSigning, ShipError> {
    resolve_signing_with(config, project_dir, no_sign, env_non_empty)
}

/// Pure, env-injectable macOS signing resolver so unit tests can verify
/// environment-variable precedence and partial-credential errors without
/// mutating process-wide environment state.
pub(crate) fn resolve_signing_with<F>(
    config: &ShipConfig,
    project_dir: &Path,
    no_sign: bool,
    env_fn: F,
) -> Result<ResolvedMacosSigning, ShipError>
where
    F: Fn(&str) -> Option<String>,
{
    if no_sign {
        return Ok(ResolvedMacosSigning::default());
    }

    let cfg = config.macos.clone().unwrap_or_default();
    let entitlements = cfg
        .entitlements
        .as_ref()
        .map(|p| resolve_project_path(project_dir, p));

    // Signing identity: env var takes precedence and works even when `[macos]` is omitted.
    let signing_identity =
        env_fn("SHIP_MACOS_SIGNING_IDENTITY").or_else(|| cfg.signing_identity.clone());

    let notarization = resolve_notarization_with(&cfg, project_dir, &env_fn)?;

    Ok(ResolvedMacosSigning {
        signing_identity,
        entitlements,
        notarization,
    })
}

/// Validate macOS notarization credentials against the live environment.
pub(crate) fn validate_notarization(
    config: &ShipConfig,
    project_dir: &Path,
    no_sign: bool,
) -> Result<(), ShipError> {
    if no_sign {
        return Ok(());
    }
    let cfg = config.macos.clone().unwrap_or_default();
    let _ = resolve_notarization_with(&cfg, project_dir, env_non_empty)?;
    Ok(())
}

/// Resolve macOS notarization credentials (App Store Connect API Key or Apple ID).
///
/// Environment variables (`SHIP_APPLE_API_KEY_PATH`, `SHIP_APPLE_API_KEY_ID`,
/// `SHIP_APPLE_API_ISSUER`, `SHIP_APPLE_ID`, `SHIP_APPLE_TEAM_ID`,
/// `SHIP_APPLE_PASSWORD`) take precedence over `[macos]` fields and apply even
/// when `[macos]` is omitted from `Ship.toml`.
///
/// Returns an explicit [`ShipError::Config`] if only a partial set of
/// credentials is supplied so CI never silently ships an un-notarized bundle.
fn resolve_notarization_with<F>(
    cfg: &MacosConfig,
    project_dir: &Path,
    env_fn: F,
) -> Result<Option<MacosNotarization>, ShipError>
where
    F: Fn(&str) -> Option<String>,
{
    let api_key_path = env_fn("SHIP_APPLE_API_KEY_PATH")
        .map(PathBuf::from)
        .or_else(|| cfg.api_key_path.clone())
        .map(|p| resolve_project_path(project_dir, &p));
    let api_key_id = env_fn("SHIP_APPLE_API_KEY_ID").or_else(|| cfg.api_key_id.clone());
    let api_issuer = env_fn("SHIP_APPLE_API_ISSUER").or_else(|| cfg.api_issuer.clone());

    match (api_key_path, api_key_id, api_issuer) {
        (Some(key_path), Some(key_id), Some(issuer)) => {
            return Ok(Some(MacosNotarization::ApiKey {
                key_path,
                key_id,
                issuer,
            }));
        }
        (None, None, None) => {}
        (key_path, key_id, issuer) => {
            let mut missing = Vec::new();
            if key_path.is_none() {
                missing.push("SHIP_APPLE_API_KEY_PATH / [macos].api-key-path");
            }
            if key_id.is_none() {
                missing.push("SHIP_APPLE_API_KEY_ID / [macos].api-key-id");
            }
            if issuer.is_none() {
                missing.push("SHIP_APPLE_API_ISSUER / [macos].api-issuer");
            }
            return Err(ShipError::Config {
                message: format!(
                    "partial App Store Connect API key notarization credentials — missing: {} \
                     (set all three, unset them, or pass `--no-sign` for unsigned local builds)",
                    missing.join(", ")
                ),
            });
        }
    }

    let apple_id = env_fn("SHIP_APPLE_ID").or_else(|| cfg.apple_id.clone());
    let team_id = env_fn("SHIP_APPLE_TEAM_ID").or_else(|| cfg.team_id.clone());
    let password = env_fn("SHIP_APPLE_PASSWORD");

    match (apple_id, password, team_id) {
        (Some(apple_id), Some(password), Some(team_id)) => Ok(Some(MacosNotarization::AppleId {
            apple_id,
            password,
            team_id,
        })),
        (None, None, None) => Ok(None),
        (id, pw, team) => {
            let mut missing = Vec::new();
            if id.is_none() {
                missing.push("SHIP_APPLE_ID / [macos].apple-id");
            }
            if pw.is_none() {
                missing.push("SHIP_APPLE_PASSWORD");
            }
            if team.is_none() {
                missing.push("SHIP_APPLE_TEAM_ID / [macos].team-id");
            }
            Err(ShipError::Config {
                message: format!(
                    "partial Apple ID notarization credentials — missing: {} \
                     (set all three, unset them, or pass `--no-sign` for unsigned local builds)",
                    missing.join(", ")
                ),
            })
        }
    }
}

/// One target discovered inside a `.app` bundle for inside-out `codesign`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SignTarget {
    /// Path to sign.
    pub path: PathBuf,
    /// `true` for Mach-O executables/dylibs and app bundles (enables `--options runtime`).
    pub is_native_binary: bool,
}

/// Discover all inner Mach-O binaries, nested bundles/frameworks, and finally
/// the outer `.app` bundle itself in Apple's required inside-out signing order
/// (deepest paths first, outer `.app` bundle last).
pub(super) fn collect_app_sign_targets(
    app_bundle_path: &Path,
) -> Result<Vec<SignTarget>, ShipError> {
    let mut inner = Vec::new();
    walk_bundle_for_sign_targets(app_bundle_path, &mut inner)?;

    // Sort deepest paths first (inside-out signing), breaking ties lexicographically
    // so signing order is deterministic.
    inner.sort_by(|a, b| {
        let a_depth = a.path.components().count();
        let b_depth = b.path.components().count();
        b_depth.cmp(&a_depth).then_with(|| a.path.cmp(&b.path))
    });
    inner.dedup_by(|a, b| a.path == b.path);

    inner.push(SignTarget {
        path: app_bundle_path.to_path_buf(),
        is_native_binary: true,
    });
    Ok(inner)
}

fn walk_bundle_for_sign_targets(dir: &Path, out: &mut Vec<SignTarget>) -> Result<(), ShipError> {
    let entries = fs::read_dir(dir).map_err(|source| ShipError::Io {
        path: Some(dir.to_path_buf()),
        source,
    })?;

    for entry in entries {
        let entry = entry.map_err(|source| ShipError::Io {
            path: Some(dir.to_path_buf()),
            source,
        })?;
        let path = entry.path();
        // `file_type()` does not follow symlinks, avoiding cycles like
        // `Foo.framework/Versions/Current`.
        let file_type = entry.file_type().map_err(|source| ShipError::Io {
            path: Some(path.clone()),
            source,
        })?;

        if file_type.is_symlink() {
            continue;
        }

        if file_type.is_dir() {
            walk_bundle_for_sign_targets(&path, out)?;
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                let lower = ext.to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "framework" | "app" | "xpc" | "appex" | "plugin" | "bundle"
                ) {
                    out.push(SignTarget {
                        path,
                        is_native_binary: lower != "framework",
                    });
                }
            }
        } else if file_type.is_file() && is_mach_o_file(&path)? {
            out.push(SignTarget {
                path,
                is_native_binary: true,
            });
        }
    }

    Ok(())
}

/// Inspect the leading magic bytes of `path` to determine whether it is a Mach-O
/// executable, dylib, or universal (fat) binary.
pub(super) fn is_mach_o_file(path: &Path) -> Result<bool, ShipError> {
    let meta = fs::metadata(path).map_err(|source| ShipError::Io {
        path: Some(path.to_path_buf()),
        source,
    })?;
    if !meta.is_file() || meta.len() < 4 {
        return Ok(false);
    }

    let mut file = File::open(path).map_err(|source| ShipError::Io {
        path: Some(path.to_path_buf()),
        source,
    })?;
    let mut header = [0u8; 8];
    let to_read = if meta.len() >= 8 { 8 } else { 4 };
    let Some(slice) = header.get_mut(..to_read) else {
        return Ok(false);
    };
    file.read_exact(slice).map_err(|source| ShipError::Io {
        path: Some(path.to_path_buf()),
        source,
    })?;

    let [b0, b1, b2, b3, b4, b5, b6, b7] = header;
    let magic = u32::from_be_bytes([b0, b1, b2, b3]);
    match magic {
        // MH_MAGIC, MH_MAGIC_64, MH_CIGAM, MH_CIGAM_64
        0xfeed_face | 0xfeed_facf | 0xcefa_edfe | 0xcffa_edfe => Ok(true),
        // FAT_MAGIC / FAT_MAGIC_64: distinguish Mach-O fat binaries (low nfat_arch)
        // from Java `.class` files (major version >= 45 in bytes 6..8).
        0xcafe_babe | 0xcafe_babf => {
            if to_read < 8 {
                return Ok(false);
            }
            let nfat_arch = u32::from_be_bytes([b4, b5, b6, b7]);
            Ok((1..=32).contains(&nfat_arch))
        }
        _ => Ok(false),
    }
}

/// Build the argument vector for `codesign`.
///
/// Separated from subprocess execution so argument construction is unit-testable
/// on every platform without needing macOS certificates.
pub(super) fn build_codesign_args(
    target: &Path,
    identity: &str,
    entitlements: Option<&Path>,
    is_native_binary: bool,
) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("--force"),
        OsString::from("--sign"),
        OsString::from(identity),
    ];

    if is_native_binary {
        if let Some(ent_path) = entitlements {
            args.push(OsString::from("--entitlements"));
            args.push(ent_path.as_os_str().to_os_string());
        }
        args.push(OsString::from("--options"));
        args.push(OsString::from("runtime"));
    }

    // Ad-hoc signatures (`-`) do not use an Apple timestamp server; omitting
    // `--timestamp` keeps ad-hoc signing working offline.
    if identity != "-" {
        args.push(OsString::from("--timestamp"));
    }

    args.push(target.as_os_str().to_os_string());
    args
}

/// Build the argument vector for `xcrun notarytool submit <payload> --wait --output-format json ...`.
pub(super) fn build_notarytool_submit_args(
    payload_path: &Path,
    auth: &MacosNotarization,
) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("notarytool"),
        OsString::from("submit"),
        payload_path.as_os_str().to_os_string(),
        OsString::from("--wait"),
        OsString::from("--output-format"),
        OsString::from("json"),
    ];
    append_notarytool_auth_args(&mut args, auth);
    args
}

/// Build the argument vector for `xcrun notarytool log <submission_id> ...`.
pub(super) fn build_notarytool_log_args(
    submission_id: &str,
    auth: &MacosNotarization,
) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("notarytool"),
        OsString::from("log"),
        OsString::from(submission_id),
    ];
    append_notarytool_auth_args(&mut args, auth);
    args
}

fn append_notarytool_auth_args(args: &mut Vec<OsString>, auth: &MacosNotarization) {
    match auth {
        MacosNotarization::ApiKey {
            key_path,
            key_id,
            issuer,
        } => {
            args.push(OsString::from("--key"));
            args.push(key_path.as_os_str().to_os_string());
            args.push(OsString::from("--key-id"));
            args.push(OsString::from(key_id));
            args.push(OsString::from("--issuer"));
            args.push(OsString::from(issuer));
        }
        MacosNotarization::AppleId {
            apple_id,
            password,
            team_id,
        } => {
            args.push(OsString::from("--apple-id"));
            args.push(OsString::from(apple_id));
            args.push(OsString::from("--password"));
            args.push(OsString::from(password));
            args.push(OsString::from("--team-id"));
            args.push(OsString::from(team_id));
        }
    }
}

/// Build the argument vector for `xcrun stapler staple -v <artifact>`.
pub(super) fn build_stapler_args(artifact_path: &Path) -> Vec<OsString> {
    vec![
        OsString::from("stapler"),
        OsString::from("staple"),
        OsString::from("-v"),
        artifact_path.as_os_str().to_os_string(),
    ]
}

/// Parsed JSON output from `xcrun notarytool submit --wait --output-format json`.
#[derive(Debug, Deserialize, PartialEq, Eq)]
pub(super) struct NotarytoolSubmitOutput {
    pub id: String,
    pub status: String,
    pub message: String,
}

/// Parse the JSON payload returned by `xcrun notarytool submit --output-format json`.
pub(super) fn parse_notarytool_output(raw: &str) -> Result<NotarytoolSubmitOutput, ShipError> {
    serde_json::from_str::<NotarytoolSubmitOutput>(raw.trim()).map_err(|e| ShipError::Sign {
        message: format!(
            "failed to parse notarytool JSON output ({e}): {}",
            raw.trim()
        ),
    })
}

/// Resolve the entitlements plist path to use for signing, generating the
/// default hardened-runtime plist under `out_dir` when signing is enabled
/// without a user-supplied file.
fn ensure_entitlements_path(
    signing: &ResolvedMacosSigning,
    out_dir: &Path,
    progress: &Option<ProgressCallback>,
) -> Result<Option<PathBuf>, ShipError> {
    if let Some(ref custom) = signing.entitlements {
        if !custom.is_file() {
            return Err(ShipError::Sign {
                message: format!("macOS entitlements plist not found at {}", custom.display()),
            });
        }
        return Ok(Some(custom.clone()));
    }

    if signing.needs_default_entitlements() {
        fs::create_dir_all(out_dir).map_err(|source| ShipError::Io {
            path: Some(out_dir.to_path_buf()),
            source,
        })?;
        let path = out_dir.join("default-entitlements.plist");
        fs::write(&path, DEFAULT_HARDENED_RUNTIME_ENTITLEMENTS).map_err(|source| {
            ShipError::Io {
                path: Some(path.clone()),
                source,
            }
        })?;
        emit_output(
            progress,
            "Generated default macOS hardened-runtime entitlements plist",
        );
        return Ok(Some(path));
    }

    Ok(None)
}

/// Sign (and optionally notarize + staple) a macOS `.app` bundle in place.
///
/// Runs `xattr -cr`, discovers all Mach-O binaries and nested bundles inside
/// `app_bundle_path` (including any added by `post-bundle` hooks), signs them
/// inside-out with `codesign`, and notarizes + staples the `.app` when
/// notarization credentials are configured for a non-ad-hoc signing identity.
pub(crate) fn sign_and_notarize_app(
    app_bundle_path: &Path,
    out_dir: &Path,
    signing: &ResolvedMacosSigning,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<(), ShipError> {
    if let Some(tok) = cancel {
        tok.check()?;
    }

    let Some(ref identity) = signing.signing_identity else {
        if signing.notarization.is_some() {
            emit_warning(
                progress,
                "Skipping macOS notarization because no signing identity is configured",
            );
        }
        return Ok(());
    };

    let entitlements = ensure_entitlements_path(signing, out_dir, progress)?;

    // Remove extended attributes (FinderInfo, quarantine) that can cause codesign
    // to fail with "resource fork, Finder information, or similar detritus not allowed".
    emit_output(
        progress,
        format!(
            "Clearing extended attributes on {}",
            app_bundle_path.display()
        ),
    );
    let mut xattr_cmd = tool_command("xattr");
    xattr_cmd.arg("-cr").arg(app_bundle_path);
    run_checked(
        &mut xattr_cmd,
        "xattr -cr",
        progress,
        cancel,
        Some(app_bundle_path.to_path_buf()),
        |message, _| ShipError::Sign { message },
    )?;

    let targets = collect_app_sign_targets(app_bundle_path)?;
    for target in &targets {
        if let Some(tok) = cancel {
            tok.check()?;
        }
        emit_output(
            progress,
            format!(
                "Codesigning {} with identity \"{identity}\"",
                target.path.display()
            ),
        );
        let args = build_codesign_args(
            &target.path,
            identity,
            entitlements.as_deref(),
            target.is_native_binary,
        );
        let mut cmd = tool_command("codesign");
        cmd.args(&args);
        run_checked(
            &mut cmd,
            "codesign",
            progress,
            cancel,
            Some(target.path.clone()),
            |message, _| ShipError::Sign { message },
        )?;
    }

    if let Some(ref auth) = signing.notarization {
        if signing.is_ad_hoc() {
            emit_warning(
                progress,
                "Skipping macOS notarization for ad-hoc signing identity \"-\"",
            );
        } else {
            notarize_and_staple_artifact(app_bundle_path, auth, progress, cancel)?;
        }
    }

    Ok(())
}

/// Sign (and optionally notarize + staple) a macOS `.dmg` disk image.
pub(crate) fn sign_and_notarize_dmg(
    dmg_path: &Path,
    signing: &ResolvedMacosSigning,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<(), ShipError> {
    if let Some(tok) = cancel {
        tok.check()?;
    }

    let Some(ref identity) = signing.signing_identity else {
        return Ok(());
    };

    emit_output(
        progress,
        format!(
            "Codesigning {} with identity \"{identity}\"",
            dmg_path.display()
        ),
    );
    let args = build_codesign_args(dmg_path, identity, None, false);
    let mut cmd = tool_command("codesign");
    cmd.args(&args);
    run_checked(
        &mut cmd,
        "codesign",
        progress,
        cancel,
        Some(dmg_path.to_path_buf()),
        |message, _| ShipError::Sign { message },
    )?;

    if let Some(ref auth) = signing.notarization
        && !signing.is_ad_hoc()
    {
        notarize_and_staple_artifact(dmg_path, auth, progress, cancel)?;
    }

    Ok(())
}

/// Submit a `.app` (zipped via `ditto`) or `.dmg` to Apple's notarization
/// service (`xcrun notarytool submit --wait`) and staple the ticket on success.
fn notarize_and_staple_artifact(
    artifact_path: &Path,
    auth: &MacosNotarization,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<(), ShipError> {
    if let Some(tok) = cancel {
        tok.check()?;
    }

    let _zip_guard: Option<TempZipGuard>;
    let submit_path = if artifact_path.is_dir() {
        let stem = artifact_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("app");
        let guard = TempZipGuard::create(stem)?;
        emit_output(
            progress,
            format!("Archiving {} for notarization", artifact_path.display()),
        );
        let mut ditto = tool_command("ditto");
        ditto
            .args(["-c", "-k", "--keepParent", "--sequesterRsrc"])
            .arg(artifact_path)
            .arg(&guard.zip_path);
        run_checked(
            &mut ditto,
            "ditto",
            progress,
            cancel,
            Some(artifact_path.to_path_buf()),
            |message, _| ShipError::Sign { message },
        )?;
        let path = guard.zip_path.clone();
        _zip_guard = Some(guard);
        path
    } else {
        _zip_guard = None;
        artifact_path.to_path_buf()
    };

    emit_output(
        progress,
        format!(
            "Notarizing {} with xcrun notarytool",
            artifact_path.display()
        ),
    );

    let submit_args = build_notarytool_submit_args(&submit_path, auth);
    let mut submit_cmd = tool_command("xcrun");
    submit_cmd.args(&submit_args);
    let (success, stdout, stderr) = run_capturing_stdout(&mut submit_cmd, cancel)?;

    if !success && stdout.trim().is_empty() {
        return Err(ShipError::Sign {
            message: if stderr.trim().is_empty() {
                "xcrun notarytool submit failed".into()
            } else {
                format!("xcrun notarytool submit failed:\n{}", stderr.trim())
            },
        });
    }

    let parsed = parse_notarytool_output(&stdout)?;
    let summary = format!(
        "status {} for id {} ({})",
        parsed.status, parsed.id, parsed.message
    );

    if parsed.status != "Accepted" {
        let log_args = build_notarytool_log_args(&parsed.id, auth);
        let mut log_cmd = tool_command("xcrun");
        log_cmd.args(&log_args);
        let log_detail = run_capturing_stdout(&mut log_cmd, cancel)
            .ok()
            .filter(|(ok, out, _)| *ok && !out.trim().is_empty())
            .map(|(_, out, _)| format!("\nNotarization log:\n{out}"))
            .unwrap_or_default();
        return Err(ShipError::Sign {
            message: format!("notarization rejected: {summary}{log_detail}"),
        });
    }

    emit_output(progress, format!("Notarization accepted: {summary}"));

    emit_output(
        progress,
        format!(
            "Stapling notarization ticket to {}",
            artifact_path.display()
        ),
    );
    let staple_args = build_stapler_args(artifact_path);
    let mut staple_cmd = tool_command("xcrun");
    staple_cmd.args(&staple_args);
    match run_streaming(
        &mut staple_cmd,
        progress,
        cancel,
        None,
        Some(artifact_path.to_path_buf()),
    )? {
        RunOutcome::Cancelled => Err(ShipError::Cancelled),
        RunOutcome::TimedOut => Err(ShipError::Sign {
            message: "xcrun stapler staple timed out".into(),
        }),
        RunOutcome::Exited(outcome) if !outcome.success => Err(ShipError::Sign {
            message: if outcome.stderr_tail.is_empty() {
                "xcrun stapler staple failed".into()
            } else {
                format!("xcrun stapler staple failed:\n{}", outcome.stderr_tail)
            },
        }),
        RunOutcome::Exited(_) => Ok(()),
    }
}

/// Spawn `cmd`, wait cooperatively honoring `cancel`, and return `(success, stdout, stderr)`.
fn run_capturing_stdout(
    cmd: &mut Command,
    cancel: Option<&CancelToken>,
) -> Result<(bool, String, String), ShipError> {
    if cancel.is_some_and(CancelToken::is_cancelled) {
        return Err(ShipError::Cancelled);
    }

    suppress_console_window(cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|source| ShipError::Io { path: None, source })?;

    let stdout_handle = child.stdout.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    });
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    });

    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = stdout_handle
                    .and_then(|h| h.join().ok())
                    .unwrap_or_default();
                let stderr = stderr_handle
                    .and_then(|h| h.join().ok())
                    .unwrap_or_default();
                return Ok((status.success(), stdout, stderr));
            }
            Ok(None) => {
                if cancel.is_some_and(CancelToken::is_cancelled) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(ShipError::Cancelled);
                }
                thread::sleep(NOTARY_POLL_INTERVAL);
            }
            Err(source) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ShipError::Io { path: None, source });
            }
        }
    }
}

/// RAII temporary directory holding the PKZip archive submitted to `notarytool`.
struct TempZipGuard {
    dir: PathBuf,
    zip_path: PathBuf,
}

impl TempZipGuard {
    fn create(stem: &str) -> Result<Self, ShipError> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "cargo-ship-notarize-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).map_err(|source| ShipError::Io {
            path: Some(dir.clone()),
            source,
        })?;
        let zip_path = dir.join(format!("{stem}.zip"));
        Ok(Self { dir, zip_path })
    }
}

impl Drop for TempZipGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

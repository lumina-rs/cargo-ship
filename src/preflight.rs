//! Host capability preflight checks.
//!
//! Answers whether the current machine has the OS, Rust targets, and external
//! tools needed to build for a given [`Platform`]. Both `cargo ship doctor`
//! and GUI frontends (such as `lumina-builder`) read [`PreflightReport`] so
//! unavailable targets explain *why* they cannot run before a build starts.

use crate::compile;
use crate::config::{Platform, ShipConfig, env_non_empty};
use crate::tool_env::ToolEnv;
use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;

pub use crate::compile::release_profile_warning;

/// Status of a single environment prerequisite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RequirementStatus {
    /// Prerequisite is present and ready.
    Satisfied,
    /// Required prerequisite is missing; this target cannot be built.
    Missing,
    /// Optional prerequisite is missing; the build can still succeed with reduced capability.
    OptionalMissing,
}

/// One environment check performed by [`preflight`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Requirement {
    /// Short name of the tool, OS, or target (e.g. `"macOS"`, `"lipo"`, `"wasm32-unknown-unknown"`).
    pub name: String,
    /// Whether the prerequisite is satisfied, missing, or optionally missing.
    pub status: RequirementStatus,
    /// Why this prerequisite is needed.
    pub purpose: String,
    /// Actionable remediation hint when missing.
    pub hint: Option<String>,
}

/// Result of checking whether the current host can build for a target platform.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PreflightReport {
    /// Target platform that was checked.
    pub platform: Platform,
    /// `true` when every required prerequisite is satisfied.
    pub buildable: bool,
    /// Detailed list of checked prerequisites, in check order.
    pub requirements: Vec<Requirement>,
}

impl PreflightReport {
    /// Concise one-line reason why this target cannot be built, or `None` if buildable.
    ///
    /// Intended for UI target selectors (e.g. `"Requires macOS"`, `"Install trunk"`).
    pub fn summary_reason(&self) -> Option<String> {
        if self.buildable {
            return None;
        }
        let first = self
            .requirements
            .iter()
            .find(|r| r.status == RequirementStatus::Missing)?;

        if first.purpose.starts_with("Native packaging requires") {
            return Some(format!("Requires {}", first.name));
        }

        Some(match &first.hint {
            Some(hint) => format!("Missing {} ({hint})", first.name),
            None => format!("Missing {}", first.name),
        })
    }

    /// All hard blockers preventing this target from building.
    pub fn missing_required(&self) -> impl Iterator<Item = &Requirement> {
        self.requirements
            .iter()
            .filter(|r| r.status == RequirementStatus::Missing)
    }

    /// Optional tools that are absent (warnings, not blockers).
    pub fn missing_optional(&self) -> impl Iterator<Item = &Requirement> {
        self.requirements
            .iter()
            .filter(|r| r.status == RequirementStatus::OptionalMissing)
    }
}

impl fmt::Display for PreflightReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let header = if self.buildable {
            format!("{}: ready", self.platform.as_str())
        } else {
            let reason = self
                .summary_reason()
                .unwrap_or_else(|| "missing prerequisites".into());
            format!("{}: unavailable ({reason})", self.platform.as_str())
        };
        writeln!(f, "{header}")?;
        for req in &self.requirements {
            let mark = match req.status {
                RequirementStatus::Satisfied => "✓",
                RequirementStatus::Missing => "✗",
                RequirementStatus::OptionalMissing => "!",
            };
            write!(f, "  {mark} {} — {}", req.name, req.purpose)?;
            if req.status != RequirementStatus::Satisfied
                && let Some(ref hint) = req.hint
            {
                write!(f, " [{hint}]")?;
            }
            writeln!(f)?;
        }
        Ok(())
    }
}

/// Abstract host environment probe so preflight logic is pure and unit-testable.
struct HostProbe<'a> {
    host: Platform,
    installed_targets: Option<BTreeSet<String>>,
    has_tool: Box<dyn Fn(&str) -> bool + 'a>,
}

impl HostProbe<'static> {
    fn detect() -> Self {
        let env = crate::tool_env::refresh();
        let installed_targets = query_rustup_targets(&env);
        Self {
            host: Platform::host(),
            installed_targets,
            has_tool: Box::new(move |name| {
                if name == "signtool" {
                    crate::windows::find_signtool().is_some()
                } else {
                    env.which(name).is_some()
                }
            }),
        }
    }
}

fn query_rustup_targets(env: &ToolEnv) -> Option<BTreeSet<String>> {
    let mut cmd = env.command("rustup");
    cmd.args(["target", "list", "--installed"]);
    crate::process::suppress_console_window(&mut cmd);
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Some(
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect(),
    )
}

/// Check whether the current host can build for `platform`.
///
/// Pass `config` when available so optional toggles (such as `universal-binary`,
/// selected formats, signing, or Trunk mode) are factored into the checks.
pub fn preflight(platform: Platform, config: Option<&ShipConfig>) -> PreflightReport {
    let probe = HostProbe::detect();
    evaluate(platform, config, &probe)
}

/// Check all four platforms (`Macos`, `Windows`, `Linux`, `Web`) in one pass,
/// querying `rustup` only once.
pub fn preflight_all(config: Option<&ShipConfig>) -> Vec<PreflightReport> {
    let probe = HostProbe::detect();
    [
        Platform::Macos,
        Platform::Windows,
        Platform::Linux,
        Platform::Web,
    ]
    .into_iter()
    .map(|platform| evaluate(platform, config, &probe))
    .collect()
}

fn evaluate(
    platform: Platform,
    config: Option<&ShipConfig>,
    probe: &HostProbe<'_>,
) -> PreflightReport {
    let mut reqs = Vec::new();

    // 1. Host OS check for native desktop platforms.
    if platform != Platform::Web {
        let os_name = match platform {
            Platform::Macos => "macOS",
            Platform::Windows => "Windows",
            Platform::Linux => "Linux",
            Platform::Web => unreachable!(),
        };
        let host_ok = probe.host == platform;
        reqs.push(Requirement {
            name: os_name.to_string(),
            status: if host_ok {
                RequirementStatus::Satisfied
            } else {
                RequirementStatus::Missing
            },
            purpose: format!("Native packaging requires a {os_name} host"),
            hint: (!host_ok).then(|| format!("Run this build on {os_name}")),
        });
        if !host_ok {
            return PreflightReport {
                platform,
                buildable: false,
                requirements: reqs,
            };
        }
    }

    // 2. Cargo itself.
    reqs.push(tool_req(
        probe,
        "cargo",
        true,
        "Compiles the Rust crate",
        "Install Rust via https://rustup.rs",
    ));

    // 3. Required Rust target triples.
    let universal = config.is_some_and(|c| c.package.universal_binary);
    for triple in compile::target_triples(platform, universal) {
        let found = match &probe.installed_targets {
            Some(set) => set.contains(triple),
            // Without rustup (e.g. distro-packaged rustc), assume the host's
            // single native target is present but cross/wasm targets are not.
            None => platform == probe.host && !(platform == Platform::Macos && universal),
        };
        reqs.push(Requirement {
            name: triple.to_string(),
            status: if found {
                RequirementStatus::Satisfied
            } else {
                RequirementStatus::Missing
            },
            purpose: format!("Rust compilation target for {}", platform.as_str()),
            hint: (!found).then(|| format!("rustup target add {triple}")),
        });
    }

    // 4. Platform-specific tools.
    let formats = requested_formats(platform, config);
    match platform {
        Platform::Macos => check_macos_tools(probe, config, universal, &formats, &mut reqs),
        Platform::Linux => check_linux_tools(probe, &formats, &mut reqs),
        Platform::Windows => check_windows_tools(probe, config, &mut reqs),
        Platform::Web => check_web_tools(probe, config, &mut reqs),
    }

    let buildable = reqs.iter().all(|r| r.status != RequirementStatus::Missing);

    PreflightReport {
        platform,
        buildable,
        requirements: reqs,
    }
}

fn check_macos_tools(
    probe: &HostProbe<'_>,
    config: Option<&ShipConfig>,
    universal: bool,
    formats: &[String],
    reqs: &mut Vec<Requirement>,
) {
    if universal {
        reqs.push(tool_req(
            probe,
            "lipo",
            true,
            "Merges arm64 and x86_64 binaries into a universal binary",
            "xcode-select --install",
        ));
    }
    reqs.push(tool_req(
        probe,
        "iconutil",
        false,
        "Converts generated PNG iconsets to .icns (falls back to PNGs)",
        "xcode-select --install",
    ));
    if formats.is_empty() || formats.iter().any(|f| f.eq_ignore_ascii_case("dmg")) {
        reqs.push(tool_req(
            probe,
            "hdiutil",
            true,
            "Creates macOS .dmg disk images",
            "Included with macOS",
        ));
        if config.is_some_and(crate::macos::has_custom_dmg_layout) {
            reqs.push(tool_req(
                probe,
                "create-dmg",
                false,
                "Applies [macos.dmg] Finder window layout options (falls back to hdiutil)",
                "brew install create-dmg",
            ));
        }
    }
    let wants_signing = config
        .and_then(|c| c.macos.as_ref())
        .is_some_and(|m| m.signing_identity.is_some())
        || env_non_empty("SHIP_MACOS_SIGNING_IDENTITY").is_some();
    if wants_signing {
        reqs.push(tool_req(
            probe,
            "codesign",
            true,
            "Signs the macOS application bundle",
            "xcode-select --install",
        ));
    }
    let wants_notarization = config
        .and_then(|c| c.macos.as_ref())
        .is_some_and(|m| m.apple_id.is_some() || m.api_key_id.is_some())
        || env_non_empty("SHIP_APPLE_ID").is_some()
        || env_non_empty("SHIP_APPLE_API_KEY_ID").is_some();
    if wants_signing && wants_notarization {
        reqs.push(tool_req(
            probe,
            "xcrun",
            true,
            "Submits and staples macOS notarization tickets (notarytool + stapler)",
            "xcode-select --install",
        ));
    }
}

fn check_linux_tools(probe: &HostProbe<'_>, formats: &[String], reqs: &mut Vec<Requirement>) {
    // `.deb` (cargo-packager) and `.rpm` (rpm) are built in pure Rust — no external tools required.
    if formats.iter().any(|f| f.eq_ignore_ascii_case("pacman")) {
        reqs.push(tool_req(
            probe,
            "makepkg",
            true,
            "Builds Arch Linux pacman packages",
            "Install base-devel (Arch Linux)",
        ));
    }
}

fn check_windows_tools(
    probe: &HostProbe<'_>,
    config: Option<&ShipConfig>,
    reqs: &mut Vec<Requirement>,
) {
    // Portable `.exe` needs only `cargo` + the MSVC target. NSIS and WiX
    // installers are auto-downloaded and cached by `cargo-packager` on
    // Windows hosts, so neither `makensis` nor `candle` is required on PATH.
    let signing =
        crate::windows::resolve_signing(config.and_then(|c| c.windows.as_ref()), Path::new("."));
    if signing.uses_signtool() {
        reqs.push(tool_req(
            probe,
            "signtool",
            true,
            "Signs Windows executables and installers",
            "Install the Windows 10/11 SDK or set [windows].sign-command",
        ));
    }
}

fn check_web_tools(
    probe: &HostProbe<'_>,
    config: Option<&ShipConfig>,
    reqs: &mut Vec<Requirement>,
) {
    let use_trunk = config
        .and_then(|c| c.web.as_ref())
        .and_then(|w| w.use_trunk);
    match use_trunk {
        Some(true) => {
            reqs.push(tool_req(
                probe,
                "trunk",
                true,
                "Builds and bundles the WASM web application",
                "cargo install trunk",
            ));
        }
        Some(false) => {
            reqs.push(tool_req(
                probe,
                "wasm-bindgen",
                true,
                "Generates JS bindings for the compiled WASM module",
                "cargo install wasm-bindgen-cli",
            ));
        }
        None => {
            let has_trunk = (probe.has_tool)("trunk");
            let has_bindgen = (probe.has_tool)("wasm-bindgen");
            reqs.push(Requirement {
                name: if has_bindgen && !has_trunk {
                    "wasm-bindgen".into()
                } else {
                    "trunk".into()
                },
                status: if has_trunk || has_bindgen {
                    RequirementStatus::Satisfied
                } else {
                    RequirementStatus::Missing
                },
                purpose: "Bundles the WASM web application (trunk or wasm-bindgen)".into(),
                hint: (!(has_trunk || has_bindgen)).then(|| "cargo install trunk".into()),
            });
        }
    }

    let optimize = config
        .and_then(|c| c.web.as_ref())
        .map(|w| w.optimize)
        .unwrap_or(true);
    if optimize {
        reqs.push(tool_req(
            probe,
            "wasm-opt",
            false,
            "Optimizes WASM binary size (-Oz)",
            "Install binaryen (brew install binaryen / apt install binaryen)",
        ));
    }
}

fn requested_formats(platform: Platform, config: Option<&ShipConfig>) -> Vec<String> {
    let Some(cfg) = config else {
        return Vec::new();
    };
    cfg.formats_for(platform).unwrap_or_default()
}

fn tool_req(
    probe: &HostProbe<'_>,
    tool: &str,
    required: bool,
    purpose: &str,
    hint: &str,
) -> Requirement {
    let found = (probe.has_tool)(tool);
    let status = if found {
        RequirementStatus::Satisfied
    } else if required {
        RequirementStatus::Missing
    } else {
        RequirementStatus::OptionalMissing
    };
    Requirement {
        name: tool.to_string(),
        status,
        purpose: purpose.to_string(),
        hint: (!found).then(|| hint.to_string()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn fake_probe<'a>(host: Platform, targets: &[&str], tools: &'a [&'a str]) -> HostProbe<'a> {
        HostProbe {
            host,
            installed_targets: Some(targets.iter().map(|s| (*s).to_string()).collect()),
            has_tool: Box::new(move |name| tools.contains(&name)),
        }
    }

    #[test]
    fn non_matching_host_reports_unbuildable_with_concise_reason() {
        let probe = fake_probe(Platform::Linux, &["x86_64-unknown-linux-gnu"], &["cargo"]);
        let report = evaluate(Platform::Macos, None, &probe);
        assert!(!report.buildable);
        assert_eq!(report.summary_reason().as_deref(), Some("Requires macOS"));
    }

    #[test]
    fn linux_deb_and_rpm_need_only_cargo_and_target() {
        let triple = compile::target_triple(Platform::Linux);
        let probe = fake_probe(Platform::Linux, &[triple], &["cargo"]);
        for formats in ["[\"deb\"]", "[\"rpm\"]", "[\"deb\", \"rpm\"]"] {
            let cfg: ShipConfig = toml::from_str(&format!(
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nformats = {formats}\n"
            ))
            .unwrap();
            let report = evaluate(Platform::Linux, Some(&cfg), &probe);
            assert!(report.buildable, "{report}");
            assert!(report.summary_reason().is_none());
        }
    }

    #[test]
    fn macos_universal_requires_both_targets_and_lipo() {
        let cfg: ShipConfig = toml::from_str(
            r#"
[package]
name = "demo"
version = "0.1.0"
universal-binary = true
formats = ["app", "dmg"]
"#,
        )
        .unwrap();

        let missing_x86 = fake_probe(
            Platform::Macos,
            &["aarch64-apple-darwin"],
            &["cargo", "lipo", "hdiutil"],
        );
        let r1 = evaluate(Platform::Macos, Some(&cfg), &missing_x86);
        assert!(!r1.buildable);
        assert!(
            r1.missing_required()
                .any(|r| r.name == "x86_64-apple-darwin")
        );

        let complete = fake_probe(
            Platform::Macos,
            &["aarch64-apple-darwin", "x86_64-apple-darwin"],
            &["cargo", "lipo", "hdiutil"],
        );
        let r2 = evaluate(Platform::Macos, Some(&cfg), &complete);
        assert!(r2.buildable, "{r2}");
        // iconutil is optional so its absence doesn't block the build
        assert!(r2.missing_optional().any(|r| r.name == "iconutil"));
    }

    #[test]
    fn web_is_buildable_from_any_host_with_wasm_target_and_trunk() {
        let probe = fake_probe(
            Platform::Linux,
            &["wasm32-unknown-unknown"],
            &["cargo", "trunk"],
        );
        let report = evaluate(Platform::Web, None, &probe);
        assert!(report.buildable, "{report}");
        assert!(report.missing_optional().any(|r| r.name == "wasm-opt"));

        let no_trunk = fake_probe(Platform::Macos, &["wasm32-unknown-unknown"], &["cargo"]);
        let r2 = evaluate(Platform::Web, None, &no_trunk);
        assert!(!r2.buildable);
        assert!(r2.summary_reason().unwrap().contains("trunk"));
    }

    #[test]
    fn windows_portable_exe_and_nsis_need_only_cargo_and_target() {
        let triple = compile::target_triple(Platform::Windows);
        let probe = fake_probe(Platform::Windows, &[triple], &["cargo"]);
        for toml_str in [
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nformats = [\"exe\"]\n",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nformats = [\"nsis\", \"wix\"]\n",
        ] {
            let cfg: ShipConfig = toml::from_str(toml_str).unwrap();
            let report = evaluate(Platform::Windows, Some(&cfg), &probe);
            assert!(report.buildable, "{report}");
            assert!(report.summary_reason().is_none());
        }
    }

    #[test]
    fn windows_signing_requires_signtool_unless_custom_sign_command() {
        let cfg: ShipConfig = toml::from_str(
            r#"
[package]
name = "demo"
version = "0.1.0"

[windows]
formats = ["exe"]
certificate-thumbprint = "ABCDEF"
"#,
        )
        .unwrap();

        let triple = compile::target_triple(Platform::Windows);
        let no_signtool = fake_probe(Platform::Windows, &[triple], &["cargo"]);
        let r1 = evaluate(Platform::Windows, Some(&cfg), &no_signtool);
        assert!(!r1.buildable);
        assert!(r1.missing_required().any(|r| r.name == "signtool"));

        let with_signtool = fake_probe(Platform::Windows, &[triple], &["cargo", "signtool"]);
        let r2 = evaluate(Platform::Windows, Some(&cfg), &with_signtool);
        assert!(r2.buildable, "{r2}");

        let custom_cfg: ShipConfig = toml::from_str(
            r#"
[package]
name = "demo"
version = "0.1.0"

[windows]
formats = ["exe"]
sign-command = "osslsigncode sign %1"
"#,
        )
        .unwrap();
        let r3 = evaluate(Platform::Windows, Some(&custom_cfg), &no_signtool);
        assert!(r3.buildable, "{r3}");
    }
}

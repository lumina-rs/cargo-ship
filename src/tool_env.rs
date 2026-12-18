//! Tool discovery and subprocess environment resolution.
//!
//! Desktop GUI hosts launched outside a terminal (macOS LaunchServices `.app`
//! bundles, Linux `.desktop`/AppImage launchers) inherit a stripped `PATH`
//! (e.g. `/usr/bin:/bin:/usr/sbin:/sbin`) that omits `~/.cargo/bin`, Homebrew,
//! and user-configured tool directories. Because `cargo-ship` is embedded as a
//! library in GUI tools and forbids `unsafe` (so process-global
//! `std::env::set_var` is unavailable in Rust 2024), this module computes an
//! augmented `PATH` (plus `CARGO_HOME`/`RUSTUP_HOME` when set by a login shell)
//! and applies it per-`Command` and per-`which_in` lookup.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::process::Stdio;
#[cfg(unix)]
use std::thread;
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
const ENV_START_MARKER: &str = "__CARGO_SHIP_ENV_START__";
#[cfg(unix)]
const ENV_END_MARKER: &str = "__CARGO_SHIP_ENV_END__";
#[cfg(unix)]
const SHELL_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(unix)]
const SHELL_PROBE_POLL: Duration = Duration::from_millis(10);
#[cfg(unix)]
const SHELL_PROBE_MAX_BYTES: u64 = 256 * 1024;

/// Effective tool-discovery environment passed to external commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolEnv {
    /// Merged `PATH` used for tool lookup and child processes.
    pub(crate) path: OsString,
    /// `CARGO_HOME` recovered from the login shell when unset in this process.
    pub(crate) cargo_home: Option<OsString>,
    /// `RUSTUP_HOME` recovered from the login shell when unset in this process.
    pub(crate) rustup_home: Option<OsString>,
}

/// Values extracted from a Unix login-shell environment probe.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct ShellEnvProbe {
    path: Option<OsString>,
    cargo_home: Option<OsString>,
    rustup_home: Option<OsString>,
}

static CACHED_ENV: OnceLock<Mutex<Option<ToolEnv>>> = OnceLock::new();

fn cache_slot() -> &'static Mutex<Option<ToolEnv>> {
    CACHED_ENV.get_or_init(|| Mutex::new(None))
}

/// Return the cached [`ToolEnv`], computing it on first use.
pub(crate) fn current() -> ToolEnv {
    let slot = cache_slot();
    if let Ok(guard) = slot.lock()
        && let Some(ref env) = *guard
    {
        return env.clone();
    }

    let resolved = ToolEnv::resolve();
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(resolved.clone());
    }
    resolved
}

/// Re-resolve [`ToolEnv`] and update the cache.
///
/// Called by preflight so clicking "Re-check" in a GUI after installing Rust
/// or Homebrew tools picks up newly configured paths without restarting the app.
pub(crate) fn refresh() -> ToolEnv {
    let resolved = ToolEnv::resolve();
    if let Ok(mut guard) = cache_slot().lock() {
        *guard = Some(resolved.clone());
    }
    resolved
}

/// Locate an executable by name using the cached [`ToolEnv`].
pub(crate) fn which_tool(tool: &str) -> Option<PathBuf> {
    current().which(tool)
}

/// Construct a [`Command`] configured with the cached [`ToolEnv`].
pub(crate) fn tool_command(program: impl AsRef<OsStr>) -> Command {
    current().command(program)
}

impl ToolEnv {
    /// Resolve the effective tool environment for the current host process.
    fn resolve() -> Self {
        let inherited_path = non_empty_env("PATH");
        let inherited_cargo_home = non_empty_env("CARGO_HOME");
        let inherited_rustup_home = non_empty_env("RUSTUP_HOME");
        let home = user_home_dir();

        let cwd = current_dir_fallback();
        let cargo_in_inherited = inherited_path
            .as_deref()
            .is_some_and(|p| which::which_in("cargo", Some(p), &cwd).is_ok());

        // Fast path: CLI / terminal / CI launches already have `cargo` on PATH.
        // Skip spawning a login shell and keep the caller's exact PATH order.
        let probe = if cargo_in_inherited {
            None
        } else {
            probe_login_shell_env()
        };

        Self::assemble(
            inherited_path.as_deref(),
            inherited_cargo_home.as_deref(),
            inherited_rustup_home.as_deref(),
            home.as_deref(),
            probe,
        )
    }

    /// Pure assembly helper combining inherited env, optional login-shell probe,
    /// and standard platform fallback directories.
    fn assemble(
        inherited_path: Option<&OsStr>,
        inherited_cargo_home: Option<&OsStr>,
        inherited_rustup_home: Option<&OsStr>,
        home: Option<&OsStr>,
        probe: Option<ShellEnvProbe>,
    ) -> Self {
        let probe_path = probe.as_ref().and_then(|p| p.path.as_deref());
        let probe_cargo_home = probe.as_ref().and_then(|p| p.cargo_home.as_deref());
        let probe_rustup_home = probe.as_ref().and_then(|p| p.rustup_home.as_deref());

        let effective_cargo_home = inherited_cargo_home.or(probe_cargo_home);
        let fallbacks = fallback_bin_dirs(effective_cargo_home, home);

        // When a login shell was probed (meaning inherited PATH lacked `cargo`),
        // honor the login shell's ordering first so user-installed tools
        // (Homebrew, Nix, mise, rustup) take precedence over `/usr/bin`.
        let (primary, secondary) = if probe_path.is_some() {
            (probe_path, inherited_path)
        } else {
            (inherited_path, None)
        };

        let path = merge_paths(primary, secondary, &fallbacks);

        Self {
            path,
            cargo_home: if inherited_cargo_home.is_none() {
                probe_cargo_home.map(OsStr::to_os_string)
            } else {
                None
            },
            rustup_home: if inherited_rustup_home.is_none() {
                probe_rustup_home.map(OsStr::to_os_string)
            } else {
                None
            },
        }
    }

    /// Locate `tool` inside this environment's `PATH`.
    pub(crate) fn which(&self, tool: &str) -> Option<PathBuf> {
        let cwd = current_dir_fallback();
        which::which_in(tool, Some(&self.path), cwd).ok()
    }

    /// Build a [`Command`] whose executable is resolved against this
    /// environment's `PATH` (when `program` is a bare name) and whose child
    /// environment receives the merged `PATH`, `CARGO_HOME`, and `RUSTUP_HOME`.
    pub(crate) fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let program_ref = program.as_ref();
        let resolved = resolve_program(program_ref, &self.path);
        let mut cmd = Command::new(resolved);
        self.apply_to(&mut cmd);
        cmd
    }

    /// Apply this environment's `PATH`, `CARGO_HOME`, and `RUSTUP_HOME` to `cmd`.
    pub(crate) fn apply_to(&self, cmd: &mut Command) {
        if !self.path.is_empty() {
            cmd.env("PATH", &self.path);
        }
        if let Some(ref cargo_home) = self.cargo_home {
            cmd.env("CARGO_HOME", cargo_home);
        }
        if let Some(ref rustup_home) = self.rustup_home {
            cmd.env("RUSTUP_HOME", rustup_home);
        }
    }
}

fn non_empty_env(key: &str) -> Option<OsString> {
    std::env::var_os(key).filter(|v| !v.is_empty())
}

fn current_dir_fallback() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn user_home_dir() -> Option<OsString> {
    #[cfg(windows)]
    {
        non_empty_env("USERPROFILE").or_else(|| non_empty_env("HOME"))
    }
    #[cfg(not(windows))]
    {
        non_empty_env("HOME")
    }
}

/// Resolve a bare executable name against `path` so spawning does not rely on
/// the parent process's stripped `PATH`. Explicit paths (containing a directory
/// separator) are returned unchanged.
fn resolve_program(program: &OsStr, path: &OsStr) -> OsString {
    if is_bare_program_name(program)
        && let Ok(found) = which::which_in(program, Some(path), current_dir_fallback())
    {
        return found.into_os_string();
    }
    program.to_os_string()
}

fn is_bare_program_name(program: &OsStr) -> bool {
    let mut components = Path::new(program).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

/// Standard user and package-manager binary directories appended as fallbacks.
fn fallback_bin_dirs(cargo_home: Option<&OsStr>, home: Option<&OsStr>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(ch) = cargo_home
        && !ch.is_empty()
    {
        dirs.push(PathBuf::from(ch).join("bin"));
    }
    if let Some(h) = home
        && !h.is_empty()
    {
        dirs.push(PathBuf::from(h).join(".cargo").join("bin"));
    }

    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/opt/homebrew/sbin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        dirs.push(PathBuf::from("/usr/local/bin"));
    }

    #[cfg(unix)]
    if let Some(h) = home
        && !h.is_empty()
    {
        dirs.push(PathBuf::from(h).join(".local").join("bin"));
    }

    dirs
}

/// Merge `primary`, `secondary`, and `fallbacks` into a deduplicated `PATH`,
/// preserving first-seen order.
fn merge_paths(
    primary: Option<&OsStr>,
    secondary: Option<&OsStr>,
    fallbacks: &[PathBuf],
) -> OsString {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut ordered: Vec<PathBuf> = Vec::new();

    let mut push_unique = |dir: PathBuf| {
        if !dir.as_os_str().is_empty() && seen.insert(dir.clone()) {
            ordered.push(dir);
        }
    };

    if let Some(p) = primary {
        for dir in std::env::split_paths(p) {
            push_unique(dir);
        }
    }
    if let Some(s) = secondary {
        for dir in std::env::split_paths(s) {
            push_unique(dir);
        }
    }
    for dir in fallbacks {
        push_unique(dir.clone());
    }

    if let Ok(joined) = std::env::join_paths(&ordered) {
        return joined;
    }

    // Fallback if a single unusual entry contains a platform PATH separator:
    // drop only offending entries so valid tool directories remain usable.
    let safe: Vec<PathBuf> = ordered
        .into_iter()
        .filter(|dir| std::env::join_paths(std::iter::once(dir)).is_ok())
        .collect();
    std::env::join_paths(&safe).unwrap_or_else(|_| {
        primary
            .or(secondary)
            .map(OsStr::to_os_string)
            .unwrap_or_default()
    })
}

/// Probe the user's non-interactive login shell for `PATH`, `CARGO_HOME`, and
/// `RUSTUP_HOME`. Returns `None` on non-Unix platforms, shell errors, or timeout.
#[cfg(unix)]
fn probe_login_shell_env() -> Option<ShellEnvProbe> {
    let shell = default_login_shell();
    probe_shell_binary(&shell, SHELL_PROBE_TIMEOUT)
}

#[cfg(not(unix))]
fn probe_login_shell_env() -> Option<ShellEnvProbe> {
    None
}

#[cfg(unix)]
fn default_login_shell() -> PathBuf {
    if let Some(shell) = non_empty_env("SHELL") {
        let p = PathBuf::from(shell);
        if p.is_file() {
            return p;
        }
    }
    #[cfg(target_os = "macos")]
    {
        let zsh = PathBuf::from("/bin/zsh");
        if zsh.is_file() {
            return zsh;
        }
    }
    PathBuf::from("/bin/sh")
}

#[cfg(unix)]
fn probe_shell_binary(shell: &Path, timeout: Duration) -> Option<ShellEnvProbe> {
    let env_bin = if Path::new("/usr/bin/env").is_file() {
        "/usr/bin/env"
    } else {
        "env"
    };
    let script = format!("echo {ENV_START_MARKER}; {env_bin}; echo {ENV_END_MARKER}");

    let mut cmd = Command::new(shell);
    cmd.args(["-l", "-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = cmd.spawn().ok()?;
    let stdout_pipe = child.stdout.take()?;

    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe
            .take(SHELL_PROBE_MAX_BYTES)
            .read_to_end(&mut buf);
        buf
    });

    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let bytes = reader.join().ok()?;
                let text = String::from_utf8_lossy(&bytes);
                return parse_env_probe(&text);
            }
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(SHELL_PROBE_POLL);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Extract `PATH`, `CARGO_HOME`, and `RUSTUP_HOME` from the sentinel-framed
/// `env` output produced by [`probe_shell_binary`].
#[cfg(any(unix, test))]
fn parse_env_probe(output: &str) -> Option<ShellEnvProbe> {
    #[cfg(not(unix))]
    const ENV_START_MARKER: &str = "__CARGO_SHIP_ENV_START__";
    #[cfg(not(unix))]
    const ENV_END_MARKER: &str = "__CARGO_SHIP_ENV_END__";

    let mut in_block = false;
    let mut found_end = false;
    let mut probe = ShellEnvProbe::default();

    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        if !in_block {
            if line == ENV_START_MARKER {
                in_block = true;
            }
            continue;
        }
        if line == ENV_END_MARKER {
            found_end = true;
            break;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        match key {
            "PATH" => probe.path = Some(OsString::from(value)),
            "CARGO_HOME" => probe.cargo_home = Some(OsString::from(value)),
            "RUSTUP_HOME" => probe.rustup_home = Some(OsString::from(value)),
            _ => {}
        }
    }

    if !in_block || !found_end {
        return None;
    }

    (probe.path.is_some() || probe.cargo_home.is_some() || probe.rustup_home.is_some())
        .then_some(probe)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn merge_paths_deduplicates_and_preserves_order() {
        let primary = std::env::join_paths([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/opt/homebrew/bin"),
        ])
        .unwrap();
        let secondary =
            std::env::join_paths([PathBuf::from("/usr/bin"), PathBuf::from("/bin")]).unwrap();
        let fallbacks = vec![
            PathBuf::from("/Users/dev/.cargo/bin"),
            PathBuf::from("/opt/homebrew/bin"),
        ];

        let merged = merge_paths(Some(&primary), Some(&secondary), &fallbacks);
        let parts: Vec<PathBuf> = std::env::split_paths(&merged).collect();
        assert_eq!(
            parts,
            vec![
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/bin"),
                PathBuf::from("/Users/dev/.cargo/bin"),
            ]
        );
    }

    #[test]
    fn assemble_prefers_login_shell_order_and_fills_missing_homes() {
        let inherited =
            std::env::join_paths([PathBuf::from("/usr/bin"), PathBuf::from("/bin")]).unwrap();
        let shell_path = std::env::join_paths([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/custom/cargo/bin"),
            PathBuf::from("/usr/bin"),
        ])
        .unwrap();

        let env = ToolEnv::assemble(
            Some(&inherited),
            None,
            None,
            Some(OsStr::new("/Users/dev")),
            Some(ShellEnvProbe {
                path: Some(shell_path),
                cargo_home: Some(OsString::from("/custom/cargo")),
                rustup_home: Some(OsString::from("/custom/rustup")),
            }),
        );

        let parts: Vec<PathBuf> = std::env::split_paths(&env.path).collect();
        assert_eq!(parts[0], PathBuf::from("/opt/homebrew/bin"));
        assert_eq!(parts[1], PathBuf::from("/custom/cargo/bin"));
        assert!(parts.contains(&PathBuf::from("/bin")));
        assert!(parts.contains(&PathBuf::from("/Users/dev/.cargo/bin")));
        assert_eq!(env.cargo_home.as_deref(), Some(OsStr::new("/custom/cargo")));
        assert_eq!(
            env.rustup_home.as_deref(),
            Some(OsStr::new("/custom/rustup"))
        );
    }

    #[test]
    fn assemble_never_overrides_inherited_cargo_or_rustup_home() {
        let inherited = std::env::join_paths([PathBuf::from("/usr/bin")]).unwrap();
        let env = ToolEnv::assemble(
            Some(&inherited),
            Some(OsStr::new("/explicit/cargo")),
            Some(OsStr::new("/explicit/rustup")),
            Some(OsStr::new("/Users/dev")),
            Some(ShellEnvProbe {
                path: Some(OsString::from("/other/bin")),
                cargo_home: Some(OsString::from("/shell/cargo")),
                rustup_home: Some(OsString::from("/shell/rustup")),
            }),
        );

        assert_eq!(env.cargo_home, None);
        assert_eq!(env.rustup_home, None);
        let parts: Vec<PathBuf> = std::env::split_paths(&env.path).collect();
        assert!(parts.contains(&PathBuf::from("/explicit/cargo/bin")));
    }

    #[test]
    fn assemble_without_probe_keeps_inherited_first_and_appends_fallbacks() {
        let inherited =
            std::env::join_paths([PathBuf::from("/my/custom/bin"), PathBuf::from("/usr/bin")])
                .unwrap();
        let env = ToolEnv::assemble(
            Some(&inherited),
            None,
            None,
            Some(OsStr::new("/Users/dev")),
            None,
        );

        let parts: Vec<PathBuf> = std::env::split_paths(&env.path).collect();
        assert_eq!(parts[0], PathBuf::from("/my/custom/bin"));
        assert_eq!(parts[1], PathBuf::from("/usr/bin"));
        assert!(parts.contains(&PathBuf::from("/Users/dev/.cargo/bin")));
    }

    #[test]
    fn parse_env_probe_ignores_profile_noise_outside_markers() {
        let raw = "\
Welcome to zsh!\n\
PATH=/should/be/ignored\n\
__CARGO_SHIP_ENV_START__\n\
USER=dev\n\
PATH=/opt/homebrew/bin:/Users/dev/.cargo/bin:/usr/bin\n\
CARGO_HOME=/Users/dev/.local/share/cargo\n\
RUSTUP_HOME=\n\
__CARGO_SHIP_ENV_END__\n\
Goodbye banner\n\
CARGO_HOME=/ignored/after\n";

        let probe = parse_env_probe(raw).expect("valid marker block");
        assert_eq!(
            probe.path.as_deref(),
            Some(OsStr::new(
                "/opt/homebrew/bin:/Users/dev/.cargo/bin:/usr/bin"
            ))
        );
        assert_eq!(
            probe.cargo_home.as_deref(),
            Some(OsStr::new("/Users/dev/.local/share/cargo"))
        );
        assert_eq!(probe.rustup_home, None);
    }

    #[test]
    fn parse_env_probe_rejects_incomplete_marker_block() {
        assert!(parse_env_probe("PATH=/usr/bin\n").is_none());
        assert!(parse_env_probe("__CARGO_SHIP_ENV_START__\nPATH=/usr/bin\n").is_none());
    }

    #[test]
    fn bare_program_name_detection() {
        assert!(is_bare_program_name(OsStr::new("cargo")));
        assert!(is_bare_program_name(OsStr::new("wasm-opt")));
        assert!(!is_bare_program_name(OsStr::new("/usr/bin/cargo")));
        assert!(!is_bare_program_name(OsStr::new("./cargo")));
        assert!(!is_bare_program_name(OsStr::new("bin/cargo")));
    }

    #[test]
    #[cfg(unix)]
    fn tool_env_discovers_and_executes_tool_outside_parent_path() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();

        let helper = bin_dir.join("cargo-ship-fake-child");
        std::fs::write(&helper, "#!/bin/sh\necho child-ok\n").unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();

        let tool = bin_dir.join("cargo-ship-fake-tool");
        std::fs::write(
            &tool,
            "#!/bin/sh\necho \"CARGO_HOME=$CARGO_HOME\"\ncargo-ship-fake-child\n",
        )
        .unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();

        let path =
            std::env::join_paths([&bin_dir, &PathBuf::from("/bin"), &PathBuf::from("/usr/bin")])
                .unwrap();
        let env = ToolEnv {
            path,
            cargo_home: Some(OsString::from("/tmp/fake-cargo-home")),
            rustup_home: None,
        };

        assert_eq!(env.which("cargo-ship-fake-tool"), Some(tool));

        let output = env.command("cargo-ship-fake-tool").output().unwrap();
        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("CARGO_HOME=/tmp/fake-cargo-home"));
        assert!(stdout.contains("child-ok"));
    }

    #[test]
    #[cfg(unix)]
    fn probe_shell_binary_recovers_env_and_respects_timeout() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();

        // Fake shell that prints banner noise before executing `-c` script.
        let ok_shell = dir.path().join("fake-shell");
        std::fs::write(
            &ok_shell,
            "#!/bin/sh\n\
             echo 'noisy profile banner'\n\
             export PATH=\"/fake/cargo/bin:/usr/bin:/bin\"\n\
             export CARGO_HOME=\"/fake/cargo\"\n\
             shift 2\n\
             eval \"$1\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&ok_shell, std::fs::Permissions::from_mode(0o755)).unwrap();

        let probe = probe_shell_binary(&ok_shell, Duration::from_secs(2))
            .expect("probe should parse env from fake login shell");
        assert_eq!(
            probe.path.as_deref(),
            Some(OsStr::new("/fake/cargo/bin:/usr/bin:/bin"))
        );
        assert_eq!(probe.cargo_home.as_deref(), Some(OsStr::new("/fake/cargo")));

        // Hanging shell must be killed cleanly within the timeout.
        let slow_shell = dir.path().join("hanging-shell");
        std::fs::write(&slow_shell, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&slow_shell, std::fs::Permissions::from_mode(0o755)).unwrap();

        let started = Instant::now();
        let timed_out = probe_shell_binary(&slow_shell, Duration::from_millis(120));
        assert!(timed_out.is_none());
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "hanging login shell was not killed promptly: {:?}",
            started.elapsed()
        );
    }
}

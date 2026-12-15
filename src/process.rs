//! Streaming subprocess execution and cooperative cancellation.
//!
//! All long-running external commands (`cargo build`, `lipo`, `iconutil`,
//! pipeline hooks) run through [`run_streaming`] so their stdout/stderr reach
//! [`PipelineEvent::Output`] live and respond promptly to a [`CancelToken`].

use crate::error::ShipError;
use crate::pipeline::PipelineEvent;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Shared progress callback signature used across pipeline stages.
pub type ProgressCallback = Arc<dyn Fn(PipelineEvent) + Send + Sync>;

/// Emit a non-error progress output line if a callback is registered.
pub(crate) fn emit_output(progress: &Option<ProgressCallback>, msg: impl Into<String>) {
    if let Some(cb) = progress {
        cb(PipelineEvent::Output {
            line: msg.into(),
            is_stderr: false,
        });
    }
}

/// Emit a non-fatal warning event if a callback is registered.
pub(crate) fn emit_warning(progress: &Option<ProgressCallback>, msg: impl Into<String>) {
    if let Some(cb) = progress {
        cb(PipelineEvent::Warning {
            message: msg.into(),
        });
    }
}

/// Poll interval while waiting for a child process and checking cancellation.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Maximum number of trailing stderr lines retained in [`ProcessOutcome::stderr_tail`].
const STDERR_TAIL_LIMIT: usize = 20;

/// Windows process creation flag preventing a console window from opening when
/// a GUI-subsystem host (such as `lumina-builder`) spawns CLI tools (`cargo`,
/// `rustup`, `signtool`, hooks).
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Configure `cmd` so spawning it from a GUI-subsystem host on Windows does
/// not flash a transient console window. No-op on non-Windows targets.
pub(crate) fn suppress_console_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Cooperative cancellation handle shared between a caller and a running pipeline.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    /// Create a new uncancelled token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Request cancellation. Idempotent and safe to call from any thread.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Returns `true` once [`cancel`](Self::cancel) has been called.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Return `Err(ShipError::Cancelled)` if cancellation has been requested.
    pub fn check(&self) -> Result<(), ShipError> {
        if self.is_cancelled() {
            Err(ShipError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Completed process exit details.
#[derive(Debug, Clone)]
pub(crate) struct ProcessOutcome {
    /// Exit code, if the process terminated normally.
    pub(crate) exit_code: Option<i32>,
    /// Whether the process exited with status 0.
    pub(crate) success: bool,
    /// Trailing lines captured from stderr, joined by `\n`.
    pub(crate) stderr_tail: String,
}

/// Outcome of running a subprocess through [`run_streaming`].
#[derive(Debug, Clone)]
pub(crate) enum RunOutcome {
    /// Process ran to completion.
    Exited(ProcessOutcome),
    /// Process was killed because the [`CancelToken`] fired.
    Cancelled,
    /// Process was killed because it exceeded the configured timeout.
    TimedOut,
}

/// Spawn `cmd` with piped stdout/stderr, streaming every line to `progress`
/// as it arrives while polling `cancel` and `timeout`.
pub(crate) fn run_streaming(
    cmd: &mut Command,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
    timeout: Option<Duration>,
    io_path: Option<PathBuf>,
) -> Result<RunOutcome, ShipError> {
    if cancel.is_some_and(CancelToken::is_cancelled) {
        return Ok(RunOutcome::Cancelled);
    }

    suppress_console_window(cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| ShipError::Io {
        path: io_path.clone(),
        source: e,
    })?;

    let stdout_handle = child
        .stdout
        .take()
        .map(|pipe| spawn_pipe_reader(pipe, false, progress.clone(), false));
    let stderr_handle = child
        .stderr
        .take()
        .map(|pipe| spawn_pipe_reader(pipe, true, progress.clone(), true));

    let started = Instant::now();

    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // Join reader threads only on normal exit so every emitted line
                // reaches `progress` before we return.
                if let Some(h) = stdout_handle {
                    let _ = h.join();
                }
                let stderr_tail = stderr_handle
                    .and_then(|h| h.join().ok())
                    .map(|lines| lines.into_iter().collect::<Vec<_>>().join("\n"))
                    .unwrap_or_default();

                return Ok(RunOutcome::Exited(ProcessOutcome {
                    exit_code: status.code(),
                    success: status.success(),
                    stderr_tail,
                }));
            }
            Ok(None) => {
                if cancel.is_some_and(CancelToken::is_cancelled) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(RunOutcome::Cancelled);
                }
                if timeout.is_some_and(|limit| started.elapsed() >= limit) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(RunOutcome::TimedOut);
                }
                thread::sleep(POLL_INTERVAL);
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ShipError::Io {
                    path: io_path,
                    source: e,
                });
            }
        }
    }
}

/// Run `cmd` via [`run_streaming`] and map cancellation, timeouts, and non-zero
/// exits into [`ShipError`].
///
/// `label` identifies the command in error messages (e.g. `"lipo -create"`).
/// `make_err` constructs the stage-appropriate [`ShipError`] variant from the
/// formatted message and optional process exit code.
pub(crate) fn run_checked<F>(
    cmd: &mut Command,
    label: &str,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
    io_path: Option<PathBuf>,
    make_err: F,
) -> Result<(), ShipError>
where
    F: FnOnce(String, Option<i32>) -> ShipError,
{
    match run_streaming(cmd, progress, cancel, None, io_path)? {
        RunOutcome::Cancelled => Err(ShipError::Cancelled),
        RunOutcome::TimedOut => Err(make_err(format!("{label} timed out"), None)),
        RunOutcome::Exited(outcome) if !outcome.success => {
            let message = if outcome.stderr_tail.is_empty() {
                match outcome.exit_code {
                    Some(code) => format!("{label} failed (exit code {code})"),
                    None => format!("{label} failed"),
                }
            } else {
                format!("{label} failed:\n{}", outcome.stderr_tail)
            };
            Err(make_err(message, outcome.exit_code))
        }
        RunOutcome::Exited(_) => Ok(()),
    }
}

fn spawn_pipe_reader<R: Read + Send + 'static>(
    pipe: R,
    is_stderr: bool,
    progress: Option<ProgressCallback>,
    keep_tail: bool,
) -> JoinHandle<VecDeque<String>> {
    thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        let mut buf = Vec::new();
        let mut tail = VecDeque::new();

        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    while matches!(buf.last(), Some(b'\n' | b'\r')) {
                        buf.pop();
                    }
                    let line = String::from_utf8_lossy(&buf).into_owned();
                    if keep_tail {
                        if tail.len() == STDERR_TAIL_LIMIT {
                            tail.pop_front();
                        }
                        tail.push_back(line.clone());
                    }
                    if let Some(ref cb) = progress {
                        cb(PipelineEvent::Output { line, is_stderr });
                    }
                }
                Err(_) => break,
            }
        }

        tail
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn shell_cmd(script: &str) -> Command {
        if cfg!(target_os = "windows") {
            let mut c = Command::new("cmd");
            c.args(["/C", script]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", script]);
            c
        }
    }

    #[test]
    fn streams_stdout_and_stderr_lines() {
        let captured: Arc<Mutex<Vec<(String, bool)>>> = Arc::new(Mutex::new(Vec::new()));
        let cb_buf = Arc::clone(&captured);
        let progress: Option<ProgressCallback> = Some(Arc::new(move |ev| {
            if let PipelineEvent::Output { line, is_stderr } = ev {
                cb_buf.lock().unwrap().push((line, is_stderr));
            }
        }));

        let mut cmd = if cfg!(target_os = "windows") {
            shell_cmd("echo out-line & echo err-line 1>&2")
        } else {
            shell_cmd("echo out-line; echo err-line >&2")
        };

        let outcome = run_streaming(&mut cmd, &progress, None, None, None).unwrap();
        let RunOutcome::Exited(proc_out) = outcome else {
            panic!("expected Exited, got {outcome:?}");
        };
        assert!(proc_out.success);
        assert_eq!(proc_out.exit_code, Some(0));
        assert!(proc_out.stderr_tail.contains("err-line"));

        let events = captured.lock().unwrap();
        assert!(events.iter().any(|(l, err)| l.trim() == "out-line" && !err));
        assert!(events.iter().any(|(l, err)| l.trim() == "err-line" && *err));
    }

    #[test]
    fn pre_cancelled_token_returns_without_spawning() {
        let token = CancelToken::new();
        token.cancel();
        let mut cmd = Command::new("this-binary-does-not-exist-cargo-ship-test");
        let outcome = run_streaming(&mut cmd, &None, Some(&token), None, None).unwrap();
        assert!(matches!(outcome, RunOutcome::Cancelled));
    }

    #[test]
    #[cfg(unix)]
    fn cancel_kills_running_subprocess_promptly() {
        let token = CancelToken::new();
        let cancel_trigger = token.clone();
        let trigger_thread = thread::spawn(move || {
            thread::sleep(Duration::from_millis(80));
            cancel_trigger.cancel();
        });

        let started = Instant::now();
        let mut cmd = shell_cmd("exec sleep 30");
        let outcome = run_streaming(&mut cmd, &None, Some(&token), None, None).unwrap();
        let elapsed = started.elapsed();

        trigger_thread.join().unwrap();
        assert!(matches!(outcome, RunOutcome::Cancelled));
        assert!(
            elapsed < Duration::from_secs(5),
            "cancellation took too long: {elapsed:?}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn timeout_kills_running_subprocess_promptly() {
        let started = Instant::now();
        let mut cmd = shell_cmd("exec sleep 30");
        let outcome = run_streaming(
            &mut cmd,
            &None,
            None,
            Some(Duration::from_millis(100)),
            None,
        )
        .unwrap();
        let elapsed = started.elapsed();

        assert!(matches!(outcome, RunOutcome::TimedOut));
        assert!(
            elapsed < Duration::from_secs(5),
            "timeout took too long: {elapsed:?}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn run_checked_maps_success_failure_and_cancellation() {
        let mut ok_cmd = shell_cmd("true");
        run_checked(&mut ok_cmd, "true", &None, None, None, |message, _| {
            ShipError::Web { message }
        })
        .unwrap();

        let mut err_cmd = shell_cmd("echo boom >&2; exit 7");
        let err = run_checked(
            &mut err_cmd,
            "my-tool",
            &None,
            None,
            None,
            |message, exit_code| ShipError::Compile { message, exit_code },
        )
        .unwrap_err();
        match err {
            ShipError::Compile { message, exit_code } => {
                assert!(message.contains("my-tool failed:\n"));
                assert!(message.contains("boom"));
                assert_eq!(exit_code, Some(7));
            }
            other => panic!("expected Compile error, got {other:?}"),
        }

        let mut quiet_err_cmd = shell_cmd("exit 3");
        let err = run_checked(
            &mut quiet_err_cmd,
            "quiet-tool",
            &None,
            None,
            None,
            |message, _| ShipError::Sign { message },
        )
        .unwrap_err();
        assert!(err.to_string().contains("quiet-tool failed (exit code 3)"));

        let token = CancelToken::new();
        token.cancel();
        let mut cancelled_cmd = Command::new("this-binary-does-not-exist-cargo-ship-test");
        let err = run_checked(
            &mut cancelled_cmd,
            "missing",
            &None,
            Some(&token),
            None,
            |message, _| ShipError::Web { message },
        )
        .unwrap_err();
        assert!(matches!(err, ShipError::Cancelled));
    }
}

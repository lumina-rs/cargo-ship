//! Hook executor — runs user-defined scripts at pipeline stage transitions.

use crate::config::{HookEnv, HookStage, HooksConfig, Platform};
use crate::error::ShipError;
use crate::pipeline::PipelineEvent;
use crate::process::{CancelToken, ProgressCallback, RunOutcome, run_streaming};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// Execute all hooks for a given stage.
///
/// Runs each command sequentially via `sh -c` (Unix) or `cmd /C` (Windows).
/// Aborts on the first non-zero exit code.
pub fn run_hooks(
    hooks_config: &HooksConfig,
    stage: HookStage,
    platform: Platform,
    env: &HookEnv,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
) -> Result<(), ShipError> {
    run_hooks_with_cancel(
        hooks_config,
        stage,
        platform,
        env,
        project_dir,
        progress,
        None,
    )
}

/// Execute all hooks for a given stage with optional cooperative cancellation.
pub fn run_hooks_with_cancel(
    hooks_config: &HooksConfig,
    stage: HookStage,
    platform: Platform,
    env: &HookEnv,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<(), ShipError> {
    let commands = hooks_config.resolve(stage, platform);
    if commands.is_empty() {
        return Ok(());
    }

    let timeout = Duration::from_secs(hooks_config.timeout);

    for cmd in commands {
        if let Some(tok) = cancel {
            tok.check()?;
        }

        if let Some(cb) = progress {
            cb(PipelineEvent::HookStarted {
                hook_stage: stage,
                command: cmd.clone(),
            });
        }

        let (exit_code, stderr_tail) =
            execute_hook(cmd, env, project_dir, timeout, progress, cancel)?;

        if let Some(cb) = progress {
            cb(PipelineEvent::HookCompleted {
                hook_stage: stage,
                command: cmd.clone(),
                exit_code,
            });
        }

        if exit_code != 0 {
            return Err(ShipError::Hook {
                command: cmd.clone(),
                exit_code,
                stderr: (!stderr_tail.is_empty()).then_some(stderr_tail),
            });
        }
    }

    Ok(())
}

/// Execute a single hook command, streaming output live, and return `(exit_code, stderr_tail)`.
fn execute_hook(
    command: &str,
    env: &HookEnv,
    project_dir: &Path,
    timeout: Duration,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<(i32, String), ShipError> {
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", command]);
        c
    };

    cmd.current_dir(project_dir);
    cmd.envs(&env.vars);

    match run_streaming(
        &mut cmd,
        progress,
        cancel,
        Some(timeout),
        Some(project_dir.to_path_buf()),
    )? {
        RunOutcome::Cancelled => Err(ShipError::Cancelled),
        RunOutcome::TimedOut => Err(ShipError::Hook {
            command: command.to_string(),
            exit_code: -1,
            stderr: Some(format!(
                "hook timed out after {} seconds",
                timeout.as_secs()
            )),
        }),
        RunOutcome::Exited(outcome) => Ok((outcome.exit_code.unwrap_or(-1), outcome.stderr_tail)),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::config::ShipConfig;

    #[test]
    fn run_hooks_with_empty_commands() {
        let config: ShipConfig =
            toml::from_str("[package]\nname = \"test\"\nversion = \"0.1.0\"\n").unwrap();
        let env = HookEnv::new(&config, Platform::Macos, "release");
        let result = run_hooks(
            &config.hooks,
            HookStage::PostCompile,
            Platform::Macos,
            &env,
            Path::new("."),
            &None,
        );
        assert!(result.is_ok());
    }

    #[test]
    #[cfg(unix)]
    fn run_hook_success() {
        let env = HookEnv {
            vars: Default::default(),
        };
        let (code, _) = execute_hook(
            "true",
            &env,
            Path::new("."),
            Duration::from_secs(10),
            &None,
            None,
        )
        .unwrap();
        assert_eq!(code, 0);
    }

    #[test]
    #[cfg(unix)]
    fn run_hook_failure() {
        let env = HookEnv {
            vars: Default::default(),
        };
        let (code, _) = execute_hook(
            "false",
            &env,
            Path::new("."),
            Duration::from_secs(10),
            &None,
            None,
        )
        .unwrap();
        assert_ne!(code, 0);
    }

    #[test]
    #[cfg(unix)]
    fn hook_receives_env_vars() {
        let mut env = HookEnv {
            vars: Default::default(),
        };
        env.vars.insert("SHIP_TEST_VAR".into(), "hello".into());
        let (code, _) = execute_hook(
            "test \"$SHIP_TEST_VAR\" = \"hello\"",
            &env,
            Path::new("."),
            Duration::from_secs(10),
            &None,
            None,
        )
        .unwrap();
        assert_eq!(code, 0);
    }

    #[test]
    #[cfg(unix)]
    fn hook_honors_cancel_token() {
        let env = HookEnv {
            vars: Default::default(),
        };
        let token = CancelToken::new();
        token.cancel();
        let err = execute_hook(
            "echo should-not-run",
            &env,
            Path::new("."),
            Duration::from_secs(10),
            &None,
            Some(&token),
        )
        .unwrap_err();
        assert!(matches!(err, ShipError::Cancelled));
    }
}

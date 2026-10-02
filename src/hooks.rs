//! Hook executor — runs user-defined scripts at pipeline stage transitions.

use crate::config::{HookEnv, HookStage, HooksConfig, Platform};
use crate::error::ShipError;
use crate::pipeline::PipelineEvent;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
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
    progress: &Option<Arc<dyn Fn(PipelineEvent) + Send + Sync>>,
) -> Result<(), ShipError> {
    let commands = hooks_config.resolve(stage, platform);
    if commands.is_empty() {
        return Ok(());
    }

    let timeout = Duration::from_secs(hooks_config.timeout);

    for cmd in commands {
        if let Some(cb) = progress {
            cb(PipelineEvent::HookStarted {
                hook_stage: stage,
                command: cmd.clone(),
            });
        }

        let exit_code = execute_hook(cmd, env, project_dir, timeout, progress)?;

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
                stderr: None,
            });
        }
    }

    Ok(())
}

/// Execute a single hook command and return its exit code.
fn execute_hook(
    command: &str,
    env: &HookEnv,
    project_dir: &Path,
    timeout: Duration,
    progress: &Option<Arc<dyn Fn(PipelineEvent) + Send + Sync>>,
) -> Result<i32, ShipError> {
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

    // Capture output for streaming
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    let child = cmd.spawn().map_err(|e| ShipError::Io {
        path: Some(project_dir.to_path_buf()),
        source: e,
    })?;

    // Wait with timeout
    let output = wait_with_timeout(child, timeout, command)?;

    // Stream output lines to progress callback
    if let Some(cb) = progress {
        let stdout = String::from_utf8_lossy(&output.stdout);
        for line in stdout.lines() {
            cb(PipelineEvent::Output {
                line: line.to_string(),
                is_stderr: false,
            });
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        for line in stderr.lines() {
            cb(PipelineEvent::Output {
                line: line.to_string(),
                is_stderr: true,
            });
        }
    }

    Ok(output.status.code().unwrap_or(-1))
}

/// Wait for a child process with a timeout.
fn wait_with_timeout(
    child: std::process::Child,
    timeout: Duration,
    command: &str,
) -> Result<std::process::Output, ShipError> {
    // For simplicity, use wait_with_output with a thread-based timeout.
    // std::process::Child doesn't have native timeout support.
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        let child = child;
        let result = child.wait_with_output();
        let _ = tx.send(result);
    });

    match rx.recv_timeout(timeout) {
        Ok(result) => {
            let _ = handle.join();
            result.map_err(|e| ShipError::Io {
                path: None,
                source: e,
            })
        }
        Err(_) => {
            // Timeout — the thread still owns the child, which will be killed on drop
            Err(ShipError::Hook {
                command: command.to_string(),
                exit_code: -1,
                stderr: Some(format!(
                    "hook timed out after {} seconds",
                    timeout.as_secs()
                )),
            })
        }
    }
}

#[cfg(test)]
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
        let result = execute_hook("true", &env, Path::new("."), Duration::from_secs(10), &None);
        assert_eq!(result.unwrap(), 0);
    }

    #[test]
    #[cfg(unix)]
    fn run_hook_failure() {
        let env = HookEnv {
            vars: Default::default(),
        };
        let result = execute_hook(
            "false",
            &env,
            Path::new("."),
            Duration::from_secs(10),
            &None,
        );
        assert_ne!(result.unwrap(), 0);
    }

    #[test]
    #[cfg(unix)]
    fn hook_receives_env_vars() {
        let mut env = HookEnv {
            vars: Default::default(),
        };
        env.vars.insert("SHIP_TEST_VAR".into(), "hello".into());
        let result = execute_hook(
            "test \"$SHIP_TEST_VAR\" = \"hello\"",
            &env,
            Path::new("."),
            Duration::from_secs(10),
            &None,
        );
        assert_eq!(result.unwrap(), 0);
    }
}

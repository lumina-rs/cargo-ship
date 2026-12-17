//! Public stage, event, output, and dry-run types for [`super::ShipPipeline`].

use crate::config::{HookStage, Platform};
use std::fmt;
use std::path::PathBuf;

/// A named pipeline stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Stage {
    /// `cargo build` (+ universal binary merge on macOS).
    Compile,
    /// Icon generation from source PNG.
    Icons,
    /// Platform bundle creation (via cargo-packager).
    Bundle,
    /// Code signing (codesign / signtool).
    Sign,
    /// Final packaging (DMG / NSIS / deb / AppImage).
    Package,
}

impl Stage {
    /// Returns a fractional progress value (0.0–1.0) for UI progress bars.
    pub fn progress_fraction(self) -> f32 {
        match self {
            Stage::Compile => 0.0,
            Stage::Icons => 0.2,
            Stage::Bundle => 0.4,
            Stage::Sign => 0.7,
            Stage::Package => 0.9,
        }
    }
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Stage::Compile => write!(f, "Compiling"),
            Stage::Icons => write!(f, "Generating icons"),
            Stage::Bundle => write!(f, "Bundling"),
            Stage::Sign => write!(f, "Signing"),
            Stage::Package => write!(f, "Packaging"),
        }
    }
}

/// Events emitted during pipeline execution.
///
/// Consumers (CLI, GUI tools) use these to drive progress indicators,
/// log panels, and status messages.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum PipelineEvent {
    /// A pipeline stage is starting.
    StageStarted {
        /// Which stage is starting.
        stage: Stage,
        /// Human-readable description of what's about to happen.
        message: String,
    },

    /// A pipeline stage completed successfully.
    StageCompleted {
        /// Which stage completed.
        stage: Stage,
    },

    /// A user-defined hook is starting.
    HookStarted {
        /// Which pipeline transition this hook belongs to.
        hook_stage: HookStage,
        /// The command being executed.
        command: String,
    },

    /// A user-defined hook completed.
    HookCompleted {
        /// Which pipeline transition this hook belongs to.
        hook_stage: HookStage,
        /// The command that ran.
        command: String,
        /// Exit code (0 = success).
        exit_code: i32,
    },

    /// Subprocess output (stdout or stderr) from a build step or hook.
    Output {
        /// The line of output.
        line: String,
        /// Whether this came from stderr.
        is_stderr: bool,
    },

    /// A non-fatal warning.
    Warning {
        /// Human-readable warning message.
        message: String,
    },
}

impl fmt::Display for PipelineEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PipelineEvent::StageStarted { stage, .. } => write!(f, "▶ {stage}"),
            PipelineEvent::StageCompleted { stage } => write!(f, "✓ {stage}"),
            PipelineEvent::HookStarted { command, .. } => write!(f, "  hook: {command}"),
            PipelineEvent::HookCompleted {
                command, exit_code, ..
            } => {
                write!(f, "  hook: {command} (exit {exit_code})")
            }
            PipelineEvent::Output { line, is_stderr } => {
                if *is_stderr {
                    write!(f, "  stderr: {line}")
                } else {
                    write!(f, "  {line}")
                }
            }
            PipelineEvent::Warning { message } => write!(f, "  ⚠ {message}"),
        }
    }
}

/// A distributable artifact produced by the pipeline.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PackageOutput {
    /// Absolute path to the artifact on disk.
    pub path: PathBuf,

    /// Human-readable format name (e.g. "dmg", "nsis", "deb", "appimage").
    pub format: String,

    /// Platform this artifact targets.
    pub platform: Platform,

    /// Total size in bytes (for bundle directories such as `.app` or web output,
    /// the recursive sum of regular files inside).
    pub size_bytes: u64,
}

impl fmt::Display for PackageOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let size_mb = self.size_bytes as f64 / 1_048_576.0;
        write!(
            f,
            "{} ({}) — {:.1} MB",
            self.path.display(),
            self.format,
            size_mb
        )
    }
}

/// A single step in the pipeline, as returned by [`super::ShipPipeline::dry_run`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PipelineStep {
    /// Which stage this step belongs to.
    pub stage: Stage,

    /// Human-readable description of what this step does.
    pub description: String,

    /// Hook commands that would run after this stage.
    pub hooks_after: Vec<String>,
}

/// Format the steps returned by [`super::ShipPipeline::dry_run`] for CLI or MCP display.
pub fn format_dry_run(platform: Platform, steps: &[PipelineStep]) -> String {
    let mut lines = vec![format!("Pipeline steps for {}:", platform.as_str())];
    for step in steps {
        lines.push(format!("  {} — {}", step.stage, step.description));
        for hook in &step.hooks_after {
            lines.push(format!("    hook: {hook}"));
        }
    }
    lines.join("\n")
}

//! Error types for cargo-ship.

use std::path::PathBuf;

/// Top-level error type for cargo-ship operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ShipError {
    /// Failed to parse or validate configuration.
    #[error("config error: {message}")]
    Config {
        /// What went wrong.
        message: String,
    },

    /// Failed to compile the project.
    #[error("compilation failed: {message}")]
    Compile {
        /// What went wrong.
        message: String,
        /// Exit code from cargo, if available.
        exit_code: Option<i32>,
    },

    /// Failed to generate icons.
    #[error("icon generation failed: {message}")]
    Icon {
        /// What went wrong.
        message: String,
    },

    /// Failed during bundling (cargo-packager).
    #[error("bundling failed: {message}")]
    Bundle {
        /// What went wrong.
        message: String,
    },

    /// Failed during code signing.
    #[error("signing failed: {message}")]
    Sign {
        /// What went wrong.
        message: String,
    },

    /// A pipeline hook failed.
    #[error("hook failed: `{command}` exited with code {exit_code}")]
    Hook {
        /// The hook command that failed.
        command: String,
        /// Exit code from the hook process.
        exit_code: i32,
        /// Captured stderr, if any.
        stderr: Option<String>,
    },

    /// WASM/web pipeline error.
    #[error("web build failed: {message}")]
    Web {
        /// What went wrong.
        message: String,
    },

    /// A required external tool is not installed.
    #[error("{tool} not found — {hint}")]
    ToolNotFound {
        /// Name of the missing tool.
        tool: String,
        /// Installation hint.
        hint: String,
    },

    /// I/O error (file operations, subprocess spawning).
    #[error("I/O error at {}: {source}", path.as_ref().map(|p| p.display().to_string()).unwrap_or_default())]
    Io {
        /// Path involved, if applicable.
        path: Option<PathBuf>,
        /// Underlying I/O error.
        source: std::io::Error,
    },

    /// The pipeline was cancelled before completion.
    #[error("build cancelled")]
    Cancelled,
}

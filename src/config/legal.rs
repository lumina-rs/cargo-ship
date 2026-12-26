//! Automatic discovery and staging of standard root legal and third-party
//! notice files (`LICENSE*`, `NOTICE*`, `THIRD_PARTY_NOTICES*`).

use crate::config::resolve_project_path;
use crate::error::ShipError;
use crate::process::{ProgressCallback, emit_output};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Standard root legal and third-party notice filenames auto-discovered in a
/// project directory and bundled into distributable artifacts.
///
/// Kept in deterministic ASCII sort order.
pub const STANDARD_LEGAL_NOTICE_FILES: &[&str] = &[
    "LICENSE",
    "LICENSE-APACHE",
    "LICENSE-MIT",
    "LICENSE.md",
    "LICENSE.txt",
    "NOTICE",
    "NOTICE.md",
    "NOTICE.txt",
    "THIRD_PARTY_NOTICES",
    "THIRD_PARTY_NOTICES.md",
    "THIRD_PARTY_NOTICES.txt",
];

/// Discover standard root legal/notice regular files directly inside
/// `project_dir`, returned in deterministic lexicographical order.
///
/// Directories, absent files, and non-matching filenames are skipped. Matching
/// uses exact filenames from `read_dir` so case-insensitive filesystems behave
/// identically to case-sensitive ones.
pub fn discover_legal_notice_files(project_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(project_dir) else {
        return Vec::new();
    };

    let mut matched_names = BTreeSet::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if STANDARD_LEGAL_NOTICE_FILES.contains(&name_str) && entry.path().is_file() {
            matched_names.insert(name_str.to_string());
        }
    }

    matched_names
        .into_iter()
        .map(|name| project_dir.join(name))
        .collect()
}

/// Discover standard root legal/notice files in `project_dir`, excluding any
/// file already covered by `explicit_assets` (`[assets].files`).
pub(crate) fn discover_legal_notice_files_deduped(
    project_dir: &Path,
    explicit_assets: &[String],
) -> Vec<PathBuf> {
    discover_legal_notice_files(project_dir)
        .into_iter()
        .filter(|notice_path| {
            let Some(name) = notice_path.file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            !explicit_assets
                .iter()
                .any(|entry| explicit_asset_covers_notice(entry, name, notice_path, project_dir))
        })
        .collect()
}

/// Copy discovered root legal/notice files from `project_dir` into `dest_dir`.
///
/// When `overwrite` is `false`, existing files in `dest_dir` are left untouched
/// so build tools such as Trunk that already copied a notice file are never
/// clobbered.
pub(crate) fn copy_legal_notice_files(
    project_dir: &Path,
    dest_dir: &Path,
    overwrite: bool,
    progress: &Option<ProgressCallback>,
) -> Result<Vec<PathBuf>, ShipError> {
    let notices = discover_legal_notice_files(project_dir);
    let mut copied = Vec::new();

    for src in notices {
        let Some(name) = src.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let dst = dest_dir.join(name);
        if is_same_file(&src, &dst) {
            continue;
        }
        if !overwrite && dst.exists() {
            continue;
        }
        fs::copy(&src, &dst).map_err(|e| ShipError::Io {
            path: Some(dst.clone()),
            source: e,
        })?;
        emit_output(progress, format!("Bundled legal notice {name}"));
        copied.push(dst);
    }

    Ok(copied)
}

fn explicit_asset_covers_notice(
    entry: &str,
    notice_name: &str,
    notice_path: &Path,
    project_dir: &Path,
) -> bool {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return false;
    }

    let normalized = trimmed.replace('\\', "/");
    let mut stripped = normalized.as_str();
    while let Some(rest) = stripped.strip_prefix("./") {
        stripped = rest;
    }
    let stripped = stripped.trim_end_matches('/');

    // Compare both the full normalized relative path and the final path segment
    // because cargo-packager places single-file resources by basename at the
    // root of the bundle's resources directory.
    if stripped == notice_name || stripped.rsplit('/').next() == Some(notice_name) {
        return true;
    }

    let resolved = resolve_project_path(project_dir, Path::new(trimmed));
    if resolved == notice_path {
        return true;
    }
    is_same_file(&resolved, notice_path)
}

fn is_same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    if let (Ok(ca), Ok(cb)) = (fs::canonicalize(a), fs::canonicalize(b)) {
        return ca == cb;
    }
    false
}

//! Web/WASM compilation and PWA bundle assembly.
//!
//! Supports two build modes for [`Platform::Web`](crate::config::Platform::Web):
//! - [`WebBuildMode::Trunk`]: delegates compilation and asset bundling to
//!   `trunk build --release --dist <out_dir>`.
//! - [`WebBuildMode::Manual`]: runs `cargo build --release --target wasm32-unknown-unknown`,
//!   generates JS glue via `wasm-bindgen --target web`, optionally runs `wasm-opt -Oz`,
//!   and ensures an `index.html` entrypoint exists.
//!
//! After compilation, [`assemble_pwa`] copies generated web icons, writes a
//! `manifest.json`, optionally generates a cache-first service worker (`sw.js`),
//! and returns the recursive bundle size in bytes.

use crate::compile;
use crate::config::{ShipConfig, WebConfig};
use crate::error::ShipError;
use crate::pipeline::PipelineEvent;
use crate::process::{CancelToken, ProgressCallback, RunOutcome, run_streaming};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Target triple used for WebAssembly builds.
pub(crate) const WASM_TARGET_TRIPLE: &str = "wasm32-unknown-unknown";

/// Web icon filenames recognized by [`assemble_pwa`].
const WEB_ICON_NAMES: &[&str] = &["icon-192.png", "icon-512.png", "favicon-32.png"];

/// Strategy used to compile a Rust crate to WebAssembly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebBuildMode {
    /// Delegate compilation and HTML/asset processing to `trunk`.
    Trunk,
    /// Run `cargo build`, `wasm-bindgen`, and optional `wasm-opt` directly.
    Manual,
}

/// Output of the Web/WASM compilation stage.
#[derive(Debug, Clone)]
pub struct WebCompileOutput {
    /// Directory containing the compiled web assets (`.wasm`, `.js`, `index.html`).
    pub dist_dir: PathBuf,
    /// Build mode that produced this bundle.
    pub mode: WebBuildMode,
}

/// Detect whether the project should be built with Trunk or the manual
/// `cargo` + `wasm-bindgen` pipeline.
///
/// Explicit `[web].use-trunk` settings take precedence. When unset, returns
/// [`WebBuildMode::Trunk`] if `project_dir/index.html` exists and contains a
/// `data-trunk` directive (case-insensitive), otherwise [`WebBuildMode::Manual`].
pub fn detect_mode(project_dir: &Path, web: Option<&WebConfig>) -> WebBuildMode {
    if let Some(use_trunk) = web.and_then(|w| w.use_trunk) {
        return if use_trunk {
            WebBuildMode::Trunk
        } else {
            WebBuildMode::Manual
        };
    }

    let index_html = project_dir.join("index.html");
    if let Ok(contents) = fs::read_to_string(&index_html)
        && is_trunk_html(&contents)
    {
        return WebBuildMode::Trunk;
    }

    WebBuildMode::Manual
}

/// Output directory where the Web/WASM distribution bundle is written:
/// `<target-dir>/ship/web`.
pub fn output_dir(project_dir: &Path) -> PathBuf {
    compile::target_dir(project_dir).join("ship").join("web")
}

/// Compile the project for WebAssembly into `<target-dir>/ship/web`.
///
/// Honors cooperative cancellation via `cancel`, streams subprocess stdout/stderr
/// through `progress`, and emits non-fatal warnings when `Cargo.toml` lacks a
/// size-oriented release profile or when `wasm-opt` is unavailable.
pub fn compile_web(
    config: &ShipConfig,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<WebCompileOutput, ShipError> {
    if let Some(tok) = cancel {
        tok.check()?;
    }

    config.validate_build()?;

    // Warn (non-fatally) if Cargo.toml lacks opt-level = "z" or "s" on a
    // non-dev profile.
    if !config.build.is_dev_profile() {
        let profile = config.build.profile_name();
        if let Some(contents) = compile::read_effective_profile_manifest(project_dir, profile)
            && !has_wasm_size_profile(&contents, profile)
        {
            emit_warning(
                progress,
                &format!(
                    "Cargo.toml does not set [profile.{profile}] opt-level = \"z\" or \"s\" — \
                     WASM bundles may be larger than necessary"
                ),
            );
        }
    }

    let mode = detect_mode(project_dir, config.web.as_ref());
    let out_dir = output_dir(project_dir);

    match mode {
        WebBuildMode::Trunk => compile_with_trunk(config, project_dir, &out_dir, progress, cancel)?,
        WebBuildMode::Manual => compile_manual(config, project_dir, &out_dir, progress, cancel)?,
    }

    Ok(WebCompileOutput {
        dist_dir: out_dir,
        mode,
    })
}

/// Assemble PWA metadata and assets inside `dist_dir`.
///
/// Copies any generated web icons (`icon-192.png`, `icon-512.png`, `favicon-32.png`)
/// into `dist_dir`, writes `manifest.json`, optionally generates a cache-first
/// service worker (`sw.js`) when `[web].service-worker = true`, and returns the
/// recursive total size in bytes of all files in `dist_dir`.
pub fn assemble_pwa(
    config: &ShipConfig,
    dist_dir: &Path,
    icon_paths: &[PathBuf],
    progress: &Option<ProgressCallback>,
) -> Result<u64, ShipError> {
    fs::create_dir_all(dist_dir).map_err(|e| ShipError::Io {
        path: Some(dist_dir.to_path_buf()),
        source: e,
    })?;

    // Copy recognized generated web icons into dist_dir, skipping missing paths.
    let mut copied_icons = BTreeSet::new();
    for src in icon_paths {
        let Some(name) = src.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !WEB_ICON_NAMES.contains(&name) || !src.is_file() {
            continue;
        }
        let dst = dist_dir.join(name);
        if src != &dst {
            fs::copy(src, &dst).map_err(|e| ShipError::Io {
                path: Some(dst),
                source: e,
            })?;
        }
        copied_icons.insert(name.to_string());
    }

    // Include 192px and 512px PNG icons in manifest.json when present.
    let mut manifest_icons = Vec::new();
    if copied_icons.contains("icon-192.png") {
        manifest_icons.push(("icon-192.png", "192x192"));
    }
    if copied_icons.contains("icon-512.png") {
        manifest_icons.push(("icon-512.png", "512x512"));
    }

    // Write manifest.json.
    let manifest_json = render_manifest_json(config, &manifest_icons);
    let manifest_path = dist_dir.join("manifest.json");
    fs::write(&manifest_path, manifest_json).map_err(|e| ShipError::Io {
        path: Some(manifest_path),
        source: e,
    })?;
    emit_output(progress, "Wrote manifest.json");

    // Optionally generate a cache-first service worker.
    if config.web.as_ref().is_some_and(|w| w.service_worker) {
        let assets = collect_relative_files(dist_dir)?;
        let cache_name = format!(
            "{}-v{}",
            slugify(config.effective_binary_name()),
            config.package.version
        );
        let sw_js = render_service_worker(&cache_name, &assets);
        let sw_path = dist_dir.join("sw.js");
        fs::write(&sw_path, sw_js).map_err(|e| ShipError::Io {
            path: Some(sw_path),
            source: e,
        })?;
        emit_output(progress, "Wrote service worker sw.js");
    }

    crate::pipeline::dir_size_bytes(dist_dir)
}

// ---------------------------------------------------------------------------
// Compilation helpers
// ---------------------------------------------------------------------------

fn trunk_build_args(config: &ShipConfig, dist_arg: &Path) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec!["build".into()];

    let profile = config.build.profile_name();
    if profile == "release" {
        args.push("--release".into());
    } else if profile != "dev" {
        args.push("--cargo-profile".into());
        args.push(profile.into());
    }

    args.push("--dist".into());
    args.push(dist_arg.as_os_str().to_os_string());

    if let Some(example) = config.build.example() {
        args.push("--example".into());
        args.push(example.into());
    }
    if config.build.no_default_features {
        args.push("--no-default-features".into());
    }
    if config.build.all_features {
        args.push("--all-features".into());
    }
    if !config.build.features.is_empty() {
        let joined: Vec<&str> = config.build.features.iter().map(|s| s.trim()).collect();
        args.push("--features".into());
        args.push(joined.join(",").into());
    }

    args
}

fn compile_with_trunk(
    config: &ShipConfig,
    project_dir: &Path,
    out_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<(), ShipError> {
    let trunk_path = which::which("trunk").map_err(|_| ShipError::ToolNotFound {
        tool: "trunk".into(),
        hint: "Install Trunk: cargo install trunk".into(),
    })?;

    if config.build.package().is_some() {
        emit_warning(
            progress,
            "[build].package is ignored when building with Trunk — \
             point Trunk at a workspace member via <link data-trunk rel=\"rust\" href=\"...\"> in index.html",
        );
    }

    prepare_clean_dir(out_dir)?;
    let dist_arg = absolutize(out_dir);

    emit_output(progress, "Building WASM bundle with trunk");

    let args = trunk_build_args(config, &dist_arg);
    let mut cmd = Command::new(trunk_path);
    cmd.args(&args).current_dir(project_dir);

    match run_streaming(
        &mut cmd,
        progress,
        cancel,
        None,
        Some(project_dir.to_path_buf()),
    )? {
        RunOutcome::Cancelled => Err(ShipError::Cancelled),
        RunOutcome::TimedOut => Err(ShipError::Web {
            message: "trunk build timed out".into(),
        }),
        RunOutcome::Exited(outcome) if !outcome.success => Err(ShipError::Web {
            message: format_failure("trunk build failed", &outcome.stderr_tail),
        }),
        RunOutcome::Exited(_) => Ok(()),
    }
}

fn compile_manual(
    config: &ShipConfig,
    project_dir: &Path,
    out_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<(), ShipError> {
    emit_output(progress, &format!("Compiling for {WASM_TARGET_TRIPLE}"));

    let cargo_args = compile::cargo_build_args(config, WASM_TARGET_TRIPLE, false);
    let mut cargo_cmd = Command::new("cargo");
    cargo_cmd.args(&cargo_args).current_dir(project_dir);

    match run_streaming(
        &mut cargo_cmd,
        progress,
        cancel,
        None,
        Some(project_dir.to_path_buf()),
    )? {
        RunOutcome::Cancelled => return Err(ShipError::Cancelled),
        RunOutcome::TimedOut => {
            return Err(ShipError::Compile {
                message: format!("cargo build timed out for target {WASM_TARGET_TRIPLE}"),
                exit_code: None,
            });
        }
        RunOutcome::Exited(outcome) if !outcome.success => {
            return Err(ShipError::Compile {
                message: format_failure(
                    &format!("cargo build failed for target {WASM_TARGET_TRIPLE}"),
                    &outcome.stderr_tail,
                ),
                exit_code: outcome.exit_code,
            });
        }
        RunOutcome::Exited(_) => {}
    }

    if let Some(tok) = cancel {
        tok.check()?;
    }

    let stem = wasm_stem(config.effective_binary_name());
    let mut wasm_dir = compile::target_dir(project_dir)
        .join(WASM_TARGET_TRIPLE)
        .join(config.build.target_profile_dir());
    if config.build.example().is_some() {
        wasm_dir = wasm_dir.join("examples");
    }
    let wasm_path = wasm_dir.join(format!("{stem}.wasm"));

    if !wasm_path.is_file() {
        return Err(ShipError::Compile {
            message: format!("expected WASM binary not found at {}", wasm_path.display()),
            exit_code: None,
        });
    }

    let bindgen_path = which::which("wasm-bindgen").map_err(|_| ShipError::ToolNotFound {
        tool: "wasm-bindgen".into(),
        hint: "Install wasm-bindgen-cli: cargo install wasm-bindgen-cli".into(),
    })?;

    prepare_clean_dir(out_dir)?;

    emit_output(progress, "Generating JS bindings with wasm-bindgen");

    let mut bindgen_cmd = Command::new(bindgen_path);
    bindgen_cmd
        .args(["--target", "web", "--out-dir"])
        .arg(out_dir)
        .arg(&wasm_path);

    match run_streaming(
        &mut bindgen_cmd,
        progress,
        cancel,
        None,
        Some(out_dir.to_path_buf()),
    )? {
        RunOutcome::Cancelled => return Err(ShipError::Cancelled),
        RunOutcome::TimedOut => {
            return Err(ShipError::Web {
                message: "wasm-bindgen timed out".into(),
            });
        }
        RunOutcome::Exited(outcome) if !outcome.success => {
            return Err(ShipError::Web {
                message: format_failure("wasm-bindgen failed", &outcome.stderr_tail),
            });
        }
        RunOutcome::Exited(_) => {}
    }

    if let Some(tok) = cancel {
        tok.check()?;
    }

    let optimize = config.web.as_ref().is_none_or(|w| w.optimize);
    if optimize {
        let bg_wasm = out_dir.join(format!("{stem}_bg.wasm"));
        if let Ok(wasm_opt_path) = which::which("wasm-opt") {
            if bg_wasm.is_file() {
                emit_output(progress, "Optimizing WASM binary with wasm-opt -Oz");
                let mut opt_cmd = Command::new(wasm_opt_path);
                // Stripped Rust WASM binaries (strip = "symbols") drop the
                // `target_features` custom section; pass Rust's default wasm32
                // features explicitly so wasm-opt validates them.
                opt_cmd
                    .args([
                        "-Oz",
                        "--enable-bulk-memory",
                        "--enable-nontrapping-float-to-int",
                        "--enable-sign-ext",
                        "--enable-mutable-globals",
                        "-o",
                    ])
                    .arg(&bg_wasm)
                    .arg(&bg_wasm);

                match run_streaming(&mut opt_cmd, progress, cancel, None, Some(bg_wasm.clone()))? {
                    RunOutcome::Cancelled => return Err(ShipError::Cancelled),
                    RunOutcome::TimedOut => {
                        return Err(ShipError::Web {
                            message: "wasm-opt timed out".into(),
                        });
                    }
                    RunOutcome::Exited(outcome) if !outcome.success => {
                        return Err(ShipError::Web {
                            message: format_failure("wasm-opt failed", &outcome.stderr_tail),
                        });
                    }
                    RunOutcome::Exited(_) => {}
                }
            }
        } else {
            emit_warning(
                progress,
                "wasm-opt not found — skipping WASM size optimization \
                 (install binaryen for smaller bundles)",
            );
        }
    }

    if let Some(tok) = cancel {
        tok.check()?;
    }

    // Copy a user-provided non-Trunk index.html if present; otherwise write a minimal bootstrap page.
    let src_index = project_dir.join("index.html");
    let dst_index = out_dir.join("index.html");
    let copy_existing = src_index.is_file()
        && fs::read_to_string(&src_index)
            .map(|c| !is_trunk_html(&c))
            .unwrap_or(false);

    if copy_existing {
        fs::copy(&src_index, &dst_index).map_err(|e| ShipError::Io {
            path: Some(dst_index),
            source: e,
        })?;
        emit_output(progress, "Copied project index.html");
    } else {
        let html = render_minimal_index_html(config, &stem);
        fs::write(&dst_index, html).map_err(|e| ShipError::Io {
            path: Some(dst_index),
            source: e,
        })?;
        emit_output(progress, "Generated minimal index.html");
    }

    Ok(())
}

fn prepare_clean_dir(dir: &Path) -> Result<(), ShipError> {
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|e| ShipError::Io {
            path: Some(dir.to_path_buf()),
            source: e,
        })?;
    }
    fs::create_dir_all(dir).map_err(|e| ShipError::Io {
        path: Some(dir.to_path_buf()),
        source: e,
    })
}

fn absolutize(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

fn format_failure(prefix: &str, stderr_tail: &str) -> String {
    if stderr_tail.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}:\n{stderr_tail}")
    }
}

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested below)
// ---------------------------------------------------------------------------

/// Convert a Cargo binary name to its compiled `.wasm` filename stem.
pub(crate) fn wasm_stem(binary_name: &str) -> String {
    binary_name.replace('-', "_")
}

/// Returns `true` if `html` contains a Trunk directive (`data-trunk`, case-insensitive).
fn is_trunk_html(html: &str) -> bool {
    html.to_ascii_lowercase().contains("data-trunk")
}

/// Returns `true` if `cargo_toml` configures `[profile.<profile>]` (following
/// `inherits`) with `opt-level = "z"` or `opt-level = "s"`.
fn has_wasm_size_profile(cargo_toml: &str, profile: &str) -> bool {
    let Ok(doc) = cargo_toml.parse::<toml::Table>() else {
        return false;
    };
    let opt_level =
        compile::resolve_profile_value(&doc, profile, "opt-level").and_then(toml::Value::as_str);
    matches!(opt_level, Some("z" | "s"))
}

/// Render a standards-compliant PWA `manifest.json` with proper JSON string escaping.
fn render_manifest_json(config: &ShipConfig, icons: &[(&str, &str)]) -> String {
    let web = config.web.as_ref();
    let display = web
        .and_then(|w| w.display_mode.as_deref())
        .unwrap_or("standalone");
    let theme_color = web.and_then(|w| w.theme_color.as_deref());

    let mut fields = Vec::new();
    fields.push(format!("  \"name\": {}", json_string(&config.package.name)));
    fields.push(format!(
        "  \"short_name\": {}",
        json_string(&config.package.name)
    ));
    if let Some(desc) = config
        .package
        .description
        .as_deref()
        .filter(|d| !d.is_empty())
    {
        fields.push(format!("  \"description\": {}", json_string(desc)));
    }
    fields.push(format!("  \"start_url\": {}", json_string(".")));
    fields.push(format!("  \"display\": {}", json_string(display)));
    if let Some(color) = theme_color {
        fields.push(format!("  \"theme_color\": {}", json_string(color)));
        fields.push(format!("  \"background_color\": {}", json_string(color)));
    }

    if icons.is_empty() {
        fields.push("  \"icons\": []".to_string());
    } else {
        let mut icon_entries = Vec::with_capacity(icons.len());
        for (src, sizes) in icons {
            icon_entries.push(format!(
                "    {{\n      \"src\": {},\n      \"sizes\": {},\n      \"type\": \"image/png\"\n    }}",
                json_string(src),
                json_string(sizes)
            ));
        }
        fields.push(format!("  \"icons\": [\n{}\n  ]", icon_entries.join(",\n")));
    }

    format!("{{\n{}\n}}\n", fields.join(",\n"))
}

/// Render a minimal HTML5 entrypoint that boots `./<wasm_stem>.js`.
fn render_minimal_index_html(config: &ShipConfig, stem: &str) -> String {
    let title = escape_html(&config.package.name);
    let theme_meta = config
        .web
        .as_ref()
        .and_then(|w| w.theme_color.as_deref())
        .map(|c| {
            format!(
                "  <meta name=\"theme-color\" content=\"{}\">\n",
                escape_html(c)
            )
        })
        .unwrap_or_default();
    let sw_snippet = if config.web.as_ref().is_some_and(|w| w.service_worker) {
        "    if (\"serviceWorker\" in navigator) {\n      navigator.serviceWorker.register(\"./sw.js\");\n    }\n"
    } else {
        ""
    };

    format!(
        "<!DOCTYPE html>\n\
<html lang=\"en\">\n\
<head>\n\
  <meta charset=\"utf-8\">\n\
  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
  <title>{title}</title>\n\
{theme_meta}\
  <link rel=\"manifest\" href=\"manifest.json\">\n\
</head>\n\
<body>\n\
  <script type=\"module\">\n\
    import init from \"./{stem}.js\";\n\
    init();\n\
{sw_snippet}\
  </script>\n\
</body>\n\
</html>\n"
    )
}

/// Render a cache-first service worker caching `assets` under `cache_name`.
fn render_service_worker(cache_name: &str, assets: &[String]) -> String {
    let mut sorted: Vec<&str> = assets.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    sorted.dedup();

    let mut asset_lines = Vec::with_capacity(sorted.len() + 1);
    if !sorted.contains(&"./") {
        asset_lines.push(format!("  {}", json_string("./")));
    }
    for asset in sorted {
        asset_lines.push(format!("  {}", json_string(asset)));
    }

    format!(
        "const CACHE_NAME = {};\n\
const ASSETS = [\n\
{}\n\
];\n\
\n\
self.addEventListener(\"install\", (event) => {{\n\
  event.waitUntil(\n\
    caches.open(CACHE_NAME).then((cache) => cache.addAll(ASSETS))\n\
  );\n\
}});\n\
\n\
self.addEventListener(\"activate\", (event) => {{\n\
  event.waitUntil(\n\
    caches.keys().then((keys) =>\n\
      Promise.all(\n\
        keys\n\
          .filter((key) => key !== CACHE_NAME)\n\
          .map((key) => caches.delete(key))\n\
      )\n\
    )\n\
  );\n\
}});\n\
\n\
self.addEventListener(\"fetch\", (event) => {{\n\
  if (event.request.method !== \"GET\") {{\n\
    return;\n\
  }}\n\
  event.respondWith(\n\
    caches.match(event.request).then((cached) => cached || fetch(event.request))\n\
  );\n\
}});\n",
        json_string(cache_name),
        asset_lines.join(",\n"),
    )
}

/// Format a string as a double-quoted RFC 8259 JSON string literal.
fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Escape text for safe embedding inside HTML elements and attributes.
fn escape_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Sanitize a name into a lowercase ASCII hyphenated slug for cache keys.
fn slugify(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            slug.push(lower);
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "app".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Collect relative `./<path>` entries for all regular files under `root`,
/// skipping `sw.js` itself and returning them in sorted order.
fn collect_relative_files(root: &Path) -> Result<Vec<String>, ShipError> {
    let mut files = Vec::new();
    collect_relative_files_inner(root, root, &mut files)?;
    files.sort();
    Ok(files)
}

fn collect_relative_files_inner(
    root: &Path,
    current: &Path,
    out: &mut Vec<String>,
) -> Result<(), ShipError> {
    let entries = fs::read_dir(current).map_err(|e| ShipError::Io {
        path: Some(current.to_path_buf()),
        source: e,
    })?;

    for entry in entries {
        let entry = entry.map_err(|e| ShipError::Io {
            path: Some(current.to_path_buf()),
            source: e,
        })?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|e| ShipError::Io {
            path: Some(path.clone()),
            source: e,
        })?;

        if file_type.is_dir() {
            collect_relative_files_inner(root, &path, out)?;
        } else if file_type.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            let parts: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let joined = parts.join("/");
            if joined != "sw.js" && !joined.is_empty() {
                out.push(format!("./{joined}"));
            }
        }
    }

    Ok(())
}

fn emit_output(progress: &Option<ProgressCallback>, msg: &str) {
    if let Some(cb) = progress {
        cb(PipelineEvent::Output {
            line: msg.to_string(),
            is_stderr: false,
        });
    }
}

fn emit_warning(progress: &Option<ProgressCallback>, msg: &str) {
    if let Some(cb) = progress {
        cb(PipelineEvent::Warning {
            message: msg.to_string(),
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn parse_config(toml_str: &str) -> ShipConfig {
        toml::from_str(toml_str).expect("valid ShipConfig TOML")
    }

    /// Minimal RFC 8259 JSON syntax validator for testing generated JSON
    /// without adding `serde_json` as a dependency.
    fn assert_valid_json(input: &str) {
        struct Parser<'a> {
            bytes: &'a [u8],
            pos: usize,
        }

        impl<'a> Parser<'a> {
            fn skip_ws(&mut self) {
                while let Some(&b) = self.bytes.get(self.pos) {
                    if matches!(b, b' ' | b'\n' | b'\r' | b'\t') {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
            }

            fn parse_value(&mut self) -> Result<(), String> {
                self.skip_ws();
                match self.bytes.get(self.pos).copied() {
                    Some(b'{') => self.parse_object(),
                    Some(b'[') => self.parse_array(),
                    Some(b'"') => self.parse_string(),
                    Some(b't') => self.expect_literal(b"true"),
                    Some(b'f') => self.expect_literal(b"false"),
                    Some(b'n') => self.expect_literal(b"null"),
                    Some(b) => Err(format!("unexpected byte {:?} at {}", b as char, self.pos)),
                    None => Err("unexpected EOF".into()),
                }
            }

            fn expect_literal(&mut self, lit: &[u8]) -> Result<(), String> {
                if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
                    self.pos += lit.len();
                    Ok(())
                } else {
                    Err(format!("expected literal at {}", self.pos))
                }
            }

            fn parse_string(&mut self) -> Result<(), String> {
                if self.bytes.get(self.pos) != Some(&b'"') {
                    return Err(format!("expected '\"' at {}", self.pos));
                }
                self.pos += 1;
                while let Some(&b) = self.bytes.get(self.pos) {
                    self.pos += 1;
                    match b {
                        b'"' => return Ok(()),
                        b'\\' => match self.bytes.get(self.pos).copied() {
                            Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                                self.pos += 1;
                            }
                            Some(b'u') => {
                                self.pos += 1;
                                for _ in 0..4 {
                                    match self.bytes.get(self.pos).copied() {
                                        Some(h) if h.is_ascii_hexdigit() => self.pos += 1,
                                        _ => {
                                            return Err(format!(
                                                "invalid unicode escape at {}",
                                                self.pos
                                            ));
                                        }
                                    }
                                }
                            }
                            _ => return Err(format!("invalid escape at {}", self.pos)),
                        },
                        0x00..=0x1F => {
                            return Err(format!(
                                "unescaped control char 0x{b:02x} at {}",
                                self.pos
                            ));
                        }
                        _ => {}
                    }
                }
                Err("unterminated string".into())
            }

            fn parse_object(&mut self) -> Result<(), String> {
                self.pos += 1; // '{'
                self.skip_ws();
                if self.bytes.get(self.pos) == Some(&b'}') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_ws();
                    self.parse_string()?;
                    self.skip_ws();
                    if self.bytes.get(self.pos) != Some(&b':') {
                        return Err(format!("expected ':' at {}", self.pos));
                    }
                    self.pos += 1;
                    self.parse_value()?;
                    self.skip_ws();
                    match self.bytes.get(self.pos) {
                        Some(&b',') => self.pos += 1,
                        Some(&b'}') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err(format!("expected ',' or '}}' at {}", self.pos)),
                    }
                }
            }

            fn parse_array(&mut self) -> Result<(), String> {
                self.pos += 1; // '['
                self.skip_ws();
                if self.bytes.get(self.pos) == Some(&b']') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.parse_value()?;
                    self.skip_ws();
                    match self.bytes.get(self.pos) {
                        Some(&b',') => self.pos += 1,
                        Some(&b']') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err(format!("expected ',' or ']' at {}", self.pos)),
                    }
                }
            }
        }

        let mut p = Parser {
            bytes: input.as_bytes(),
            pos: 0,
        };
        p.parse_value()
            .unwrap_or_else(|e| panic!("invalid JSON: {e}\n{input}"));
        p.skip_ws();
        assert_eq!(p.pos, p.bytes.len(), "trailing bytes after JSON:\n{input}");
    }

    #[test]
    fn detect_mode_respects_explicit_use_trunk_setting() {
        let dir = tempfile::tempdir().unwrap();
        let trunk_true = WebConfig {
            use_trunk: Some(true),
            optimize: true,
            display_mode: None,
            theme_color: None,
            service_worker: false,
        };
        let trunk_false = WebConfig {
            use_trunk: Some(false),
            optimize: true,
            display_mode: None,
            theme_color: None,
            service_worker: false,
        };

        // Explicit true wins even without index.html.
        assert_eq!(
            detect_mode(dir.path(), Some(&trunk_true)),
            WebBuildMode::Trunk
        );

        // Explicit false wins even when index.html has data-trunk.
        fs::write(
            dir.path().join("index.html"),
            "<html><head><link data-trunk rel=\"rust\" /></head></html>",
        )
        .unwrap();
        assert_eq!(
            detect_mode(dir.path(), Some(&trunk_false)),
            WebBuildMode::Manual
        );
    }

    #[test]
    fn detect_mode_auto_detects_data_trunk_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(detect_mode(dir.path(), None), WebBuildMode::Manual);

        // Plain index.html without data-trunk stays Manual.
        fs::write(
            dir.path().join("index.html"),
            "<!DOCTYPE html><html><body>Hello</body></html>",
        )
        .unwrap();
        assert_eq!(detect_mode(dir.path(), None), WebBuildMode::Manual);

        // Mixed-case DATA-TRUNK triggers Trunk mode.
        fs::write(
            dir.path().join("index.html"),
            "<!DOCTYPE html><link DATA-TRUNK rel=\"rust\" />",
        )
        .unwrap();
        assert_eq!(detect_mode(dir.path(), None), WebBuildMode::Trunk);
    }

    #[test]
    fn wasm_stem_converts_hyphens_to_underscores() {
        assert_eq!(wasm_stem("order-history"), "order_history");
        assert_eq!(wasm_stem("simple"), "simple");
        assert_eq!(wasm_stem("a-b-c"), "a_b_c");
    }

    #[test]
    fn render_manifest_json_escapes_and_handles_optional_fields() {
        let cfg = parse_config(
            r##"
[package]
name = "Order \"History\" \\ Tool"
version = "1.2.3"
description = "Line 1\nLine 2\tTab"

[web]
display-mode = "fullscreen"
theme-color = "#1e293b"
"##,
        );

        let with_icons = render_manifest_json(
            &cfg,
            &[("icon-192.png", "192x192"), ("icon-512.png", "512x512")],
        );
        assert_valid_json(&with_icons);
        assert!(with_icons.contains(r#""name": "Order \"History\" \\ Tool""#));
        assert!(with_icons.contains(r#""description": "Line 1\nLine 2\tTab""#));
        assert!(with_icons.contains(r#""start_url": ".""#));
        assert!(with_icons.contains(r#""display": "fullscreen""#));
        assert!(with_icons.contains(r##""theme_color": "#1e293b""##));
        assert!(with_icons.contains(r##""background_color": "#1e293b""##));
        assert!(with_icons.contains(r#""src": "icon-192.png""#));
        assert!(with_icons.contains(r#""sizes": "512x512""#));

        // Without icons or web section, defaults to standalone and empty icons array.
        let minimal = parse_config(
            r#"
[package]
name = "example-app"
version = "0.1.0"
"#,
        );
        let without_icons = render_manifest_json(&minimal, &[]);
        assert_valid_json(&without_icons);
        assert!(without_icons.contains(r#""display": "standalone""#));
        assert!(without_icons.contains(r#""icons": []"#));
        assert!(!without_icons.contains("theme_color"));
        assert!(!without_icons.contains("background_color"));
    }

    #[test]
    fn render_service_worker_uses_cache_name_and_sorted_assets() {
        let assets = vec![
            "./order_history_bg.wasm".to_string(),
            "./index.html".to_string(),
            "./manifest.json".to_string(),
            "./index.html".to_string(),
        ];
        let sw = render_service_worker("order-history-v1.0.0", &assets);
        assert!(sw.contains(r#"const CACHE_NAME = "order-history-v1.0.0";"#));

        let pos_root = sw.find(r#""./""#).expect("root entry");
        let pos_index = sw.find(r#""./index.html""#).expect("index entry");
        let pos_manifest = sw.find(r#""./manifest.json""#).expect("manifest entry");
        let pos_wasm = sw.find(r#""./order_history_bg.wasm""#).expect("wasm entry");
        assert!(pos_root < pos_index);
        assert!(pos_index < pos_manifest);
        assert!(pos_manifest < pos_wasm);
        // Duplicate "./index.html" should be deduplicated.
        assert_eq!(sw.matches(r#""./index.html""#).count(), 1);
    }

    #[test]
    fn has_wasm_size_profile_checks_opt_level_z_and_s() {
        assert!(has_wasm_size_profile(
            "[package]\nname = \"demo\"\n\n[profile.release]\nopt-level = \"z\"\n",
            "release",
        ));
        assert!(has_wasm_size_profile(
            "[package]\nname = \"demo\"\n\n[profile.release]\nopt-level = \"s\"\n",
            "release",
        ));
        assert!(has_wasm_size_profile(
            "[package]\nname = \"demo\"\n\n[profile.release]\nopt-level = \"s\"\n\n[profile.dist]\ninherits = \"release\"\n",
            "dist",
        ));
        assert!(!has_wasm_size_profile(
            "[package]\nname = \"demo\"\n\n[profile.release]\nopt-level = 3\n",
            "release",
        ));
        assert!(!has_wasm_size_profile(
            "[package]\nname = \"demo\"\n",
            "release",
        ));
        assert!(!has_wasm_size_profile("not valid toml {{{", "release"));
    }

    #[test]
    fn trunk_build_args_maps_profile_example_and_features() {
        let cfg = parse_config(
            r#"
[package]
name = "Demo"
version = "0.1.0"

[build]
profile = "dist"
example = "web_demo"
no-default-features = true
features = ["webgl", "audio"]
"#,
        );
        let args: Vec<String> = trunk_build_args(&cfg, Path::new("/tmp/dist"))
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec![
                "build",
                "--cargo-profile",
                "dist",
                "--dist",
                "/tmp/dist",
                "--example",
                "web_demo",
                "--no-default-features",
                "--features",
                "webgl,audio",
            ]
        );

        let dev_cfg = parse_config(
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[build]\nprofile = \"dev\"\n",
        );
        let dev_args: Vec<String> = trunk_build_args(&dev_cfg, Path::new("/tmp/dist"))
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(dev_args, vec!["build", "--dist", "/tmp/dist"]);
    }

    #[test]
    fn compile_web_respects_pre_cancelled_token() {
        let cfg = parse_config("[package]\nname = \"demo\"\nversion = \"0.1.0\"\n");
        let token = CancelToken::new();
        token.cancel();

        let err = compile_web(&cfg, Path::new("."), &None, Some(&token)).unwrap_err();
        assert!(matches!(err, ShipError::Cancelled));
    }
}

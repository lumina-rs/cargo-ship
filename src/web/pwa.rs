//! PWA metadata (`manifest.json`), bootstrap `index.html`, and service worker (`sw.js`) assembly.

use crate::config::{ShipConfig, copy_legal_notice_files};
use crate::error::ShipError;
use crate::process::{ProgressCallback, emit_output};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// Web icon filenames recognized by [`assemble_pwa`].
const WEB_ICON_NAMES: &[&str] = &["icon-192.png", "icon-512.png", "favicon-32.png"];

/// Assemble PWA metadata and assets inside `dist_dir`.
///
/// Copies any generated web icons (`icon-192.png`, `icon-512.png`, `favicon-32.png`)
/// and auto-discovered root legal/notice files from `project_dir` (without
/// overwriting files already placed by Trunk) into `dist_dir`, writes
/// `manifest.json`, optionally generates a cache-first service worker (`sw.js`)
/// when `[web].service-worker = true`, and returns the recursive total size in
/// bytes of all files in `dist_dir`.
pub(crate) fn assemble_pwa(
    config: &ShipConfig,
    project_dir: &Path,
    dist_dir: &Path,
    icon_paths: &[PathBuf],
    progress: &Option<ProgressCallback>,
) -> Result<u64, ShipError> {
    fs::create_dir_all(dist_dir).map_err(|e| ShipError::Io {
        path: Some(dist_dir.to_path_buf()),
        source: e,
    })?;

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

    let mut manifest_icons = Vec::new();
    if copied_icons.contains("icon-192.png") {
        manifest_icons.push(("icon-192.png", "192x192"));
    }
    if copied_icons.contains("icon-512.png") {
        manifest_icons.push(("icon-512.png", "512x512"));
    }

    if config.include_legal_notices() {
        copy_legal_notice_files(project_dir, dist_dir, false, progress)?;
    }

    let manifest_json = render_manifest_json(config, &manifest_icons);
    let manifest_path = dist_dir.join("manifest.json");
    fs::write(&manifest_path, manifest_json).map_err(|e| ShipError::Io {
        path: Some(manifest_path),
        source: e,
    })?;
    emit_output(progress, "Wrote manifest.json");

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

/// Render a standards-compliant PWA `manifest.json` with proper JSON string escaping.
pub(super) fn render_manifest_json(config: &ShipConfig, icons: &[(&str, &str)]) -> String {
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
pub(super) fn render_minimal_index_html(config: &ShipConfig, stem: &str) -> String {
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
pub(super) fn render_service_worker(cache_name: &str, assets: &[String]) -> String {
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

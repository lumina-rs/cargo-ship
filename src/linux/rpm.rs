//! Pure-Rust `.rpm` package builder backed by the `rpm` crate.

use crate::bundler::{DESKTOP_ENTRY_TEMPLATE, category_for};
use crate::compile;
use crate::config::{
    Platform, RpmConfig, ShipConfig, discover_legal_notice_files_deduped, env_non_empty,
    resolve_project_path,
};
use crate::error::ShipError;
use crate::process::{ProgressCallback, emit_output};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Validate RPM-specific configuration fail-fast before paying for compilation.
pub(crate) fn validate_rpm_config(config: &ShipConfig) -> Result<(), ShipError> {
    let linux = config.linux.as_ref();
    let rpm_cfg = linux.and_then(|l| l.rpm.as_ref());

    let _ = rpm_package_name(config)?;
    let _ = rpm_version_from_semver(&config.package.version)?;

    if let Some(cfg) = rpm_cfg {
        if let Some(ref rel) = cfg.release {
            let _ = validate_rpm_release(rel)?;
        }
        if let Some(ref comp) = cfg.compression {
            let _ = parse_rpm_compression(comp)?;
        }
        for (src, dst) in &cfg.files {
            validate_extra_file_mapping("[linux.rpm].files", src, dst)?;
        }
        for (src, dst) in &cfg.config_files {
            validate_extra_file_mapping("[linux.rpm].config-files", src, dst)?;
        }
        for dep in &cfg.requires {
            let _ = parse_rpm_dependency("[linux.rpm].requires", dep)?;
        }
        for dep in &cfg.provides {
            let _ = parse_rpm_dependency("[linux.rpm].provides", dep)?;
        }
        for dep in &cfg.conflicts {
            let _ = parse_rpm_dependency("[linux.rpm].conflicts", dep)?;
        }
        for dep in &cfg.obsoletes {
            let _ = parse_rpm_dependency("[linux.rpm].obsoletes", dep)?;
        }
        for dep in &cfg.recommends {
            let _ = parse_rpm_dependency("[linux.rpm].recommends", dep)?;
        }
        for dep in &cfg.suggests {
            let _ = parse_rpm_dependency("[linux.rpm].suggests", dep)?;
        }
    }

    // Validate shared [linux].dependencies when [linux.rpm].requires does not override them.
    let uses_shared_deps = rpm_cfg.is_none_or(|c| c.requires.is_empty());
    if uses_shared_deps && let Some(linux) = linux {
        for dep in &linux.dependencies {
            let _ = parse_rpm_dependency("[linux].dependencies", dep)?;
        }
    }

    Ok(())
}

/// Build a `.rpm` package for the compiled Linux binary and write it into
/// `out_dir_override` (or `<target-dir>/ship/`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn package_rpm(
    config: &ShipConfig,
    binary_path: &Path,
    icon_paths: &[PathBuf],
    target_triple: &str,
    project_dir: &Path,
    out_dir_override: Option<&Path>,
    progress: &Option<ProgressCallback>,
) -> Result<PathBuf, ShipError> {
    let linux = config.linux.clone().unwrap_or_default();
    let rpm_cfg = linux.rpm.clone().unwrap_or_default();

    let pkg_name = rpm_package_name(config)?;
    let rpm_version = rpm_version_from_semver(&config.package.version)?;
    let release = match rpm_cfg.release.as_deref() {
        Some(raw) => validate_rpm_release(raw)?,
        None => "1".to_string(),
    };
    let arch = rpm_arch_from_target(target_triple);
    let license = config
        .package
        .license
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Unspecified");
    let summary = rpm_summary(config, &rpm_cfg);
    let description = config
        .package
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(config.package.name.as_str());

    let compression = match rpm_cfg.compression.as_deref() {
        Some(raw) => parse_rpm_compression(raw)?,
        None => rpm::CompressionType::Gzip,
    };

    let mut build_config = rpm::BuildConfig::v4().compression(compression);
    if let Some(epoch_str) = env_non_empty("SOURCE_DATE_EPOCH")
        && let Ok(ts) = epoch_str.parse::<u32>()
    {
        build_config = build_config.source_date(ts);
    }

    let out_dir = out_dir_override
        .map(Path::to_path_buf)
        .unwrap_or_else(|| compile::target_dir(project_dir).join("ship"));
    fs::create_dir_all(&out_dir).map_err(|source| ShipError::Io {
        path: Some(out_dir.clone()),
        source,
    })?;

    let rpm_filename = format!("{pkg_name}-{rpm_version}-{release}.{arch}.rpm");
    let rpm_path = out_dir.join(&rpm_filename);

    emit_output(progress, format!("Building RPM package {rpm_filename}"));

    let mut builder = rpm::PackageBuilder::new(&pkg_name, &rpm_version, license, arch, &summary);
    builder.using_config(build_config);
    builder.release(&release);
    builder.description(description);

    if let Some(epoch) = rpm_cfg.epoch {
        builder.epoch(epoch);
    }
    if let Some(url) = config
        .package
        .homepage
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        builder.url(url);
    }
    if let Some(vendor) = rpm_cfg
        .vendor
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        builder.vendor(vendor);
    }
    if !config.package.authors.is_empty() {
        builder.packager(config.package.authors.join(", "));
    }
    if let Some(group) = rpm_cfg
        .group
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        builder.group(group);
    }

    // Dependencies and package relationships.
    let requires_list = if rpm_cfg.requires.is_empty() {
        &linux.dependencies
    } else {
        &rpm_cfg.requires
    };
    let requires_field = if rpm_cfg.requires.is_empty() {
        "[linux].dependencies"
    } else {
        "[linux.rpm].requires"
    };
    for dep in requires_list {
        builder.requires(parse_rpm_dependency(requires_field, dep)?);
    }
    for dep in &rpm_cfg.provides {
        builder.provides(parse_rpm_dependency("[linux.rpm].provides", dep)?);
    }
    for dep in &rpm_cfg.conflicts {
        builder.conflicts(parse_rpm_dependency("[linux.rpm].conflicts", dep)?);
    }
    for dep in &rpm_cfg.obsoletes {
        builder.obsoletes(parse_rpm_dependency("[linux.rpm].obsoletes", dep)?);
    }
    for dep in &rpm_cfg.recommends {
        builder.recommends(parse_rpm_dependency("[linux.rpm].recommends", dep)?);
    }
    for dep in &rpm_cfg.suggests {
        builder.suggests(parse_rpm_dependency("[linux.rpm].suggests", dep)?);
    }

    // Scriptlets.
    if let Some(script) = non_empty_trimmed(rpm_cfg.pre_install_script.as_deref()) {
        builder.pre_install_script(script);
    }
    if let Some(script) = non_empty_trimmed(rpm_cfg.post_install_script.as_deref()) {
        builder.post_install_script(script);
    }
    if let Some(script) = non_empty_trimmed(rpm_cfg.pre_uninstall_script.as_deref()) {
        builder.pre_uninstall_script(script);
    }
    if let Some(script) = non_empty_trimmed(rpm_cfg.post_uninstall_script.as_deref()) {
        builder.post_uninstall_script(script);
    }

    // 1. Main executable in /usr/bin/<binary_name>.
    let bin_name = config.effective_binary_name();
    let bin_dest = format!("/usr/bin/{bin_name}");
    builder
        .with_file(
            binary_path,
            rpm::FileOptions::new(&bin_dest).permissions(0o755),
        )
        .map_err(|e| ShipError::Bundle {
            message: format!("failed to add binary {} to RPM: {e}", binary_path.display()),
        })?;

    // 2. Freedesktop .desktop entry in /usr/share/applications/<binary_name>.desktop.
    if linux.desktop_entry {
        let desktop_content = render_desktop_entry(config, &rpm_cfg, project_dir)?;
        let desktop_dest = format!("/usr/share/applications/{bin_name}.desktop");
        builder
            .with_file_contents(
                desktop_content.into_bytes(),
                rpm::FileOptions::new(&desktop_dest).permissions(0o644),
            )
            .map_err(|e| ShipError::Bundle {
                message: format!("failed to add desktop entry to RPM: {e}"),
            })?;
    }

    // 3. Hicolor PNG icons in /usr/share/icons/hicolor/<w>x<h>/apps/<binary_name>.png.
    let mut seen_icon_dims = BTreeSet::new();
    for icon_path in icon_paths {
        let is_png = icon_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("png"));
        if !is_png {
            continue;
        }
        let (width, height) =
            image::image_dimensions(icon_path).map_err(|e| ShipError::Bundle {
                message: format!(
                    "failed to read icon dimensions from {}: {e}",
                    icon_path.display()
                ),
            })?;
        if !seen_icon_dims.insert((width, height)) {
            continue;
        }
        let icon_dest = format!("/usr/share/icons/hicolor/{width}x{height}/apps/{bin_name}.png");
        builder
            .with_file(
                icon_path,
                rpm::FileOptions::new(&icon_dest).permissions(0o644),
            )
            .map_err(|e| ShipError::Bundle {
                message: format!("failed to add icon {} to RPM: {e}", icon_path.display()),
            })?;
    }

    // 4. Explicit [assets].files under /usr/lib/<binary_name>/ (matching .deb).
    let explicit_assets: &[String] = config
        .assets
        .as_ref()
        .map(|a| a.files.as_slice())
        .unwrap_or(&[]);
    let asset_root = format!("/usr/lib/{bin_name}");
    add_assets(&mut builder, project_dir, explicit_assets, &asset_root)?;

    // 5. Auto-discovered root legal/notice files in /usr/share/licenses/<pkg_name>/
    // marked with RPM `%license`.
    if config.include_legal_notices() {
        for notice_path in discover_legal_notice_files_deduped(project_dir, explicit_assets) {
            let Some(name) = notice_path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let dest = format!("/usr/share/licenses/{pkg_name}/{name}");
            builder
                .with_file(
                    &notice_path,
                    rpm::FileOptions::new(&dest).permissions(0o644).license(),
                )
                .map_err(|e| ShipError::Bundle {
                    message: format!(
                        "failed to add legal notice {} to RPM: {e}",
                        notice_path.display()
                    ),
                })?;
            emit_output(progress, format!("Bundled legal notice {name}"));
        }
    }

    // 6. Extra `[linux.rpm].files` and `%config(noreplace)` `[linux.rpm].config-files`.
    add_extra_files(&mut builder, project_dir, &rpm_cfg.files, false)?;
    add_extra_files(&mut builder, project_dir, &rpm_cfg.config_files, true)?;

    let pkg = builder.build().map_err(|e| ShipError::Bundle {
        message: format!("failed to build RPM package: {e}"),
    })?;

    pkg.write_to(&rpm_path).map_err(|e| ShipError::Bundle {
        message: format!("failed to write RPM to {}: {e}", rpm_path.display()),
    })?;

    emit_output(
        progress,
        format!("Wrote RPM package {}", rpm_path.display()),
    );

    Ok(rpm_path)
}

/// Sanitize a name into a valid RPM `Name` header value.
pub(super) fn rpm_package_name(config: &ShipConfig) -> Result<String, ShipError> {
    if let Some(explicit) = config
        .linux
        .as_ref()
        .and_then(|l| l.rpm.as_ref())
        .and_then(|r| r.package_name.as_deref())
    {
        let trimmed = explicit.trim();
        if trimmed.is_empty()
            || !trimmed
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric())
            || !trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'))
        {
            return Err(ShipError::Config {
                message: format!(
                    "invalid [linux.rpm].package-name \"{explicit}\" \
                     (must start with an ASCII letter or digit and contain only letters, digits, '-', '_', '.', '+')"
                ),
            });
        }
        return Ok(trimmed.to_string());
    }

    let raw = config.effective_binary_name();
    rpm_package_slug(raw).ok_or_else(|| ShipError::Config {
        message: format!(
            "cannot derive a valid RPM package name from \"{raw}\"; \
             set [linux.rpm].package-name or package.binary-name"
        ),
    })
}

/// Convert an arbitrary display/binary name to a valid lowercase RPM package slug.
pub(super) fn rpm_package_slug(raw: &str) -> Option<String> {
    let mut slug = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() || matches!(lower, '_' | '.' | '+')
        {
            slug.push(lower);
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    if !trimmed.is_empty()
        && trimmed
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
    {
        Some(trimmed.to_string())
    } else {
        None
    }
}

/// Convert a SemVer version string to an RPM-compliant `Version` string.
///
/// RPM forbids hyphens (`-`) in `Version`. Following Fedora packaging
/// guidelines, SemVer build metadata (`+...`) is stripped and a prerelease tag
/// (`-alpha.1`) is converted using RPM's tilde (`~`) operator (`1.0.0~alpha.1`)
/// so prereleases sort before the final release (`1.0.0`). Any additional
/// hyphens inside the prerelease identifier are replaced with `.`.
pub(super) fn rpm_version_from_semver(raw: &str) -> Result<String, ShipError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ShipError::Config {
            message: "package.version must not be empty when building an RPM".into(),
        });
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(ShipError::Config {
            message: format!("package.version \"{raw}\" must not contain whitespace for RPM"),
        });
    }

    let without_build = trimmed.split_once('+').map_or(trimmed, |(base, _)| base);
    let converted = match without_build.split_once('-') {
        Some((base, pre)) if !base.is_empty() && !pre.is_empty() => {
            format!("{base}~{}", pre.replace('-', "."))
        }
        Some(_) => {
            return Err(ShipError::Config {
                message: format!("package.version \"{raw}\" is not a valid RPM version"),
            });
        }
        None => without_build.to_string(),
    };

    if converted.is_empty()
        || !converted
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '~' | '^'))
    {
        return Err(ShipError::Config {
            message: format!(
                "package.version \"{raw}\" converts to invalid RPM version \"{converted}\""
            ),
        });
    }

    Ok(converted)
}

/// Validate an explicit `[linux.rpm].release` string.
pub(super) fn validate_rpm_release(raw: &str) -> Result<String, ShipError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_whitespace)
        || trimmed.contains('-')
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '~' | '^'))
    {
        return Err(ShipError::Config {
            message: format!(
                "invalid [linux.rpm].release \"{raw}\" \
                 (must be non-empty, contain no whitespace or '-', and use only ASCII letters, digits, '.', '_', '~', '^')"
            ),
        });
    }
    Ok(trimmed.to_string())
}

/// Map a Rust compilation target triple to an RPM architecture name.
pub(super) fn rpm_arch_from_target(target_triple: &str) -> &str {
    let arch = target_triple.split('-').next().unwrap_or(target_triple);
    match arch {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        "i686" | "i586" | "i386" => "i686",
        "armv7" => "armv7hl",
        "arm" => "armhfp",
        "riscv64gc" | "riscv64" => "riscv64",
        "powerpc64le" => "ppc64le",
        "powerpc64" => "ppc64",
        "s390x" => "s390x",
        "loongarch64" => "loongarch64",
        other if !other.is_empty() => other,
        _ => "noarch",
    }
}

/// Parse `[linux.rpm].compression` into an `rpm::CompressionType`.
pub(super) fn parse_rpm_compression(raw: &str) -> Result<rpm::CompressionType, ShipError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "gzip" | "gz" => Ok(rpm::CompressionType::Gzip),
        "none" | "off" => Ok(rpm::CompressionType::None),
        other => Err(ShipError::Config {
            message: format!(
                "unknown [linux.rpm] compression: \"{other}\" (expected one of: gzip, none)"
            ),
        }),
    }
}

/// Parse an RPM dependency specification such as `"glibc"`, `"glibc >= 2.34"`,
/// `"pkgconfig(gtk4) >= 4.0"`, or a rich boolean expression `"(foo or bar)"`.
pub(super) fn parse_rpm_dependency(field: &str, raw: &str) -> Result<rpm::Dependency, ShipError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ShipError::Config {
            message: format!("{field} entries must not be empty"),
        });
    }

    // RPM rich boolean dependency (e.g. `(libX11 or libwayland-client)`).
    if trimmed.starts_with('(') && trimmed.ends_with(')') {
        return Ok(rpm::Dependency::any(trimmed));
    }

    // Check two-character operators before single-character operators.
    let operators = [">=", "<=", "==", ">", "<", "="];
    for op in operators {
        if let Some((lhs, rhs)) = trimmed.split_once(op) {
            let name = lhs.trim();
            let version = rhs.trim();
            if name.is_empty() || version.is_empty() || version.chars().any(char::is_whitespace) {
                return Err(ShipError::Config {
                    message: format!(
                        "invalid RPM dependency \"{raw}\" in {field} \
                         (expected \"<name>\" or \"<name> {op} <version>\")"
                    ),
                });
            }
            return Ok(match op {
                ">=" => rpm::Dependency::greater_eq(name, version),
                "<=" => rpm::Dependency::less_eq(name, version),
                "==" | "=" => rpm::Dependency::eq(name, version),
                ">" => rpm::Dependency::greater(name, version),
                "<" => rpm::Dependency::less(name, version),
                _ => rpm::Dependency::any(name),
            });
        }
    }

    if trimmed.chars().any(char::is_whitespace) {
        return Err(ShipError::Config {
            message: format!(
                "invalid RPM dependency \"{raw}\" in {field} \
                 (expected \"<name>\" or \"<name> <op> <version>\" with op in >=, <=, =, >, <)"
            ),
        });
    }

    Ok(rpm::Dependency::any(trimmed))
}

fn rpm_summary(config: &ShipConfig, rpm_cfg: &RpmConfig) -> String {
    if let Some(summary) = non_empty_trimmed(rpm_cfg.summary.as_deref()) {
        return first_non_empty_line(summary).unwrap_or_else(|| config.package.name.clone());
    }
    config
        .package
        .description
        .as_deref()
        .and_then(first_non_empty_line)
        .unwrap_or_else(|| config.package.name.clone())
}

fn first_non_empty_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(String::from)
}

fn non_empty_trimmed(opt: Option<&str>) -> Option<&str> {
    opt.map(str::trim).filter(|s| !s.is_empty())
}

/// Render the `.desktop` entry for an RPM package using either a custom
/// `[linux.rpm].desktop-template` or `cargo-ship`'s shared default template
/// (`StartupNotify=true`).
pub(super) fn render_desktop_entry(
    config: &ShipConfig,
    rpm_cfg: &RpmConfig,
    project_dir: &Path,
) -> Result<String, ShipError> {
    let template = match rpm_cfg.desktop_template.as_ref() {
        Some(path) => {
            let resolved = resolve_project_path(project_dir, path);
            fs::read_to_string(&resolved).map_err(|source| ShipError::Io {
                path: Some(resolved),
                source,
            })?
        }
        None => DESKTOP_ENTRY_TEMPLATE.to_string(),
    };

    let bin_name = config.effective_binary_name();
    let exec = if bin_name.contains(' ') {
        format!("\"{bin_name}\"")
    } else {
        bin_name.to_string()
    };

    let mut exec_arg = "";
    let mut mime_types = Vec::new();
    if !config.file_associations.is_empty() {
        exec_arg = "%F";
        for assoc in &config.file_associations {
            if let Some(ref mime) = assoc.mime_type {
                let m = mime.trim();
                if !m.is_empty() {
                    mime_types.push(m.to_string());
                }
            }
        }
    }
    if !config.deep_link_protocols.is_empty() {
        exec_arg = "%U";
        for proto in &config.deep_link_protocols {
            for scheme in &proto.schemes {
                let s = scheme.trim();
                if !s.is_empty() {
                    mime_types.push(format!("x-scheme-handler/{s}"));
                }
            }
        }
    }

    let categories = category_for(config, Platform::Linux)?
        .map(|cat| cat.gnome_desktop_categories())
        .unwrap_or("");
    let comment = config
        .package
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mime_type = (!mime_types.is_empty()).then(|| mime_types.join(";"));

    let mut vars: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    vars.insert("categories", Some(categories));
    vars.insert("comment", comment);
    vars.insert("exec", Some(exec.as_str()));
    vars.insert("exec_arg", (!exec_arg.is_empty()).then_some(exec_arg));
    vars.insert("icon", Some(bin_name));
    vars.insert("name", Some(config.package.name.as_str()));
    vars.insert("mime_type", mime_type.as_deref());

    Ok(render_handlebars_subset(&template, &vars))
}

/// Render the small Handlebars subset (`{{#if key}}...{{/if}}` and `{{key}}`)
/// used by `cargo-ship`'s `.desktop` template and custom desktop templates.
fn render_handlebars_subset(template: &str, vars: &BTreeMap<&str, Option<&str>>) -> String {
    // 1. Expand `{{#if key}}...{{/if}}` blocks.
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start_idx) = rest.find("{{#if ") {
        if let Some(before) = rest.get(..start_idx) {
            out.push_str(before);
        }
        let after_open = rest.get(start_idx + "{{#if ".len()..).unwrap_or("");
        let Some(header_end) = after_open.find("}}") else {
            if let Some(tail) = rest.get(start_idx..) {
                out.push_str(tail);
            }
            rest = "";
            break;
        };
        let key = after_open.get(..header_end).unwrap_or("").trim();
        let body_start = after_open.get(header_end + "}}".len()..).unwrap_or("");
        let body_start = body_start
            .strip_prefix("\r\n")
            .or_else(|| body_start.strip_prefix('\n'))
            .unwrap_or(body_start);

        let Some(close_idx) = body_start.find("{{/if}}") else {
            if let Some(tail) = rest.get(start_idx..) {
                out.push_str(tail);
            }
            rest = "";
            break;
        };
        let body = body_start.get(..close_idx).unwrap_or("");
        let after_close = body_start.get(close_idx + "{{/if}}".len()..).unwrap_or("");
        let after_close = after_close
            .strip_prefix("\r\n")
            .or_else(|| after_close.strip_prefix('\n'))
            .unwrap_or(after_close);

        let truthy = vars
            .get(key)
            .and_then(|v| *v)
            .is_some_and(|s| !s.is_empty());
        if truthy {
            out.push_str(body);
        }
        rest = after_close;
    }
    out.push_str(rest);

    // 2. Substitute `{{key}}` placeholders.
    for (key, value) in vars {
        let needle = format!("{{{{{key}}}}}");
        out = out.replace(&needle, value.unwrap_or(""));
    }

    // 3. Avoid trailing spaces on `Exec=<bin> ` when `exec_arg` is empty.
    let mut cleaned = String::with_capacity(out.len());
    for line in out.lines() {
        if line.starts_with("Exec=") {
            cleaned.push_str(line.trim_end());
        } else {
            cleaned.push_str(line);
        }
        cleaned.push('\n');
    }
    cleaned
}

fn validate_extra_file_mapping(field: &str, src: &str, dst: &str) -> Result<(), ShipError> {
    if src.trim().is_empty() {
        return Err(ShipError::Config {
            message: format!("{field} contains an empty source path"),
        });
    }
    let _ = normalize_rpm_dest(field, dst)?;
    Ok(())
}

/// Normalize an RPM destination path to a clean absolute Unix path (`/...`),
/// rejecting empty paths and `..` traversal components.
pub(super) fn normalize_rpm_dest(field: &str, raw: &str) -> Result<String, ShipError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ShipError::Config {
            message: format!("{field} contains an empty destination path"),
        });
    }
    let normalized_slashes = trimmed.replace('\\', "/");
    let mut parts = Vec::new();
    for comp in Path::new(&normalized_slashes).components() {
        match comp {
            Component::RootDir => {}
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if !s.is_empty() {
                    parts.push(s.into_owned());
                }
            }
            Component::ParentDir | Component::CurDir | Component::Prefix(_) => {
                return Err(ShipError::Config {
                    message: format!(
                        "{field} destination \"{raw}\" must not contain relative or traversal path segments"
                    ),
                });
            }
        }
    }
    if parts.is_empty() {
        return Err(ShipError::Config {
            message: format!("{field} destination \"{raw}\" must name a file or directory path"),
        });
    }
    Ok(format!("/{}", parts.join("/")))
}

fn add_assets(
    builder: &mut rpm::PackageBuilder,
    project_dir: &Path,
    explicit_assets: &[String],
    asset_root: &str,
) -> Result<(), ShipError> {
    for entry in explicit_assets {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }

        if trimmed.contains('*') || trimmed.contains('?') {
            let matched = expand_simple_glob(project_dir, trimmed)?;
            if matched.is_empty() {
                return Err(ShipError::Bundle {
                    message: format!(
                        "[assets].files pattern \"{trimmed}\" matched no files under {}",
                        project_dir.display()
                    ),
                });
            }
            for src in matched {
                let rel = src.strip_prefix(project_dir).unwrap_or(&src);
                let rel_str = path_to_unix_rel(rel);
                let dest = format!("{asset_root}/{rel_str}");
                add_file_entry(builder, &src, &dest, false)?;
            }
            continue;
        }

        let resolved = resolve_project_path(project_dir, Path::new(trimmed));
        if !resolved.exists() {
            return Err(ShipError::Bundle {
                message: format!("[assets].files path not found: {}", resolved.display()),
            });
        }

        if resolved.is_file() {
            let Some(name) = resolved.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let dest = format!("{asset_root}/{name}");
            add_file_entry(builder, &resolved, &dest, false)?;
        } else if resolved.is_dir() {
            let dir_name = resolved
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("assets");
            let dest_prefix = format!("{asset_root}/{dir_name}");
            add_directory_tree(builder, &resolved, &dest_prefix, false)?;
        }
    }
    Ok(())
}

fn add_extra_files(
    builder: &mut rpm::PackageBuilder,
    project_dir: &Path,
    mappings: &BTreeMap<String, String>,
    is_config: bool,
) -> Result<(), ShipError> {
    let field = if is_config {
        "[linux.rpm].config-files"
    } else {
        "[linux.rpm].files"
    };
    for (src_raw, dst_raw) in mappings {
        let dest = normalize_rpm_dest(field, dst_raw)?;
        let resolved = resolve_project_path(project_dir, Path::new(src_raw));
        if !resolved.exists() {
            return Err(ShipError::Bundle {
                message: format!("{field} source not found: {}", resolved.display()),
            });
        }
        if resolved.is_file() {
            add_file_entry(builder, &resolved, &dest, is_config)?;
        } else if resolved.is_dir() {
            add_directory_tree(builder, &resolved, &dest, is_config)?;
        }
    }
    Ok(())
}

fn add_directory_tree(
    builder: &mut rpm::PackageBuilder,
    src_dir: &Path,
    dest_prefix: &str,
    is_config: bool,
) -> Result<(), ShipError> {
    let mut files = Vec::new();
    collect_files_sorted(src_dir, src_dir, &mut files)?;
    for (rel, abs) in files {
        let dest = format!("{}/{}", dest_prefix.trim_end_matches('/'), rel);
        add_file_entry(builder, &abs, &dest, is_config)?;
    }
    Ok(())
}

fn collect_files_sorted(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), ShipError> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|source| ShipError::Io {
            path: Some(dir.to_path_buf()),
            source,
        })?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();

    for path in entries {
        let meta = fs::symlink_metadata(&path).map_err(|source| ShipError::Io {
            path: Some(path.clone()),
            source,
        })?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_files_sorted(root, &path, out)?;
        } else if meta.is_file() {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            out.push((path_to_unix_rel(rel), path));
        }
    }
    Ok(())
}

fn add_file_entry(
    builder: &mut rpm::PackageBuilder,
    src: &Path,
    dest: &str,
    is_config: bool,
) -> Result<(), ShipError> {
    let perms = if is_config {
        0o644
    } else {
        source_file_permissions(src)
    };
    let mut opts = rpm::FileOptions::new(dest).permissions(perms);
    if is_config {
        opts = opts.config().noreplace();
    }
    builder
        .with_file(src, opts)
        .map_err(|e| ShipError::Bundle {
            message: format!("failed to add {} -> {dest} to RPM: {e}", src.display()),
        })?;
    Ok(())
}

#[cfg(unix)]
fn source_file_permissions(path: &Path) -> u16 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .ok()
        .filter(|m| m.permissions().mode() & 0o111 != 0)
        .map_or(0o644, |_| 0o755)
}

#[cfg(not(unix))]
fn source_file_permissions(_path: &Path) -> u16 {
    0o644
}

fn path_to_unix_rel(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(seg) => Some(seg.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Expand simple file globs (e.g. `assets/themes/*.theme.toml` or `assets/**/*.png`)
/// relative to `project_dir` without pulling an extra glob crate dependency.
fn expand_simple_glob(project_dir: &Path, pattern: &str) -> Result<Vec<PathBuf>, ShipError> {
    let normalized = pattern.replace('\\', "/");
    let segments: Vec<&str> = normalized
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    if segments.contains(&"..") {
        return Err(ShipError::Bundle {
            message: format!(
                "[assets].files pattern \"{pattern}\" must not traverse above project_dir"
            ),
        });
    }

    let mut matches = Vec::new();
    walk_glob_segments(project_dir, &segments, &mut matches)?;
    matches.sort();
    matches.dedup();
    Ok(matches)
}

fn walk_glob_segments(
    dir: &Path,
    segments: &[&str],
    out: &mut Vec<PathBuf>,
) -> Result<(), ShipError> {
    let Some((&head, tail)) = segments.split_first() else {
        if dir.is_file() {
            out.push(dir.to_path_buf());
        }
        return Ok(());
    };

    if head == "**" {
        // Zero directories match: try remaining segments in `dir`.
        walk_glob_segments(dir, tail, out)?;
        // One or more directories match: descend into child dirs.
        if dir.is_dir() {
            for entry in fs::read_dir(dir)
                .map_err(|source| ShipError::Io {
                    path: Some(dir.to_path_buf()),
                    source,
                })?
                .flatten()
            {
                let path = entry.path();
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    walk_glob_segments(&path, segments, out)?;
                }
            }
        }
        return Ok(());
    }

    if !head.contains('*') && !head.contains('?') {
        let next = dir.join(head);
        if next.exists() {
            if tail.is_empty() {
                if next.is_file() {
                    out.push(next);
                } else if next.is_dir() {
                    let mut nested = Vec::new();
                    collect_files_sorted(&next, &next, &mut nested)?;
                    out.extend(nested.into_iter().map(|(_, p)| p));
                }
            } else {
                walk_glob_segments(&next, tail, out)?;
            }
        }
        return Ok(());
    }

    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)
        .map_err(|source| ShipError::Io {
            path: Some(dir.to_path_buf()),
            source,
        })?
        .flatten()
    {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if wildcard_match(head, name_str) {
            let next = entry.path();
            if tail.is_empty() {
                if next.is_file() {
                    out.push(next);
                }
            } else if next.is_dir() {
                walk_glob_segments(&next, tail, out)?;
            }
        }
    }
    Ok(())
}

/// Match a single path segment against a `*` / `?` wildcard pattern.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None, 0usize);

    while ti < t.len() {
        let p_ch = p.get(pi).copied();
        let t_ch = t.get(ti).copied();
        if p_ch == Some('?') || (p_ch.is_some() && p_ch == t_ch) {
            pi += 1;
            ti += 1;
        } else if p_ch == Some('*') {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while p.get(pi) == Some(&'*') {
        pi += 1;
    }
    pi == p.len()
}

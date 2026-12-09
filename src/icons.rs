//! Icon generation — one source PNG to all platform icon formats.

use crate::compile;
use crate::config::{IconConfig, Platform};
use crate::error::ShipError;
use crate::pipeline::PipelineEvent;
use crate::process::{CancelToken, ProgressCallback, RunOutcome, run_streaming};
use image::DynamicImage;
use image::imageops::FilterType;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

/// Result of the icon generation stage.
#[derive(Debug, Clone)]
pub struct IconOutput {
    /// Paths to generated/resolved icon files for cargo-packager.
    pub icon_paths: Vec<PathBuf>,
}

/// Run the icon generation stage.
///
/// If pre-built .icns/.ico are specified in config, returns those directly.
/// If no icon source is configured, emits [`PipelineEvent::Warning`] and
/// returns an empty [`IconOutput`] so projects can ship before icons exist.
/// Otherwise generates icons from the source PNG.
pub fn generate_icons(
    icon_config: &IconConfig,
    platform: Platform,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
) -> Result<IconOutput, ShipError> {
    generate_icons_with_cancel(icon_config, platform, project_dir, progress, None)
}

/// Run the icon generation stage with optional cooperative cancellation.
pub fn generate_icons_with_cancel(
    icon_config: &IconConfig,
    platform: Platform,
    project_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<IconOutput, ShipError> {
    if let Some(tok) = cancel {
        tok.check()?;
    }

    // Check for pre-built icons first
    match platform {
        Platform::Macos => {
            if let Some(ref icns) = icon_config.icns {
                let path = project_dir.join(icns);
                if path.exists() {
                    return Ok(IconOutput {
                        icon_paths: vec![path],
                    });
                }
            }
        }
        Platform::Windows => {
            if let Some(ref ico) = icon_config.ico {
                let path = project_dir.join(ico);
                if path.exists() {
                    return Ok(IconOutput {
                        icon_paths: vec![path],
                    });
                }
            }
        }
        _ => {}
    }

    // No icon source configured: warn and bundle without an application icon.
    let Some(source) = icon_config.source.as_ref() else {
        if let Some(cb) = progress {
            cb(PipelineEvent::Warning {
                message: "No icon source configured — bundling without an application icon".into(),
            });
        }
        return Ok(IconOutput {
            icon_paths: Vec::new(),
        });
    };

    let source_path = project_dir.join(source);
    if !source_path.exists() {
        return Err(ShipError::Icon {
            message: format!("icon source not found: {}", source_path.display()),
        });
    }

    // Check cache
    let cache_dir = compile::target_dir(project_dir).join("ship-icons");
    let hash = hash_file(&source_path)?;
    let hash_file_path = cache_dir.join(".hash");
    if hash_file_path.exists()
        && let Ok(cached_hash) = fs::read_to_string(&hash_file_path)
        && cached_hash.trim() == hash
    {
        // Cache hit — find existing icons
        let icons = find_cached_icons(&cache_dir, platform);
        if !icons.is_empty() {
            emit(progress, "Icons cached, skipping generation");
            return Ok(IconOutput { icon_paths: icons });
        }
    }

    emit(progress, "Generating icons from source PNG");

    // Load source image
    let img = image::open(&source_path).map_err(|e| ShipError::Icon {
        message: format!("failed to open source PNG: {e}"),
    })?;

    fs::create_dir_all(&cache_dir).map_err(|e| ShipError::Io {
        path: Some(cache_dir.clone()),
        source: e,
    })?;

    let icon_paths = match platform {
        Platform::Macos => generate_macos_icons(&img, &cache_dir, progress, cancel)?,
        Platform::Windows => generate_windows_ico(&img, &cache_dir)?,
        Platform::Linux => generate_linux_icons(&img, &cache_dir)?,
        Platform::Web => generate_web_icons(&img, &cache_dir)?,
    };

    // Write hash for cache
    fs::write(&hash_file_path, &hash).map_err(|e| ShipError::Io {
        path: Some(hash_file_path),
        source: e,
    })?;

    Ok(IconOutput { icon_paths })
}

/// Generate macOS .icns via iconutil (macOS only) or fall back to PNG set.
fn generate_macos_icons(
    img: &DynamicImage,
    cache_dir: &Path,
    progress: &Option<ProgressCallback>,
    cancel: Option<&CancelToken>,
) -> Result<Vec<PathBuf>, ShipError> {
    let iconset_dir = cache_dir.join("AppIcon.iconset");
    fs::create_dir_all(&iconset_dir).map_err(|e| ShipError::Io {
        path: Some(iconset_dir.clone()),
        source: e,
    })?;

    // macOS iconset sizes: name → pixel size
    let sizes: &[(&str, u32)] = &[
        ("icon_16x16.png", 16),
        ("icon_16x16@2x.png", 32),
        ("icon_32x32.png", 32),
        ("icon_32x32@2x.png", 64),
        ("icon_128x128.png", 128),
        ("icon_128x128@2x.png", 256),
        ("icon_256x256.png", 256),
        ("icon_256x256@2x.png", 512),
        ("icon_512x512.png", 512),
        ("icon_512x512@2x.png", 1024),
    ];

    for (name, size) in sizes {
        let resized = img.resize_exact(*size, *size, FilterType::Lanczos3);
        let out_path = iconset_dir.join(name);
        resized.save(&out_path).map_err(|e| ShipError::Icon {
            message: format!("failed to write {name}: {e}"),
        })?;
    }

    // Try iconutil to produce .icns
    let icns_path = cache_dir.join("AppIcon.icns");
    if let Ok(iconutil) = which::which("iconutil") {
        let mut cmd = std::process::Command::new(iconutil);
        cmd.args(["--convert", "icns", "--output"])
            .arg(&icns_path)
            .arg(&iconset_dir);

        match run_streaming(&mut cmd, progress, cancel, None, None)? {
            RunOutcome::Cancelled => return Err(ShipError::Cancelled),
            RunOutcome::Exited(outcome) if outcome.success => {
                return Ok(vec![icns_path]);
            }
            RunOutcome::Exited(_) | RunOutcome::TimedOut => {
                emit(progress, "iconutil failed, falling back to PNG icons");
            }
        }
    } else {
        emit(
            progress,
            "iconutil not found (not on macOS?), using PNG icons",
        );
    }

    // Fallback: cargo-packager accepts PNG icon paths too
    let mut paths = Vec::new();
    let png_32 = cache_dir.join("icon_32x32.png");
    let png_128 = cache_dir.join("icon_128x128.png");
    let png_256 = cache_dir.join("icon_256x256.png");
    let png_512 = cache_dir.join("icon_512x512.png");

    // Copy key sizes out of iconset dir
    for (src_name, dst) in [
        ("icon_32x32.png", &png_32),
        ("icon_128x128.png", &png_128),
        ("icon_256x256.png", &png_256),
        ("icon_512x512.png", &png_512),
    ] {
        let src = iconset_dir.join(src_name);
        fs::copy(&src, dst).map_err(|e| ShipError::Io {
            path: Some(src),
            source: e,
        })?;
        paths.push(dst.clone());
    }

    Ok(paths)
}

/// Generate Windows .ico with multiple resolutions.
fn generate_windows_ico(img: &DynamicImage, cache_dir: &Path) -> Result<Vec<PathBuf>, ShipError> {
    let ico_path = cache_dir.join("icon.ico");
    let sizes = [16u32, 32, 48, 256];

    // Build ICO file using the image crate's ICO encoder
    let file = fs::File::create(&ico_path).map_err(|e| ShipError::Io {
        path: Some(ico_path.clone()),
        source: e,
    })?;

    let encoder = image::codecs::ico::IcoEncoder::new(file);
    let mut images = Vec::new();

    for size in &sizes {
        let resized = img.resize_exact(*size, *size, FilterType::Lanczos3);
        let rgba = resized.to_rgba8();
        images.push((*size, rgba));
    }

    // Encode all images into the ICO
    let ico_images: Vec<_> = images
        .iter()
        .map(|(size, rgba)| {
            image::codecs::ico::IcoFrame::as_png(
                rgba.as_raw(),
                *size,
                *size,
                image::ColorType::Rgba8.into(),
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| ShipError::Icon {
            message: format!("failed to create ICO frames: {e}"),
        })?;

    encoder
        .encode_images(&ico_images)
        .map_err(|e| ShipError::Icon {
            message: format!("failed to write ICO: {e}"),
        })?;

    Ok(vec![ico_path])
}

/// Generate Linux hicolor PNGs.
fn generate_linux_icons(img: &DynamicImage, cache_dir: &Path) -> Result<Vec<PathBuf>, ShipError> {
    let sizes = [16u32, 32, 48, 64, 128, 256, 512];
    let mut paths = Vec::new();

    for size in &sizes {
        let resized = img.resize_exact(*size, *size, FilterType::Lanczos3);
        let path = cache_dir.join(format!("icon_{size}x{size}.png"));
        resized.save(&path).map_err(|e| ShipError::Icon {
            message: format!("failed to write {size}x{size} PNG: {e}"),
        })?;
        paths.push(path);
    }

    Ok(paths)
}

/// Generate web/PWA icons.
fn generate_web_icons(img: &DynamicImage, cache_dir: &Path) -> Result<Vec<PathBuf>, ShipError> {
    let mut paths = Vec::new();

    for (name, size) in [
        ("icon-192.png", 192u32),
        ("icon-512.png", 512),
        ("favicon-32.png", 32),
    ] {
        let resized = img.resize_exact(size, size, FilterType::Lanczos3);
        let path = cache_dir.join(name);
        resized.save(&path).map_err(|e| ShipError::Icon {
            message: format!("failed to write {name}: {e}"),
        })?;
        paths.push(path);
    }

    Ok(paths)
}

/// Find cached icons for a platform.
fn find_cached_icons(cache_dir: &Path, platform: Platform) -> Vec<PathBuf> {
    match platform {
        Platform::Macos => {
            let icns = cache_dir.join("AppIcon.icns");
            if icns.exists() {
                return vec![icns];
            }
            // Fallback PNGs
            [32, 128, 256, 512]
                .iter()
                .map(|s| cache_dir.join(format!("icon_{s}x{s}.png")))
                .filter(|p| p.exists())
                .collect()
        }
        Platform::Windows => {
            let ico = cache_dir.join("icon.ico");
            if ico.exists() { vec![ico] } else { vec![] }
        }
        Platform::Linux => [16, 32, 48, 64, 128, 256, 512]
            .iter()
            .map(|s| cache_dir.join(format!("icon_{s}x{s}.png")))
            .filter(|p| p.exists())
            .collect(),
        Platform::Web => ["icon-192.png", "icon-512.png", "favicon-32.png"]
            .iter()
            .map(|n| cache_dir.join(n))
            .filter(|p| p.exists())
            .collect(),
    }
}

/// SHA-256 hash of a file, returned as hex string.
fn hash_file(path: &Path) -> Result<String, ShipError> {
    let data = fs::read(path).map_err(|e| ShipError::Io {
        path: Some(path.to_path_buf()),
        source: e,
    })?;
    let mut hasher = Sha256::new();
    hasher.update(&data);
    Ok(hex::encode(hasher.finalize()))
}

fn emit(progress: &Option<ProgressCallback>, msg: &str) {
    if let Some(cb) = progress {
        cb(PipelineEvent::Output {
            line: msg.to_string(),
            is_stderr: false,
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn unset_icon_source_warns_and_returns_empty_output() {
        let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let warnings_cb = Arc::clone(&warnings);
        let progress: Option<ProgressCallback> = Some(Arc::new(move |ev| {
            if let PipelineEvent::Warning { message } = ev {
                warnings_cb.lock().unwrap().push(message);
            }
        }));

        let output = generate_icons(
            &IconConfig::default(),
            Platform::Linux,
            Path::new("."),
            &progress,
        )
        .expect("unset icon should not error");
        assert!(output.icon_paths.is_empty());
        assert_eq!(warnings.lock().unwrap().len(), 1);
    }

    #[test]
    fn explicit_missing_icon_source_still_errors() {
        let cfg = IconConfig {
            source: Some(PathBuf::from("assets/does-not-exist.png")),
            ..IconConfig::default()
        };
        let err = generate_icons(&cfg, Platform::Linux, Path::new("."), &None).unwrap_err();
        assert!(matches!(err, ShipError::Icon { .. }));
    }
}

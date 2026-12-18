//! Icon generation — one source PNG to all platform icon formats.

use crate::compile;
use crate::config::{IconConfig, Platform};
use crate::error::ShipError;
use crate::process::{
    CancelToken, ProgressCallback, RunOutcome, emit_output, emit_warning, run_streaming,
};
use crate::tool_env::{tool_command, which_tool};
use image::DynamicImage;
use image::imageops::FilterType;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

/// Maximum accepted source icon file size (50 MiB) to guard against abusive inputs.
const MAX_ICON_FILE_BYTES: u64 = 50 * 1024 * 1024;

/// Maximum accepted source icon width or height in pixels (4096×4096).
const MAX_ICON_DIMENSION: u32 = 4096;

/// Result of the icon generation stage.
#[derive(Debug, Clone)]
pub struct IconOutput {
    /// Paths to generated/resolved icon files for cargo-packager.
    pub icon_paths: Vec<PathBuf>,
}

/// Run the icon generation stage with optional cooperative cancellation.
///
/// If pre-built `.icns`/`.ico` files are specified in config, returns those directly.
/// If no icon source is configured, emits [`crate::pipeline::PipelineEvent::Warning`] and
/// returns an empty [`IconOutput`] so projects can ship before icons exist.
/// Otherwise validates the source image (size and header dimensions), checks the
/// per-platform SHA-256 cache, and generates icons for `platform`.
pub(crate) fn generate_icons(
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
        emit_warning(
            progress,
            "No icon source configured — bundling without an application icon",
        );
        return Ok(IconOutput {
            icon_paths: Vec::new(),
        });
    };

    let source_path = project_dir.join(source);
    let (width, height) = validate_icon_source(&source_path)?;

    // Check per-platform SHA-256 cache so updating a source PNG and rebuilding
    // one platform never leaves another platform serving stale cached icons.
    let cache_dir = compile::target_dir(project_dir).join("ship-icons");
    let hash = hash_file(&source_path)?;
    let hash_file_path = platform_hash_path(&cache_dir, platform);
    if hash_file_path.exists()
        && let Ok(cached_hash) = fs::read_to_string(&hash_file_path)
        && cached_hash.trim() == hash
        && let Some(icons) = find_complete_cached_icons(&cache_dir, platform)
    {
        emit_output(progress, "Icons cached, skipping generation");
        return Ok(IconOutput { icon_paths: icons });
    }

    if width != height {
        emit_warning(
            progress,
            format!(
                "Icon source {} is {width}x{height} (non-square) — icons will be scaled to square dimensions",
                source_path.display()
            ),
        );
    }

    emit_output(progress, "Generating icons from source PNG");

    // Load source image (bounds already verified before allocating pixel buffers)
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

    // Write per-platform hash for cache
    fs::write(&hash_file_path, &hash).map_err(|e| ShipError::Io {
        path: Some(hash_file_path),
        source: e,
    })?;

    Ok(IconOutput { icon_paths })
}

/// Validate icon file existence, byte size, and decoded header dimensions
/// before allocating pixel buffers.
fn validate_icon_source(source_path: &Path) -> Result<(u32, u32), ShipError> {
    if !source_path.exists() {
        return Err(ShipError::Icon {
            message: format!("icon source not found: {}", source_path.display()),
        });
    }

    let meta = fs::metadata(source_path).map_err(|source| ShipError::Io {
        path: Some(source_path.to_path_buf()),
        source,
    })?;

    if !meta.is_file() {
        return Err(ShipError::Icon {
            message: format!(
                "icon source must be a regular file: {}",
                source_path.display()
            ),
        });
    }

    validate_icon_file_size(source_path, meta.len())?;

    let reader = image::ImageReader::open(source_path)
        .map_err(|source| ShipError::Io {
            path: Some(source_path.to_path_buf()),
            source,
        })?
        .with_guessed_format()
        .map_err(|source| ShipError::Io {
            path: Some(source_path.to_path_buf()),
            source,
        })?;

    let (width, height) = reader.into_dimensions().map_err(|e| ShipError::Icon {
        message: format!(
            "failed to read icon dimensions from {}: {e}",
            source_path.display()
        ),
    })?;

    validate_icon_dimensions(source_path, width, height)?;

    Ok((width, height))
}

fn validate_icon_file_size(path: &Path, byte_len: u64) -> Result<(), ShipError> {
    if byte_len > MAX_ICON_FILE_BYTES {
        return Err(ShipError::Icon {
            message: format!(
                "icon source exceeds maximum allowed size of {} MiB ({} bytes): {}",
                MAX_ICON_FILE_BYTES / (1024 * 1024),
                byte_len,
                path.display()
            ),
        });
    }
    Ok(())
}

fn validate_icon_dimensions(path: &Path, width: u32, height: u32) -> Result<(), ShipError> {
    if width == 0 || height == 0 {
        return Err(ShipError::Icon {
            message: format!(
                "icon source has zero dimension ({width}x{height}): {}",
                path.display()
            ),
        });
    }
    if width > MAX_ICON_DIMENSION || height > MAX_ICON_DIMENSION {
        return Err(ShipError::Icon {
            message: format!(
                "icon source dimensions {width}x{height} exceed maximum {MAX_ICON_DIMENSION}x{MAX_ICON_DIMENSION}: {}",
                path.display()
            ),
        });
    }
    Ok(())
}

fn platform_hash_path(cache_dir: &Path, platform: Platform) -> PathBuf {
    cache_dir.join(format!(".hash-{}", platform.as_str()))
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
    if let Some(iconutil) = which_tool("iconutil") {
        let mut cmd = tool_command(iconutil);
        cmd.args(["--convert", "icns", "--output"])
            .arg(&icns_path)
            .arg(&iconset_dir);

        match run_streaming(&mut cmd, progress, cancel, None, None)? {
            RunOutcome::Cancelled => return Err(ShipError::Cancelled),
            RunOutcome::Exited(outcome) if outcome.success => {
                return Ok(vec![icns_path]);
            }
            RunOutcome::Exited(_) | RunOutcome::TimedOut => {
                emit_output(progress, "iconutil failed, falling back to PNG icons");
            }
        }
    } else {
        emit_output(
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

/// Find cached icons for `platform`, returning `Some` only when the full
/// expected set for that platform is present on disk.
fn find_complete_cached_icons(cache_dir: &Path, platform: Platform) -> Option<Vec<PathBuf>> {
    match platform {
        Platform::Macos => {
            let icns = cache_dir.join("AppIcon.icns");
            if icns.is_file() {
                return Some(vec![icns]);
            }
            let fallback: Vec<PathBuf> = [32, 128, 256, 512]
                .iter()
                .map(|s| cache_dir.join(format!("icon_{s}x{s}.png")))
                .collect();
            fallback.iter().all(|p| p.is_file()).then_some(fallback)
        }
        Platform::Windows => {
            let ico = cache_dir.join("icon.ico");
            ico.is_file().then(|| vec![ico])
        }
        Platform::Linux => {
            let pngs: Vec<PathBuf> = [16, 32, 48, 64, 128, 256, 512]
                .iter()
                .map(|s| cache_dir.join(format!("icon_{s}x{s}.png")))
                .collect();
            pngs.iter().all(|p| p.is_file()).then_some(pngs)
        }
        Platform::Web => {
            let pngs: Vec<PathBuf> = ["icon-192.png", "icon-512.png", "favicon-32.png"]
                .iter()
                .map(|n| cache_dir.join(n))
                .collect();
            pngs.iter().all(|p| p.is_file()).then_some(pngs)
        }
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::pipeline::PipelineEvent;
    use image::{ImageBuffer, Rgba};
    use std::sync::{Arc, Mutex};

    fn write_solid_png(path: &Path, width: u32, height: u32, color: [u8; 4]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let img = ImageBuffer::from_pixel(width, height, Rgba(color));
        img.save(path).unwrap();
    }

    fn setup_project(width: u32, height: u32, color: [u8; 4]) -> (tempfile::TempDir, IconConfig) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"icon-test\"\nversion = \"0.1.0\"\n[workspace]\n",
        )
        .unwrap();
        let icon_path = dir.path().join("assets/icon.png");
        write_solid_png(&icon_path, width, height, color);
        let cfg = IconConfig {
            source: Some(PathBuf::from("assets/icon.png")),
            ..Default::default()
        };
        (dir, cfg)
    }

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
            None,
        )
        .expect("unset icon should not error");
        assert!(output.icon_paths.is_empty());
        assert_eq!(warnings.lock().unwrap().len(), 1);
    }

    #[test]
    fn explicit_missing_icon_source_still_errors() {
        let cfg = IconConfig {
            source: Some(PathBuf::from("assets/does-not-exist.png")),
            ..Default::default()
        };
        let err = generate_icons(&cfg, Platform::Linux, Path::new("."), &None, None).unwrap_err();
        assert!(matches!(err, ShipError::Icon { .. }));
    }

    #[test]
    fn generates_linux_web_and_windows_icons_with_expected_dimensions() {
        let (dir, cfg) = setup_project(256, 256, [220, 60, 40, 255]);

        // Linux: 7 hicolor PNG sizes.
        let linux = generate_icons(&cfg, Platform::Linux, dir.path(), &None, None).unwrap();
        let expected_linux = [16u32, 32, 48, 64, 128, 256, 512];
        assert_eq!(linux.icon_paths.len(), expected_linux.len());
        for (path, expected_size) in linux.icon_paths.iter().zip(expected_linux) {
            let (w, h) = image::image_dimensions(path).unwrap();
            assert_eq!((w, h), (expected_size, expected_size));
        }

        // Web: 192, 512, 32 favicon.
        let web = generate_icons(&cfg, Platform::Web, dir.path(), &None, None).unwrap();
        let expected_web = [192u32, 512, 32];
        assert_eq!(web.icon_paths.len(), expected_web.len());
        for (path, expected_size) in web.icon_paths.iter().zip(expected_web) {
            let (w, h) = image::image_dimensions(path).unwrap();
            assert_eq!((w, h), (expected_size, expected_size));
        }

        // Windows: valid multi-resolution ICO with 4 frames.
        let win = generate_icons(&cfg, Platform::Windows, dir.path(), &None, None).unwrap();
        assert_eq!(win.icon_paths.len(), 1);
        let ico_bytes = fs::read(&win.icon_paths[0]).unwrap();
        // ICO header: reserved=0x0000, type=0x0001 (ICO), count=0x0004 (16, 32, 48, 256).
        assert!(ico_bytes.len() > 6);
        assert_eq!(&ico_bytes[0..6], &[0x00, 0x00, 0x01, 0x00, 0x04, 0x00]);
    }

    #[test]
    fn generates_macos_icons_as_icns_or_png_fallback() {
        let (dir, cfg) = setup_project(256, 256, [40, 120, 220, 255]);
        let macos = generate_icons(&cfg, Platform::Macos, dir.path(), &None, None).unwrap();

        if macos.icon_paths.len() == 1 {
            assert_eq!(
                macos.icon_paths[0].extension().and_then(|e| e.to_str()),
                Some("icns")
            );
            let bytes = fs::read(&macos.icon_paths[0]).unwrap();
            assert_eq!(&bytes[0..4], b"icns");
        } else {
            let expected = [32u32, 128, 256, 512];
            assert_eq!(macos.icon_paths.len(), expected.len());
            for (path, size) in macos.icon_paths.iter().zip(expected) {
                let (w, h) = image::image_dimensions(path).unwrap();
                assert_eq!((w, h), (size, size));
            }
        }
    }

    #[test]
    fn icon_cache_hits_on_unchanged_source_and_invalidates_per_platform() {
        let (dir, cfg) = setup_project(128, 128, [255, 0, 0, 255]);

        // Initial generation for both Linux and Web (red).
        generate_icons(&cfg, Platform::Linux, dir.path(), &None, None).unwrap();
        let web_v1 = generate_icons(&cfg, Platform::Web, dir.path(), &None, None).unwrap();
        let web_192 = &web_v1.icon_paths[0];
        assert_eq!(
            image::open(web_192).unwrap().to_rgba8().get_pixel(0, 0).0,
            [255, 0, 0, 255]
        );

        // Second Web run with unchanged source should hit the cache.
        let logs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let logs_cb = Arc::clone(&logs);
        let progress: Option<ProgressCallback> = Some(Arc::new(move |ev| {
            if let PipelineEvent::Output { line, .. } = ev {
                logs_cb.lock().unwrap().push(line);
            }
        }));
        generate_icons(&cfg, Platform::Web, dir.path(), &progress, None).unwrap();
        assert!(
            logs.lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("Icons cached")),
            "expected cache hit message"
        );

        // Update source PNG to green, rebuild Linux first, then rebuild Web.
        // Web MUST regenerate from the green PNG instead of returning stale red icons.
        write_solid_png(
            &dir.path().join("assets/icon.png"),
            128,
            128,
            [0, 255, 0, 255],
        );
        generate_icons(&cfg, Platform::Linux, dir.path(), &None, None).unwrap();
        let web_v2 = generate_icons(&cfg, Platform::Web, dir.path(), &None, None).unwrap();
        let pixel = image::open(&web_v2.icon_paths[0])
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert_eq!(
            pixel,
            [0, 255, 0, 255],
            "web icons must not serve stale cached PNGs after another platform updated its hash"
        );
    }

    #[test]
    fn prebuilt_icns_and_ico_passthrough_skips_generation() {
        let dir = tempfile::tempdir().unwrap();
        let icns = dir.path().join("assets/custom.icns");
        let ico = dir.path().join("assets/custom.ico");
        fs::create_dir_all(dir.path().join("assets")).unwrap();
        fs::write(&icns, b"icns-placeholder").unwrap();
        fs::write(&ico, b"ico-placeholder").unwrap();

        let cfg = IconConfig {
            icns: Some(PathBuf::from("assets/custom.icns")),
            ico: Some(PathBuf::from("assets/custom.ico")),
            ..Default::default()
        };

        let mac = generate_icons(&cfg, Platform::Macos, dir.path(), &None, None).unwrap();
        assert_eq!(mac.icon_paths, vec![icns]);

        let win = generate_icons(&cfg, Platform::Windows, dir.path(), &None, None).unwrap();
        assert_eq!(win.icon_paths, vec![ico]);
    }

    #[test]
    fn validates_icon_file_size_and_dimension_limits_and_warns_non_square() {
        let dummy = Path::new("icon.png");
        assert!(validate_icon_file_size(dummy, MAX_ICON_FILE_BYTES).is_ok());
        assert!(validate_icon_file_size(dummy, MAX_ICON_FILE_BYTES + 1).is_err());

        assert!(validate_icon_dimensions(dummy, 1024, 1024).is_ok());
        assert!(validate_icon_dimensions(dummy, 0, 64).is_err());
        assert!(validate_icon_dimensions(dummy, MAX_ICON_DIMENSION + 1, 64).is_err());

        // Real PNG header exceeding MAX_ICON_DIMENSION fails before allocating a huge pixel buffer.
        let (dir, cfg) = setup_project(4097, 1, [0, 0, 0, 255]);
        let err = generate_icons(&cfg, Platform::Linux, dir.path(), &None, None).unwrap_err();
        assert!(err.to_string().contains("exceed maximum"), "got: {err}");

        // Non-square valid icon succeeds but emits a warning.
        let (ns_dir, ns_cfg) = setup_project(128, 64, [10, 20, 30, 255]);
        let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let warnings_cb = Arc::clone(&warnings);
        let progress: Option<ProgressCallback> = Some(Arc::new(move |ev| {
            if let PipelineEvent::Warning { message } = ev {
                warnings_cb.lock().unwrap().push(message);
            }
        }));
        generate_icons(&ns_cfg, Platform::Web, ns_dir.path(), &progress, None).unwrap();
        assert!(
            warnings
                .lock()
                .unwrap()
                .iter()
                .any(|w| w.contains("non-square")),
            "expected non-square warning"
        );
    }
}

use anyhow::{anyhow, Context, Result};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage, RgbaImage};
use std::fs::File;
use std::path::Path;

pub const RAW_EXTENSIONS: &[&str] = &["cr2", "cr3", "nef", "arw", "dng", "orf", "rw2", "raf"];

pub fn requires_extended_decoder(path: &Path) -> bool {
    let ext = extension(path);
    matches!(ext.as_str(), "avif" | "heic" | "heif") || RAW_EXTENSIONS.contains(&ext.as_str())
}

pub fn open(path: &Path) -> Result<DynamicImage> {
    let ext = extension(path);
    let result = if matches!(ext.as_str(), "heic" | "heif") {
        (|| decode(heifer::image_crate::HeifDecoder::new(File::open(path)?)?))()
    } else if RAW_EXTENSIONS.contains(&ext.as_str()) {
        open_raw(path)
    } else {
        (|| {
            decode(
                ImageReader::open(path)?
                    .with_guessed_format()?
                    .into_decoder()?,
            )
        })()
    };

    result.or_else(|native| {
        if !requires_extended_decoder(path) || !crate::thumbnails::ffmpeg_available() {
            return Err(native);
        }
        open_with_ffmpeg(path).with_context(|| format!("Built-in decoder: {native}"))
    })
}

/// An image reduced to fit a bounding square, with the dimensions of the original.
pub struct Scaled {
    pub image: DynamicImage,
    pub width: u32,
    pub height: u32,
}

/// Opens an image no larger than `bound` on either side. Much cheaper than `open` for WebP,
/// where the decoder scales while it decodes.
pub fn open_scaled(path: &Path, bound: u32) -> Result<Scaled> {
    if extension(path) == "webp" {
        if let Some(scaled) = open_webp_scaled(&std::fs::read(path)?, bound) {
            return Ok(scaled);
        }
    }
    let image = open(path)?;
    Ok(Scaled { width: image.width(), height: image.height(), image: fit_within(&image, bound) })
}

fn fitted_size(width: u32, height: u32, bound: u32) -> (u32, u32) {
    if width <= bound && height <= bound {
        return (width, height);
    }
    let ratio = f64::from(bound) / f64::from(width.max(height));
    let scale = |side: u32| ((f64::from(side) * ratio).round() as u32).clamp(1, bound);
    (scale(width), scale(height))
}

/// Shrinks an image to fit a bounding square. Smaller images keep their size.
pub fn fit_within(image: &DynamicImage, bound: u32) -> DynamicImage {
    let (width, height) = fitted_size(image.width(), image.height(), bound);
    resize_exact(image, width, height)
}

/// Resizes to exactly this size, ignoring the aspect ratio.
pub fn resize_exact(image: &DynamicImage, width: u32, height: u32) -> DynamicImage {
    use fast_image_resize::{FilterType, ResizeAlg, ResizeOptions, Resizer};

    if (width, height) == (image.width(), image.height()) {
        return image.clone();
    }
    let mut target = DynamicImage::new(width, height, image.color());
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear));
    match Resizer::new().resize(image, &mut target, &options) {
        Ok(()) => target,
        Err(_) => image.resize_exact(width, height, image::imageops::FilterType::Triangle),
    }
}

/// Returns `None` for anything libwebp's still-image decoder does not handle, such as
/// animations, so the caller can fall back to the general decoder.
fn open_webp_scaled(data: &[u8], bound: u32) -> Option<Scaled> {
    use libwebp_sys::{
        VP8StatusCode, WEBP_CSP_MODE, WebPDecode, WebPDecoderConfig, WebPGetFeatures,
    };

    let mut config = WebPDecoderConfig::new().ok()?;
    // SAFETY: `data` outlives the call and its real length is passed.
    let status = unsafe { WebPGetFeatures(data.as_ptr(), data.len(), &mut config.input) };
    if status != VP8StatusCode::VP8_STATUS_OK || config.input.has_animation != 0 {
        return None;
    }
    let (full_width, full_height) = (config.input.width as u32, config.input.height as u32);
    let has_alpha = config.input.has_alpha != 0;
    let (width, height) = fitted_size(full_width, full_height, bound);

    let stride = width as usize * if has_alpha { 4 } else { 3 };
    let mut pixels = vec![0u8; stride * height as usize];
    config.options.use_threads = 1;
    config.options.use_scaling = 1;
    config.options.scaled_width = width as i32;
    config.options.scaled_height = height as i32;
    config.output.colorspace =
        if has_alpha { WEBP_CSP_MODE::MODE_RGBA } else { WEBP_CSP_MODE::MODE_RGB };
    config.output.is_external_memory = 1;
    config.output.u.RGBA.rgba = pixels.as_mut_ptr();
    config.output.u.RGBA.stride = stride as i32;
    config.output.u.RGBA.size = pixels.len();
    // SAFETY: the output buffer is exactly `height` rows of `stride` bytes and stays alive.
    if unsafe { WebPDecode(data.as_ptr(), data.len(), &mut config) } != VP8StatusCode::VP8_STATUS_OK {
        return None;
    }

    let mut image = if has_alpha {
        DynamicImage::ImageRgba8(RgbaImage::from_raw(width, height, pixels)?)
    } else {
        DynamicImage::ImageRgb8(RgbImage::from_raw(width, height, pixels)?)
    };
    let orientation = ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::WebP)
        .into_decoder()
        .and_then(|mut decoder| decoder.orientation())
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    image.apply_orientation(orientation);
    let turned = image.width() != width || (image.height() != height);
    let (width, height) = if turned { (full_height, full_width) } else { (full_width, full_height) };
    Some(Scaled { image, width, height })
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn decode(mut decoder: impl ImageDecoder) -> Result<DynamicImage> {
    let mut limits = image::Limits::default();
    limits.reserve(decoder.total_bytes())?;
    decoder.set_limits(limits)?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

fn open_raw(path: &Path) -> Result<DynamicImage> {
    use flashraw::{DecodeOptions, FlashRaw, OutputFormat, RawPixelData};

    let raw = FlashRaw::open_path(path)?;
    let frame = raw.decode(DecodeOptions {
        output: OutputFormat::Rgba8,
        ..Default::default()
    })?;
    let RawPixelData::U8(pixels) = frame.data else {
        return Err(anyhow!("RAW decoder returned an unexpected pixel format"));
    };
    RgbaImage::from_raw(frame.width, frame.height, pixels)
        .map(DynamicImage::ImageRgba8)
        .context("Invalid RAW frame dimensions")
}

fn open_with_ffmpeg(path: &Path) -> Result<DynamicImage> {
    let output = crate::thumbnails::ffmpeg_command()
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-protocol_whitelist",
            "file,pipe",
            "-i",
        ])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-f",
            "image2pipe",
            "-c:v",
            "png",
            "pipe:1",
        ])
        .output()?;
    if !output.status.success() {
        return Err(anyhow!(
            "FFmpeg could not decode this image: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(image::load_from_memory_with_format(
        &output.stdout,
        image::ImageFormat::Png,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_webp_matches_the_full_decoder() {
        let path = std::env::temp_dir().join(format!("hive_webp_fixture_{}.webp", uuid::Uuid::new_v4()));
        let source = RgbImage::from_fn(1600, 1000, |x, y| image::Rgb([(x / 7) as u8, (y / 4) as u8, 90]));
        source.save(&path).unwrap();
        let scaled = open_scaled(&path, 800).unwrap();
        assert_eq!((scaled.width, scaled.height), (1600, 1000));
        assert_eq!((scaled.image.width(), scaled.image.height()), (800, 500));
        let expected = fit_within(&open(&path).unwrap(), 800).to_rgb8();
        for (got, want) in scaled.image.to_rgb8().iter().zip(expected.iter()) {
            assert!(got.abs_diff(*want) <= 4, "{got} vs {want}");
        }
        assert_eq!(open_scaled(&path, 4000).unwrap().image.width(), 1600, "never enlarged");
        let _ = std::fs::remove_file(path);
    }
}

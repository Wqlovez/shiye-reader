use image::{DynamicImage, ImageFormat, ImageReader, Limits};
use reader_model::{ErrorCode, ReaderError, ReaderResult};
use std::io::Cursor;

pub const IMAGE_MAX_COMPRESSED_BYTES: usize = 16 * 1024 * 1024;
pub const IMAGE_MAX_PIXELS: u64 = 16_000_000;
pub const IMAGE_MAX_SIDE: u32 = 8_192;
pub const IMAGE_MAX_ALLOC_BYTES: u64 = 96 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageMeta {
    pub mime: String,
    pub width: u32,
    pub height: u32,
}

pub fn sniff_image_kind(bytes: &[u8]) -> Option<ImageFormat> {
    match image::guess_format(bytes).ok()? {
        ImageFormat::Jpeg => Some(ImageFormat::Jpeg),
        ImageFormat::Png => Some(ImageFormat::Png),
        ImageFormat::WebP => Some(ImageFormat::WebP),
        _ => None,
    }
}

pub fn mime_for_kind(kind: ImageFormat) -> Option<&'static str> {
    match kind {
        ImageFormat::Jpeg => Some("image/jpeg"),
        ImageFormat::Png => Some("image/png"),
        ImageFormat::WebP => Some("image/webp"),
        _ => None,
    }
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(IMAGE_MAX_SIDE);
    limits.max_image_height = Some(IMAGE_MAX_SIDE);
    limits.max_alloc = Some(IMAGE_MAX_ALLOC_BYTES);
    limits
}

/// Fully decodes an image once under strict limits. This catches corrupt or
/// truncated images during import rather than turning them into blank pages.
pub fn decode_validated(
    bytes: &[u8],
    max_compressed: usize,
) -> ReaderResult<(DynamicImage, ImageMeta)> {
    if bytes.is_empty() || bytes.len() > max_compressed {
        return Err(ReaderError::new(ErrorCode::LimitExceeded, "image")
            .with_detail("image exceeds the compressed-size limit"));
    }
    let Some(kind) = sniff_image_kind(bytes) else {
        return Err(ReaderError::new(ErrorCode::UnsupportedFormat, "image")
            .with_detail("仅支持 JPEG、PNG 和静态 WebP 图片"));
    };
    let mime = mime_for_kind(kind).unwrap_or("application/octet-stream");
    let mut reader = ImageReader::with_format(Cursor::new(bytes), kind);
    reader.limits(limits());
    let image = match reader.decode() {
        Ok(image) => image,
        Err(image::ImageError::Limits(_)) => {
            return Err(
                ReaderError::new(ErrorCode::LimitExceeded, "image").with_detail("图片尺寸超出限制")
            )
        }
        Err(error) => {
            return Err(ReaderError::new(ErrorCode::ResourceUnavailable, "image")
                .with_detail(error.to_string()))
        }
    };
    let width = image.width();
    let height = image.height();
    if width == 0
        || height == 0
        || width > IMAGE_MAX_SIDE
        || height > IMAGE_MAX_SIDE
        || width as u64 * height as u64 > IMAGE_MAX_PIXELS
    {
        return Err(ReaderError::new(ErrorCode::LimitExceeded, "image")
            .with_detail("图片像素数超出 1600 万或单边超出 8192"));
    }
    Ok((
        image,
        ImageMeta {
            mime: mime.to_string(),
            width,
            height,
        },
    ))
}

pub fn validate_image_bytes(bytes: &[u8], max_compressed: usize) -> ReaderResult<ImageMeta> {
    let (_, meta) = decode_validated(bytes, max_compressed)?;
    Ok(meta)
}

/// Reads image dimensions from the header only. Used by the EPUB adapter to
/// attach width/height to placeholders before any decoding happens.
pub fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32, String)> {
    let kind = sniff_image_kind(bytes)?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), kind);
    reader.limits(limits());
    let (width, height) = reader.into_dimensions().ok()?;
    if width == 0
        || height == 0
        || width > IMAGE_MAX_SIDE
        || height > IMAGE_MAX_SIDE
        || width as u64 * height as u64 > IMAGE_MAX_PIXELS
    {
        return None;
    }
    Some((width, height, mime_for_kind(kind)?.to_string()))
}

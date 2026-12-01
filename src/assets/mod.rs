//! Deterministic asset validation over already acquired immutable bytes.
//! Filesystem acquisition and bundle delivery belong to separate IO boundaries.
pub mod bundle;
pub(crate) mod delivery;
mod font;
mod jpeg;
mod png;
pub(crate) mod source;
mod webp;

use crate::Diagnostic;
use serde::Serialize;

pub const MAX_IMAGE_BYTES: usize = crate::limits::DEFAULT.asset_image_bytes;
pub const MAX_FONT_BYTES: usize = crate::limits::DEFAULT.asset_font_bytes;
pub const MAX_ASSETS: usize = crate::limits::DEFAULT.asset_count;
pub const MAX_BUNDLE_BYTES: usize = crate::limits::DEFAULT.asset_bundle_bytes;
pub use font::FontFormat;
pub fn validate_font(bytes: &[u8]) -> Result<FontFormat, Diagnostic> {
    font::validate(bytes)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Dimensions {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Webp,
}
impl ImageFormat {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }
}

pub fn validate_image(bytes: &[u8]) -> Result<(ImageFormat, Dimensions), Diagnostic> {
    if bytes.len() > crate::limits::asset_image_bytes() {
        return Err(error("ASSET_SIZE", "image exceeds 8 MiB encoded bytes"));
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok((ImageFormat::Png, png::validate(bytes)?))
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        Ok((ImageFormat::Jpeg, jpeg::validate(bytes)?))
    } else if bytes.starts_with(b"RIFF") {
        Ok((ImageFormat::Webp, webp::validate(bytes)?))
    } else {
        Err(error(
            "ASSET_FORMAT",
            "expected PNG, JPEG or WebP image bytes",
        ))
    }
}

fn error(code: &str, message: &str) -> Diagnostic {
    Diagnostic::new(code, message, 0, 0)
}

fn dimensions(width: u32, height: u32) -> Result<Dimensions, Diagnostic> {
    if width == 0
        || height == 0
        || width as usize > crate::limits::asset_dimension()
        || height as usize > crate::limits::asset_dimension()
        || u64::from(width) * u64::from(height) > crate::limits::asset_pixels() as u64
    {
        return Err(error(
            "ASSET_DIMENSIONS",
            "image dimensions exceed the admitted pixel bounds",
        ));
    }
    Ok(Dimensions { width, height })
}

/// Validate PNG structure and advertised dimensions. Pixel decompression remains
/// the browser decoder's responsibility; this is not a complete decoder check.
pub fn validate_png(bytes: &[u8]) -> Result<Dimensions, Diagnostic> {
    if bytes.len() > crate::limits::asset_image_bytes() {
        return Err(error("ASSET_SIZE", "image exceeds 8 MiB encoded bytes"));
    }
    png::validate(bytes)
}

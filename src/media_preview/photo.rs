use std::{
    fs::File,
    io::{Cursor, Read},
    sync::Arc,
};

use gpui::RenderImage;
use image::{DynamicImage, Frame, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits};

use super::{PreviewError, PreviewKey, validate_file};

const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SOURCE_SIDE: u32 = 16_384;
const MAX_DECODER_BYTES: u64 = 160 * 1024 * 1024;
const MAX_SOURCE_PIXELS: u64 = 40_000_000;
const MAX_PREVIEW_SIDE: u32 = 2_560;

#[cfg(test)]
pub(super) fn decode(key: &PreviewKey, file: File) -> Result<Arc<RenderImage>, PreviewError> {
    sized(key, file, MAX_PREVIEW_SIDE)
}
pub(super) fn sized(
    key: &PreviewKey,
    file: File,
    side: u32,
) -> Result<Arc<RenderImage>, PreviewError> {
    decode_with_details(key, file, side, &mut None)
}
pub(super) fn full(
    key: &PreviewKey,
    file: File,
) -> Result<(Arc<RenderImage>, Option<String>), PreviewError> {
    let mut details = None;
    let frame = decode_with_details(key, file, MAX_PREVIEW_SIDE, &mut details)?;
    Ok((frame, details))
}
fn decode_with_details(
    key: &PreviewKey,
    file: File,
    side: u32,
    details: &mut Option<String>,
) -> Result<Arc<RenderImage>, PreviewError> {
    let length = file.metadata().map_err(PreviewError::read)?.len();
    if length > MAX_FILE_BYTES {
        return Err(PreviewError::Unsupported(
            "The photo is too large to preview.".into(),
        ));
    }
    // Some decoders buffer their entire input before processing image limits.
    // Snapshot a bounded number of bytes even if the open file grows mid-read.
    let mut bytes = Vec::with_capacity((length + 1) as usize);
    (&file)
        .take(length + 1)
        .read_to_end(&mut bytes)
        .map_err(PreviewError::read)?;
    if bytes.len() as u64 != length {
        return Err(PreviewError::changed());
    }
    validate_file(key, &file)?;
    #[cfg(target_os = "macos")]
    if side == MAX_PREVIEW_SIDE {
        *details = super::imageio::details(&bytes);
    }
    #[cfg(target_os = "macos")]
    if key
        .path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("heic") || ext.eq_ignore_ascii_case("heif"))
    {
        let pixels = super::imageio::decode(bytes, MAX_SOURCE_SIDE, MAX_SOURCE_PIXELS, side)?;
        validate_file(key, &file)?;
        return Ok(Arc::new(RenderImage::new([Frame::new(pixels)])));
    }
    let mut reader = ImageReader::new(Cursor::new(bytes));
    if let Ok(format) = ImageFormat::from_path(&key.path) {
        reader.set_format(format);
    }
    let mut reader = reader.with_guessed_format().map_err(PreviewError::read)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_SIDE);
    limits.max_image_height = Some(MAX_SOURCE_SIDE);
    limits.max_alloc = Some(MAX_DECODER_BYTES);
    reader.limits(limits);

    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_SOURCE_PIXELS
        || decoder.total_bytes() > MAX_DECODER_BYTES
    {
        return Err(PreviewError::Unsupported(
            "The photo dimensions exceed the preview limit.".into(),
        ));
    }
    if side == MAX_PREVIEW_SIDE && details.is_none() {
        *details = Some(format!("{width} × {height}"));
    }
    let orientation = decoder.orientation().map_err(decode_error)?;
    let mut photo = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    if width > side || height > side {
        photo = photo.thumbnail(side, side);
    }
    photo.apply_orientation(orientation);
    let mut pixels = photo.into_rgba8();
    // GPUI expects BGRA even though the frame container is named RGBA.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    validate_file(key, &file)?;
    Ok(Arc::new(RenderImage::new([Frame::new(pixels)])))
}

fn decode_error(error: ImageError) -> PreviewError {
    match error {
        ImageError::Unsupported(_) => {
            PreviewError::Unsupported("This photo format cannot be previewed.".into())
        }
        ImageError::Limits(_) => {
            PreviewError::Unsupported("The photo dimensions exceed the preview limit.".into())
        }
        _ => PreviewError::Failed(format!("Could not decode the photo. {error}")),
    }
}

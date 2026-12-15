//! Image I/O supplies a bounded, orientation-aware HEIC thumbnail on macOS.
use std::{ptr, sync::Arc};

use core_foundation::{
    base::{CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    data::{CFData, CFDataRef},
    dictionary::{CFDictionary, CFDictionaryRef},
    number::CFNumber,
    string::{CFString, CFStringRef},
};
use core_graphics::geometry::{CGPoint, CGRect, CGSize};
use image::RgbaImage;

use super::PreviewError;

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    static kCGImagePropertyPixelWidth: CFStringRef;
    static kCGImagePropertyPixelHeight: CFStringRef;
    static kCGImageSourceShouldCache: CFStringRef;
    static kCGImageSourceCreateThumbnailFromImageAlways: CFStringRef;
    static kCGImageSourceCreateThumbnailWithTransform: CFStringRef;
    static kCGImageSourceThumbnailMaxPixelSize: CFStringRef;

    fn CGImageSourceCreateWithData(data: CFDataRef, options: CFDictionaryRef) -> CFTypeRef;
    fn CGImageSourceGetPrimaryImageIndex(source: CFTypeRef) -> usize;
    fn CGImageSourceCopyPropertiesAtIndex(
        source: CFTypeRef,
        index: usize,
        options: CFDictionaryRef,
    ) -> CFDictionaryRef;
    fn CGImageSourceCreateThumbnailAtIndex(
        source: CFTypeRef,
        index: usize,
        options: CFDictionaryRef,
    ) -> CFTypeRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: CFStringRef;

    fn CGColorSpaceCreateWithName(name: CFStringRef) -> CFTypeRef;
    fn CGImageGetWidth(image: CFTypeRef) -> usize;
    fn CGImageGetHeight(image: CFTypeRef) -> usize;
    fn CGBitmapContextCreate(
        data: *mut u8,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CFTypeRef,
        bitmap_info: u32,
    ) -> CFTypeRef;
    fn CGContextDrawImage(context: CFTypeRef, rect: CGRect, image: CFTypeRef);
}

pub(super) fn decode(
    bytes: Vec<u8>,
    max_source_side: u32,
    max_source_pixels: u64,
    max_preview_side: u32,
) -> Result<RgbaImage, PreviewError> {
    let data = CFData::from_arc(Arc::new(bytes));
    // Each Create/Copy result is checked for null before its owning CF wrapper.
    unsafe {
        let options = CFDictionary::from_CFType_pairs(&[(
            CFString::wrap_under_get_rule(kCGImageSourceShouldCache),
            CFBoolean::false_value(),
        )]);
        let source =
            CGImageSourceCreateWithData(data.as_concrete_TypeRef(), options.as_concrete_TypeRef());
        if source.is_null() {
            return Err(decode_error());
        }
        let source = CFType::wrap_under_create_rule(source);
        let cursor = CGImageSourceGetPrimaryImageIndex(source.as_CFTypeRef());
        let properties =
            CGImageSourceCopyPropertiesAtIndex(source.as_CFTypeRef(), cursor, ptr::null());
        if properties.is_null() {
            return Err(decode_error());
        }
        let properties = CFDictionary::<CFString, CFType>::wrap_under_create_rule(properties);
        let dimension = |key| {
            let key = CFString::wrap_under_get_rule(key);
            properties
                .find(&key)?
                .downcast::<CFNumber>()?
                .to_i64()?
                .try_into()
                .ok()
        };
        let (Some(width), Some(height)): (Option<u32>, Option<u32>) = (
            dimension(kCGImagePropertyPixelWidth),
            dimension(kCGImagePropertyPixelHeight),
        ) else {
            return Err(decode_error());
        };
        if width > max_source_side
            || height > max_source_side
            || u64::from(width) * u64::from(height) > max_source_pixels
        {
            return Err(PreviewError::Unsupported(
                "The photo dimensions exceed the preview limit.".into(),
            ));
        }
        let thumbnail_options = CFDictionary::from_CFType_pairs(&[
            (
                CFString::wrap_under_get_rule(kCGImageSourceCreateThumbnailFromImageAlways),
                CFBoolean::true_value().as_CFType(),
            ),
            (
                CFString::wrap_under_get_rule(kCGImageSourceCreateThumbnailWithTransform),
                CFBoolean::true_value().as_CFType(),
            ),
            (
                CFString::wrap_under_get_rule(kCGImageSourceThumbnailMaxPixelSize),
                CFNumber::from(i64::from(max_preview_side)).as_CFType(),
            ),
        ]);
        let thumbnail = CGImageSourceCreateThumbnailAtIndex(
            source.as_CFTypeRef(),
            cursor,
            thumbnail_options.as_concrete_TypeRef(),
        );
        if thumbnail.is_null() {
            return Err(decode_error());
        }
        let thumbnail = CFType::wrap_under_create_rule(thumbnail);
        render_thumbnail(&thumbnail, max_preview_side as usize)
    }
}

pub(super) fn render_thumbnail(image: &CFType, max_side: usize) -> Result<RgbaImage, PreviewError> {
    // The CF object is a retained CGImage returned by Image I/O.
    let width = unsafe { CGImageGetWidth(image.as_CFTypeRef()) };
    let height = unsafe { CGImageGetHeight(image.as_CFTypeRef()) };
    if width == 0 || height == 0 || width > max_side || height > max_side {
        return Err(decode_error());
    }
    let color_space = unsafe { CGColorSpaceCreateWithName(kCGColorSpaceSRGB) };
    if color_space.is_null() {
        return Err(decode_error());
    }
    let color_space = unsafe { CFType::wrap_under_create_rule(color_space) };
    let row_bytes = width * 4;
    let mut pixels = vec![0; row_bytes * height];
    // Little-endian ARGB is BGRA in memory. The buffer outlives the context.
    const LITTLE_ENDIAN_PREMULTIPLIED_FIRST: u32 = (2 << 12) | 2;
    let context = unsafe {
        CGBitmapContextCreate(
            pixels.as_mut_ptr(),
            width,
            height,
            8,
            row_bytes,
            color_space.as_CFTypeRef(),
            LITTLE_ENDIAN_PREMULTIPLIED_FIRST,
        )
    };
    if context.is_null() {
        return Err(decode_error());
    }
    let context = unsafe { CFType::wrap_under_create_rule(context) };
    let rect = CGRect::new(
        &CGPoint::new(0.0, 0.0),
        &CGSize::new(width as f64, height as f64),
    );
    unsafe { CGContextDrawImage(context.as_CFTypeRef(), rect, image.as_CFTypeRef()) };
    drop(context);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        if (1..255).contains(&alpha) {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    RgbaImage::from_raw(width as u32, height as u32, pixels).ok_or_else(decode_error)
}

fn decode_error() -> PreviewError {
    PreviewError::Failed("Could not decode this HEIC or HEIF photo.".into())
}

/// Read orientation-independent source dimensions and optional camera tags from
/// the same size-limited byte snapshot used by the photo decoder.
pub(super) fn details(bytes: &[u8]) -> Option<String> {
    let data = CFData::from_buffer(bytes);
    // The Create/Copy calls return owned references; borrowed dictionary values
    // are type-checked before use. Nothing borrowed leaves this scope.
    unsafe {
        let source = CGImageSourceCreateWithData(data.as_concrete_TypeRef(), ptr::null());
        if source.is_null() {
            return None;
        }
        let source = CFType::wrap_under_create_rule(source);
        let properties = CGImageSourceCopyPropertiesAtIndex(
            source.as_CFTypeRef(),
            CGImageSourceGetPrimaryImageIndex(source.as_CFTypeRef()),
            ptr::null(),
        );
        if properties.is_null() {
            return None;
        }
        let properties = CFDictionary::<CFString, CFType>::wrap_under_create_rule(properties);
        let number = |key| {
            properties
                .find(CFString::wrap_under_get_rule(key))?
                .downcast::<CFNumber>()?
                .to_i64()
        };
        let mut text = format!(
            "{} × {}",
            number(kCGImagePropertyPixelWidth)?,
            number(kCGImagePropertyPixelHeight)?
        );
        for (group, name) in [("{TIFF}", "Model"), ("{Exif}", "DateTimeOriginal")] {
            if let Some(dict) = properties
                .find(CFString::new(group))
                .and_then(|d| d.downcast::<CFDictionary>())
                && let Some(value) = dict.find(CFString::new(name).as_CFTypeRef().cast())
            {
                let field = CFType::wrap_under_get_rule(*value);
                if let Some(s) = field.downcast::<CFString>() {
                    text.push_str(" · ");
                    text.extend(s.to_string().chars().filter(|c| !c.is_control()).take(64));
                }
            }
        }
        Some(text)
    }
}

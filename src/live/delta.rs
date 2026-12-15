//! Final visual checks can use the changed rectangle. A crop never authorizes input.
use super::Frame;
use image::{codecs::jpeg::JpegEncoder, imageops, ImageFormat};

pub(super) fn changed_region(before: &Frame, after: &Frame) -> Option<(Vec<u8>, u32, u32)> {
    if before.target_pid != after.target_pid
        || before.view != after.view
        || before.jpeg == after.jpeg
    {
        return None;
    }
    let decode = |image: &Frame| {
        image::load_from_memory_with_format(&image.jpeg, ImageFormat::Jpeg)
            .ok()
            .map(|v| v.into_rgb8())
    };
    let a = decode(before)?;
    let b = decode(after)?;
    let (width, height) = b.dimensions();
    if a.dimensions() != (width, height) || (width, height) != (after.width, after.height) {
        return None;
    }
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
    for (y, (old, new)) in a.rows().zip(b.rows()).enumerate() {
        for (x, (p, q)) in old.zip(new).enumerate() {
            if p != q {
                left = left.min(x as u32);
                top = top.min(y as u32);
                right = right.max(x as u32 + 1);
                bottom = bottom.max(y as u32 + 1);
            }
        }
    }
    if right <= left {
        return None;
    }
    // Include nearby labels. Prefer the original when cropping saves little.
    left = left.saturating_sub(64);
    top = top.saturating_sub(64);
    let w = (right + 64).min(width) - left;
    let h = (bottom + 64).min(height) - top;
    if u64::from(w) * u64::from(h) * 2 > u64::from(width) * u64::from(height) {
        return None;
    }
    let crop = imageops::crop_imm(&b, left, top, w, h).to_image();
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&crop)
        .ok()?;
    (jpeg.len() < after.jpeg.len()).then_some((jpeg, w, h))
}

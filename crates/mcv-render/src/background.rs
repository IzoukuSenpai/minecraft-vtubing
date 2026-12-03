//! Decor : decodage des images de fond (entree non fiable) et decor par defaut.

use image::{DynamicImage, ImageFormat, ImageReader, Limits};
use std::io::Cursor;

/// Cote maximal accepte pour une image de fond.
pub const MAX_BACKGROUND_DIM: u32 = 8192;

/// Allocation maximale du decodeur (300 Mio).
const MAX_DECODER_ALLOC: u64 = 300 * 1024 * 1024;

/// Image de fond en RGBA 8 bits (le canal alpha est ignore au rendu).
#[derive(Debug, Clone)]
pub struct Background {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("unsupported image format (PNG or JPEG only)")]
    UnsupportedFormat,
    #[error("image too large: {0}x{1}")]
    TooLarge(u32, u32),
    #[error("invalid image")]
    InvalidImage,
}

/// Decode un decor PNG ou JPEG (entree non fiable).
///
/// Le format est detecte par les octets d'en-tete, les dimensions sont lues
/// avant tout decodage des pixels, et le decodeur est limite en dimensions
/// (8192) et en allocation (300 Mio).
pub fn decode_background(bytes: &[u8]) -> Result<Background, RenderError> {
    let format = detect_format(bytes).ok_or(RenderError::UnsupportedFormat)?;
    // Premiere lecture, sans limite : l'en-tete seul donne les dimensions (pour `TooLarge`).
    let mut probe = ImageReader::with_format(Cursor::new(bytes), format);
    probe.no_limits();
    let (width, height) = probe
        .into_dimensions()
        .map_err(|_| RenderError::InvalidImage)?;
    if width > MAX_BACKGROUND_DIM || height > MAX_BACKGROUND_DIM {
        return Err(RenderError::TooLarge(width, height));
    }
    if width == 0 || height == 0 {
        return Err(RenderError::InvalidImage);
    }
    // Un JPEG tronque est decode en partie sans erreur : exiger le marqueur de fin (EOI).
    if format == ImageFormat::Jpeg && !has_jpeg_eoi(bytes) {
        return Err(RenderError::InvalidImage);
    }
    let mut limits = Limits::no_limits();
    limits.max_image_width = Some(MAX_BACKGROUND_DIM);
    limits.max_image_height = Some(MAX_BACKGROUND_DIM);
    limits.max_alloc = Some(MAX_DECODER_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|_| RenderError::InvalidImage)?;
    let image = DynamicImage::from_decoder(decoder).map_err(|_| RenderError::InvalidImage)?;
    let rgba = image.into_rgba8();
    if rgba.dimensions() != (width, height) {
        return Err(RenderError::InvalidImage);
    }
    Ok(Background {
        rgba: rgba.into_raw(),
        width,
        height,
    })
}

fn has_jpeg_eoi(bytes: &[u8]) -> bool {
    let end = bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    bytes[..end].ends_with(&[0xFF, 0xD9])
}

fn detect_format(bytes: &[u8]) -> Option<ImageFormat> {
    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    const JPEG: [u8; 3] = [0xFF, 0xD8, 0xFF];
    if bytes.starts_with(&PNG) {
        Some(ImageFormat::Png)
    } else if bytes.starts_with(&JPEG) {
        Some(ImageFormat::Jpeg)
    } else {
        None
    }
}

/// Degrade vertical 16x9 : `#0B1020` en haut vers `#1E90FF` en bas.
pub fn default_background() -> Background {
    const TOP: [u8; 3] = [0x0B, 0x10, 0x20];
    const BOTTOM: [u8; 3] = [0x1E, 0x90, 0xFF];
    const WIDTH: u32 = 16;
    const HEIGHT: u32 = 9;
    let mut rgba = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for y in 0..HEIGHT {
        let t = y as f32 / (HEIGHT - 1) as f32;
        let lerp = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
        let row = [
            lerp(TOP[0], BOTTOM[0]),
            lerp(TOP[1], BOTTOM[1]),
            lerp(TOP[2], BOTTOM[2]),
            255,
        ];
        for _ in 0..WIDTH {
            rgba.extend_from_slice(&row);
        }
    }
    Background {
        rgba,
        width: WIDTH,
        height: HEIGHT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(img: DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn background_accepts_png_and_jpeg() {
        let png = encode(DynamicImage::new_rgba8(4, 3), ImageFormat::Png);
        let bg = decode_background(&png).unwrap();
        assert_eq!((bg.width, bg.height), (4, 3));
        assert_eq!(bg.rgba.len(), 4 * 3 * 4);

        let jpeg = encode(DynamicImage::new_rgb8(8, 8), ImageFormat::Jpeg);
        let bg = decode_background(&jpeg).unwrap();
        assert_eq!((bg.width, bg.height), (8, 8));
        assert_eq!(bg.rgba.len(), 8 * 8 * 4);
    }

    #[test]
    fn background_rejects_other_formats() {
        let gif: &[u8] = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;";
        let bmp: &[u8] = b"BM\x1e\x00\x00\x00\x00\x00\x00\x00\x1a\x00\x00\x00";
        for bytes in [gif, bmp, b"hello world".as_slice(), b"".as_slice()] {
            assert!(matches!(
                decode_background(bytes),
                Err(RenderError::UnsupportedFormat)
            ));
        }
    }

    #[test]
    fn background_rejects_oversized() {
        // Image reelle mais minuscule : seule l'en-tete annonce 8193 de large.
        let png = encode(DynamicImage::new_rgba8(8193, 10), ImageFormat::Png);
        assert!(matches!(
            decode_background(&png),
            Err(RenderError::TooLarge(8193, 10))
        ));
        let png = encode(DynamicImage::new_rgba8(10, 8193), ImageFormat::Png);
        assert!(matches!(
            decode_background(&png),
            Err(RenderError::TooLarge(10, 8193))
        ));
    }

    #[test]
    fn background_rejects_truncated() {
        // Pixels pseudo-aleatoires : les donnees compressees dominent le fichier.
        let mut seed = 0x2545_F491_u32;
        let raw: Vec<u8> = (0..32 * 32 * 4)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            })
            .collect();
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_raw(32, 32, raw).unwrap());
        let png = encode(img, ImageFormat::Png);
        for len in [12, png.len() / 2, png.len() * 3 / 4] {
            assert!(
                matches!(
                    decode_background(&png[..len]),
                    Err(RenderError::InvalidImage)
                ),
                "len {len}"
            );
        }
        // JPEG tronque (sans marqueur de fin).
        let raw: Vec<u8> = (0..32 * 32 * 3).map(|i| (i * 37 % 251) as u8).collect();
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_raw(32, 32, raw).unwrap());
        let jpeg = encode(img, ImageFormat::Jpeg);
        assert!(decode_background(&jpeg).is_ok());
        for len in [jpeg.len() / 2, jpeg.len() * 3 / 4, jpeg.len() - 2] {
            assert!(
                matches!(
                    decode_background(&jpeg[..len]),
                    Err(RenderError::InvalidImage)
                ),
                "jpeg len {len}"
            );
        }
    }

    #[test]
    fn default_background_is_16_by_9() {
        let bg = default_background();
        assert_eq!((bg.width, bg.height), (16, 9));
        assert_eq!(bg.rgba.len(), 16 * 9 * 4);
        assert_eq!(&bg.rgba[0..4], &[0x0B, 0x10, 0x20, 255]);
        let last = bg.rgba.len() - 4;
        assert_eq!(&bg.rgba[last..], &[0x1E, 0x90, 0xFF, 255]);
    }
}

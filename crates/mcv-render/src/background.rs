//! Decor : decodage des images de fond (entree non fiable) et decor par defaut.

/// Cote maximal accepte pour une image de fond.
pub const MAX_BACKGROUND_DIM: u32 = 8192;

/// Image de fond en RGBA 8 bits.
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

pub fn decode_background(_bytes: &[u8]) -> Result<Background, RenderError> {
    Err(RenderError::InvalidImage)
}

pub fn default_background() -> Background {
    Background {
        rgba: Vec::new(),
        width: 0,
        height: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat};
    use std::io::Cursor;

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
        let png = encode(DynamicImage::new_rgba8(16, 16), ImageFormat::Png);
        for len in [12, png.len() / 2, png.len() - 4] {
            assert!(
                matches!(
                    decode_background(&png[..len]),
                    Err(RenderError::InvalidImage)
                ),
                "len {len}"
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

use crate::{Skin, SkinError, SkinModel, MAX_SKIN_BYTES, SKIN_SIZE};

pub fn decode_skin_png(_bytes: &[u8], _model: Option<SkinModel>) -> Result<Skin, SkinError> {
    todo!()
}

pub fn fallback_skin() -> Skin {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;

    const BYTES_64: usize = 64 * 64 * 4;

    fn png(img: &RgbaImage) -> Vec<u8> {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    fn opaque(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba([10, 20, 30, 255]))
    }

    fn px(skin: &Skin, x: usize, y: usize) -> [u8; 4] {
        let i = (y * 64 + x) * 4;
        skin.rgba[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn decodes_64x64() {
        let s = decode_skin_png(&png(&opaque(64, 64)), None).unwrap();
        assert_eq!(s.rgba.len(), BYTES_64);
    }

    #[test]
    fn converts_64x32_to_64x64() {
        let s = decode_skin_png(&png(&opaque(64, 32)), None).unwrap();
        assert_eq!(s.rgba.len(), BYTES_64);
        assert_eq!(s.model, SkinModel::Classic);
    }

    #[test]
    fn legacy_left_limbs_are_mirrored() {
        let mut img = opaque(64, 32);
        img.put_pixel(44, 20, Rgba([255, 0, 0, 255]));
        let s = decode_skin_png(&png(&img), None).unwrap();
        assert_eq!(px(&s, 39, 52), [255, 0, 0, 255]);
        // Le bas de l'image doit etre transparent hors membres copies.
        assert_eq!(px(&s, 0, 40)[3], 0);
    }

    #[test]
    fn rejects_bad_dimensions() {
        for (w, h) in [(128, 128), (64, 63)] {
            let r = decode_skin_png(&png(&opaque(w, h)), None);
            assert!(matches!(r, Err(SkinError::BadDimensions(a, b)) if a == w && b == h));
        }
    }

    #[test]
    fn rejects_not_png() {
        assert!(matches!(
            decode_skin_png(b"hello", None),
            Err(SkinError::NotPng)
        ));
        let rgb = image::RgbImage::from_pixel(64, 64, image::Rgb([1, 2, 3]));
        let mut jpg = Vec::new();
        rgb.write_to(&mut Cursor::new(&mut jpg), ImageFormat::Jpeg)
            .unwrap();
        assert!(matches!(
            decode_skin_png(&jpg, None),
            Err(SkinError::NotPng)
        ));
    }

    #[test]
    fn rejects_truncated_png() {
        let full = png(&opaque(64, 64));
        let cut = &full[..full.len() / 2];
        assert!(matches!(decode_skin_png(cut, None), Err(SkinError::NotPng)));
    }

    #[test]
    fn rejects_too_large() {
        let big = vec![0u8; MAX_SKIN_BYTES + 1];
        assert!(matches!(
            decode_skin_png(&big, None),
            Err(SkinError::TooLarge)
        ));
    }

    #[test]
    fn detects_slim() {
        let mut img = opaque(64, 64);
        img.put_pixel(54, 20, Rgba([0, 0, 0, 0]));
        let s = decode_skin_png(&png(&img), None).unwrap();
        assert_eq!(s.model, SkinModel::Slim);
        img.put_pixel(54, 20, Rgba([0, 0, 0, 255]));
        let s = decode_skin_png(&png(&img), None).unwrap();
        assert_eq!(s.model, SkinModel::Classic);
    }

    #[test]
    fn model_hint_wins() {
        let s = decode_skin_png(&png(&opaque(64, 64)), Some(SkinModel::Slim)).unwrap();
        assert_eq!(s.model, SkinModel::Slim);
    }

    #[test]
    fn fallback_is_valid() {
        let s = fallback_skin();
        assert_eq!(s.rgba.len(), BYTES_64);
        assert_eq!(s.model, SkinModel::Classic);
        for y in 8..16 {
            for x in 8..16 {
                assert_eq!(px(&s, x, y)[3], 255, "({x},{y})");
            }
        }
    }
}

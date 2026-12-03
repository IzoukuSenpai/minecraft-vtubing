use crate::{Skin, SkinError, SkinModel, MAX_SKIN_BYTES, SKIN_SIZE};
use image::{ImageFormat, ImageReader};
use std::io::Cursor;

const ROW_BYTES: usize = SKIN_SIZE as usize * 4;
const SKIN_BYTES: usize = ROW_BYTES * SKIN_SIZE as usize;

/// Decode un skin PNG (64x64 ou 64x32) en RGBA 64x64.
///
/// La taille est controlee avant tout, puis les dimensions sont lues dans
/// l'en-tete avant le decodage complet. Le format est force a PNG.
pub fn decode_skin_png(bytes: &[u8], model: Option<SkinModel>) -> Result<Skin, SkinError> {
    if bytes.len() > MAX_SKIN_BYTES {
        return Err(SkinError::TooLarge);
    }

    let (w, h) = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png)
        .into_dimensions()
        .map_err(|_| SkinError::NotPng)?;
    if w != SKIN_SIZE || (h != SKIN_SIZE && h != SKIN_SIZE / 2) {
        return Err(SkinError::BadDimensions(w, h));
    }

    let img = image::load_from_memory_with_format(bytes, ImageFormat::Png)
        .map_err(|_| SkinError::NotPng)?
        .into_rgba8();
    if img.width() != w || img.height() != h {
        return Err(SkinError::NotPng);
    }

    let mut rgba = vec![0u8; SKIN_BYTES];
    let raw = img.as_raw();
    rgba[..raw.len()].copy_from_slice(raw);

    let legacy = h == SKIN_SIZE / 2;
    if legacy {
        // Bras droit (40,16) -> bras gauche (32,48), jambe droite (0,16) -> jambe gauche (16,48).
        mirror_limb(&mut rgba, 40, 16, 32, 48);
        mirror_limb(&mut rgba, 0, 16, 16, 48);
    }

    let detected = if !legacy && rgba[(20 * SKIN_SIZE as usize + 54) * 4 + 3] == 0 {
        SkinModel::Slim
    } else {
        SkinModel::Classic
    };

    Ok(Skin {
        rgba,
        model: model.unwrap_or(detected),
    })
}

/// Copie un membre 16x16 avec miroir horizontal face par face.
///
/// Les faces droite et gauche du membre sont echangees pour que la copie
/// soit un vrai miroir.
fn mirror_limb(rgba: &mut [u8], sx: usize, sy: usize, dx: usize, dy: usize) {
    // (x, y, largeur, hauteur) de la face source, puis (x, y) de destination.
    type Face = (usize, usize, usize, usize, usize, usize);
    const FACES: [Face; 6] = [
        (4, 0, 4, 4, 4, 0),    // dessus
        (8, 0, 4, 4, 8, 0),    // dessous
        (0, 4, 4, 12, 8, 4),   // droite -> gauche
        (4, 4, 4, 12, 4, 4),   // devant
        (8, 4, 4, 12, 0, 4),   // gauche -> droite
        (12, 4, 4, 12, 12, 4), // derriere
    ];
    for (fx, fy, fw, fh, tx, ty) in FACES {
        for row in 0..fh {
            for col in 0..fw {
                let src = ((sy + fy + row) * SKIN_SIZE as usize + sx + fx + col) * 4;
                let dst = ((dy + ty + row) * SKIN_SIZE as usize + dx + tx + (fw - 1 - col)) * 4;
                let px: [u8; 4] = rgba[src..src + 4].try_into().unwrap();
                rgba[dst..dst + 4].copy_from_slice(&px);
            }
        }
    }
}

/// Skin de secours uni, genere par le code (sans seconde couche).
pub fn fallback_skin() -> Skin {
    const SKIN_TONE: [u8; 4] = [232, 190, 150, 255];
    const AZUR_BLUE: [u8; 4] = [0x1E, 0x90, 0xFF, 255];
    const DARK_GRAY: [u8; 4] = [60, 60, 66, 255];

    let mut rgba = vec![0u8; SKIN_BYTES];
    let mut fill = |x: usize, y: usize, w: usize, h: usize, c: [u8; 4]| {
        for yy in y..y + h {
            for xx in x..x + w {
                let i = (yy * SKIN_SIZE as usize + xx) * 4;
                rgba[i..i + 4].copy_from_slice(&c);
            }
        }
    };
    fill(0, 0, 32, 16, SKIN_TONE); // tete
    fill(16, 16, 24, 16, AZUR_BLUE); // buste
    fill(40, 16, 16, 16, SKIN_TONE); // bras droit
    fill(32, 48, 16, 16, SKIN_TONE); // bras gauche
    fill(0, 16, 16, 16, DARK_GRAY); // jambe droite
    fill(16, 48, 16, 16, DARK_GRAY); // jambe gauche

    Skin {
        rgba,
        model: SkinModel::Classic,
    }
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
    fn legacy_mirror_swaps_side_faces_and_covers_leg() {
        let red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];
        let mut img = opaque(64, 32);
        // Bras droit (origine 40,16), face droite (offset 0,4), colonne 0.
        img.put_pixel(40, 20, Rgba(red));
        // Jambe droite (origine 0,16), face avant (offset 4,4), colonne 0.
        img.put_pixel(4, 20, Rgba(blue));
        let s = decode_skin_png(&png(&img), None).unwrap();
        // Bras gauche (origine 32,48), face gauche (offset 8,4), derniere colonne : 32+8+3, 48+4.
        assert_eq!(px(&s, 43, 52), red);
        // Jambe gauche (origine 16,48), face avant (offset 4,4), colonne miroir : 16+4+3, 48+4.
        assert_eq!(px(&s, 23, 52), blue);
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

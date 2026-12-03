//! Modele MoveNet embarque, pretraitement (letterbox bilineaire) et lecture de la sortie
//! (AzurHOSTS). Fonctions pures : aucune image ne sort de ce module.

use crate::keypoints::{Keypoint, Keypoints, KP_COUNT};
use crate::runtime::TrackingError;

/// MoveNet SinglePose Lightning (ONNX, Apache-2.0), voir `models/README.md`.
pub(crate) static MODEL_BYTES: &[u8] =
    include_bytes!("../models/movenet_singlepose_lightning.onnx");

/// Cote maximal accepte pour une image (plus grand : refuse).
pub const MAX_FRAME_DIM: u32 = 8192;

/// Image RGB 8 bits, lignes contigues. Empruntee : l'estimateur ne la conserve pas.
#[derive(Debug, Clone, Copy)]
pub struct RgbFrame<'a> {
    pub data: &'a [u8],
    pub width: u32,
    pub height: u32,
}

impl<'a> RgbFrame<'a> {
    /// Valide et emprunte (sans copie) un tampon `width * height * 3` octets.
    pub fn new(data: &'a [u8], width: u32, height: u32) -> Result<Self, TrackingError> {
        let frame = RgbFrame {
            data,
            width,
            height,
        };
        frame.validate()?;
        Ok(frame)
    }

    /// Les champs etant publics, `estimate` revalide toujours.
    pub fn validate(&self) -> Result<(), TrackingError> {
        if self.width == 0
            || self.height == 0
            || self.width > MAX_FRAME_DIM
            || self.height > MAX_FRAME_DIM
        {
            return Err(TrackingError::BadFrame);
        }
        let expected = u64::from(self.width) * u64::from(self.height) * 3;
        if self.data.len() as u64 != expected {
            return Err(TrackingError::BadFrame);
        }
        Ok(())
    }
}

/// Placement d'une image `width x height` au centre d'un carre `size x size`, sans deformation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Letterbox {
    pub size: u32,
    pub width: u32,
    pub height: u32,
    /// Pixels du carre par pixel de l'image.
    pub scale: f32,
    /// Decalage (pixels du carre) du coin haut gauche de l'image.
    pub off_x: f32,
    pub off_y: f32,
}

impl Letterbox {
    pub fn new(width: u32, height: u32, size: u32) -> Letterbox {
        let scale = size as f32 / width.max(height) as f32;
        Letterbox {
            size,
            width,
            height,
            scale,
            off_x: (size as f32 - width as f32 * scale) / 2.0,
            off_y: (size as f32 - height as f32 * scale) / 2.0,
        }
    }

    /// Point normalise de l'image (0..1) -> point normalise du carre d'entree (0..1).
    #[cfg(test)]
    pub fn to_input(self, x: f32, y: f32) -> (f32, f32) {
        let s = self.size as f32;
        (
            (x * self.width as f32 * self.scale + self.off_x) / s,
            (y * self.height as f32 * self.scale + self.off_y) / s,
        )
    }

    /// Point normalise du carre d'entree (0..1) -> point normalise de l'image (hors 0..1 si le
    /// point tombe dans une bande).
    pub fn to_image(self, nx: f32, ny: f32) -> (f32, f32) {
        let s = self.size as f32;
        (
            (nx * s - self.off_x) / (self.width as f32 * self.scale),
            (ny * s - self.off_y) / (self.height as f32 * self.scale),
        )
    }
}

/// Echantillon bilineaire en virgule fixe : deux indices source et le poids du second (0..=256).
#[derive(Clone, Copy)]
struct Tap {
    i0: u32,
    i1: u32,
    w1: u32,
}

fn taps(dst_len: u32, off: f32, scale: f32, src_len: u32) -> Vec<Tap> {
    (0..dst_len)
        .map(|d| {
            let s = ((d as f32 + 0.5 - off) / scale - 0.5).clamp(0.0, (src_len - 1) as f32);
            let i0 = s.floor() as u32;
            Tap {
                i0,
                i1: (i0 + 1).min(src_len - 1),
                w1: ((s - i0 as f32) * 256.0).round() as u32,
            }
        })
        .collect()
}

/// Pretraitement avec tampons reutilises : aucune allocation tant que la taille d'image ne change
/// pas.
pub(crate) struct Preprocessor {
    size: u32,
    letterbox: Option<Letterbox>,
    xs: Vec<Tap>,
    ys: Vec<Tap>,
    /// Image d'entree NHWC RGB, valeurs 0..=255, bandes a 0.
    pub rgb: Vec<u8>,
}

impl Preprocessor {
    pub fn new(size: u32) -> Self {
        Preprocessor {
            size,
            letterbox: None,
            xs: Vec::new(),
            ys: Vec::new(),
            rgb: vec![0; (size * size * 3) as usize],
        }
    }

    /// Redimensionne `frame` dans `self.rgb` ; renvoie le letterbox utilise.
    pub fn run(&mut self, frame: &RgbFrame<'_>) -> Result<Letterbox, TrackingError> {
        frame.validate()?;
        let lb = match self.letterbox {
            Some(lb) if lb.width == frame.width && lb.height == frame.height => lb,
            _ => {
                let lb = Letterbox::new(frame.width, frame.height, self.size);
                // Les bandes restent a zero ; seule la zone image est reecrite a chaque image.
                self.rgb.fill(0);
                self.xs = taps(self.size, lb.off_x, lb.scale, frame.width);
                self.ys = taps(self.size, lb.off_y, lb.scale, frame.height);
                self.letterbox = Some(lb);
                lb
            }
        };
        let size = self.size as usize;
        let w = frame.width as usize;
        // Zone du carre couverte par l'image.
        let x_lo = lb.off_x.ceil() as usize;
        let x_hi = ((lb.off_x + frame.width as f32 * lb.scale).floor() as usize).min(size);
        let y_lo = lb.off_y.ceil() as usize;
        let y_hi = ((lb.off_y + frame.height as f32 * lb.scale).floor() as usize).min(size);
        if x_lo >= x_hi || y_lo >= y_hi {
            // Image plus fine qu'un pixel du carre : rien a ecrire, le carre reste noir.
            return Ok(lb);
        }
        // Virgule fixe (poids sur 8 bits par axe, 16 bits au total) : pas de conversion flottante
        // par pixel, et des tranches de lignes plutot que des indices absolus.
        for (dy, out_row) in self
            .rgb
            .chunks_exact_mut(size * 3)
            .enumerate()
            .take(y_hi)
            .skip(y_lo)
        {
            let ty = self.ys[dy];
            let (wy1, wy0) = (ty.w1, 256 - ty.w1);
            let row0 = &frame.data[ty.i0 as usize * w * 3..][..w * 3];
            let row1 = &frame.data[ty.i1 as usize * w * 3..][..w * 3];
            let (out, _) = out_row[x_lo * 3..x_hi * 3].as_chunks_mut::<3>();
            for (px, tx) in out.iter_mut().zip(&self.xs[x_lo..x_hi]) {
                let (a, b) = (tx.i0 as usize * 3, tx.i1 as usize * 3);
                let (wx1, wx0) = (tx.w1, 256 - tx.w1);
                let (p00, p01) = (&row0[a..a + 3], &row0[b..b + 3]);
                let (p10, p11) = (&row1[a..a + 3], &row1[b..b + 3]);
                for c in 0..3 {
                    let top = u32::from(p00[c]) * wx0 + u32::from(p01[c]) * wx1;
                    let bottom = u32::from(p10[c]) * wx0 + u32::from(p11[c]) * wx1;
                    px[c] = ((top * wy0 + bottom * wy1 + 32768) >> 16) as u8;
                }
            }
        }
        Ok(lb)
    }
}

/// Lit la sortie `[1, 1, 17, 3]` (y, x, score) du modele et retire le letterbox.
/// Forme inattendue ou valeur non finie : erreur (jamais de valeur absurde en aval).
pub(crate) fn parse_output(
    shape: &[i64],
    data: &[f32],
    lb: &Letterbox,
) -> Result<Keypoints, TrackingError> {
    if shape != [1, 1, KP_COUNT as i64, 3] || data.len() != KP_COUNT * 3 {
        return Err(TrackingError::Inference);
    }
    if data.iter().any(|v| !v.is_finite()) {
        return Err(TrackingError::Inference);
    }
    let mut points = [Keypoint {
        x: 0.5,
        y: 0.5,
        score: 0.0,
    }; KP_COUNT];
    let (triples, _) = data.as_chunks::<3>();
    for (p, v) in points.iter_mut().zip(triples) {
        let (x, y) = lb.to_image(v[1], v[0]);
        *p = Keypoint { x, y, score: v[2] };
    }
    Ok(Keypoints {
        points,
        aspect: lb.width as f32 / lb.height as f32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn model_bytes_match_pinned_hash() {
        let readme = include_str!("../models/README.md");
        let pinned = readme
            .lines()
            .find_map(|l| l.strip_prefix("- SHA-256:"))
            .expect("SHA-256 line in models/README.md")
            .trim();
        let actual: String = Sha256::digest(MODEL_BYTES)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(actual, pinned);
    }

    #[test]
    fn rejects_bad_frames() {
        let ok = vec![0u8; 4 * 2 * 3];
        assert!(RgbFrame::new(&ok, 4, 2).is_ok());
        assert!(RgbFrame::new(&ok, 0, 2).is_err());
        assert!(RgbFrame::new(&ok, 4, 0).is_err());
        assert!(RgbFrame::new(&ok[..23], 4, 2).is_err());
        assert!(RgbFrame::new(&ok, 4, 3).is_err());
        let big = vec![0u8; 3];
        assert!(matches!(
            RgbFrame::new(&big, 20_000, 20_000),
            Err(TrackingError::BadFrame)
        ));
        // Les champs publics sont revalides par le pretraitement.
        let forged = RgbFrame {
            data: &big,
            width: 20_000,
            height: 20_000,
        };
        assert!(matches!(
            Preprocessor::new(192).run(&forged),
            Err(TrackingError::BadFrame)
        ));
    }

    #[test]
    fn letterbox_keeps_aspect() {
        let lb = Letterbox::new(640, 480, 192);
        assert!((lb.scale - 0.3).abs() < 1e-6);
        assert!(lb.off_x.abs() < 1e-4);
        assert!((lb.off_y - 24.0).abs() < 1e-4);
        // Bandes en haut et en bas : le haut de l'image est a y = 24/192.
        let (_, ny) = lb.to_input(0.5, 0.0);
        assert!((ny - 24.0 / 192.0).abs() < 1e-6);
        let (_, ny) = lb.to_input(0.5, 1.0);
        assert!((ny - 168.0 / 192.0).abs() < 1e-6);
        for &(w, h) in &[(640u32, 480u32), (480, 640), (1920, 1080), (100, 100)] {
            let lb = Letterbox::new(w, h, 192);
            for &(x, y) in &[(0.0f32, 0.0f32), (1.0, 1.0), (0.25, 0.8), (0.5, 0.5)] {
                let (nx, ny) = lb.to_input(x, y);
                let (rx, ry) = lb.to_image(nx, ny);
                assert!((rx - x).abs() < 1e-4 && (ry - y).abs() < 1e-4, "{w}x{h}");
            }
        }
    }

    #[test]
    fn preprocess_pads_and_fills() {
        let (w, h) = (64u32, 32u32);
        let data = vec![200u8; (w * h * 3) as usize];
        let mut p = Preprocessor::new(32);
        let lb = p.run(&RgbFrame::new(&data, w, h).unwrap()).unwrap();
        assert_eq!(lb.off_y, 8.0);
        // Bande du haut noire, centre rempli (couleur uniforme conservee par le bilineaire).
        assert!(p.rgb[..(8 * 32 * 3)].iter().all(|&v| v == 0));
        let mid = (16 * 32 + 16) * 3;
        assert_eq!(&p.rgb[mid..mid + 3], &[200, 200, 200]);
        let bottom = (31 * 32) * 3;
        assert_eq!(p.rgb[bottom], 0);
    }

    #[test]
    fn output_parsing_maps_yx_score() {
        let lb = Letterbox::new(640, 480, 192);
        let mut data = vec![0.0f32; 51];
        // Point 5 : y = 0.5, x = 0.25 dans le carre, score 0.9.
        data[5 * 3] = 0.5;
        data[5 * 3 + 1] = 0.25;
        data[5 * 3 + 2] = 0.9;
        // Point 0 : y = 24/192 (haut de l'image) -> y image 0.
        data[0] = 24.0 / 192.0;
        data[1] = 1.0;
        data[2] = 0.7;
        let k = parse_output(&[1, 1, 17, 3], &data, &lb).unwrap();
        assert!((k.aspect - 640.0 / 480.0).abs() < 1e-6);
        assert!((k.points[5].x - 0.25).abs() < 1e-4);
        assert!((k.points[5].y - 0.5).abs() < 1e-4);
        assert!((k.points[5].score - 0.9).abs() < 1e-6);
        assert!(k.points[0].y.abs() < 1e-4);
        assert!((k.points[0].x - 1.0).abs() < 1e-4);
    }

    #[test]
    fn output_parsing_rejects_bad_shape_and_non_finite() {
        let lb = Letterbox::new(640, 480, 192);
        let data = vec![0.1f32; 51];
        assert!(parse_output(&[1, 17, 3], &data, &lb).is_err());
        assert!(parse_output(&[1, 1, 17, 3], &data[..50], &lb).is_err());
        let mut bad = data.clone();
        bad[7] = f32::NAN;
        assert!(parse_output(&[1, 1, 17, 3], &bad, &lb).is_err());
        bad[7] = f32::INFINITY;
        assert!(parse_output(&[1, 1, 17, 3], &bad, &lb).is_err());
    }

    /// Reference bilinear en f32, ecrite sans virgule fixe, sur la meme geometrie de letterbox.
    fn reference(data: &[u8], w: u32, h: u32, size: u32) -> Vec<u8> {
        let lb = Letterbox::new(w, h, size);
        let mut out = vec![0u8; (size * size * 3) as usize];
        let x_lo = lb.off_x.ceil() as u32;
        let x_hi = ((lb.off_x + w as f32 * lb.scale).floor() as u32).min(size);
        let y_lo = lb.off_y.ceil() as u32;
        let y_hi = ((lb.off_y + h as f32 * lb.scale).floor() as u32).min(size);
        let src = |d: u32, off: f32, len: u32| {
            ((d as f32 + 0.5 - off) / lb.scale - 0.5).clamp(0.0, (len - 1) as f32)
        };
        for dy in y_lo..y_hi {
            let sy = src(dy, lb.off_y, h);
            let (y0, fy) = (sy.floor() as u32, sy - sy.floor());
            let y1 = (y0 + 1).min(h - 1);
            for dx in x_lo..x_hi {
                let sx = src(dx, lb.off_x, w);
                let (x0, fx) = (sx.floor() as u32, sx - sx.floor());
                let x1 = (x0 + 1).min(w - 1);
                for c in 0..3u32 {
                    let at = |x: u32, y: u32| f32::from(data[((y * w + x) * 3 + c) as usize]);
                    let top = at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx;
                    let bottom = at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx;
                    out[((dy * size + dx) * 3 + c) as usize] =
                        (top * (1.0 - fy) + bottom * fy + 0.5) as u8;
                }
            }
        }
        out
    }

    #[test]
    fn preprocess_matches_float_reference_on_gradients() {
        for &(w, h, size) in &[
            (640u32, 480u32, 192u32),
            (61, 37, 192),
            (37, 61, 192),
            (61, 37, 31),
        ] {
            // Trois rampes differentes : un echange de canaux ou de poids est visible.
            let mut data = Vec::with_capacity((w * h * 3) as usize);
            for y in 0..h {
                for x in 0..w {
                    data.push((x * 255 / (w - 1)) as u8);
                    data.push((y * 255 / (h - 1)) as u8);
                    data.push((255 - (x + y) * 255 / (w + h - 2)) as u8);
                }
            }
            let mut p = Preprocessor::new(size);
            p.run(&RgbFrame::new(&data, w, h).unwrap()).unwrap();
            let expected = reference(&data, w, h, size);
            let worst = p
                .rgb
                .iter()
                .zip(&expected)
                .map(|(&a, &b)| (i32::from(a) - i32::from(b)).abs())
                .max()
                .unwrap();
            assert!(worst <= 2, "{w}x{h} -> {size}: max diff {worst}");
        }
    }

    #[test]
    fn preprocess_handles_degenerate_shapes_without_panic() {
        for &(w, h, size) in &[
            (8192u32, 1u32, 192u32),
            (1, 8192, 192),
            (1, 1, 192),
            (8192, 1, 31),
            (1, 8192, 31),
            (3, 2, 7),
        ] {
            let data = vec![77u8; (w * h * 3) as usize];
            let mut p = Preprocessor::new(size);
            p.run(&RgbFrame::new(&data, w, h).unwrap()).unwrap();
            assert_eq!(p.rgb.len(), (size * size * 3) as usize);
        }
    }
}

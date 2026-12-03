//! Capture webcam (Media Foundation via nokhwa).
//!
//! Aucune image n'est ecrite sur disque ni journalisee : les images sont
//! decodees dans un tampon fourni par l'appelant et ne quittent pas le thread
//! de suivi. Les conversions (NV12, YUYV, MJPEG) sont faites ici, sans la
//! fonctionnalite `decoding` de nokhwa (pas de code C supplementaire).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
#![forbid(unsafe_code)]

use nokhwa::utils::{
    ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType,
};

/// Largeur ou hauteur maximale acceptee pour une image (les images sont une entree non fiable).
pub const MAX_DIMENSION: u32 = 4096;
/// Longueur maximale (en caracteres) d'un nom de camera conserve.
pub const MAX_NAME_CHARS: usize = 128;
/// Taille maximale d'une image compressee (MJPEG) acceptee avant decodage.
const MAX_COMPRESSED_BYTES: usize = 16 * 1024 * 1024;
/// Nombre maximal de cameras listees.
const MAX_CAMERAS: usize = 16;

const TARGET_W: u32 = 640;
const TARGET_H: u32 = 480;
const TARGET_FPS: u32 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraInfo {
    pub index: u32,
    pub name: String,
}

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("no camera found")]
    NoCamera,
    /// Occupee, refusee par Windows, debranchee.
    #[error("camera unavailable")]
    Unavailable,
    #[error("unsupported camera format")]
    Format,
    #[error("capture failed")]
    Failed,
}

/// Formats de pixels pris en charge. Les formats non compresses sont preferes
/// (pas de decodage JPEG sur des donnees externes quand c'est evitable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelKind {
    Nv12,
    Yuyv,
    Mjpeg,
}

impl PixelKind {
    fn rank(self) -> u8 {
        match self {
            PixelKind::Nv12 => 0,
            PixelKind::Yuyv => 1,
            PixelKind::Mjpeg => 2,
        }
    }

    fn from_frame_format(f: FrameFormat) -> Option<Self> {
        match f {
            FrameFormat::NV12 => Some(PixelKind::Nv12),
            FrameFormat::YUYV => Some(PixelKind::Yuyv),
            FrameFormat::MJPEG => Some(PixelKind::Mjpeg),
            _ => None,
        }
    }

    fn to_frame_format(self) -> FrameFormat {
        match self {
            PixelKind::Nv12 => FrameFormat::NV12,
            PixelKind::Yuyv => FrameFormat::YUYV,
            PixelKind::Mjpeg => FrameFormat::MJPEG,
        }
    }

    fn label(self) -> &'static str {
        match self {
            PixelKind::Nv12 => "NV12",
            PixelKind::Yuyv => "YUYV",
            PixelKind::Mjpeg => "MJPEG",
        }
    }
}

fn is_hidden_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
            | '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
    )
}

/// Retire les caracteres de controle et de mise en forme invisibles
/// (bidirectionnel, largeur nulle...) et tronque a `MAX_NAME_CHARS` caracteres.
pub fn sanitize_name(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control() && !is_hidden_format_char(*c))
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Format candidat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub kind: PixelKind,
}

/// Choisit le format le plus proche de 640x480 a 30 fps. Priorite a la
/// resolution (distance en pixels), puis a la cadence, puis aux formats non
/// compresses. Les dimensions hors bornes sont ecartees.
pub fn choose_format(candidates: &[Candidate]) -> Option<Candidate> {
    candidates
        .iter()
        .copied()
        .filter(|c| dims_ok(c.width, c.height))
        .min_by_key(|c| {
            let dw = u64::from(c.width.abs_diff(TARGET_W));
            let dh = u64::from(c.height.abs_diff(TARGET_H));
            let df = u64::from(c.fps.abs_diff(TARGET_FPS));
            (dw * dw + dh * dh, df, c.kind.rank())
        })
}

fn clamp8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// BT.601, plage limitee, entiers.
fn yuv_to_rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let c = 298 * (i32::from(y) - 16);
    let d = i32::from(u) - 128;
    let e = i32::from(v) - 128;
    [
        clamp8((c + 409 * e + 128) >> 8),
        clamp8((c - 100 * d - 208 * e + 128) >> 8),
        clamp8((c + 516 * d + 128) >> 8),
    ]
}

fn dims_ok(w: u32, h: u32) -> bool {
    w > 0 && h > 0 && w <= MAX_DIMENSION && h <= MAX_DIMENSION
}

fn yuyv_to_rgb(w: u32, h: u32, data: &[u8], out: &mut [u8]) -> Result<(), CaptureError> {
    let (w, h) = (w as usize, h as usize);
    if w % 2 != 0 || data.len() != w * h * 2 || out.len() != w * h * 3 {
        return Err(CaptureError::Failed);
    }
    for i in 0..data.len() / 4 {
        let (y0, u, y1, v) = (
            data[i * 4],
            data[i * 4 + 1],
            data[i * 4 + 2],
            data[i * 4 + 3],
        );
        out[i * 6..i * 6 + 3].copy_from_slice(&yuv_to_rgb(y0, u, v));
        out[i * 6 + 3..i * 6 + 6].copy_from_slice(&yuv_to_rgb(y1, u, v));
    }
    Ok(())
}

fn nv12_to_rgb(w: u32, h: u32, data: &[u8], out: &mut [u8]) -> Result<(), CaptureError> {
    let (w, h) = (w as usize, h as usize);
    if w % 2 != 0 || h % 2 != 0 || data.len() != w * h * 3 / 2 || out.len() != w * h * 3 {
        return Err(CaptureError::Failed);
    }
    let (luma, chroma) = data.split_at(w * h);
    for row in 0..h {
        for col in 0..w {
            let y = luma[row * w + col];
            let ci = (row / 2) * w + (col / 2) * 2;
            let rgb = yuv_to_rgb(y, chroma[ci], chroma[ci + 1]);
            let o = (row * w + col) * 3;
            out[o..o + 3].copy_from_slice(&rgb);
        }
    }
    Ok(())
}

fn mjpeg_to_rgb(w: u32, h: u32, data: &[u8], out: &mut [u8]) -> Result<(), CaptureError> {
    use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
    if data.is_empty() || data.len() > MAX_COMPRESSED_BYTES || out.len() != (w * h * 3) as usize {
        return Err(CaptureError::Failed);
    }
    let mut reader = ImageReader::with_format(std::io::Cursor::new(data), ImageFormat::Jpeg);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(u64::from(MAX_DIMENSION) * u64::from(MAX_DIMENSION) * 4);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(|_| CaptureError::Failed)?;
    // Dimensions lues dans l'en-tete, verifiees AVANT tout decodage.
    if decoder.dimensions() != (w, h) {
        return Err(CaptureError::Failed);
    }
    let img = DynamicImage::from_decoder(decoder).map_err(|_| CaptureError::Failed)?;
    let rgb = img.into_rgb8();
    if rgb.as_raw().len() != out.len() {
        return Err(CaptureError::Failed);
    }
    out.copy_from_slice(rgb.as_raw());
    Ok(())
}

/// Convertit une image brute vers RGB8 dans `buf` (redimensionne). `buf` est
/// vide en cas d'erreur.
fn decode_to_rgb(
    kind: PixelKind,
    w: u32,
    h: u32,
    data: &[u8],
    buf: &mut Vec<u8>,
) -> Result<(), CaptureError> {
    buf.clear();
    if !dims_ok(w, h) {
        return Err(CaptureError::Format);
    }
    buf.resize((w as usize) * (h as usize) * 3, 0);
    let r = match kind {
        PixelKind::Yuyv => yuyv_to_rgb(w, h, data, buf),
        PixelKind::Nv12 => nv12_to_rgb(w, h, data, buf),
        PixelKind::Mjpeg => mjpeg_to_rgb(w, h, data, buf),
    };
    if r.is_err() {
        buf.clear();
    }
    r
}

fn map_err(_: nokhwa::NokhwaError) -> CaptureError {
    // Le texte brut de nokhwa n'est volontairement pas expose.
    CaptureError::Unavailable
}

pub fn list_cameras() -> Result<Vec<CameraInfo>, CaptureError> {
    let infos = nokhwa::query(ApiBackend::MediaFoundation).map_err(map_err)?;
    Ok(infos
        .into_iter()
        .filter_map(|info| match info.index() {
            CameraIndex::Index(n) => Some(CameraInfo {
                index: *n,
                name: sanitize_name(&info.human_name()),
            }),
            CameraIndex::String(_) => None,
        })
        .take(MAX_CAMERAS)
        .collect())
}

/// Camera ouverte.
///
/// `Camera` n'est PAS `Send` (le backend nokhwa est un objet non `Send`, ce que le
/// compilateur verifie) : elle doit etre creee (`open`), lue (`read_rgb`) et
/// detruite sur le meme thread, le thread de suivi. Pour la remplacer apres une
/// erreur, la recreer sur ce thread.
pub struct Camera {
    inner: nokhwa::Camera,
    size: (u32, u32),
    kind: PixelKind,
}

impl Camera {
    /// Ouvre la camera au format le plus proche de 640x480 a 30 fps
    /// (NV12, YUYV ou MJPEG ; `Format` si aucun n'est utilisable).
    pub fn open(index: u32) -> Result<Self, CaptureError> {
        if list_cameras()?.iter().all(|c| c.index != index) {
            return Err(CaptureError::NoCamera);
        }
        let all = [
            FrameFormat::MJPEG,
            FrameFormat::YUYV,
            FrameFormat::NV12,
            FrameFormat::GRAY,
            FrameFormat::RAWRGB,
            FrameFormat::RAWBGR,
        ];
        let first = RequestedFormat::with_formats(RequestedFormatType::None, &all);
        let mut inner = nokhwa::Camera::new(CameraIndex::Index(index), first).map_err(map_err)?;
        let formats = inner.compatible_camera_formats().map_err(map_err)?;
        let candidates: Vec<Candidate> = formats
            .iter()
            .filter_map(|f| {
                Some(Candidate {
                    width: f.width(),
                    height: f.height(),
                    fps: f.frame_rate(),
                    kind: PixelKind::from_frame_format(f.format())?,
                })
            })
            .collect();
        let best = choose_format(&candidates).ok_or(CaptureError::Format)?;
        let exact = CameraFormat::new_from(
            best.width,
            best.height,
            best.kind.to_frame_format(),
            best.fps,
        );
        inner
            .set_camera_requset(RequestedFormat::with_formats(
                RequestedFormatType::Exact(exact),
                &all,
            ))
            .map_err(|_| CaptureError::Format)?;
        inner.open_stream().map_err(map_err)?;
        Ok(Self {
            inner,
            size: (best.width, best.height),
            kind: best.kind,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Nom du format negocie (`NV12`, `YUYV` ou `MJPEG`).
    pub fn format_name(&self) -> &'static str {
        self.kind.label()
    }

    /// Bloque jusqu'a la prochaine image et la decode en RGB8 dans `buf`
    /// (reutilise, redimensionne si besoin) : pixels serres, ligne par ligne,
    /// `len = largeur * hauteur * 3`. En cas d'erreur, `buf` est vide.
    ///
    /// Attention : l'appel peut bloquer indefiniment dans Media Foundation si le
    /// pilote se fige (aucun delai d'attente). L'appelant doit l'executer sur un
    /// thread dedie qu'il ne joint jamais de facon synchrone, et sur le meme
    /// thread que `open`.
    pub fn read_rgb(&mut self, buf: &mut Vec<u8>) -> Result<(u32, u32), CaptureError> {
        let (w, h) = self.size;
        let frame = match self.inner.frame_raw() {
            Ok(f) => f,
            Err(_) => {
                buf.clear();
                return Err(CaptureError::Failed);
            }
        };
        decode_to_rgb(self.kind, w, h, &frame, buf)?;
        Ok((w, h))
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        let _ = self.inner.stop_stream();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[u8], b: [u8; 3], tol: i32) -> bool {
        a.iter()
            .zip(b)
            .all(|(x, y)| (i32::from(*x) - i32::from(y)).abs() <= tol)
    }

    #[test]
    fn list_cameras_never_panics() {
        let _ = list_cameras();
    }

    #[test]
    fn open_missing_camera_is_an_error() {
        let r = Camera::open(9999);
        assert!(
            matches!(
                r,
                Err(CaptureError::NoCamera) | Err(CaptureError::Unavailable)
            ),
            "unexpected result"
        );
    }

    #[test]
    fn no_camera_yields_status_not_panic() {
        // Ne jamais ouvrir la vraie camera ici : on ne tente open(0) que si la liste est vide.
        if let Ok(v) = list_cameras() {
            if v.is_empty() {
                assert!(matches!(
                    Camera::open(0),
                    Err(CaptureError::NoCamera) | Err(CaptureError::Unavailable)
                ));
            }
        }
    }

    #[test]
    fn camera_names_are_sanitized() {
        assert_eq!(sanitize_name("Cam\u{0}\n\u{7}era\t1"), "Camera1");
        let long = "a".repeat(1000);
        assert_eq!(sanitize_name(&long).chars().count(), MAX_NAME_CHARS);
        let multi = "\u{e9}".repeat(500);
        assert_eq!(sanitize_name(&multi).chars().count(), MAX_NAME_CHARS);
        assert_eq!(
            sanitize_name("\u{202E}Web\u{200B}cam\u{2066}X\u{2069}\u{FEFF}"),
            "WebcamX"
        );
    }

    fn cand(width: u32, height: u32, fps: u32, kind: PixelKind) -> Candidate {
        Candidate {
            width,
            height,
            fps,
            kind,
        }
    }

    #[test]
    fn format_choice_prefers_640x480_30() {
        use PixelKind::*;
        let list = [
            cand(1920, 1080, 30, Mjpeg),
            cand(640, 480, 15, Mjpeg),
            cand(640, 480, 30, Mjpeg),
            cand(320, 240, 60, Mjpeg),
        ];
        assert_eq!(choose_format(&list), Some(cand(640, 480, 30, Mjpeg)));
        let no_exact = [
            cand(1920, 1080, 30, Yuyv),
            cand(640, 480, 15, Yuyv),
            cand(320, 240, 60, Yuyv),
        ];
        assert_eq!(choose_format(&no_exact), Some(cand(640, 480, 15, Yuyv)));
        assert_eq!(choose_format(&[]), None);
        assert_eq!(choose_format(&[cand(100000, 480, 30, Yuyv)]), None);
        // A resolution et cadence egales, le non compresse gagne.
        let tie = [
            cand(640, 480, 30, Mjpeg),
            cand(640, 480, 30, Yuyv),
            cand(640, 480, 30, Nv12),
        ];
        assert_eq!(choose_format(&tie), Some(cand(640, 480, 30, Nv12)));
    }

    #[test]
    fn yuyv_converts_known_colors() {
        // 2x1 : blanc puis noir (U/V neutres).
        let mut out = [0u8; 6];
        yuyv_to_rgb(2, 1, &[235, 128, 16, 128], &mut out).unwrap();
        assert!(close(&out[..3], [255, 255, 255], 2));
        assert!(close(&out[3..], [0, 0, 0], 2));
        // Rouge approx : Y=82, U=90, V=240.
        yuyv_to_rgb(2, 1, &[82, 90, 82, 240], &mut out).unwrap();
        assert!(close(&out[..3], [255, 0, 0], 6));
        assert!(yuyv_to_rgb(2, 1, &[0; 3], &mut out).is_err());
        assert!(yuyv_to_rgb(3, 1, &[0; 6], &mut [0u8; 9]).is_err());
    }

    #[test]
    fn nv12_converts_known_colors() {
        // 2x2 : Y (blanc, blanc, noir, noir), un seul couple UV neutre.
        let data = [235, 235, 16, 16, 128, 128];
        let mut out = [0u8; 12];
        nv12_to_rgb(2, 2, &data, &mut out).unwrap();
        assert!(close(&out[..3], [255, 255, 255], 2));
        assert!(close(&out[3..6], [255, 255, 255], 2));
        assert!(close(&out[6..9], [0, 0, 0], 2));
        assert!(close(&out[9..], [0, 0, 0], 2));
        // Bleu approx : Y=41, U=240, V=110.
        nv12_to_rgb(2, 2, &[41, 41, 41, 41, 240, 110], &mut out).unwrap();
        assert!(close(&out[..3], [0, 0, 255], 8));
        assert!(nv12_to_rgb(2, 2, &[0; 5], &mut out).is_err());
        assert!(nv12_to_rgb(3, 2, &[0; 9], &mut [0u8; 18]).is_err());
    }

    fn make_jpeg(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut px = Vec::new();
        for _ in 0..w * h {
            px.extend_from_slice(&rgb);
        }
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95)
            .encode(&px, w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        out
    }

    #[test]
    fn mjpeg_decodes_small_jpeg() {
        let jpeg = make_jpeg(16, 16, [200, 40, 40]);
        let mut buf = Vec::new();
        decode_to_rgb(PixelKind::Mjpeg, 16, 16, &jpeg, &mut buf).unwrap();
        assert_eq!(buf.len(), 16 * 16 * 3);
        assert!(close(&buf[..3], [200, 40, 40], 12));
        assert!(close(&buf[buf.len() - 3..], [200, 40, 40], 12));
    }

    #[test]
    fn mjpeg_rejects_bad_input() {
        let mut buf = vec![1, 2, 3];
        // Dimensions de l'en-tete differentes de celles negociees.
        let jpeg = make_jpeg(16, 16, [1, 2, 3]);
        assert!(decode_to_rgb(PixelKind::Mjpeg, 32, 16, &jpeg, &mut buf).is_err());
        assert!(buf.is_empty());
        // Donnees corrompues et vides.
        assert!(decode_to_rgb(PixelKind::Mjpeg, 16, 16, &[0xFF, 0xD8, 0, 1, 2], &mut buf).is_err());
        assert!(decode_to_rgb(PixelKind::Mjpeg, 16, 16, &[], &mut buf).is_err());
        // Dimensions negociees hors bornes : rejet sans allocation.
        assert!(matches!(
            decode_to_rgb(PixelKind::Yuyv, MAX_DIMENSION + 2, 2, &[], &mut buf),
            Err(CaptureError::Format)
        ));
        assert!(buf.is_empty());
    }

    #[test]
    fn decode_error_clears_buffer() {
        let mut buf = vec![9; 100];
        assert!(decode_to_rgb(PixelKind::Yuyv, 2, 2, &[0; 3], &mut buf).is_err());
        assert!(buf.is_empty());
    }

    /// Verification materielle : `cargo test -p mcv-capture -- --ignored --nocapture`.
    /// N'affiche que dimensions, format et temps moyen ; aucune image n'est ecrite.
    #[test]
    #[ignore]
    fn real_camera_reads_frames() {
        let Ok(list) = list_cameras() else {
            println!("enumeration en erreur : test ignore");
            return;
        };
        if list.is_empty() {
            println!("aucune camera : test ignore");
            return;
        }
        let mut cam = match Camera::open(list[0].index) {
            Ok(c) => c,
            Err(e) => {
                println!("ouverture impossible ({e}) : test ignore");
                return;
            }
        };
        let (w, h) = cam.size();
        let mut buf = Vec::new();
        let start = std::time::Instant::now();
        let mut n = 0u32;
        let mut varied = false;
        while n < 30 && start.elapsed() < std::time::Duration::from_secs(5) {
            let (rw, rh) = cam.read_rgb(&mut buf).expect("read_rgb");
            assert_eq!((rw, rh), (w, h));
            assert_eq!(buf.len(), (w * h * 3) as usize);
            varied |= buf.iter().any(|b| *b != buf[0]);
            n += 1;
        }
        println!(
            "camera: {w}x{h} format={} frames={n} moyenne={:?}/image",
            cam.format_name(),
            start.elapsed() / n.max(1)
        );
        assert!(n > 0);
        assert!(varied, "image constante");
    }
}

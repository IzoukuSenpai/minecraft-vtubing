//! Capture webcam (Media Foundation via nokhwa).
//!
//! Aucune image n'est ecrite sur disque ni journalisee : les images sont
//! decodees dans un tampon fourni par l'appelant et ne quittent pas le thread
//! de suivi.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
#![forbid(unsafe_code)]

use nokhwa::pixel_format::RgbFormat;
use nokhwa::utils::{
    ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType,
};

/// Largeur ou hauteur maximale acceptee pour une image (les images sont une entree non fiable).
pub const MAX_DIMENSION: u32 = 4096;
/// Longueur maximale (en caracteres) d'un nom de camera conserve.
pub const MAX_NAME_CHARS: usize = 128;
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

/// Retire les caracteres de controle et tronque a `MAX_NAME_CHARS` caracteres.
pub fn sanitize_name(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Format candidat (largeur, hauteur, images par seconde).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// Choisit le format le plus proche de 640x480 a 30 fps.
/// Priorite a la resolution (distance en pixels), puis a la cadence.
pub fn choose_format(candidates: &[Candidate]) -> Option<Candidate> {
    candidates
        .iter()
        .copied()
        .filter(|c| {
            c.width > 0 && c.height > 0 && c.width <= MAX_DIMENSION && c.height <= MAX_DIMENSION
        })
        .min_by_key(|c| {
            let dw = u64::from(c.width.abs_diff(TARGET_W));
            let dh = u64::from(c.height.abs_diff(TARGET_H));
            let df = u64::from(c.fps.abs_diff(TARGET_FPS));
            (dw * dw + dh * dh, df)
        })
}

fn map_err(_: nokhwa::NokhwaError) -> CaptureError {
    // Le texte brut de nokhwa n'est volontairement pas expose.
    CaptureError::Unavailable
}

pub fn list_cameras() -> Result<Vec<CameraInfo>, CaptureError> {
    let infos = nokhwa::query(ApiBackend::MediaFoundation).map_err(map_err)?;
    Ok(infos
        .into_iter()
        .enumerate()
        .take(MAX_CAMERAS)
        .map(|(i, info)| CameraInfo {
            index: match info.index() {
                CameraIndex::Index(n) => *n,
                CameraIndex::String(_) => i as u32,
            },
            name: sanitize_name(&info.human_name()),
        })
        .collect())
}

pub struct Camera {
    inner: nokhwa::Camera,
    size: (u32, u32),
}

impl Camera {
    /// Ouvre la camera au format le plus proche de 640x480 a 30 fps.
    pub fn open(index: u32) -> Result<Self, CaptureError> {
        if list_cameras()?.iter().all(|c| c.index != index) {
            return Err(CaptureError::NoCamera);
        }
        let target = CameraFormat::new_from(TARGET_W, TARGET_H, FrameFormat::MJPEG, TARGET_FPS);
        let request = RequestedFormat::new::<RgbFormat>(RequestedFormatType::Closest(target));
        let mut inner = nokhwa::Camera::new(CameraIndex::Index(index), request).map_err(map_err)?;
        inner.open_stream().map_err(map_err)?;
        let res = inner.resolution();
        let size = (res.width(), res.height());
        if size.0 == 0 || size.1 == 0 || size.0 > MAX_DIMENSION || size.1 > MAX_DIMENSION {
            return Err(CaptureError::Format);
        }
        Ok(Self { inner, size })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Bloque jusqu'a la prochaine image et la decode en RGB dans `buf`
    /// (reutilise, redimensionne si besoin).
    pub fn read_rgb(&mut self, buf: &mut Vec<u8>) -> Result<(u32, u32), CaptureError> {
        let frame = self.inner.frame().map_err(|_| CaptureError::Failed)?;
        let res = frame.resolution();
        let (w, h) = (res.width(), res.height());
        if w == 0 || h == 0 || w > MAX_DIMENSION || h > MAX_DIMENSION {
            return Err(CaptureError::Format);
        }
        let len = (w as usize) * (h as usize) * 3;
        buf.resize(len, 0);
        frame
            .decode_image_to_buffer::<RgbFormat>(buf)
            .map_err(|_| CaptureError::Failed)?;
        self.size = (w, h);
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

    #[test]
    fn list_cameras_never_panics() {
        let _ = list_cameras();
    }

    #[test]
    fn open_missing_camera_is_an_error() {
        match Camera::open(9999) {
            Err(CaptureError::NoCamera) | Err(CaptureError::Unavailable) => {}
            Err(_) => {}
            Ok(_) => panic!("camera 9999 must not exist"),
        }
    }

    #[test]
    fn no_camera_yields_status_not_panic() {
        let empty = matches!(list_cameras(), Ok(v) if v.is_empty());
        let r = Camera::open(0);
        if empty {
            assert!(r.is_err());
        }
    }

    #[test]
    fn camera_names_are_sanitized() {
        assert_eq!(sanitize_name("Cam\u{0}\n\u{7}era\t1"), "Camera1");
        let long = "a".repeat(1000);
        assert_eq!(sanitize_name(&long).chars().count(), MAX_NAME_CHARS);
        let multi = "é".repeat(500);
        assert_eq!(sanitize_name(&multi).chars().count(), MAX_NAME_CHARS);
    }

    #[test]
    fn format_choice_prefers_640x480_30() {
        let c = |width, height, fps| Candidate { width, height, fps };
        let list = [
            c(1920, 1080, 30),
            c(640, 480, 15),
            c(640, 480, 30),
            c(320, 240, 60),
        ];
        assert_eq!(choose_format(&list), Some(c(640, 480, 30)));
        let no_exact = [c(1920, 1080, 30), c(640, 480, 15), c(320, 240, 60)];
        assert_eq!(choose_format(&no_exact), Some(c(640, 480, 15)));
        assert_eq!(choose_format(&[]), None);
        assert_eq!(choose_format(&[c(100000, 480, 30)]), None);
    }
}

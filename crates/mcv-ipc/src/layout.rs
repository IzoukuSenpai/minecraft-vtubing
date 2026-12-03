//! Disposition de la region : un tableau de mots `u64` little-endian. Aucune
//! struct `#[repr(C)]` lue par cast, toute lecture passe par des indices de
//! mots verifies.

use crate::ids::{MAX_HEIGHT, MAX_WIDTH, MIN_DIM, SLOT_COUNT};

pub const HEADER_LEN: usize = 256;
pub const SLOT_HEADER_LEN: usize = 64;
/// "MCVVCAM1" en octets ASCII, lu en little-endian.
pub const MAGIC: u64 = u64::from_le_bytes(*b"MCVVCAM1");

// Indices de mots de l'en-tete.
pub const H_MAGIC: usize = 0;
pub const H_VERSION: usize = 1;
pub const H_HEADER_LEN: usize = 2;
pub const H_SLOT_COUNT: usize = 3;
pub const H_SLOT_STRIDE: usize = 4;
pub const H_LATEST_SLOT: usize = 5;
pub const H_FRAME_COUNTER: usize = 6;
pub const H_HEARTBEAT: usize = 7;
pub const H_PAUSED: usize = 8;
/// Informatif seulement, jamais utilise pour decider.
pub const H_WRITER_PID: usize = 9;
pub const H_REQ_W: usize = 10;
pub const H_REQ_H: usize = 11;
pub const H_READER_COUNT: usize = 12;

// Indices de mots dans l'en-tete d'un emplacement.
pub const S_SEQ: usize = 0;
pub const S_WIDTH: usize = 1;
pub const S_HEIGHT: usize = 2;
pub const S_FRAME_ID: usize = 3;
/// Premier mot de donnees d'un emplacement.
pub const S_DATA: usize = SLOT_HEADER_LEN / 8;

const NV12_MAX: usize = MAX_WIDTH as usize * MAX_HEIGHT as usize * 3 / 2;

/// Taille d'un emplacement : en-tete + NV12 maximal, arrondi a 4096.
pub const fn slot_stride() -> usize {
    (SLOT_HEADER_LEN + NV12_MAX).div_ceil(4096) * 4096
}

/// Taille totale de la region (environ 9,3 Mo).
pub const fn section_len() -> usize {
    HEADER_LEN + SLOT_COUNT * slot_stride()
}

/// Index du premier mot d'un emplacement, ou `None` si l'index est hors bornes
/// ou si le calcul deborde.
pub fn slot_base_word(slot: usize) -> Option<usize> {
    if slot >= SLOT_COUNT {
        return None;
    }
    let bytes = slot.checked_mul(slot_stride())?.checked_add(HEADER_LEN)?;
    Some(bytes / 8)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dims {
    pub width: u32,
    pub height: u32,
}

impl Dims {
    /// Paires, entre `MIN_DIM` et `MAX_WIDTH` x `MAX_HEIGHT`.
    pub fn validate(self) -> Result<Dims, IpcError> {
        let ok = (MIN_DIM..=MAX_WIDTH).contains(&self.width)
            && (MIN_DIM..=MAX_HEIGHT).contains(&self.height)
            && self.width.is_multiple_of(2)
            && self.height.is_multiple_of(2);
        if ok {
            Ok(self)
        } else {
            Err(IpcError::BadDims)
        }
    }

    /// Taille NV12 (w*h*3/2). Saturante : ne deborde jamais, meme sur des
    /// dimensions non validees.
    pub fn nv12_len(self) -> usize {
        (self.width as usize)
            .saturating_mul(self.height as usize)
            .saturating_mul(3)
            / 2
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum IpcError {
    #[error("signature de region invalide")]
    BadMagic,
    #[error("version de protocole non geree")]
    BadVersion,
    #[error("longueur d'en-tete invalide")]
    BadHeaderLen,
    #[error("dimensions invalides")]
    BadDims,
    #[error("emplacement invalide")]
    BadSlot,
    #[error("region trop petite")]
    SectionTooSmall,
    #[error("image en cours d'ecriture")]
    Torn,
    #[error("ecrivain inactif")]
    Stale,
    #[error("aucune image disponible")]
    NoFrame,
    #[error("tampon de destination trop petit")]
    BufferTooSmall,
    #[error("region deja initialisee")]
    AlreadyInitialized,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_len_is_bounded_and_aligned() {
        assert_eq!(HEADER_LEN, 32 * 8);
        assert_eq!(SLOT_HEADER_LEN, 8 * 8);
        assert_eq!(slot_stride() % 4096, 0);
        assert_eq!(section_len() % 8, 0);
        let max = Dims {
            width: 1920,
            height: 1080,
        };
        assert!(slot_stride() >= SLOT_HEADER_LEN + max.nv12_len());
        assert_eq!(section_len(), HEADER_LEN + SLOT_COUNT * slot_stride());
        assert!(section_len() > 9_000_000 && section_len() < 10_000_000);
        assert_eq!(slot_base_word(0), Some(HEADER_LEN / 8));
        assert_eq!(slot_base_word(SLOT_COUNT), None);
        assert_eq!(slot_base_word(usize::MAX), None);
    }

    #[test]
    fn dims_validation() {
        let d = |w, h| {
            Dims {
                width: w,
                height: h,
            }
            .validate()
        };
        for (w, h) in [
            (0, 0),
            (1281, 720),
            (1280, 721),
            (15, 16),
            (16, 15),
            (14, 16),
            (1921, 1080),
            (1920, 1081),
            (u32::MAX, u32::MAX),
            (u32::MAX, 16),
            (1922, 1080),
        ] {
            assert_eq!(d(w, h), Err(IpcError::BadDims), "{w}x{h}");
        }
        for (w, h) in [(1280, 720), (640, 360), (1920, 1080), (16, 16)] {
            assert!(d(w, h).is_ok(), "{w}x{h}");
        }
        let hd = Dims {
            width: 1280,
            height: 720,
        };
        assert_eq!(hd.nv12_len(), 1280 * 720 * 3 / 2);
        // Saturante, jamais de panique.
        let _ = Dims {
            width: u32::MAX,
            height: u32::MAX,
        }
        .nv12_len();
    }
}

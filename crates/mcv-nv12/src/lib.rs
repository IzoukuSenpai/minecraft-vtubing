//! Conversion RGBA vers NV12 (BT.601 plage limitee), mise a l'echelle et image de
//! remplacement de la camera virtuelle Minecraft VTubing.
//!
//! Crate pur, sans `unsafe`. Toutes les dimensions sont traitees comme non fiables :
//! elles sont validees (non nulles, paires, au plus [`MAX_DIM`]) et les tailles sont
//! calculees en `u64` avant toute indexation ou allocation. Aucune fonction n'alloue :
//! tout est ecrit dans le tampon `dst` fourni par l'appelant.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
#![forbid(unsafe_code)]

mod convert;
mod placeholder;

pub use convert::{nv12_len, rgba_to_nv12, rgba_to_nv12_scaled};
pub use placeholder::render_placeholder;

/// Dimension maximale (largeur ou hauteur) acceptee.
pub const MAX_DIM: u32 = 4096;

/// Erreurs de conversion. Aucune ne contient de donnees de l'appelant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Nv12Error {
    #[error("zero dimension")]
    ZeroDimension,
    /// NV12 exige une largeur et une hauteur paires.
    #[error("odd dimension")]
    OddDimension,
    #[error("dimension too large")]
    TooLarge,
    #[error("buffer too small")]
    BufferTooSmall,
    #[error("bad stride")]
    BadStride,
}

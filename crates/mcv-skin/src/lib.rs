//! Validation des pseudos et decodage des skins Minecraft.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
#![forbid(unsafe_code)]

mod cache;
mod decode;
mod mojang;
mod username;

pub use cache::SkinCache;
pub use decode::{decode_skin_png, fallback_skin};
pub use mojang::{fetch_by_username, HttpGet, UreqClient};
pub use username::validate_username;

/// Largeur et hauteur d'un skin normalise (64x64).
pub const SKIN_SIZE: u32 = 64;
/// Taille maximale acceptee pour un fichier de skin, en octets.
pub const MAX_SKIN_BYTES: usize = 1024 * 1024;

/// Modele de bras du skin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SkinModel {
    Classic,
    Slim,
}

/// Skin normalise en RGBA 64x64.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skin {
    /// Toujours 64 * 64 * 4 octets.
    pub rgba: Vec<u8>,
    pub model: SkinModel,
}

#[derive(Debug, thiserror::Error)]
pub enum SkinError {
    #[error("invalid username")]
    InvalidUsername,
    #[error("player not found")]
    NotFound,
    #[error("network error: {0}")]
    Network(String),
    #[error("unexpected response from Mojang")]
    BadResponse,
    #[error("file too large")]
    TooLarge,
    #[error("not a valid PNG")]
    NotPng,
    #[error("skin must be 64x64 or 64x32, got {0}x{1}")]
    BadDimensions(u32, u32),
    #[error("io error: {0}")]
    Io(String),
}

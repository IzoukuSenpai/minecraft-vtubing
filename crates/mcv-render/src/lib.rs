//! Rendu hors ecran du decor et de l'avatar Minecraft (wgpu).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
#![forbid(unsafe_code)]

mod background;
mod readback;
mod renderer;

pub use background::{
    decode_background, default_background, Background, RenderError, MAX_BACKGROUND_DIM,
};
pub use readback::{padded_bytes_per_row, FrameCallback, Readback, ReadbackRing, RING_LEN};
pub use renderer::{Renderer, OUTPUT_FORMAT};

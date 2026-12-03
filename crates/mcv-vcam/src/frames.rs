//! Fournisseurs d'images (logique pure, sans COM) : la section partagee ou
//! l'image de remplacement. Aucune panique, aucun blocage, aucune lecture hors
//! bornes : tout ce qui vient de la section passe par `mcv-ipc`.

use std::sync::atomic::AtomicU64;
use std::time::Instant;

use mcv_ipc::layout::Dims;
use mcv_ipc::ring::{FrameReader, SharedFrames};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameKind {
    Live { frame_id: u64 },
    Placeholder,
}

/// Source d'images d'une taille fixe (celle negociee au demarrage du flux).
pub(crate) trait FrameProvider {
    /// Remplit `dst` (NV12 serre de la taille du fournisseur) avec la meilleure
    /// image disponible. Jamais de panique, jamais de blocage.
    fn next_frame(&mut self, now: Instant, dst: &mut [u8]) -> FrameKind;
}

/// Noir NV12 (plage limitee) : luma 16, chroma 128. Borne par `dst`.
fn fill_black(dims: Dims, dst: &mut [u8]) {
    let luma = (dims.width as usize)
        .saturating_mul(dims.height as usize)
        .min(dst.len());
    let (y, uv) = dst.split_at_mut(luma);
    y.fill(16);
    uv.fill(128);
}

/// Image de remplacement pre-rendue une fois pour une taille.
pub(crate) struct PlaceholderImage {
    dims: Dims,
    bytes: Vec<u8>,
}

impl PlaceholderImage {
    pub(crate) fn new(dims: Dims) -> Self {
        let mut bytes = vec![0u8; dims.nv12_len()];
        if mcv_nv12::render_placeholder(dims.width, dims.height, &mut bytes).is_err() {
            fill_black(dims, &mut bytes);
        }
        Self { dims, bytes }
    }

    /// Copie l'image dans `dst` ; si la taille ne correspond pas, noir.
    pub(crate) fn copy_to(&self, dst: &mut [u8]) {
        if dst.len() == self.bytes.len() {
            dst.copy_from_slice(&self.bytes);
        } else {
            fill_black(self.dims, dst);
        }
    }
}

impl FrameProvider for PlaceholderImage {
    fn next_frame(&mut self, _now: Instant, dst: &mut [u8]) -> FrameKind {
        self.copy_to(dst);
        FrameKind::Placeholder
    }
}

/// Lit la section partagee ; sert l'image de remplacement au moindre doute
/// (app absente, en pause, battement perime, en-tete invalide, image dechiree,
/// taille differente de celle demandee).
pub(crate) struct SharedProvider<'a> {
    reader: FrameReader<'a>,
    dims: Dims,
    placeholder: PlaceholderImage,
    /// `true` si ce fournisseur est compte dans `reader_count`.
    counted: bool,
}

impl<'a> SharedProvider<'a> {
    /// `initialize` : `true` seulement pour le createur de la section. `None`
    /// si la region est trop petite, deja initialisee par un autre, ou si son
    /// en-tete est invalide : l'appelant sert alors l'image de remplacement.
    pub(crate) fn new(words: &'a [AtomicU64], dims: Dims, initialize: bool) -> Option<Self> {
        let dims = dims.validate().ok()?;
        let frames = SharedFrames::new(words).ok()?;
        if initialize {
            frames.initialize().ok()?;
        }
        let reader = frames.reader().ok()?;
        reader.publish_requested(dims);
        let counted = reader.reader_started();
        Some(Self {
            reader,
            dims,
            placeholder: PlaceholderImage::new(dims),
            counted,
        })
    }
}

impl Drop for SharedProvider<'_> {
    fn drop(&mut self) {
        if self.counted {
            let _ = self.reader.reader_stopped();
        }
    }
}

impl FrameProvider for SharedProvider<'_> {
    fn next_frame(&mut self, now: Instant, dst: &mut [u8]) -> FrameKind {
        if dst.len() != self.dims.nv12_len() {
            fill_black(self.dims, dst);
            return FrameKind::Placeholder;
        }
        if self.reader.is_stale(now) {
            self.placeholder.copy_to(dst);
            return FrameKind::Placeholder;
        }
        // La DLL ne redimensionne jamais : une image d'une autre taille que
        // celle demandee est ignoree (l'app s'aligne sur `requested_dims`).
        match self.reader.read_latest(dst) {
            Ok(meta) if meta.dims == self.dims => FrameKind::Live {
                frame_id: meta.frame_id,
            },
            _ => {
                self.placeholder.copy_to(dst);
                FrameKind::Placeholder
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcv_ipc::layout::section_len;
    use std::time::Duration;

    const HD: Dims = Dims {
        width: 1280,
        height: 720,
    };
    const SMALL: Dims = Dims {
        width: 640,
        height: 360,
    };

    fn region() -> Vec<AtomicU64> {
        (0..section_len() / 8).map(|_| AtomicU64::new(0)).collect()
    }

    fn placeholder_bytes(dims: Dims) -> Vec<u8> {
        let mut v = vec![0u8; dims.nv12_len()];
        mcv_nv12::render_placeholder(dims.width, dims.height, &mut v).unwrap();
        v
    }

    #[test]
    fn live_frame_is_served_when_fresh() {
        let words = region();
        let mut provider = SharedProvider::new(&words, HD, true).unwrap();
        let mut writer = SharedFrames::new(&words).unwrap().writer().unwrap();
        assert_eq!(writer.requested_dims(), Some(HD));
        assert_eq!(writer.reader_count(), 1);

        let t0 = Instant::now();
        let mut dst = vec![0u8; HD.nv12_len()];
        // Rien de publie : image de remplacement.
        assert_eq!(provider.next_frame(t0, &mut dst), FrameKind::Placeholder);
        assert_eq!(dst, placeholder_bytes(HD));

        let frame = vec![0x5Au8; HD.nv12_len()];
        let id = writer.publish(HD, &frame).unwrap();
        writer.heartbeat();
        assert_eq!(
            provider.next_frame(t0 + Duration::from_millis(10), &mut dst),
            FrameKind::Live { frame_id: id }
        );
        assert_eq!(dst, frame);

        drop(provider);
        assert_eq!(writer.reader_count(), 0);
    }

    #[test]
    fn stale_heartbeat_serves_placeholder() {
        let words = region();
        let mut provider = SharedProvider::new(&words, HD, true).unwrap();
        let mut writer = SharedFrames::new(&words).unwrap().writer().unwrap();
        let frame = vec![0x33u8; HD.nv12_len()];
        writer.publish(HD, &frame).unwrap();
        writer.heartbeat();

        let t0 = Instant::now();
        let mut dst = vec![0u8; HD.nv12_len()];
        assert!(matches!(
            provider.next_frame(t0, &mut dst),
            FrameKind::Live { .. }
        ));
        // 600 ms sans battement ni image : l'app est consideree absente.
        assert_eq!(
            provider.next_frame(t0 + Duration::from_millis(600), &mut dst),
            FrameKind::Placeholder
        );
        assert_eq!(dst, placeholder_bytes(HD));

        // L'app revient : l'image en direct reprend.
        writer.publish(HD, &frame).unwrap();
        writer.heartbeat();
        assert!(matches!(
            provider.next_frame(t0 + Duration::from_millis(700), &mut dst),
            FrameKind::Live { .. }
        ));
    }

    #[test]
    fn paused_app_serves_placeholder_immediately() {
        let words = region();
        let mut provider = SharedProvider::new(&words, HD, true).unwrap();
        let mut writer = SharedFrames::new(&words).unwrap().writer().unwrap();
        writer.publish(HD, &vec![0x77u8; HD.nv12_len()]).unwrap();
        writer.heartbeat();
        writer.set_paused(true);
        let mut dst = vec![0u8; HD.nv12_len()];
        assert_eq!(
            provider.next_frame(Instant::now(), &mut dst),
            FrameKind::Placeholder
        );
        assert_eq!(dst, placeholder_bytes(HD));
    }

    #[test]
    fn corrupt_section_serves_placeholder_not_garbage() {
        // Region aleatoire des le depart : refusee a la construction.
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let garbage: Vec<AtomicU64> = (0..section_len() / 8)
            .map(|_| AtomicU64::new(next()))
            .collect();
        assert!(SharedProvider::new(&garbage, HD, false).is_none());
        assert!(SharedProvider::new(&garbage, HD, true).is_none());
        // Region trop petite.
        let tiny: Vec<AtomicU64> = (0..16).map(|_| AtomicU64::new(0)).collect();
        assert!(SharedProvider::new(&tiny, HD, true).is_none());

        // Region valide puis corrompue par une app hostile pendant le flux.
        let words = region();
        let mut provider = SharedProvider::new(&words, HD, true).unwrap();
        let mut writer = SharedFrames::new(&words).unwrap().writer().unwrap();
        writer.publish(HD, &vec![1u8; HD.nv12_len()]).unwrap();
        writer.heartbeat();
        let t0 = Instant::now();
        let mut dst = vec![0u8; HD.nv12_len()];
        assert!(matches!(
            provider.next_frame(t0, &mut dst),
            FrameKind::Live { .. }
        ));
        let expected = placeholder_bytes(HD);
        for round in 0..8u64 {
            for cell in words.iter().take(4096) {
                cell.store(next(), std::sync::atomic::Ordering::Relaxed);
            }
            let now = t0 + Duration::from_millis(10 * (round + 1));
            assert_eq!(provider.next_frame(now, &mut dst), FrameKind::Placeholder);
            assert_eq!(dst, expected);
        }
    }

    #[test]
    fn dims_mismatch_is_rescaled_by_app_not_dll() {
        let words = region();
        let mut provider = SharedProvider::new(&words, HD, true).unwrap();
        let mut writer = SharedFrames::new(&words).unwrap().writer().unwrap();
        // L'app publie une autre taille que celle demandee.
        writer
            .publish(SMALL, &vec![0xEEu8; SMALL.nv12_len()])
            .unwrap();
        writer.heartbeat();
        let mut dst = vec![0u8; HD.nv12_len()];
        assert_eq!(
            provider.next_frame(Instant::now(), &mut dst),
            FrameKind::Placeholder
        );
        // Aucun reste de l'image refusee dans le tampon.
        assert_eq!(dst, placeholder_bytes(HD));
    }

    #[test]
    fn wrong_destination_size_never_panics() {
        let words = region();
        let mut provider = SharedProvider::new(&words, HD, true).unwrap();
        for len in [0usize, 1, 17, HD.nv12_len() - 1, HD.nv12_len() + 1] {
            let mut dst = vec![0xFFu8; len];
            assert_eq!(
                provider.next_frame(Instant::now(), &mut dst),
                FrameKind::Placeholder
            );
        }
        let mut image = PlaceholderImage::new(SMALL);
        let mut dst = vec![0xFFu8; 10];
        assert_eq!(
            image.next_frame(Instant::now(), &mut dst),
            FrameKind::Placeholder
        );
        assert!(dst.iter().all(|b| *b == 16 || *b == 128));
    }

    #[test]
    fn invalid_dims_are_refused() {
        let words = region();
        for dims in [
            Dims {
                width: 0,
                height: 0,
            },
            Dims {
                width: 4096,
                height: 4096,
            },
            Dims {
                width: 1281,
                height: 720,
            },
        ] {
            assert!(SharedProvider::new(&words, dims, false).is_none());
        }
    }
}

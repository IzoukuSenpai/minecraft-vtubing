//! Anneau de trois emplacements protege par un seqlock, construit sur des
//! `AtomicU64` : aucune course de donnees au sens du modele memoire de Rust,
//! donc aucun `unsafe`.
//!
//! Regles pour la partie lecteur (DLL dans un service) : jamais d'indexation
//! directe (`get` partout), jamais d'arithmetique d'offset non verifiee,
//! toutes les valeurs lues sont revalidees, aucune boucle non bornee.

use std::sync::atomic::{fence, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::ids::{HEARTBEAT_TIMEOUT_MS, PROTOCOL_VERSION, SLOT_COUNT};
use crate::layout::{
    section_len, slot_base_word, slot_stride, Dims, IpcError, HEADER_LEN, H_FRAME_COUNTER,
    H_HEADER_LEN, H_HEARTBEAT, H_LATEST_SLOT, H_MAGIC, H_PAUSED, H_READER_COUNT, H_REQ_H, H_REQ_W,
    H_SLOT_COUNT, H_SLOT_STRIDE, H_VERSION, H_WRITER_PID, MAGIC, S_DATA, S_FRAME_ID, S_HEIGHT,
    S_SEQ, S_WIDTH,
};

/// Nombre maximal de tentatives de lecture d'une image avant `Err(Torn)`.
const READ_ATTEMPTS: usize = 3;
/// Plafond applique au nombre de lecteurs annonce (valeur hostile bornee).
const MAX_READER_COUNT: u64 = 1024;

#[derive(Clone, Copy)]
struct Region<'a> {
    words: &'a [AtomicU64],
}

impl<'a> Region<'a> {
    fn cell(&self, index: usize) -> Result<&'a AtomicU64, IpcError> {
        self.words.get(index).ok_or(IpcError::SectionTooSmall)
    }

    fn load(&self, index: usize, order: Ordering) -> Result<u64, IpcError> {
        Ok(self.cell(index)?.load(order))
    }

    fn store(&self, index: usize, value: u64, order: Ordering) -> Result<(), IpcError> {
        self.cell(index)?.store(value, order);
        Ok(())
    }

    /// Mots de donnees d'un emplacement (`nwords` mots apres l'en-tete).
    fn slot_data(&self, slot: usize, nwords: usize) -> Result<&'a [AtomicU64], IpcError> {
        let base = slot_base_word(slot).ok_or(IpcError::BadSlot)?;
        let capacity = (slot_stride() / 8)
            .checked_sub(S_DATA)
            .ok_or(IpcError::BadSlot)?;
        if nwords > capacity {
            return Err(IpcError::BadDims);
        }
        let start = base.checked_add(S_DATA).ok_or(IpcError::BadSlot)?;
        let end = start.checked_add(nwords).ok_or(IpcError::BadSlot)?;
        self.words.get(start..end).ok_or(IpcError::SectionTooSmall)
    }

    fn slot_word(&self, slot: usize, field: usize) -> Result<&'a AtomicU64, IpcError> {
        let base = slot_base_word(slot).ok_or(IpcError::BadSlot)?;
        self.cell(base.checked_add(field).ok_or(IpcError::BadSlot)?)
    }

    fn validate_header(&self) -> Result<(), IpcError> {
        if self.load(H_MAGIC, Ordering::Relaxed)? != MAGIC {
            return Err(IpcError::BadMagic);
        }
        if self.load(H_VERSION, Ordering::Relaxed)? != u64::from(PROTOCOL_VERSION) {
            return Err(IpcError::BadVersion);
        }
        if self.load(H_HEADER_LEN, Ordering::Relaxed)? != HEADER_LEN as u64 {
            return Err(IpcError::BadHeaderLen);
        }
        if self.load(H_SLOT_COUNT, Ordering::Relaxed)? != SLOT_COUNT as u64
            || self.load(H_SLOT_STRIDE, Ordering::Relaxed)? != slot_stride() as u64
        {
            return Err(IpcError::BadSlot);
        }
        Ok(())
    }

    fn latest_slot(&self) -> Result<usize, IpcError> {
        let raw = self.load(H_LATEST_SLOT, Ordering::Relaxed)?;
        usize::try_from(raw)
            .ok()
            .filter(|s| *s < SLOT_COUNT)
            .ok_or(IpcError::BadSlot)
    }
}

/// Dimensions annoncees dans deux mots, ou `None` si elles ne sont pas valides.
fn dims_from_words(w: u64, h: u64) -> Option<Dims> {
    let dims = Dims {
        width: u32::try_from(w).ok()?,
        height: u32::try_from(h).ok()?,
    };
    dims.validate().ok()
}

/// Vue validee d'une region partagee.
pub struct SharedFrames<'a> {
    region: Region<'a>,
}

impl<'a> SharedFrames<'a> {
    /// Verifie la longueur seulement. Une vue plus grande que `section_len()`
    /// (arrondi a la page par le systeme) est acceptee : seuls les
    /// `section_len() / 8` premiers mots sont utilises.
    pub fn new(words: &'a [AtomicU64]) -> Result<Self, IpcError> {
        let needed = section_len() / 8;
        let words = words.get(..needed).ok_or(IpcError::SectionTooSmall)?;
        Ok(Self {
            region: Region { words },
        })
    }

    /// Cote createur : ecrit magic, version, geometrie et remet les compteurs
    /// et les en-tetes d'emplacement a zero.
    pub fn initialize(&self) {
        let r = &self.region;
        for i in 0..HEADER_LEN / 8 {
            let _ = r.store(i, 0, Ordering::Relaxed);
        }
        for slot in 0..SLOT_COUNT {
            for field in [S_SEQ, S_WIDTH, S_HEIGHT, S_FRAME_ID] {
                if let Ok(cell) = r.slot_word(slot, field) {
                    cell.store(0, Ordering::Relaxed);
                }
            }
        }
        let _ = r.store(H_VERSION, u64::from(PROTOCOL_VERSION), Ordering::Relaxed);
        let _ = r.store(H_HEADER_LEN, HEADER_LEN as u64, Ordering::Relaxed);
        let _ = r.store(H_SLOT_COUNT, SLOT_COUNT as u64, Ordering::Relaxed);
        let _ = r.store(H_SLOT_STRIDE, slot_stride() as u64, Ordering::Relaxed);
        // Le magic en dernier : une region "annoncee" est complete.
        let _ = r.store(H_MAGIC, MAGIC, Ordering::Release);
    }

    pub fn validate_header(&self) -> Result<(), IpcError> {
        fence(Ordering::Acquire);
        self.region.validate_header()
    }

    pub fn writer(&self) -> Result<FrameWriter<'a>, IpcError> {
        self.validate_header()?;
        let r = self.region;
        let latest = r.latest_slot().unwrap_or(0);
        let counter = r.load(H_FRAME_COUNTER, Ordering::Relaxed)?;
        let _ = r.store(
            H_WRITER_PID,
            u64::from(std::process::id()),
            Ordering::Relaxed,
        );
        Ok(FrameWriter {
            region: r,
            latest,
            counter,
        })
    }

    pub fn reader(&self) -> Result<FrameReader<'a>, IpcError> {
        self.validate_header()?;
        Ok(FrameReader {
            region: self.region,
            heartbeat: None,
        })
    }
}

/// Cote application.
pub struct FrameWriter<'a> {
    region: Region<'a>,
    /// Emplacement annonce "dernier" : jamais reecrit par la publication suivante.
    latest: usize,
    counter: u64,
}

impl FrameWriter<'_> {
    /// Ecrit une image NV12 dans l'emplacement libre (jamais celui annonce
    /// "dernier"), selon le seqlock, puis la publie. Renvoie le `frame_id`
    /// (jamais 0 ; le compteur peut deborder sans incident).
    pub fn publish(&mut self, dims: Dims, nv12: &[u8]) -> Result<u64, IpcError> {
        let dims = dims.validate()?;
        if nv12.len() != dims.nv12_len() {
            return Err(IpcError::BadDims);
        }
        let r = self.region;
        let slot = (self.latest + 1) % SLOT_COUNT;
        let data = r.slot_data(slot, nv12.len().div_ceil(8))?;
        let seq = r.slot_word(slot, S_SEQ)?;

        let mut frame_id = self.counter.wrapping_add(1);
        if frame_id == 0 {
            frame_id = 1;
        }

        // Ouverture : seq impair, puis barriere avant les ecritures de donnees.
        let base = seq.load(Ordering::Relaxed) & !1;
        seq.store(base.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);

        r.slot_word(slot, S_WIDTH)?
            .store(u64::from(dims.width), Ordering::Relaxed);
        r.slot_word(slot, S_HEIGHT)?
            .store(u64::from(dims.height), Ordering::Relaxed);
        r.slot_word(slot, S_FRAME_ID)?
            .store(frame_id, Ordering::Relaxed);
        for (cell, chunk) in data.iter().zip(nv12.chunks(8)) {
            let mut bytes = [0u8; 8];
            if let Some(dst) = bytes.get_mut(..chunk.len()) {
                dst.copy_from_slice(chunk);
            }
            cell.store(u64::from_le_bytes(bytes), Ordering::Relaxed);
        }

        // Fermeture : seq pair (Release), puis publication de l'emplacement.
        seq.store(base.wrapping_add(2), Ordering::Release);
        r.store(H_LATEST_SLOT, slot as u64, Ordering::Relaxed)?;
        r.store(H_FRAME_COUNTER, frame_id, Ordering::Release)?;
        self.latest = slot;
        self.counter = frame_id;
        Ok(frame_id)
    }

    /// Incremente le battement (a appeler au moins toutes les 100 ms).
    pub fn heartbeat(&self) {
        if let Ok(cell) = self.region.cell(H_HEARTBEAT) {
            cell.fetch_add(1, Ordering::Release);
        }
    }

    pub fn set_paused(&self, paused: bool) {
        let _ = self
            .region
            .store(H_PAUSED, u64::from(paused), Ordering::Release);
    }

    /// Taille demandee par la DLL, `None` si absente ou invalide.
    pub fn requested_dims(&self) -> Option<Dims> {
        let w = self.region.load(H_REQ_W, Ordering::Relaxed).ok()?;
        let h = self.region.load(H_REQ_H, Ordering::Relaxed).ok()?;
        dims_from_words(w, h)
    }

    /// Lecteurs actifs annonces par la DLL, plafonnes.
    pub fn reader_count(&self) -> u32 {
        let raw = self
            .region
            .load(H_READER_COUNT, Ordering::Relaxed)
            .unwrap_or(0);
        u32::try_from(raw.min(MAX_READER_COUNT)).unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameMeta {
    pub dims: Dims,
    pub frame_id: u64,
}

/// Cote DLL.
pub struct FrameReader<'a> {
    region: Region<'a>,
    /// Dernier battement observe et instant (horloge locale) de son changement.
    heartbeat: Option<(u64, Instant)>,
}

impl FrameReader<'_> {
    /// Copie la derniere image stable dans `dst` (au moins `nv12_len`
    /// octets). Reessaie au plus `READ_ATTEMPTS` fois ; `Err(Torn)` ensuite.
    /// En cas d'erreur, le contenu de `dst` est indefini.
    pub fn read_latest(&mut self, dst: &mut [u8]) -> Result<FrameMeta, IpcError> {
        let r = self.region;
        r.validate_header()?;
        for _ in 0..READ_ATTEMPTS {
            let slot = r.latest_slot()?;
            if r.load(H_FRAME_COUNTER, Ordering::Acquire)? == 0 {
                return Err(IpcError::NoFrame);
            }
            let seq = r.slot_word(slot, S_SEQ)?;
            let s1 = seq.load(Ordering::Acquire);
            if s1 & 1 == 1 {
                continue;
            }
            let w = r.slot_word(slot, S_WIDTH)?.load(Ordering::Relaxed);
            let h = r.slot_word(slot, S_HEIGHT)?.load(Ordering::Relaxed);
            let frame_id = r.slot_word(slot, S_FRAME_ID)?.load(Ordering::Relaxed);
            fence(Ordering::Acquire);
            if seq.load(Ordering::Relaxed) != s1 {
                continue;
            }
            // Dimensions stables : une valeur invalide est hostile, pas torn.
            let dims = dims_from_words(w, h).ok_or(IpcError::BadDims)?;
            let len = dims.nv12_len();
            let out = dst.get_mut(..len).ok_or(IpcError::BadDims)?;
            let data = r.slot_data(slot, len.div_ceil(8))?;
            for (cell, chunk) in data.iter().zip(out.chunks_mut(8)) {
                let bytes = cell.load(Ordering::Relaxed).to_le_bytes();
                let n = chunk.len();
                if let Some(src) = bytes.get(..n) {
                    chunk.copy_from_slice(src);
                }
            }
            fence(Ordering::Acquire);
            if seq.load(Ordering::Relaxed) != s1 {
                continue;
            }
            return Ok(FrameMeta { dims, frame_id });
        }
        Err(IpcError::Torn)
    }

    /// Vrai si le battement n'a pas change depuis `HEARTBEAT_TIMEOUT_MS`
    /// (horloge locale, jamais une heure ecrite par l'app) ou si `paused`.
    /// Au premier appel, le battement courant sert de reference.
    pub fn is_stale(&mut self, now: Instant) -> bool {
        let paused = self
            .region
            .load(H_PAUSED, Ordering::Acquire)
            .map(|v| v != 0)
            .unwrap_or(true);
        let beat = match self.region.load(H_HEARTBEAT, Ordering::Acquire) {
            Ok(b) => b,
            Err(_) => return true,
        };
        let since = match self.heartbeat {
            Some((last, at)) if last == beat => at,
            _ => {
                self.heartbeat = Some((beat, now));
                now
            }
        };
        if paused {
            return true;
        }
        now.saturating_duration_since(since) >= Duration::from_millis(HEARTBEAT_TIMEOUT_MS)
    }

    /// La DLL annonce la taille negociee.
    pub fn publish_requested(&self, dims: Dims) {
        let _ = self
            .region
            .store(H_REQ_W, u64::from(dims.width), Ordering::Relaxed);
        let _ = self
            .region
            .store(H_REQ_H, u64::from(dims.height), Ordering::Relaxed);
    }

    pub fn reader_started(&self) {
        self.adjust_readers(|v| v.saturating_add(1).min(MAX_READER_COUNT));
    }

    pub fn reader_stopped(&self) {
        self.adjust_readers(|v| v.saturating_sub(1));
    }

    /// Mise a jour par comparaison-echange, bornee (pas de boucle infinie).
    fn adjust_readers(&self, f: impl Fn(u64) -> u64) {
        let Ok(cell) = self.region.cell(H_READER_COUNT) else {
            return;
        };
        let mut cur = cell.load(Ordering::Relaxed);
        for _ in 0..8 {
            match cell.compare_exchange_weak(cur, f(cur), Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return,
                Err(actual) => cur = actual,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section() -> Vec<AtomicU64> {
        (0..section_len() / 8).map(|_| AtomicU64::new(0)).collect()
    }

    fn ready(words: &[AtomicU64]) -> SharedFrames<'_> {
        let s = SharedFrames::new(words).expect("len");
        s.initialize();
        s
    }

    fn set(words: &[AtomicU64], i: usize, v: u64) {
        words[i].store(v, Ordering::Relaxed);
    }

    fn slot_set(words: &[AtomicU64], slot: usize, field: usize, v: u64) {
        words[slot_base_word(slot).unwrap() + field].store(v, Ordering::Relaxed);
    }

    fn dims(w: u32, h: u32) -> Dims {
        Dims {
            width: w,
            height: h,
        }
    }

    fn frame(d: Dims, fill: impl Fn(usize) -> u8) -> Vec<u8> {
        (0..d.nv12_len()).map(fill).collect()
    }

    #[test]
    fn bad_magic_version_header_len_rejected() {
        let words = section();
        let s = ready(&words);
        assert!(s.validate_header().is_ok());
        set(&words, H_MAGIC, 0);
        assert_eq!(s.validate_header(), Err(IpcError::BadMagic));
        assert!(s.writer().is_err() && s.reader().is_err());
        set(&words, H_MAGIC, MAGIC);
        set(&words, H_VERSION, 2);
        assert_eq!(s.validate_header(), Err(IpcError::BadVersion));
        set(&words, H_VERSION, 1 << 32 | 1);
        assert_eq!(s.validate_header(), Err(IpcError::BadVersion));
        set(&words, H_VERSION, 1);
        set(&words, H_HEADER_LEN, 255);
        assert_eq!(s.validate_header(), Err(IpcError::BadHeaderLen));
        set(&words, H_HEADER_LEN, u64::MAX);
        assert_eq!(s.validate_header(), Err(IpcError::BadHeaderLen));
        set(&words, H_HEADER_LEN, 256);
        set(&words, H_SLOT_COUNT, 4);
        assert_eq!(s.validate_header(), Err(IpcError::BadSlot));
        set(&words, H_SLOT_COUNT, 3);
        set(&words, H_SLOT_STRIDE, u64::MAX);
        assert_eq!(s.validate_header(), Err(IpcError::BadSlot));
        set(&words, H_SLOT_STRIDE, slot_stride() as u64);
        assert!(s.validate_header().is_ok());
    }

    #[test]
    fn short_words_slice_rejected() {
        let words = section();
        for len in [0, 1, 31, 32, section_len() / 8 - 1] {
            assert!(matches!(
                SharedFrames::new(&words[..len]),
                Err(IpcError::SectionTooSmall)
            ));
        }
        assert!(SharedFrames::new(&words).is_ok());
    }

    #[test]
    fn huge_dims_rejected() {
        let words = section();
        let s = ready(&words);
        set(&words, H_FRAME_COUNTER, 1);
        slot_set(&words, 0, S_WIDTH, 65535);
        slot_set(&words, 0, S_HEIGHT, 65535);
        let mut dst = vec![0u8; 1920 * 1080 * 3 / 2];
        let mut r = s.reader().unwrap();
        assert_eq!(r.read_latest(&mut dst).unwrap_err(), IpcError::BadDims);
        slot_set(&words, 0, S_WIDTH, u64::MAX);
        assert_eq!(r.read_latest(&mut dst).unwrap_err(), IpcError::BadDims);
        slot_set(&words, 0, S_WIDTH, 1 << 32 | 16);
        slot_set(&words, 0, S_HEIGHT, 16);
        assert_eq!(r.read_latest(&mut dst).unwrap_err(), IpcError::BadDims);
    }

    #[test]
    fn slot_index_out_of_range_rejected() {
        let words = section();
        let s = ready(&words);
        set(&words, H_FRAME_COUNTER, 1);
        let mut dst = vec![0u8; 64 * 64 * 3 / 2];
        let mut r = s.reader().unwrap();
        for bad in [3u64, 7, u64::MAX, 1 << 32] {
            set(&words, H_LATEST_SLOT, bad);
            assert_eq!(r.read_latest(&mut dst).unwrap_err(), IpcError::BadSlot);
        }
    }

    #[test]
    fn publish_then_read_roundtrip() {
        let words = section();
        let s = ready(&words);
        let mut w = s.writer().unwrap();
        let mut r = s.reader().unwrap();
        // Tailles non multiples de 8 octets pour le dernier mot : 18x16 -> 432 o.
        for d in [dims(64, 48), dims(18, 16), dims(1280, 720), dims(16, 16)] {
            let src = frame(d, |i| (i * 31 + 7) as u8);
            let id = w.publish(d, &src).unwrap();
            let mut dst = vec![0xEEu8; src.len() + 5];
            let meta = r.read_latest(&mut dst).unwrap();
            assert_eq!(
                meta,
                FrameMeta {
                    dims: d,
                    frame_id: id
                }
            );
            assert_eq!(&dst[..src.len()], &src[..]);
            assert!(
                dst[src.len()..].iter().all(|b| *b == 0xEE),
                "pas de debordement"
            );
        }
        // Une image maximale tient.
        let d = dims(1920, 1080);
        let src = frame(d, |i| i as u8);
        w.publish(d, &src).unwrap();
        let mut dst = vec![0u8; src.len()];
        assert_eq!(r.read_latest(&mut dst).unwrap().dims, d);
        assert_eq!(dst, src);
    }

    #[test]
    fn dst_too_small_is_an_error_not_a_panic() {
        let words = section();
        let s = ready(&words);
        let mut w = s.writer().unwrap();
        let d = dims(64, 48);
        w.publish(d, &frame(d, |_| 1)).unwrap();
        let mut r = s.reader().unwrap();
        assert_eq!(
            r.read_latest(&mut [0u8; 10]).unwrap_err(),
            IpcError::BadDims
        );
        assert_eq!(r.read_latest(&mut []).unwrap_err(), IpcError::BadDims);
    }

    #[test]
    fn publish_rejects_wrong_buffer_length() {
        let words = section();
        let s = ready(&words);
        let mut w = s.writer().unwrap();
        let d = dims(64, 48);
        let n = d.nv12_len();
        assert_eq!(w.publish(d, &vec![0; n - 1]), Err(IpcError::BadDims));
        assert_eq!(w.publish(d, &vec![0; n + 1]), Err(IpcError::BadDims));
        assert_eq!(w.publish(d, &[]), Err(IpcError::BadDims));
        assert_eq!(w.publish(dims(15, 16), &[0; 360]), Err(IpcError::BadDims));
        assert_eq!(
            w.publish(dims(u32::MAX, u32::MAX), &[0; 8]),
            Err(IpcError::BadDims)
        );
        // Rien n'a ete publie.
        let mut dst = vec![0u8; n];
        assert_eq!(
            s.reader().unwrap().read_latest(&mut dst).unwrap_err(),
            IpcError::NoFrame
        );
    }

    #[test]
    fn read_before_any_frame_gives_no_frame() {
        let words = section();
        let s = ready(&words);
        let mut dst = vec![0u8; 64 * 48 * 3 / 2];
        assert_eq!(
            s.reader().unwrap().read_latest(&mut dst).unwrap_err(),
            IpcError::NoFrame
        );
    }

    #[test]
    fn stuck_odd_seq_gives_up() {
        let words = section();
        let s = ready(&words);
        let mut w = s.writer().unwrap();
        let d = dims(64, 48);
        w.publish(d, &frame(d, |_| 9)).unwrap();
        let latest = words[H_LATEST_SLOT].load(Ordering::Relaxed) as usize;
        slot_set(&words, latest, S_SEQ, 7);
        let mut dst = vec![0u8; d.nv12_len()];
        let mut r = s.reader().unwrap();
        assert_eq!(r.read_latest(&mut dst).unwrap_err(), IpcError::Torn);
        slot_set(&words, latest, S_SEQ, u64::MAX);
        assert_eq!(r.read_latest(&mut dst).unwrap_err(), IpcError::Torn);
    }

    #[test]
    fn writer_never_overwrites_the_latest_slot() {
        let words = section();
        let s = ready(&words);
        let mut w = s.writer().unwrap();
        let d = dims(32, 32);
        let src = frame(d, |_| 5);
        for _ in 0..20 {
            let before = words[H_LATEST_SLOT].load(Ordering::Relaxed) as usize;
            let seq_before = words[slot_base_word(before).unwrap() + S_SEQ].load(Ordering::Relaxed);
            w.publish(d, &src).unwrap();
            let after = words[H_LATEST_SLOT].load(Ordering::Relaxed) as usize;
            assert_ne!(before, after);
            let seq_after = words[slot_base_word(before).unwrap() + S_SEQ].load(Ordering::Relaxed);
            assert_eq!(
                seq_before, seq_after,
                "l'ancien dernier emplacement n'a pas ete touche"
            );
            assert!(after < SLOT_COUNT);
        }
    }

    #[test]
    fn writer_survives_hostile_latest_slot_in_header() {
        let words = section();
        let s = ready(&words);
        set(&words, H_LATEST_SLOT, u64::MAX);
        let mut w = s.writer().unwrap();
        let d = dims(32, 32);
        assert!(w.publish(d, &frame(d, |_| 1)).is_ok());
        assert!(w.publish(d, &frame(d, |_| 2)).is_ok());
    }

    #[test]
    fn frame_counter_wraparound_is_harmless() {
        let words = section();
        let s = ready(&words);
        set(&words, H_FRAME_COUNTER, u64::MAX - 2);
        for slot in 0..SLOT_COUNT {
            slot_set(&words, slot, S_SEQ, u64::MAX - 1);
        }
        let mut w = s.writer().unwrap();
        let mut r = s.reader().unwrap();
        let d = dims(32, 32);
        let mut dst = vec![0u8; d.nv12_len()];
        let mut ids = Vec::new();
        for i in 0..8u8 {
            let id = w.publish(d, &frame(d, |_| i + 1)).unwrap();
            ids.push(id);
            let meta = r.read_latest(&mut dst).unwrap();
            assert_eq!(meta.frame_id, id);
            assert!(dst.iter().all(|b| *b == i + 1));
        }
        assert!(
            ids.iter().all(|id| *id != 0),
            "frame_id jamais nul : {ids:?}"
        );
        assert_eq!(ids[0], u64::MAX - 1);
        assert_eq!(ids[1], u64::MAX);
        assert_eq!(ids[2], 1, "le zero est saute");
        // Et seq a bien deborde et pose des valeurs paires coherentes.
        for slot in 0..SLOT_COUNT {
            assert_eq!(
                words[slot_base_word(slot).unwrap() + S_SEQ].load(Ordering::Relaxed) & 1,
                0
            );
        }
    }

    #[test]
    fn writer_repairs_odd_seq_left_by_a_crash() {
        let words = section();
        let s = ready(&words);
        for slot in 0..SLOT_COUNT {
            slot_set(&words, slot, S_SEQ, 11);
        }
        let mut w = s.writer().unwrap();
        let d = dims(32, 32);
        w.publish(d, &frame(d, |_| 3)).unwrap();
        let mut dst = vec![0u8; d.nv12_len()];
        assert!(s.reader().unwrap().read_latest(&mut dst).is_ok());
    }

    #[test]
    fn heartbeat_staleness() {
        let words = section();
        let s = ready(&words);
        let w = s.writer().unwrap();
        let mut r = s.reader().unwrap();
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        assert!(!r.is_stale(t0));
        assert!(!r.is_stale(t0 + ms(499)));
        assert!(r.is_stale(t0 + ms(500)));
        assert!(r.is_stale(t0 + ms(5000)));
        // Un battement remet a frais.
        w.heartbeat();
        assert!(!r.is_stale(t0 + ms(5001)));
        assert!(!r.is_stale(t0 + ms(5400)));
        assert!(r.is_stale(t0 + ms(5501)));
        // Pause : perime tout de suite, meme avec un battement frais.
        w.heartbeat();
        w.set_paused(true);
        assert!(r.is_stale(t0 + ms(5502)));
        w.set_paused(false);
        w.heartbeat();
        assert!(!r.is_stale(t0 + ms(5503)));
        // Horloge qui recule : pas de panique, pas perime.
        assert!(!r.is_stale(t0));
        // Valeur hostile non nulle : traitee comme pause.
        set(&words, H_PAUSED, 0xDEAD);
        assert!(r.is_stale(t0 + ms(5504)));
    }

    #[test]
    fn heartbeat_wraparound() {
        let words = section();
        let s = ready(&words);
        set(&words, H_HEARTBEAT, u64::MAX);
        let w = s.writer().unwrap();
        let mut r = s.reader().unwrap();
        let t0 = Instant::now();
        assert!(!r.is_stale(t0));
        w.heartbeat();
        assert_eq!(words[H_HEARTBEAT].load(Ordering::Relaxed), 0);
        assert!(!r.is_stale(t0 + Duration::from_millis(499)));
        w.heartbeat();
        assert!(!r.is_stale(t0 + Duration::from_millis(600)));
    }

    #[test]
    fn requested_dims_ignores_invalid_values() {
        let words = section();
        let s = ready(&words);
        let w = s.writer().unwrap();
        assert_eq!(w.requested_dims(), None);
        let r = s.reader().unwrap();
        r.publish_requested(dims(1280, 720));
        assert_eq!(w.requested_dims(), Some(dims(1280, 720)));
        for (a, b) in [
            (1281u64, 720u64),
            (1280, 0),
            (0, 0),
            (u64::MAX, u64::MAX),
            (1 << 32 | 1280, 720),
            (1280, 1 << 33),
            (4000, 4000),
            (15, 16),
        ] {
            set(&words, H_REQ_W, a);
            set(&words, H_REQ_H, b);
            assert_eq!(w.requested_dims(), None, "{a}x{b}");
        }
    }

    #[test]
    fn reader_count_is_bounded() {
        let words = section();
        let s = ready(&words);
        let w = s.writer().unwrap();
        let r = s.reader().unwrap();
        assert_eq!(w.reader_count(), 0);
        r.reader_started();
        r.reader_started();
        assert_eq!(w.reader_count(), 2);
        r.reader_stopped();
        assert_eq!(w.reader_count(), 1);
        r.reader_stopped();
        r.reader_stopped();
        assert_eq!(w.reader_count(), 0, "pas de sous-debordement");
        set(&words, H_READER_COUNT, u64::MAX);
        assert_eq!(w.reader_count(), MAX_READER_COUNT as u32);
        r.reader_started();
        assert!(w.reader_count() as u64 <= MAX_READER_COUNT);
        set(&words, H_READER_COUNT, 1 << 40);
        assert_eq!(w.reader_count(), MAX_READER_COUNT as u32);
    }

    #[test]
    fn reader_never_sees_torn_frames() {
        let words = section();
        let s = ready(&words);
        let d = dims(128, 72);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let (ok, torn) = std::thread::scope(|scope| {
            let writer = s.writer().unwrap();
            let mut reader = s.reader().unwrap();
            let stop = &stop;
            scope.spawn(move || {
                let mut w = writer;
                let mut buf = vec![0u8; d.nv12_len()];
                let mut v = 1u8;
                while !stop.load(Ordering::Relaxed) {
                    buf.fill(v);
                    w.publish(d, &buf).unwrap();
                    v = if v == 255 { 1 } else { v + 1 };
                }
            });
            let mut dst = vec![0u8; d.nv12_len()];
            let (mut ok, mut torn) = (0u64, 0u64);
            let mut last_id = 0u64;
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(2) {
                match reader.read_latest(&mut dst) {
                    Ok(meta) => {
                        ok += 1;
                        let first = dst[0];
                        assert!(first != 0);
                        assert!(dst.iter().all(|b| *b == first), "image dechiree acceptee");
                        assert_eq!(meta.dims, d);
                        assert!(meta.frame_id >= last_id, "frame_id recule");
                        last_id = meta.frame_id;
                    }
                    Err(IpcError::Torn) | Err(IpcError::NoFrame) => torn += 1,
                    Err(e) => panic!("erreur inattendue : {e}"),
                }
            }
            stop.store(true, Ordering::Relaxed);
            (ok, torn)
        });
        assert!(ok > 0, "aucune lecture reussie (torn = {torn})");
    }

    // Generateur deterministe xorshift64*.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        /// Valeurs "interessantes" : bornes, petites, grandes, aleatoires.
        fn nasty(&mut self) -> u64 {
            match self.next() % 10 {
                0 => 0,
                1 => 1,
                2 => u64::MAX,
                3 => self.next() % 8,
                4 => 1 << (self.next() % 64),
                5 => (1 << (self.next() % 64)) - 1,
                6 => u64::from(u32::MAX),
                7 => 16 + 2 * (self.next() % 24),
                _ => self.next(),
            }
        }
    }

    #[test]
    fn fuzz_header_never_panics_or_overreads() {
        let words = section();
        let s = SharedFrames::new(&words).unwrap();
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut dst_big = vec![0u8; 1920 * 1080 * 3 / 2];
        let mut dst_small = vec![0u8; 100];
        let mut oks = 0u32;
        for round in 0..200_000u32 {
            // En-tete : valide dans 2 cas sur 3, sinon champs aleatoires.
            let valid = round % 3 != 0;
            for i in 0..HEADER_LEN / 8 {
                set(&words, i, rng.nasty());
            }
            if valid {
                set(&words, H_MAGIC, MAGIC);
                set(&words, H_VERSION, 1);
                set(&words, H_HEADER_LEN, HEADER_LEN as u64);
                set(&words, H_SLOT_COUNT, SLOT_COUNT as u64);
                set(&words, H_SLOT_STRIDE, slot_stride() as u64);
                set(&words, H_LATEST_SLOT, rng.next() % 4);
            }
            for slot in 0..SLOT_COUNT {
                slot_set(&words, slot, S_SEQ, rng.nasty() & !1);
                if rng.next().is_multiple_of(4) {
                    // Dimensions plausibles et petites : declenche une vraie copie.
                    slot_set(&words, slot, S_WIDTH, 16 + 2 * (rng.next() % 20));
                    slot_set(&words, slot, S_HEIGHT, 16 + 2 * (rng.next() % 20));
                } else {
                    slot_set(&words, slot, S_WIDTH, rng.nasty());
                    slot_set(&words, slot, S_HEIGHT, rng.nasty());
                }
                slot_set(&words, slot, S_FRAME_ID, rng.nasty());
            }
            let _ = s.validate_header();
            if let Ok(mut r) = s.reader() {
                let dst = if round % 5 == 0 {
                    &mut dst_small
                } else {
                    &mut dst_big
                };
                if let Ok(meta) = r.read_latest(dst) {
                    oks += 1;
                    assert!(meta.dims.validate().is_ok());
                    assert!(dst.len() >= meta.dims.nv12_len());
                }
                let t = Instant::now();
                let _ = r.is_stale(t);
                let _ = r.is_stale(t + Duration::from_secs(1));
                r.reader_started();
                r.reader_stopped();
            }
            if let Ok(w) = s.writer() {
                if let Some(d) = w.requested_dims() {
                    assert!(d.validate().is_ok());
                }
                assert!(u64::from(w.reader_count()) <= MAX_READER_COUNT);
                let mut w = w;
                if round % 50 == 0 {
                    let d = dims(32, 32);
                    let _ = w.publish(d, &frame(d, |_| 1));
                }
            }
        }
        assert!(oks > 1000, "le fuzz doit atteindre la copie ({oks})");
    }
}

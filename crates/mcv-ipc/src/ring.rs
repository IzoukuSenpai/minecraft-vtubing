//! Anneau de trois emplacements protege par un seqlock, construit sur des
//! `AtomicU64` : aucune course de donnees au sens du modele memoire de Rust,
//! donc aucun `unsafe`.
//!
//! Regles pour la partie lecteur (DLL dans un service) : jamais d'indexation
//! directe (`get` partout), jamais d'arithmetique d'offset non verifiee,
//! toutes les valeurs lues sont revalidees, aucune boucle non bornee.
//!
//! Un seul ecrivain par section : le seqlock ne tolere pas deux ecrivains
//! (deux `seq + 1` identiques feraient accepter une image dechiree). Cette
//! unicite est imposee cote app (Tache 4, instance unique), pas par ce crate.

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
/// Valeur transitoire du magic pendant `initialize` (jamais egale a `MAGIC`).
const MAGIC_INITIALIZING: u64 = 1;
/// Tentatives du compare-echange sur `reader_count`.
const CAS_ATTEMPTS: usize = 16;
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
        // Acquire en premier : se synchronise avec le Release de `initialize`.
        if self.load(H_MAGIC, Ordering::Acquire)? != MAGIC {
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
        let raw = self.load(H_LATEST_SLOT, Ordering::Acquire)?;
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

    /// Cote createur seulement : ecrit magic, version, geometrie et remet les
    /// compteurs et les en-tetes d'emplacement a zero. Ne reussit qu'une fois
    /// par section : un compare-echange fait passer le magic de 0 a une valeur
    /// transitoire ; si la section est deja initialisee (ou en cours), renvoie
    /// `Err(AlreadyInitialized)` sans rien modifier. Une section neuve est
    /// remplie de zeros par le systeme.
    pub fn initialize(&self) -> Result<(), IpcError> {
        let r = &self.region;
        r.cell(H_MAGIC)?
            .compare_exchange(0, MAGIC_INITIALIZING, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| IpcError::AlreadyInitialized)?;
        for i in 1..HEADER_LEN / 8 {
            r.store(i, 0, Ordering::Relaxed)?;
        }
        for slot in 0..SLOT_COUNT {
            for field in [S_SEQ, S_WIDTH, S_HEIGHT, S_FRAME_ID] {
                r.slot_word(slot, field)?.store(0, Ordering::Relaxed);
            }
        }
        r.store(H_VERSION, u64::from(PROTOCOL_VERSION), Ordering::Relaxed)?;
        r.store(H_HEADER_LEN, HEADER_LEN as u64, Ordering::Relaxed)?;
        r.store(H_SLOT_COUNT, SLOT_COUNT as u64, Ordering::Relaxed)?;
        r.store(H_SLOT_STRIDE, slot_stride() as u64, Ordering::Relaxed)?;
        // Le magic en dernier : une region "annoncee" est complete.
        r.store(H_MAGIC, MAGIC, Ordering::Release)
    }

    pub fn validate_header(&self) -> Result<(), IpcError> {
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
            watch: None,
            #[cfg(test)]
            hook: None,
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
        // Toutes les references sont resolues AVANT d'ouvrir le seqlock : une
        // erreur ne peut pas laisser `seq` impair.
        let data = r.slot_data(slot, nv12.len().div_ceil(8))?;
        let seq = r.slot_word(slot, S_SEQ)?;
        let width = r.slot_word(slot, S_WIDTH)?;
        let height = r.slot_word(slot, S_HEIGHT)?;
        let id_cell = r.slot_word(slot, S_FRAME_ID)?;
        let latest_cell = r.cell(H_LATEST_SLOT)?;
        let counter_cell = r.cell(H_FRAME_COUNTER)?;

        let mut frame_id = self.counter.wrapping_add(1);
        if frame_id == 0 {
            frame_id = 1;
        }

        // Ouverture : seq impair, puis barriere avant les ecritures de donnees.
        let base = seq.load(Ordering::Relaxed) & !1;
        seq.store(base.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);

        width.store(u64::from(dims.width), Ordering::Relaxed);
        height.store(u64::from(dims.height), Ordering::Relaxed);
        id_cell.store(frame_id, Ordering::Relaxed);
        for (cell, chunk) in data.iter().zip(nv12.chunks(8)) {
            let mut bytes = [0u8; 8];
            if let Some(dst) = bytes.get_mut(..chunk.len()) {
                dst.copy_from_slice(chunk);
            }
            cell.store(u64::from_le_bytes(bytes), Ordering::Relaxed);
        }

        // Fermeture : seq pair (Release), puis publication de l'emplacement.
        seq.store(base.wrapping_add(2), Ordering::Release);
        latest_cell.store(slot as u64, Ordering::Release);
        counter_cell.store(frame_id, Ordering::Release);
        self.latest = slot;
        self.counter = frame_id;
        Ok(frame_id)
    }

    /// Incremente le battement (a appeler au moins toutes les 100 ms). La
    /// peremption cote lecteur surveille aussi `frame_id` : l'app doit donc
    /// aussi publier une image au moins toutes les `HEARTBEAT_TIMEOUT_MS`
    /// (un rendu bloque avec un thread de battement vivant est declare perime).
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

#[derive(Clone, Copy)]
struct Watch {
    beat: u64,
    beat_at: Instant,
    frame: u64,
    frame_at: Instant,
}

/// Cote DLL.
pub struct FrameReader<'a> {
    region: Region<'a>,
    /// Dernieres valeurs observees (battement, `frame_id`) et instants
    /// (horloge locale) de leur dernier changement.
    watch: Option<Watch>,
    /// Crochet de test : permet d'intercaler des ecritures a des points precis
    /// de `read_latest` (entrelacements deterministes, sans ordonnanceur).
    #[cfg(test)]
    hook: Option<Box<dyn FnMut(Phase) + 'a>>,
}

#[cfg(test)]
const PROBE_AFTER_COUNTER: Phase = Phase::Counter;
#[cfg(test)]
const PROBE_AFTER_HEADER: Phase = Phase::Header;
#[cfg(test)]
const PROBE_AFTER_COPY: Phase = Phase::Copy;
#[cfg(not(test))]
const PROBE_AFTER_COUNTER: () = ();
#[cfg(not(test))]
const PROBE_AFTER_HEADER: () = ();
#[cfg(not(test))]
const PROBE_AFTER_COPY: () = ();

/// Points de `read_latest` ou le crochet de test peut s'intercaler.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Premier chargement (compteur) fait, second (index) pas encore fait.
    Counter,
    /// En-tete de l'emplacement lu et verifie, donnees pas encore copiees.
    Header,
    /// Donnees copiees, `seq` pas encore reverifie.
    Copy,
}

impl FrameReader<'_> {
    #[cfg(test)]
    fn probe(&mut self, phase: Phase) {
        if let Some(hook) = self.hook.as_mut() {
            hook(phase);
        }
    }

    #[cfg(not(test))]
    #[inline(always)]
    fn probe(&mut self, _phase: ()) {}

    /// Copie la derniere image stable dans `dst` (au moins `nv12_len`
    /// octets). Reessaie au plus `READ_ATTEMPTS` fois ; `Err(Torn)` ensuite.
    /// En cas d'erreur, le contenu de `dst` est indefini.
    pub fn read_latest(&mut self, dst: &mut [u8]) -> Result<FrameMeta, IpcError> {
        let r = self.region;
        r.validate_header()?;
        for _ in 0..READ_ATTEMPTS {
            // ORDRE IMPORTANT : le compteur d'abord, l'index ensuite. L'ecrivain
            // publie l'index puis le compteur (Release) : voir un compteur non
            // nul garantit de voir un index au moins aussi recent, donc un
            // emplacement deja ecrit. Dans l'ordre inverse, un index perime
            // (0, jamais ecrit) pouvait etre apparie a un compteur frais et
            // donner une fausse erreur `BadDims`.
            let counter = r.load(H_FRAME_COUNTER, Ordering::Acquire)?;
            self.probe(PROBE_AFTER_COUNTER);
            if counter == 0 {
                return Err(IpcError::NoFrame);
            }
            let slot = r.latest_slot()?;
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
            self.probe(PROBE_AFTER_HEADER);
            // Dimensions stables : une valeur invalide est hostile, pas torn.
            let dims = dims_from_words(w, h).ok_or(IpcError::BadDims)?;
            let len = dims.nv12_len();
            let out = dst.get_mut(..len).ok_or(IpcError::BufferTooSmall)?;
            let data = r.slot_data(slot, len.div_ceil(8))?;
            for (cell, chunk) in data.iter().zip(out.chunks_mut(8)) {
                let bytes = cell.load(Ordering::Relaxed).to_le_bytes();
                let n = chunk.len();
                if let Some(src) = bytes.get(..n) {
                    chunk.copy_from_slice(src);
                }
            }
            self.probe(PROBE_AFTER_COPY);
            fence(Ordering::Acquire);
            if seq.load(Ordering::Relaxed) != s1 {
                continue;
            }
            return Ok(FrameMeta { dims, frame_id });
        }
        Err(IpcError::Torn)
    }

    /// Vrai si le battement OU le `frame_id` n'a pas change depuis
    /// `HEARTBEAT_TIMEOUT_MS` (horloge locale, jamais une heure ecrite par
    /// l'app) ou si `paused`. Au premier appel, les valeurs courantes servent
    /// de reference.
    pub fn is_stale(&mut self, now: Instant) -> bool {
        let r = self.region;
        let paused = r
            .load(H_PAUSED, Ordering::Acquire)
            .map(|v| v != 0)
            .unwrap_or(true);
        let (Ok(beat), Ok(frame)) = (
            r.load(H_HEARTBEAT, Ordering::Acquire),
            r.load(H_FRAME_COUNTER, Ordering::Acquire),
        ) else {
            return true;
        };
        let mut w = match self.watch {
            Some(w) => w,
            None => Watch {
                beat,
                beat_at: now,
                frame,
                frame_at: now,
            },
        };
        if w.beat != beat {
            w.beat = beat;
            w.beat_at = now;
        }
        if w.frame != frame {
            w.frame = frame;
            w.frame_at = now;
        }
        self.watch = Some(w);
        if paused {
            return true;
        }
        let limit = Duration::from_millis(HEARTBEAT_TIMEOUT_MS);
        now.saturating_duration_since(w.beat_at) >= limit
            || now.saturating_duration_since(w.frame_at) >= limit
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

    /// Declare un lecteur actif. `false` si la mise a jour a echoue (section
    /// trop petite, ou contention persistante apres `CAS_ATTEMPTS` essais).
    pub fn reader_started(&self) -> bool {
        self.adjust_readers(|v| v.saturating_add(1).min(MAX_READER_COUNT))
    }

    /// Declare la fin d'un lecteur. Meme contrat que `reader_started`.
    pub fn reader_stopped(&self) -> bool {
        self.adjust_readers(|v| v.saturating_sub(1))
    }

    /// Compare-echange borne ; renvoie `false` en cas d'abandon.
    fn adjust_readers(&self, f: impl Fn(u64) -> u64) -> bool {
        let Ok(cell) = self.region.cell(H_READER_COUNT) else {
            return false;
        };
        let mut cur = cell.load(Ordering::Relaxed);
        for _ in 0..CAS_ATTEMPTS {
            match cell.compare_exchange(cur, f(cur), Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return true,
                Err(actual) => cur = actual,
            }
        }
        false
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
        s.initialize().expect("section neuve");
        s
    }

    #[test]
    fn second_initialize_fails_and_leaves_a_live_section_untouched() {
        let words = section();
        let s = ready(&words);
        let mut w = s.writer().unwrap();
        let d = dims(64, 48);
        let src = frame(d, |i| (i % 200) as u8 + 1);
        let id = w.publish(d, &src).unwrap();
        w.heartbeat();
        s.reader().unwrap().publish_requested(dims(1280, 720));
        let snapshot: Vec<u64> = words[..HEADER_LEN / 8 + 4096]
            .iter()
            .map(|c| c.load(Ordering::Relaxed))
            .collect();
        // Un second ouvreur (autre vue sur la meme region) ne peut pas la remettre a zero.
        let other = SharedFrames::new(&words).unwrap();
        assert_eq!(other.initialize(), Err(IpcError::AlreadyInitialized));
        assert_eq!(s.initialize(), Err(IpcError::AlreadyInitialized));
        let after: Vec<u64> = words[..HEADER_LEN / 8 + 4096]
            .iter()
            .map(|c| c.load(Ordering::Relaxed))
            .collect();
        assert_eq!(snapshot, after);
        let mut dst = vec![0u8; d.nv12_len()];
        let meta = other.reader().unwrap().read_latest(&mut dst).unwrap();
        assert_eq!(meta.frame_id, id);
        assert_eq!(dst, src);
        // Magic transitoire (createur plante a mi-initialisation) : refuse aussi.
        let half = section();
        half[H_MAGIC].store(1, Ordering::Relaxed);
        let h = SharedFrames::new(&half).unwrap();
        assert_eq!(h.initialize(), Err(IpcError::AlreadyInitialized));
        assert_eq!(h.validate_header(), Err(IpcError::BadMagic));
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
            IpcError::BufferTooSmall
        );
        assert_eq!(
            r.read_latest(&mut []).unwrap_err(),
            IpcError::BufferTooSmall
        );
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
        let mut w = s.writer().unwrap();
        let mut r = s.reader().unwrap();
        let d = dims(32, 32);
        let img = frame(d, |_| 1);
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        assert!(!r.is_stale(t0));
        assert!(!r.is_stale(t0 + ms(499)));
        assert!(r.is_stale(t0 + ms(500)));
        assert!(r.is_stale(t0 + ms(5000)));
        // Battement ET image : remet a frais.
        w.heartbeat();
        w.publish(d, &img).unwrap();
        assert!(!r.is_stale(t0 + ms(5001)));
        assert!(!r.is_stale(t0 + ms(5400)));
        assert!(r.is_stale(t0 + ms(5501)));
        // Pause : perime tout de suite, meme avec battement et image frais.
        w.heartbeat();
        w.publish(d, &img).unwrap();
        w.set_paused(true);
        assert!(r.is_stale(t0 + ms(5502)));
        w.set_paused(false);
        w.heartbeat();
        w.publish(d, &img).unwrap();
        assert!(!r.is_stale(t0 + ms(5503)));
        // Horloge qui recule : pas de panique, pas perime.
        assert!(!r.is_stale(t0));
        // Valeur hostile non nulle : traitee comme pause.
        set(&words, H_PAUSED, 0xDEAD);
        assert!(r.is_stale(t0 + ms(5504)));
    }

    #[test]
    fn live_heartbeat_with_stuck_renderer_is_stale() {
        let words = section();
        let s = ready(&words);
        let mut w = s.writer().unwrap();
        let mut r = s.reader().unwrap();
        let d = dims(32, 32);
        let img = frame(d, |_| 1);
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        w.publish(d, &img).unwrap();
        assert!(!r.is_stale(t0));
        // Le battement continue, aucune nouvelle image : perime des 500 ms.
        for step in 1..=4u64 {
            w.heartbeat();
            assert!(!r.is_stale(t0 + ms(step * 100)), "step {step}");
        }
        w.heartbeat();
        assert!(r.is_stale(t0 + ms(500)));
        // Une image remet a frais.
        w.heartbeat();
        w.publish(d, &img).unwrap();
        assert!(!r.is_stale(t0 + ms(501)));
        // Inversement, des images sans battement sont perimees aussi.
        w.publish(d, &img).unwrap();
        assert!(!r.is_stale(t0 + ms(900)));
        w.publish(d, &img).unwrap();
        assert!(r.is_stale(t0 + ms(1001)));
    }

    #[test]
    fn heartbeat_wraparound() {
        let words = section();
        let s = ready(&words);
        set(&words, H_HEARTBEAT, u64::MAX);
        let mut w = s.writer().unwrap();
        let mut r = s.reader().unwrap();
        let d = dims(32, 32);
        let img = frame(d, |_| 1);
        w.publish(d, &img).unwrap();
        let t0 = Instant::now();
        assert!(!r.is_stale(t0));
        w.heartbeat();
        assert_eq!(words[H_HEARTBEAT].load(Ordering::Relaxed), 0);
        w.publish(d, &img).unwrap();
        assert!(!r.is_stale(t0 + Duration::from_millis(499)));
        w.heartbeat();
        w.publish(d, &img).unwrap();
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
        assert!(r.reader_started());
        assert!(r.reader_started());
        assert_eq!(w.reader_count(), 2);
        assert!(r.reader_stopped());
        assert_eq!(w.reader_count(), 1);
        assert!(r.reader_stopped());
        assert!(r.reader_stopped());
        assert_eq!(w.reader_count(), 0, "pas de sous-debordement");
        set(&words, H_READER_COUNT, u64::MAX);
        assert_eq!(w.reader_count(), MAX_READER_COUNT as u32);
        assert!(r.reader_started());
        assert!(w.reader_count() as u64 <= MAX_READER_COUNT);
        set(&words, H_READER_COUNT, 1 << 40);
        assert_eq!(w.reader_count(), MAX_READER_COUNT as u32);
    }

    /// Arrete l'autre thread quoi qu'il arrive (retour, erreur ou panique).
    struct StopOnDrop<'a>(&'a std::sync::atomic::AtomicBool);
    impl Drop for StopOnDrop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    #[derive(Debug, Default)]
    struct TornStats {
        ok: u64,
        torn: u64,
        distinct: u64,
        backwards: u64,
    }

    /// Un ecrivain et un lecteur concurrents pendant `run_for`. Ne boucle jamais
    /// sans fin : chaque thread a une echeance propre et un garde qui arrete
    /// l'autre. Toute violation est RENVOYEE (jamais d'assertion dans un
    /// thread) avec les valeurs observees.
    fn torn_stress(run_for: Duration) -> Result<TornStats, String> {
        let words = section();
        let s = ready(&words);
        let d = dims(128, 72);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let deadline = Instant::now() + run_for + Duration::from_secs(8);
        std::thread::scope(|scope| {
            let _guard = StopOnDrop(&stop);
            let writer = s.writer().map_err(|e| format!("writer : {e}"))?;
            let mut reader = s.reader().map_err(|e| format!("reader : {e}"))?;
            let stop_ref = &stop;
            let handle = scope.spawn(move || -> Result<u64, String> {
                let _guard = StopOnDrop(stop_ref);
                let mut w = writer;
                let mut buf = vec![0u8; d.nv12_len()];
                let mut v = 1u8;
                let mut n = 0u64;
                while !stop_ref.load(Ordering::Relaxed) && Instant::now() < deadline {
                    buf.fill(v);
                    w.publish(d, &buf).map_err(|e| format!("publish : {e}"))?;
                    n += 1;
                    v = if v == 255 { 1 } else { v + 1 };
                }
                Ok(n)
            });
            let mut stats = TornStats::default();
            let verdict = (|| -> Result<(), String> {
                let mut dst = vec![0u8; d.nv12_len()];
                let mut last_id = 0u64;
                let start = Instant::now();
                while start.elapsed() < run_for && Instant::now() < deadline {
                    match reader.read_latest(&mut dst) {
                        Ok(meta) => {
                            stats.ok += 1;
                            let first = dst[0];
                            if let Some(i) = dst.iter().position(|b| *b != first) {
                                let seqs: Vec<u64> = (0..SLOT_COUNT)
                                    .map(|sl| {
                                        words[slot_base_word(sl).unwrap() + S_SEQ]
                                            .load(Ordering::Relaxed)
                                    })
                                    .collect();
                                return Err(format!(
                                    "image dechiree acceptee : frame_id {}, octet 0 = {first}, \
                                     octet {i} = {}, seq courants {seqs:?}",
                                    meta.frame_id, dst[i]
                                ));
                            }
                            if first == 0 {
                                return Err(format!("image nulle, frame_id {}", meta.frame_id));
                            }
                            if meta.dims != d {
                                return Err(format!("dimensions {:?}", meta.dims));
                            }
                            // L'ecrivain ferme `seq` AVANT de publier l'index : un
                            // lecteur peut donc voir l'image N puis, juste apres,
                            // l'image N-1 (index pas encore avance). Jamais plus d'un
                            // cran, et jamais d'image dechiree.
                            if meta.frame_id < last_id {
                                stats.backwards += 1;
                                if last_id - meta.frame_id > 1 {
                                    return Err(format!(
                                        "frame_id recule de plus d'un cran : {} apres {last_id}",
                                        meta.frame_id
                                    ));
                                }
                                continue;
                            }
                            if meta.frame_id != last_id {
                                stats.distinct += 1;
                            }
                            last_id = meta.frame_id;
                        }
                        Err(IpcError::Torn) | Err(IpcError::NoFrame) => stats.torn += 1,
                        Err(e) => return Err(format!("erreur inattendue : {e}")),
                    }
                }
                Ok(())
            })();
            stop.store(true, Ordering::Relaxed);
            let written = handle
                .join()
                .map_err(|_| "le thread ecrivain a panique".to_string())??;
            verdict.map_err(|e| format!("{e} ({stats:?}, images ecrites : {written})"))?;
            if Instant::now() >= deadline {
                return Err(format!("echeance depassee ({stats:?})"));
            }
            Ok(stats)
        })
    }

    /// Lecteur dont le crochet execute `f(phase, ecrivain)` a chaque point.
    fn reader_with_writer<'a>(
        s: &SharedFrames<'a>,
        mut f: impl FnMut(Phase, &mut FrameWriter<'a>) + 'a,
    ) -> FrameReader<'a> {
        let mut w = s.writer().unwrap();
        let mut r = s.reader().unwrap();
        r.hook = Some(Box::new(move |p| f(p, &mut w)));
        r
    }

    #[test]
    fn first_publish_between_the_two_loads_never_gives_baddims() {
        // Regression : l'index etait lu AVANT le compteur ; une premiere
        // publication entre les deux donnait (index 0 perime, compteur 1) donc
        // l'emplacement 0, jamais ecrit : fausse erreur BadDims.
        let words = section();
        let s = ready(&words);
        let d = dims(32, 32);
        let img = frame(d, |_| 7);
        let mut fired = false;
        let mut r = reader_with_writer(&s, {
            let img = img.clone();
            move |p, w| {
                if p == Phase::Counter && !fired {
                    fired = true;
                    w.publish(d, &img).unwrap();
                }
            }
        });
        let mut dst = vec![0u8; d.nv12_len()];
        let first = r.read_latest(&mut dst);
        assert!(
            matches!(first, Ok(_) | Err(IpcError::NoFrame)),
            "obtenu {first:?}"
        );
        let meta = r.read_latest(&mut dst).unwrap();
        assert_eq!((meta.dims, meta.frame_id), (d, 1));
        assert_eq!(dst, img);
    }

    #[test]
    fn writer_lapping_the_reader_between_phases_never_tears() {
        // A chaque point de lecture, l'ecrivain publie 1 a 7 images (il
        // reecrit donc l'emplacement en cours de lecture). Resultat admis :
        // une image uniforme complete (ancienne ou nouvelle) ou `Torn`.
        for phase in [Phase::Counter, Phase::Header, Phase::Copy] {
            for burst in [1u8, 2, 3, 4, 7] {
                let words = section();
                let s = ready(&words);
                let d = dims(32, 32);
                let mut fill = 1u8;
                let mut w0 = s.writer().unwrap();
                w0.publish(d, &frame(d, |_| fill)).unwrap();
                let mut r = reader_with_writer(&s, move |p, w| {
                    if p == phase {
                        for _ in 0..burst {
                            fill = fill.wrapping_add(1);
                            w.publish(d, &frame(d, |_| fill)).unwrap();
                        }
                    }
                });
                let mut dst = vec![0u8; d.nv12_len()];
                for _ in 0..6 {
                    match r.read_latest(&mut dst) {
                        Ok(meta) => {
                            let first = dst[0];
                            assert!(
                                dst.iter().all(|b| *b == first),
                                "{phase:?} x{burst} : image dechiree (id {})",
                                meta.frame_id
                            );
                            assert_eq!(meta.dims, d);
                        }
                        Err(IpcError::Torn) => {}
                        Err(e) => panic!("{phase:?} x{burst} : {e}"),
                    }
                }
            }
        }
    }

    #[test]
    fn lap_of_exactly_three_publishes_changes_seq_and_forces_a_retry() {
        // 3 publications ramenent l'ecrivain sur le meme emplacement : `seq`
        // a avance de 2 (jamais revenu a la meme valeur), la lecture est donc
        // refusee puis refaite sur le nouveau dernier emplacement.
        let words = section();
        let s = ready(&words);
        let d = dims(32, 32);
        let mut w0 = s.writer().unwrap();
        w0.publish(d, &frame(d, |_| 1)).unwrap();
        let mut done = false;
        let mut r = reader_with_writer(&s, move |p, w| {
            if p == Phase::Header && !done {
                done = true;
                for v in 2..=4u8 {
                    w.publish(d, &frame(d, |_| v)).unwrap();
                }
            }
        });
        let mut dst = vec![0u8; d.nv12_len()];
        let meta = r.read_latest(&mut dst).unwrap();
        assert_eq!(meta.frame_id, 4, "relecture sur la derniere image");
        assert!(dst.iter().all(|b| *b == 4));
    }

    #[test]
    fn reader_never_sees_torn_frames() {
        let ms = std::env::var("MCV_IPC_TORN_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(2000);
        let stats = torn_stress(Duration::from_millis(ms)).unwrap_or_else(|e| panic!("{e}"));
        assert!(stats.ok + stats.torn > 0, "aucune lecture : {stats:?}");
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

    /// Oracle independant : ne passe PAR AUCUNE fonction du crate, seulement des
    /// litteraux du protocole (en-tete 256 o, 3 emplacements de 3 112 960 o,
    /// magic "MCVVCAM1", version 1, mots magic/version/header_len/slot_count/
    /// slot_stride aux indices 0..=4, latest_slot 5, frame_counter 6).
    fn oracle_header_ok(words: &[AtomicU64]) -> bool {
        let g = |i: usize| words[i].load(Ordering::Relaxed);
        g(0) == u64::from_le_bytes(*b"MCVVCAM1")
            && g(1) == 1
            && g(2) == 256
            && g(3) == 3
            && g(4) == 3_112_960
    }

    type Expected = (u64, (u32, u32), Vec<u8>);

    /// Resultat attendu de `read_latest` (frame_id, dims, octets) ou l'erreur.
    fn oracle_read(words: &[AtomicU64], dst_len: usize) -> Result<Expected, IpcError> {
        let g = |i: usize| words[i].load(Ordering::Relaxed);
        if !oracle_header_ok(words) {
            return Err(IpcError::BadMagic); // le genre exact n'est pas compare
        }
        if g(6) == 0 {
            return Err(IpcError::NoFrame);
        }
        let latest = g(5);
        if latest >= 3 {
            return Err(IpcError::BadSlot);
        }
        let base = (256 + latest as usize * 3_112_960) / 8;
        if g(base) % 2 == 1 {
            return Err(IpcError::Torn);
        }
        let (w, h) = (g(base + 1), g(base + 2));
        let ok = (16..=1920).contains(&w) && (16..=1080).contains(&h) && w % 2 == 0 && h % 2 == 0;
        if !ok {
            return Err(IpcError::BadDims);
        }
        let len = (w * h * 3 / 2) as usize;
        if dst_len < len {
            return Err(IpcError::BufferTooSmall);
        }
        let mut bytes = Vec::with_capacity(len + 8);
        let mut i = base + 8;
        while bytes.len() < len {
            bytes.extend_from_slice(&g(i).to_le_bytes());
            i += 1;
        }
        bytes.truncate(len);
        Ok((g(base + 3), (w as u32, h as u32), bytes))
    }

    #[test]
    fn fuzz_header_never_panics_or_overreads() {
        let words = section();
        let s = SharedFrames::new(&words).unwrap();
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut dst_big = vec![0u8; 1920 * 1080 * 3 / 2];
        let mut dst_small = vec![0u8; 100];
        let mut oks = 0u32;
        let mut by_err = std::collections::HashMap::new();
        for round in 0..200_000u32 {
            // En-tete : valide dans 2 cas sur 3, sinon champs aleatoires ; dans
            // le cas "valide", on corrompt parfois UN champ pour tester chaque controle.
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
                if round % 7 == 0 {
                    let field = [
                        H_MAGIC,
                        H_VERSION,
                        H_HEADER_LEN,
                        H_SLOT_COUNT,
                        H_SLOT_STRIDE,
                    ][(rng.next() % 5) as usize];
                    let cur = words[field].load(Ordering::Relaxed);
                    set(&words, field, cur ^ (1u64 << (rng.next() % 64)));
                }
            }
            for slot in 0..SLOT_COUNT {
                let seq = rng.nasty();
                let seq = if rng.next().is_multiple_of(6) {
                    seq | 1
                } else {
                    seq & !1
                };
                slot_set(&words, slot, S_SEQ, seq);
                if rng.next().is_multiple_of(4) {
                    // Dimensions plausibles et petites : declenche une vraie copie.
                    slot_set(&words, slot, S_WIDTH, 16 + 2 * (rng.next() % 20));
                    slot_set(&words, slot, S_HEIGHT, 16 + 2 * (rng.next() % 20));
                } else {
                    slot_set(&words, slot, S_WIDTH, rng.nasty());
                    slot_set(&words, slot, S_HEIGHT, rng.nasty());
                }
                slot_set(&words, slot, S_FRAME_ID, rng.nasty());
                let base = slot_base_word(slot).unwrap() + S_DATA;
                for k in 0..40 {
                    words[base + k].store(rng.next(), Ordering::Relaxed);
                }
            }
            // Oracle de l'en-tete.
            assert_eq!(
                s.validate_header().is_ok(),
                oracle_header_ok(&words),
                "round {round}"
            );
            if let Ok(mut r) = s.reader() {
                let dst = if round % 5 == 0 {
                    &mut dst_small
                } else {
                    &mut dst_big
                };
                let guard = dst.len().min(8192);
                dst[..guard].fill(0xA5);
                let expected = oracle_read(&words, dst.len());
                let got = r.read_latest(dst);
                match (&got, &expected) {
                    (Ok(meta), Ok((id, (w, h), bytes))) => {
                        oks += 1;
                        assert_eq!(meta.frame_id, *id, "round {round}");
                        assert_eq!((meta.dims.width, meta.dims.height), (*w, *h));
                        assert_eq!(&dst[..bytes.len()], &bytes[..], "contenu, round {round}");
                        assert!(
                            dst[bytes.len().min(guard)..guard]
                                .iter()
                                .all(|b| *b == 0xA5),
                            "ecriture au-dela de l'image"
                        );
                    }
                    (Err(a), Err(b)) => {
                        *by_err.entry(format!("{a:?}")).or_insert(0u32) += 1;
                        // Le genre exact compte, sauf pour l'en-tete (deja verifie plus haut).
                        if oracle_header_ok(&words) {
                            assert_eq!(a, b, "round {round}");
                        }
                    }
                    _ => panic!("round {round}: obtenu {got:?}, attendu {expected:?}"),
                }
                let t = Instant::now();
                let _ = r.is_stale(t);
                let _ = r.is_stale(t + Duration::from_secs(1));
                let _ = r.reader_started();
                let _ = r.reader_stopped();
            } else {
                assert!(!oracle_header_ok(&words));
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
        for kind in ["BadSlot", "NoFrame", "Torn", "BadDims", "BufferTooSmall"] {
            assert!(
                by_err.get(kind).copied().unwrap_or(0) > 100,
                "chemin {kind} peu couvert : {by_err:?}"
            );
        }
    }
}

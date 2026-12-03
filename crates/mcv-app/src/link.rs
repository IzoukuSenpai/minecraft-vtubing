//! Lien entre le thread de rendu et la camera virtuelle : ouvre la section
//! partagee creee par la DLL (verifiee par `mcv-ipc` avant tout acces), y
//! publie le rendu converti en NV12 a la taille demandee, et tient le
//! battement de coeur.
//!
//! Seul le rendu synthetique (decor + skin) passe ici : ce module ne voit
//! jamais une image de webcam. La sortie n'est jamais inversee (le miroir est
//! un reglage d'apercu, applique ailleurs).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mcv_ipc::layout::Dims;
use mcv_ipc::ring::SharedFrames;
use mcv_ipc::win::SectionError;

use crate::render_worker::FrameSink;

/// Premier delai avant une nouvelle tentative d'ouverture, double a chaque
/// echec jusqu'a `BACKOFF_MAX`.
const BACKOFF_MIN: Duration = Duration::from_millis(250);
const BACKOFF_MAX: Duration = Duration::from_secs(2);
/// Taille publiee tant que la DLL n'en a pas demande une valide.
const FALLBACK_DIMS: Dims = Dims {
    width: 1280,
    height: 720,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LinkStatus {
    /// Camera arretee : aucune section ouverte.
    Idle,
    /// Camera demarree, aucune application ne la lit encore.
    WaitingForReader,
    Streaming {
        fps: f32,
    },
    Paused,
    /// La section existe mais n'est pas celle attendue (proprietaire ou
    /// droits) : rien n'y est ecrit.
    SectionRejected,
    /// Section inaccessible ou devenue invalide : reouverture en cours.
    Lost,
}

/// Section partagee ouverte en ecriture (abstraite pour les tests).
pub trait SharedSection: Send {
    fn words(&self) -> &[AtomicU64];
}

pub trait SectionOpener: Send + 'static {
    fn open(&mut self) -> Result<Box<dyn SharedSection>, SectionError>;
}

#[cfg(windows)]
impl SharedSection for mcv_ipc::win::WriterSection {
    fn words(&self) -> &[AtomicU64] {
        mcv_ipc::win::WriterSection::words(self)
    }
}

/// Ouverture reelle : nom derive du SID du processus, proprietaire
/// (LocalService) et DACL exacte verifies avant tout acces, ecrivain unique.
#[cfg(windows)]
pub struct VerifiedOpener;

#[cfg(windows)]
impl SectionOpener for VerifiedOpener {
    fn open(&mut self) -> Result<Box<dyn SharedSection>, SectionError> {
        let sid = mcv_ipc::win::current_user_sid()?;
        let name = mcv_ipc::ids::section_name(&sid, None).map_err(|_| SectionError::InvalidSid)?;
        let section = mcv_ipc::win::open_section_for_writing(&name, &sid)?;
        Ok(Box::new(section))
    }
}

/// Aucune section : test de fumee et systemes autres que Windows.
pub struct NoSection;

impl SectionOpener for NoSection {
    fn open(&mut self) -> Result<Box<dyn SharedSection>, SectionError> {
        Err(SectionError::NotFound)
    }
}

struct Shared {
    enabled: AtomicBool,
    paused: AtomicBool,
    status: Mutex<LinkStatus>,
}

impl Shared {
    fn set_status(&self, status: LinkStatus) {
        if let Ok(mut guard) = self.status.lock() {
            *guard = status;
        }
    }
}

/// Poignee cote interface : marche/arret, pause, etat.
#[derive(Clone)]
pub struct FrameLink {
    shared: Arc<Shared>,
}

impl FrameLink {
    /// Rend la poignee et le puits a donner au thread de rendu. Le lien est
    /// inactif (`Idle`) tant que `set_enabled(true)` n'a pas ete appele.
    pub fn new(opener: impl SectionOpener) -> (Self, Box<dyn FrameSink>) {
        let shared = Arc::new(Shared {
            enabled: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            status: Mutex::new(LinkStatus::Idle),
        });
        let sink = LinkSink {
            shared: shared.clone(),
            opener: Box::new(opener),
            section: None,
            readers: 0,
            nv12: Vec::new(),
            next_open: None,
            backoff: BACKOFF_MIN,
            fps: FpsWindow::default(),
        };
        (Self { shared }, Box::new(sink))
    }

    /// Vrai quand la camera virtuelle est demarree cote Windows.
    pub fn set_enabled(&self, enabled: bool) {
        self.shared.enabled.store(enabled, Ordering::SeqCst);
        if !enabled {
            self.shared.set_status(LinkStatus::Idle);
        }
    }

    /// En pause, la DLL sert tout de suite l'image de remplacement.
    pub fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::SeqCst);
    }

    pub fn status(&self) -> LinkStatus {
        self.shared
            .status
            .lock()
            .map(|s| *s)
            .unwrap_or(LinkStatus::Lost)
    }
}

/// Images publiees par seconde, sur une fenetre d'une seconde.
#[derive(Default)]
struct FpsWindow {
    since: Option<Instant>,
    frames: u32,
    value: f32,
}

impl FpsWindow {
    fn frame(&mut self, now: Instant) {
        let since = *self.since.get_or_insert(now);
        self.frames = self.frames.saturating_add(1);
        let elapsed = now.saturating_duration_since(since);
        if elapsed >= Duration::from_secs(1) {
            self.value = self.frames as f32 / elapsed.as_secs_f32();
            self.frames = 0;
            self.since = Some(now);
        }
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Cote thread de rendu. `wants_frame` est appele a chaque tour de boucle (au
/// moins toutes les 100 ms) : c'est lui qui tient le battement et rouvre la
/// section.
struct LinkSink {
    shared: Arc<Shared>,
    opener: Box<dyn SectionOpener>,
    section: Option<Box<dyn SharedSection>>,
    readers: u32,
    /// Tampon NV12 reutilise (realloue seulement si la taille demandee change).
    nv12: Vec<u8>,
    next_open: Option<Instant>,
    backoff: Duration,
    fps: FpsWindow,
}

impl LinkSink {
    fn close(&mut self) {
        self.section = None;
        self.readers = 0;
        self.fps.reset();
    }

    fn schedule_retry(&mut self, now: Instant) {
        self.next_open = Some(now + self.backoff);
        self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
    }

    fn try_open(&mut self, now: Instant) {
        if self.next_open.is_some_and(|at| now < at) {
            return;
        }
        match self.opener.open() {
            Ok(section) => {
                self.section = Some(section);
                self.backoff = BACKOFF_MIN;
                self.next_open = None;
            }
            Err(error) => {
                self.shared.set_status(match error {
                    // La DLL ne cree la section qu'a l'ouverture de la camera
                    // par une application : absence normale.
                    SectionError::NotFound | SectionError::WriterBusy => {
                        LinkStatus::WaitingForReader
                    }
                    SectionError::WrongOwner
                    | SectionError::UnexpectedAcl
                    | SectionError::TooSmall
                    | SectionError::InvalidName
                    | SectionError::InvalidSid => LinkStatus::SectionRejected,
                    SectionError::Denied | SectionError::Os(_) | SectionError::BadData => {
                        LinkStatus::Lost
                    }
                });
                self.schedule_retry(now);
            }
        }
    }

    /// Battement, pause, nombre de lecteurs, etat. Rend vrai si une image est
    /// attendue maintenant.
    fn tick(&mut self, now: Instant) -> bool {
        if !self.shared.enabled.load(Ordering::SeqCst) {
            if self.section.is_some() {
                // Arret : la DLL voit la pause tout de suite, puis le
                // battement s'arrete avec la fermeture de la section.
                self.with_writer(|w| w.set_paused(true));
                self.close();
            }
            self.next_open = None;
            self.backoff = BACKOFF_MIN;
            return false;
        }
        if self.section.is_none() {
            self.try_open(now);
        }
        if self.section.is_none() {
            return false;
        }
        let paused = self.shared.paused.load(Ordering::SeqCst);
        let readers = self.with_writer(|w| {
            w.set_paused(paused);
            w.heartbeat();
            w.reader_count()
        });
        let Some(readers) = readers else {
            // En-tete devenu invalide : on lache la section sans rien ecrire.
            self.close();
            self.shared.set_status(LinkStatus::Lost);
            self.schedule_retry(now);
            return false;
        };
        self.readers = readers;
        self.shared.set_status(if paused {
            LinkStatus::Paused
        } else if readers == 0 {
            LinkStatus::WaitingForReader
        } else {
            LinkStatus::Streaming {
                fps: self.fps.value,
            }
        });
        readers > 0 && !paused
    }

    /// Execute `f` avec l'ecrivain de la section ; `None` si elle est absente
    /// ou si son en-tete n'est pas valide.
    fn with_writer<T>(
        &self,
        f: impl FnOnce(&mut mcv_ipc::ring::FrameWriter<'_>) -> T,
    ) -> Option<T> {
        let section = self.section.as_ref()?;
        let frames = SharedFrames::new(section.words()).ok()?;
        let mut writer = frames.writer().ok()?;
        Some(f(&mut writer))
    }

    fn publish(&mut self, rgba: &[u8], width: u32, height: u32, now: Instant) {
        let Some(section) = self.section.as_ref() else {
            return;
        };
        let Ok(frames) = SharedFrames::new(section.words()) else {
            return;
        };
        let Ok(mut writer) = frames.writer() else {
            return;
        };
        let dims = writer.requested_dims().unwrap_or(FALLBACK_DIMS);
        let len = dims.nv12_len();
        if self.nv12.len() != len {
            self.nv12.resize(len, 0);
        }
        let stride = (width as usize).saturating_mul(4);
        let converted = mcv_nv12::rgba_to_nv12_scaled(
            rgba,
            width,
            height,
            stride,
            &mut self.nv12,
            dims.width,
            dims.height,
        );
        if converted.is_ok() && writer.publish(dims, &self.nv12).is_ok() {
            self.fps.frame(now);
        }
    }
}

impl FrameSink for LinkSink {
    fn wants_frame(&mut self) -> bool {
        self.tick(Instant::now())
    }

    fn frame(&mut self, rgba: &[u8], width: u32, height: u32) {
        self.publish(rgba, width, height, Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcv_ipc::layout::section_len;
    use mcv_ipc::ring::FrameReader;
    use std::sync::atomic::AtomicUsize;

    const HD: Dims = Dims {
        width: 1280,
        height: 720,
    };
    const SMALL: Dims = Dims {
        width: 640,
        height: 360,
    };

    /// Region partagee de test, jouant aussi le role de la DLL.
    #[derive(Clone)]
    struct FakeRegion(Arc<Vec<AtomicU64>>);

    impl FakeRegion {
        fn new() -> Self {
            let words: Vec<AtomicU64> = (0..section_len() / 8).map(|_| AtomicU64::new(0)).collect();
            let region = Self(Arc::new(words));
            SharedFrames::new(&region.0).unwrap().initialize().unwrap();
            region
        }

        fn reader(&self) -> FrameReader<'_> {
            SharedFrames::new(&self.0).unwrap().reader().unwrap()
        }
    }

    impl SharedSection for FakeRegion {
        fn words(&self) -> &[AtomicU64] {
            &self.0
        }
    }

    /// Rend une suite de resultats programmes, puis repete le dernier.
    struct ScriptedOpener {
        region: FakeRegion,
        script: Vec<Option<SectionError>>,
        calls: Arc<AtomicUsize>,
    }

    impl SectionOpener for ScriptedOpener {
        fn open(&mut self) -> Result<Box<dyn SharedSection>, SectionError> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            let step = self
                .script
                .get(call)
                .or(self.script.last())
                .cloned()
                .flatten();
            match step {
                Some(error) => Err(error),
                None => Ok(Box::new(self.region.clone())),
            }
        }
    }

    struct Fixture {
        link: FrameLink,
        sink: LinkSink,
        region: FakeRegion,
        calls: Arc<AtomicUsize>,
    }

    fn fixture(script: Vec<Option<SectionError>>) -> Fixture {
        let region = FakeRegion::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let shared = Arc::new(Shared {
            enabled: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            status: Mutex::new(LinkStatus::Idle),
        });
        let sink = LinkSink {
            shared: shared.clone(),
            opener: Box::new(ScriptedOpener {
                region: region.clone(),
                script,
                calls: calls.clone(),
            }),
            section: None,
            readers: 0,
            nv12: Vec::new(),
            next_open: None,
            backoff: BACKOFF_MIN,
            fps: FpsWindow::default(),
        };
        Fixture {
            link: FrameLink { shared },
            sink,
            region,
            calls,
        }
    }

    fn rgba(width: u32, height: u32, value: u8) -> Vec<u8> {
        vec![value; (width * height * 4) as usize]
    }

    #[test]
    fn link_idle_until_camera_started() {
        let mut f = fixture(vec![None]);
        let t0 = Instant::now();
        assert!(!f.sink.tick(t0));
        assert_eq!(f.link.status(), LinkStatus::Idle);
        assert_eq!(f.calls.load(Ordering::SeqCst), 0);
        // Une image recue alors que le lien est inactif n'est pas publiee.
        f.sink.publish(&rgba(1280, 720, 200), 1280, 720, t0);
        let mut dst = vec![0u8; HD.nv12_len()];
        assert!(f.region.reader().read_latest(&mut dst).is_err());
    }

    #[test]
    fn link_waits_when_section_missing_with_backoff() {
        let mut f = fixture(vec![Some(SectionError::NotFound)]);
        f.link.set_enabled(true);
        let t0 = Instant::now();
        // Sonde toutes les 10 ms pendant 6 s : les tentatives suivent
        // 0, 250 ms, +500 ms, +1 s, +2 s, +2 s.
        let mut attempts = Vec::new();
        let mut last = 0;
        for ms in (0..6000u64).step_by(10) {
            assert!(!f.sink.tick(t0 + Duration::from_millis(ms)));
            let calls = f.calls.load(Ordering::SeqCst);
            if calls != last {
                attempts.push(ms);
                last = calls;
            }
        }
        assert_eq!(attempts, [0, 250, 750, 1750, 3750, 5750]);
        assert_eq!(f.link.status(), LinkStatus::WaitingForReader);
    }

    #[test]
    fn link_rejects_section_with_wrong_owner_and_never_writes() {
        for error in [
            SectionError::WrongOwner,
            SectionError::UnexpectedAcl,
            SectionError::TooSmall,
        ] {
            let mut f = fixture(vec![Some(error)]);
            f.link.set_enabled(true);
            let t0 = Instant::now();
            assert!(!f.sink.tick(t0));
            assert_eq!(f.link.status(), LinkStatus::SectionRejected);
            f.sink.publish(&rgba(1280, 720, 200), 1280, 720, t0);
            let mut dst = vec![0u8; HD.nv12_len()];
            let mut reader = f.region.reader();
            assert!(reader.read_latest(&mut dst).is_err());
            // Aucun battement ecrit non plus.
            assert!(!reader.is_stale(t0));
            assert!(reader.is_stale(t0 + Duration::from_millis(600)));
        }
    }

    #[test]
    fn link_sink_wants_frames_only_with_readers() {
        let mut f = fixture(vec![None]);
        f.link.set_enabled(true);
        let t0 = Instant::now();
        assert!(!f.sink.tick(t0));
        assert_eq!(f.link.status(), LinkStatus::WaitingForReader);
        let reader = f.region.reader();
        assert!(reader.reader_started());
        assert!(f.sink.tick(t0 + Duration::from_millis(10)));
        assert!(matches!(f.link.status(), LinkStatus::Streaming { .. }));
        assert!(reader.reader_stopped());
        assert!(!f.sink.tick(t0 + Duration::from_millis(20)));
        assert_eq!(f.link.status(), LinkStatus::WaitingForReader);
    }

    #[test]
    fn link_publishes_nv12_at_requested_size() {
        let mut f = fixture(vec![None]);
        f.link.set_enabled(true);
        let t0 = Instant::now();
        let mut reader = f.region.reader();
        reader.publish_requested(SMALL);
        assert!(reader.reader_started());
        assert!(f.sink.tick(t0));
        // Rendu 1280x720, la DLL demande 640x360.
        f.sink.publish(&rgba(1280, 720, 255), 1280, 720, t0);
        let mut dst = vec![0u8; HD.nv12_len()];
        let meta = reader.read_latest(&mut dst).unwrap();
        assert_eq!(meta.dims, SMALL);
        // Blanc en BT.601 plage limitee : luma 235, chroma 128.
        assert!(dst[..(640 * 360)].iter().all(|y| *y == 235));
        assert!(dst[(640 * 360)..SMALL.nv12_len()].iter().all(|c| *c == 128));
    }

    #[test]
    fn link_heartbeat_continues_while_idle() {
        // Camera demarree mais sans lecteur : pas d'image, mais le battement
        // continue (la DLL sait que l'app est vivante).
        let mut f = fixture(vec![None]);
        f.link.set_enabled(true);
        let t0 = Instant::now();
        let mut reader = f.region.reader();
        let _ = reader.is_stale(t0);
        for ms in (0..1000u64).step_by(50) {
            assert!(!f.sink.tick(t0 + Duration::from_millis(ms)));
        }
        let before = f.region.0[mcv_ipc::layout::H_HEARTBEAT].load(Ordering::SeqCst);
        assert!(!f.sink.tick(t0 + Duration::from_millis(1000)));
        let after = f.region.0[mcv_ipc::layout::H_HEARTBEAT].load(Ordering::SeqCst);
        assert_eq!(after, before + 1);
    }

    #[test]
    fn link_pause_sets_flag_and_stops_publishing() {
        let mut f = fixture(vec![None]);
        f.link.set_enabled(true);
        let t0 = Instant::now();
        let mut reader = f.region.reader();
        assert!(reader.reader_started());
        assert!(f.sink.tick(t0));
        f.link.set_paused(true);
        assert!(!f.sink.tick(t0 + Duration::from_millis(10)));
        assert_eq!(f.link.status(), LinkStatus::Paused);
        // La DLL voit la pause tout de suite.
        assert!(reader.is_stale(t0 + Duration::from_millis(10)));
        f.link.set_paused(false);
        assert!(f.sink.tick(t0 + Duration::from_millis(20)));
    }

    #[test]
    fn link_stop_closes_the_section_and_marks_pause() {
        let mut f = fixture(vec![None]);
        f.link.set_enabled(true);
        let t0 = Instant::now();
        let mut reader = f.region.reader();
        assert!(reader.reader_started());
        assert!(f.sink.tick(t0));
        f.link.set_enabled(false);
        assert!(!f.sink.tick(t0 + Duration::from_millis(10)));
        assert_eq!(f.link.status(), LinkStatus::Idle);
        assert!(f.sink.section.is_none());
        assert!(reader.is_stale(t0 + Duration::from_millis(10)));
    }

    #[test]
    fn link_survives_dll_restart() {
        let mut f = fixture(vec![None]);
        f.link.set_enabled(true);
        let t0 = Instant::now();
        assert!(f.region.reader().reader_started());
        assert!(f.sink.tick(t0));
        // En-tete ecrase (section recreee ou corrompue) : pas de panique, la
        // section est lachee puis rouverte apres le delai.
        f.region.0[mcv_ipc::layout::H_MAGIC].store(0xDEAD_BEEF, Ordering::SeqCst);
        assert!(!f.sink.tick(t0 + Duration::from_millis(10)));
        assert_eq!(f.link.status(), LinkStatus::Lost);
        f.sink.publish(&rgba(1280, 720, 9), 1280, 720, t0);
        f.region.0[mcv_ipc::layout::H_MAGIC].store(mcv_ipc::layout::MAGIC, Ordering::SeqCst);
        assert!(!f.sink.tick(t0 + Duration::from_millis(100)));
        assert!(f.sink.tick(t0 + Duration::from_millis(300)));
        assert_eq!(f.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn bad_frame_sizes_are_ignored_without_panic() {
        let mut f = fixture(vec![None]);
        f.link.set_enabled(true);
        let t0 = Instant::now();
        let mut reader = f.region.reader();
        assert!(reader.reader_started());
        assert!(f.sink.tick(t0));
        for (w, h, len) in [
            (0u32, 0u32, 0usize),
            (1280, 720, 10),
            (u32::MAX, u32::MAX, 16),
            (1281, 721, 8),
        ] {
            f.sink.publish(&vec![1u8; len], w, h, t0);
        }
        let mut dst = vec![0u8; HD.nv12_len()];
        assert!(reader.read_latest(&mut dst).is_err());
    }
}

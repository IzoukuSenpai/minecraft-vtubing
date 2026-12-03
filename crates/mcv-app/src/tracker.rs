//! Thread de suivi : webcam -> modele de pose -> solveur -> lissage -> avatar.
//!
//! Anti-objectif central : l'image de la webcam ne quitte jamais ce thread. Le
//! tampon d'image appartient a la boucle, il n'est jamais clone, ecrit sur
//! disque, journalise ni envoye ailleurs. Seuls sortent la `Pose`, les 17 points
//! (vue debug) et des compteurs.
//!
//! La boucle (`Core`) est ecrite contre trois traits internes (`FrameSource`,
//! `Estimator`, `Clock`) pour etre testee avec des faux, sans webcam, sans
//! modele et sans attendre.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use mcv_avatar::{ArmPose, Pose};
use mcv_capture::{Camera, CameraInfo, CaptureError};
use mcv_tracking::{
    Calibrator, Keypoints, PoseEstimator, PoseFilter, RgbFrame, Solver, TrackingError, LEFT_ELBOW,
    LEFT_HIP, LEFT_SHOULDER, LEFT_WRIST, MIN_SCORE, RIGHT_ELBOW, RIGHT_HIP, RIGHT_SHOULDER,
    RIGHT_WRIST,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Intervalle minimal entre deux images traitees (30 Hz au plus).
const FRAME_INTERVAL: Duration = Duration::from_micros(33_333);
/// Delai entre deux tentatives d'ouverture de la webcam.
pub const RETRY_INTERVAL: Duration = Duration::from_secs(2);
/// Attente du thread quand le moteur de suivi est indisponible (il ne fera rien d'autre).
const IDLE_WAIT: Duration = Duration::from_millis(100);
/// Attente maximale de l'arret du thread au `Drop`.
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
/// Une lecture plus courte que ceci n'a pas attendu la webcam : l'image etait deja en file.
const QUEUED_READ: Duration = Duration::from_millis(4);
/// Images en file jetees au plus par tour (on traite toujours la plus recente).
const MAX_DRAIN: u32 = 3;
/// Echecs d'inference consecutifs au-dela desquels une erreur est affichee.
const MAX_ESTIMATE_FAILURES: u32 = 30;
/// Fenetre de mesure des compteurs.
const STATS_WINDOW: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrackerStatus {
    Off,
    Starting,
    /// `fps` : images traitees par seconde (de bout en bout) ; `capture_fps` : images lues par
    /// seconde (y compris celles jetees) ; `inference_ms` : moyenne sur la derniere seconde.
    Running {
        fps: f32,
        capture_fps: f32,
        inference_ms: f32,
        confidence: f32,
    },
    NoCamera,
    CameraUnavailable,
    RuntimeUnavailable,
    /// La webcam memorisee (par son nom) n'est plus dans la liste : on attend un choix.
    CameraNotFound,
    /// L'inference echoue de facon persistante (modele ou session cassee).
    InferenceError,
    /// Le thread precedent n'a pas fini de s'arreter (lecture bloquee dans le pilote).
    Stopping,
}

impl TrackerStatus {
    /// Nom stable (rapport du test de fumee).
    #[cfg(any(test, feature = "smoke"))]
    pub fn name(&self) -> &'static str {
        match self {
            TrackerStatus::Off => "Off",
            TrackerStatus::Starting => "Starting",
            TrackerStatus::Running { .. } => "Running",
            TrackerStatus::NoCamera => "NoCamera",
            TrackerStatus::CameraUnavailable => "CameraUnavailable",
            TrackerStatus::RuntimeUnavailable => "RuntimeUnavailable",
            TrackerStatus::CameraNotFound => "CameraNotFound",
            TrackerStatus::InferenceError => "InferenceError",
            TrackerStatus::Stopping => "Stopping",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackerConfig {
    pub camera_index: u32,
    pub smoothing: f32,
    pub track_head: bool,
    pub track_arms: bool,
}

#[derive(Debug, Clone)]
pub struct TrackerSnapshot {
    pub pose: Pose,
    pub keypoints: Option<Keypoints>,
    pub status: TrackerStatus,
}

impl TrackerSnapshot {
    pub fn off() -> Self {
        TrackerSnapshot {
            pose: Pose::NEUTRAL,
            keypoints: None,
            status: TrackerStatus::Off,
        }
    }
}

// ---- Traits internes ---------------------------------------------------------

pub(crate) trait FrameSource {
    /// Remplit `buf` de pixels RGB8 serres et renvoie (largeur, hauteur). Peut bloquer.
    fn read(&mut self, buf: &mut Vec<u8>) -> Result<(u32, u32), CaptureError>;
}

pub(crate) trait Estimator {
    fn estimate(&mut self, frame: &RgbFrame<'_>) -> Result<Keypoints, TrackingError>;
}

pub(crate) trait Clock: Send {
    fn now(&self) -> Instant;
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

type OpenFn = Box<dyn FnMut(u32) -> Result<Box<dyn FrameSource>, CaptureError> + Send>;
type EstimatorFn = Box<dyn FnOnce() -> Result<Box<dyn Estimator>, TrackingError> + Send>;
type NotifyFn = Arc<dyn Fn() + Send + Sync>;

struct CameraSource(Camera);

impl FrameSource for CameraSource {
    fn read(&mut self, buf: &mut Vec<u8>) -> Result<(u32, u32), CaptureError> {
        self.0.read_rgb(buf)
    }
}

impl Estimator for PoseEstimator {
    fn estimate(&mut self, frame: &RgbFrame<'_>) -> Result<Keypoints, TrackingError> {
        PoseEstimator::estimate(self, frame)
    }
}

// ---- Etat partage ------------------------------------------------------------

struct Control {
    config: TrackerConfig,
    recenter: bool,
}

struct Shared {
    control: Mutex<Control>,
    snapshot: Mutex<TrackerSnapshot>,
    stop: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---- Compteurs ---------------------------------------------------------------

#[derive(Debug)]
struct Stats {
    window_start: Instant,
    reads: u32,
    frames: u32,
    infer_ms: f32,
    shown: Option<(f32, f32, f32)>, // (capture_fps, fps, inference_ms)
}

impl Stats {
    fn new(now: Instant) -> Self {
        Stats {
            window_start: now,
            reads: 0,
            frames: 0,
            infer_ms: 0.0,
            shown: None,
        }
    }

    fn values(&self, now: Instant) -> (f32, f32, f32) {
        let elapsed = now
            .saturating_duration_since(self.window_start)
            .as_secs_f32()
            .max(0.25);
        let ms = if self.frames > 0 {
            self.infer_ms / self.frames as f32
        } else {
            0.0
        };
        (
            self.reads as f32 / elapsed,
            self.frames as f32 / elapsed,
            ms,
        )
    }

    /// Valeurs de la derniere seconde complete (ou de la fenetre en cours au demarrage).
    fn current(&mut self, now: Instant) -> (f32, f32, f32) {
        if now.saturating_duration_since(self.window_start) >= STATS_WINDOW {
            self.shown = Some(self.values(now));
            self.window_start = now;
            self.reads = 0;
            self.frames = 0;
            self.infer_ms = 0.0;
        }
        self.shown.unwrap_or_else(|| self.values(now))
    }
}

// ---- Boucle ------------------------------------------------------------------

struct Core {
    clock: Box<dyn Clock>,
    shared: Arc<Shared>,
    notify: NotifyFn,
    open: OpenFn,
    estimator_factory: Option<EstimatorFn>,
    estimator: Option<Box<dyn Estimator>>,
    runtime_failed: bool,
    est_failures: u32,
    source: Option<Box<dyn FrameSource>>,
    config: TrackerConfig,
    next_open: Option<Instant>,
    next_tick: Option<Instant>,
    last_update: Option<Instant>,
    /// Appartient a ce thread, jamais clone ni expose.
    buf: Vec<u8>,
    calibrator: Calibrator,
    solver: Solver,
    filter: PoseFilter,
    pose: Pose,
    keypoints: Option<Keypoints>,
    status: TrackerStatus,
    stats: Stats,
    #[cfg(test)]
    dropped: u32,
}

impl Core {
    fn new(
        clock: Box<dyn Clock>,
        shared: Arc<Shared>,
        config: TrackerConfig,
        open: OpenFn,
        estimator_factory: EstimatorFn,
        notify: NotifyFn,
    ) -> Self {
        let now = clock.now();
        Core {
            clock,
            shared,
            notify,
            open,
            estimator_factory: Some(estimator_factory),
            estimator: None,
            runtime_failed: false,
            est_failures: 0,
            source: None,
            config,
            next_open: None,
            next_tick: None,
            last_update: None,
            buf: Vec::new(),
            calibrator: Calibrator::new(),
            solver: Solver::new(),
            filter: PoseFilter::new(config.smoothing),
            pose: Pose::NEUTRAL,
            keypoints: None,
            status: TrackerStatus::Starting,
            stats: Stats::new(now),
            #[cfg(test)]
            dropped: 0,
        }
    }

    /// Une iteration. Renvoie le delai a attendre avant la suivante.
    fn step(&mut self) -> Duration {
        let now = self.clock.now();
        self.apply_control();

        if self.runtime_failed || !self.ensure_estimator() {
            self.status = TrackerStatus::RuntimeUnavailable;
            self.publish();
            return IDLE_WAIT;
        }

        if self.shared.stop.load(Ordering::Relaxed) {
            return Duration::ZERO;
        }

        if self.source.is_none() {
            if let Some(due) = self.next_open.filter(|due| now < *due) {
                self.lose(now);
                self.publish();
                return self.backoff_wait(now, due);
            }
            let opened = (self.open)(self.config.camera_index);
            // Arret demande pendant l'ouverture : la webcam est liberee tout de suite.
            if self.shared.stop.load(Ordering::Relaxed) {
                drop(opened);
                return Duration::ZERO;
            }
            match opened {
                Ok(source) => {
                    self.source = Some(source);
                    self.next_open = None;
                    self.stats = Stats::new(now);
                    self.status = TrackerStatus::Starting;
                }
                Err(error) => {
                    self.status = match error {
                        CaptureError::NoCamera => TrackerStatus::NoCamera,
                        _ => TrackerStatus::CameraUnavailable,
                    };
                    let due = now + RETRY_INTERVAL;
                    self.next_open = Some(due);
                    self.lose(now);
                    self.publish();
                    return self.backoff_wait(now, due);
                }
            }
        }

        if let Some(tick) = self.next_tick.filter(|tick| now < *tick) {
            return tick.saturating_duration_since(now);
        }
        let tick_start = now;
        self.process_frame(tick_start)
    }

    /// Attente avant la prochaine tentative d'ouverture : tant que la pose revient au neutre,
    /// des tours a 30 Hz ; ensuite on dort jusqu'a l'echeance (pas de reveils a vie).
    fn backoff_wait(&self, now: Instant, due: Instant) -> Duration {
        let until_due = due.saturating_duration_since(now);
        let wait = if self.pose == Pose::NEUTRAL {
            until_due
        } else {
            until_due.min(FRAME_INTERVAL)
        };
        wait.max(Duration::from_millis(1))
    }

    fn apply_control(&mut self) {
        let (config, recenter) = {
            let mut control = lock(&self.shared.control);
            (control.config, std::mem::take(&mut control.recenter))
        };
        if recenter {
            self.calibrator.recenter();
        }
        if config.camera_index != self.config.camera_index {
            // Le changement de webcam rouvre une seule fois : la precedente est liberee.
            self.source = None;
            self.next_open = None;
            self.status = TrackerStatus::Starting;
        }
        if config.smoothing != self.config.smoothing {
            self.filter.set_smoothing(config.smoothing);
        }
        self.config = config;
    }

    /// Cree l'estimateur au premier appel. Faux si le moteur est indisponible.
    fn ensure_estimator(&mut self) -> bool {
        if self.estimator.is_some() {
            return true;
        }
        let Some(factory) = self.estimator_factory.take() else {
            return false;
        };
        match factory() {
            Ok(estimator) => {
                self.estimator = Some(estimator);
                true
            }
            Err(_) => {
                self.runtime_failed = true;
                false
            }
        }
    }

    fn camera_lost(&mut self, now: Instant) {
        self.source = None;
        self.status = TrackerStatus::CameraUnavailable;
        self.next_open = Some(now + RETRY_INTERVAL);
        self.lose(now);
        self.publish();
    }

    fn process_frame(&mut self, tick_start: Instant) -> Duration {
        let Some(source) = self.source.as_mut() else {
            return FRAME_INTERVAL;
        };
        // Toujours l'image la plus recente : si la lecture n'a pas attendu, l'image
        // etait en file (on est en retard), on la jette et on relit.
        let mut size = (0, 0);
        let mut reads = 0u32;
        let mut failed = false;
        for attempt in 0..=MAX_DRAIN {
            let before = self.clock.now();
            match source.read(&mut self.buf) {
                Ok(dims) => size = dims,
                Err(_) => {
                    failed = true;
                    break;
                }
            }
            reads += 1;
            let waited = self.clock.now().saturating_duration_since(before);
            if waited >= QUEUED_READ || attempt == MAX_DRAIN {
                break;
            }
        }
        self.stats.reads += reads;
        if failed {
            let now = self.clock.now();
            self.camera_lost(now);
            return FRAME_INTERVAL;
        }
        #[cfg(test)]
        {
            self.dropped += reads.saturating_sub(1);
        }

        let infer_start = self.clock.now();
        let detected = match (
            self.estimator.as_mut(),
            RgbFrame::new(&self.buf, size.0, size.1),
        ) {
            (Some(estimator), Ok(frame)) => estimator.estimate(&frame).ok(),
            _ => None,
        };
        // Une erreur d'inference isole = image perdue ; persistante = erreur affichee.
        self.est_failures = if detected.is_some() {
            0
        } else {
            self.est_failures.saturating_add(1)
        };
        let now = self.clock.now();
        let infer_ms = now.saturating_duration_since(infer_start).as_secs_f32() * 1000.0;

        let raw = detected.and_then(|kp| {
            self.calibrator.observe(&kp);
            let calibration = self.calibrator.calibration()?;
            Some((kp, self.solver.solve(&kp, &calibration)))
        });
        self.keypoints = raw.as_ref().map(|(kp, _)| *kp);
        let confidence = raw.as_ref().map_or(0.0, |(_, pose)| pose.confidence);
        let dt = self.dt(now);
        let raw_pose = raw.map(|(_, pose)| self.apply_switches(pose));
        let filtered = self.filter.update(raw_pose, dt);
        self.pose = self.apply_switches(filtered);

        self.stats.frames += 1;
        self.stats.infer_ms += infer_ms;
        let (capture_fps, fps, inference_ms) = self.stats.current(now);
        self.status = if self.est_failures >= MAX_ESTIMATE_FAILURES {
            TrackerStatus::InferenceError
        } else {
            TrackerStatus::Running {
                fps,
                capture_fps,
                inference_ms,
                confidence,
            }
        };
        self.publish();

        self.next_tick = Some((tick_start + FRAME_INTERVAL).max(now));
        Duration::ZERO
    }

    /// `track_head = false` : angles de tete a 0 ; `track_arms = false` : bras au repos.
    fn apply_switches(&self, mut pose: Pose) -> Pose {
        if !self.config.track_head {
            pose.head_yaw = 0.0;
            pose.head_pitch = 0.0;
            pose.head_roll = 0.0;
        }
        if !self.config.track_arms {
            pose.right_arm = ArmPose::NEUTRAL;
            pose.left_arm = ArmPose::NEUTRAL;
        }
        pose
    }

    fn dt(&mut self, now: Instant) -> f32 {
        let dt = self
            .last_update
            .map_or(FRAME_INTERVAL, |last| now.saturating_duration_since(last));
        self.last_update = Some(now);
        dt.as_secs_f32()
    }

    /// Pas de detection : le filtre tient la pose puis la ramene au neutre.
    fn lose(&mut self, now: Instant) {
        let dt = self.dt(now);
        let pose = self.filter.update(None, dt);
        self.pose = self.apply_switches(pose);
        self.keypoints = None;
    }

    fn publish(&self) {
        let snapshot = TrackerSnapshot {
            pose: self.pose,
            keypoints: self.keypoints,
            status: self.status,
        };
        let changed = {
            let mut slot = lock(&self.shared.snapshot);
            let changed = slot.pose != snapshot.pose
                || slot.status != snapshot.status
                || slot.keypoints != snapshot.keypoints;
            if changed {
                *slot = snapshot;
            }
            changed
        };
        if changed {
            (self.notify)();
        }
    }
}

/// Dort au plus 50 ms d'un coup pour verifier l'arret souvent.
fn sleep_checking_stop(shared: &Shared, wait: Duration) {
    let mut left = wait;
    while !left.is_zero() && !shared.stop.load(Ordering::Relaxed) {
        let chunk = left.min(Duration::from_millis(50));
        std::thread::sleep(chunk);
        left -= chunk;
    }
}

fn run(mut core: Core) {
    let shared = Arc::clone(&core.shared);
    while !shared.stop.load(Ordering::Relaxed) {
        let wait = core.step();
        if core.runtime_failed {
            // Moteur indisponible : rien d'autre a faire (decocher puis recocher relance).
            break;
        }
        sleep_checking_stop(&shared, wait);
    }
    // `core` est detruit ici : la webcam est liberee par le thread qui l'a ouverte.
}

// ---- Handle ------------------------------------------------------------------

pub struct TrackerHandle {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl TrackerHandle {
    /// Demarre le suivi sur la vraie webcam et le vrai modele. `dll_dir` : dossier absolu
    /// contenant `onnxruntime.dll` (le dossier de l'exe).
    pub fn spawn(config: TrackerConfig, dll_dir: PathBuf, ctx: egui::Context) -> Self {
        Self::spawn_with(
            config,
            Box::new(SystemClock),
            Box::new(|index| Camera::open(index).map(|c| Box::new(CameraSource(c)) as _)),
            Box::new(move || {
                PoseEstimator::new(&dll_dir).map(|e| Box::new(e) as Box<dyn Estimator>)
            }),
            Arc::new(move || ctx.request_repaint()),
        )
    }

    /// Test de fumee (CI, sans webcam) : image grise synthetique, vraie `onnxruntime.dll`
    /// et vrai modele (temps d'inference reel), mais points synthetiques (bras leve) pour
    /// prouver toute la chaine jusqu'au rendu.
    #[cfg(feature = "smoke")]
    pub fn spawn_smoke(config: TrackerConfig, dll_dir: PathBuf, ctx: egui::Context) -> Self {
        Self::spawn_with(
            config,
            Box::new(SystemClock),
            Box::new(|_| Ok(Box::new(smoke_source::SyntheticSource) as Box<dyn FrameSource>)),
            Box::new(move || {
                PoseEstimator::new(&dll_dir)
                    .map(|e| Box::new(smoke_source::RaisedArm(e)) as Box<dyn Estimator>)
            }),
            Arc::new(move || ctx.request_repaint()),
        )
    }

    pub(crate) fn spawn_with(
        config: TrackerConfig,
        clock: Box<dyn Clock>,
        open: OpenFn,
        estimator: EstimatorFn,
        notify: NotifyFn,
    ) -> Self {
        let shared = Arc::new(Shared {
            control: Mutex::new(Control {
                config,
                recenter: false,
            }),
            snapshot: Mutex::new(TrackerSnapshot {
                status: TrackerStatus::Starting,
                ..TrackerSnapshot::off()
            }),
            stop: AtomicBool::new(false),
        });
        let failure = Arc::clone(&shared);
        let failure_notify = Arc::clone(&notify);
        let core_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("tracking".to_string())
            .spawn(move || {
                // Une panique (pilote, modele) ne doit pas laisser un etat "en marche" perime.
                // La boucle (donc la webcam, non `Send`) est creee et detruite sur ce thread.
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run(Core::new(
                        clock,
                        core_shared,
                        config,
                        open,
                        estimator,
                        notify,
                    ));
                }));
                if outcome.is_err() {
                    *lock(&failure.snapshot) = TrackerSnapshot {
                        status: TrackerStatus::RuntimeUnavailable,
                        ..TrackerSnapshot::off()
                    };
                    failure_notify();
                }
            });
        let thread = match thread {
            Ok(handle) => Some(handle),
            Err(_) => {
                lock(&shared.snapshot).status = TrackerStatus::RuntimeUnavailable;
                None
            }
        };
        TrackerHandle { shared, thread }
    }

    /// Derniere valeur publiee, sans bloquer la boucle de rendu.
    pub fn snapshot(&self) -> TrackerSnapshot {
        lock(&self.shared.snapshot).clone()
    }

    /// Lecteur de la derniere pose, utilisable depuis un autre thread (le thread de
    /// rendu) : la sortie de la camera virtuelle suit la personne meme quand la fenetre
    /// est reduite et que l'interface ne tourne plus. Seule la pose sort, jamais l'image.
    pub fn pose_reader(&self) -> Arc<dyn Fn() -> Pose + Send + Sync> {
        let shared = Arc::clone(&self.shared);
        Arc::new(move || lock(&shared.snapshot).pose)
    }

    /// Un changement de webcam rouvre la webcam (une fois).
    pub fn set_config(&self, config: TrackerConfig) {
        lock(&self.shared.control).config = config;
    }

    pub fn recenter(&self) {
        lock(&self.shared.control).recenter = true;
    }

    /// Demande l'arret sans attendre : le thread rend la webcam des que sa lecture en cours
    /// rend la main. Voir `is_finished`.
    pub fn request_stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }

    /// Vrai quand le thread est termine (webcam liberee) ou n'a jamais pu demarrer.
    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

/// Cycle de vie du suivi : au plus un thread actif et un seul en cours d'arret. Un nouveau
/// thread n'est lance qu'une fois l'ancien termine, pour qu'un pilote fige ne fasse jamais
/// s'empiler des threads bloques (ni ouvrir la webcam deux fois).
#[derive(Default)]
pub struct TrackerSlot {
    active: Option<TrackerHandle>,
    stopping: Option<TrackerHandle>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotState {
    Idle,
    Running,
    Stopping,
}

impl TrackerSlot {
    /// `wanted` : le suivi doit tourner. `spawn` n'est appele que s'il faut demarrer.
    pub fn sync(&mut self, wanted: bool, spawn: impl FnOnce() -> TrackerHandle) -> SlotState {
        if self
            .stopping
            .as_ref()
            .is_some_and(TrackerHandle::is_finished)
        {
            self.stopping = None;
        }
        if !wanted {
            if let Some(handle) = self.active.take() {
                handle.request_stop();
                // `active` n'existe que si `stopping` etait vide au lancement : jamais deux.
                self.stopping = Some(handle);
            }
        } else if self.active.is_none() && self.stopping.is_none() {
            self.active = Some(spawn());
        }
        if self.stopping.is_some() {
            SlotState::Stopping
        } else if self.active.is_some() {
            SlotState::Running
        } else {
            SlotState::Idle
        }
    }

    pub fn active(&self) -> Option<&TrackerHandle> {
        self.active.as_ref()
    }

    /// Fermeture de l'application : arret avec attente bornee (2 s par thread).
    pub fn shutdown(&mut self) {
        drop(self.active.take());
        drop(self.stopping.take());
    }
}

impl Drop for TrackerHandle {
    /// Demande l'arret et attend le thread au plus 2 s. Une lecture bloquee dans le pilote
    /// ne fige jamais l'application : au-dela du delai, le thread est laisse en arriere-plan
    /// (il libere la webcam des qu'il reprend la main, au plus tard a la fin du processus).
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        let Some(thread) = self.thread.take() else {
            return;
        };
        let deadline = Instant::now() + STOP_TIMEOUT;
        while !thread.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        if thread.is_finished() {
            let _ = thread.join();
        }
    }
}

// ---- Choix de la webcam ------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraChoice {
    Index(u32),
    NotFound,
}

/// Retrouve la webcam memorisee dans la liste : le nom prime sur l'indice (l'ordre peut
/// changer apres un rebranchement). Si le nom n'est plus dans la liste, on n'ouvre RIEN :
/// jamais une autre webcam a la place. Sans nom memorise (reglages anciens), l'indice sert.
pub fn resolve_camera(cameras: &[CameraInfo], index: u32, name: Option<&str>) -> CameraChoice {
    let Some(name) = name else {
        return CameraChoice::Index(index);
    };
    if cameras.iter().any(|c| c.index == index && c.name == name) {
        return CameraChoice::Index(index);
    }
    cameras
        .iter()
        .find(|c| c.name == name)
        .map_or(CameraChoice::NotFound, |c| CameraChoice::Index(c.index))
}

// ---- Vue debug ---------------------------------------------------------------

/// Points et segments du squelette, en coordonnees normalisees. Fonction pure :
/// elle ne voit que les 17 points, jamais une image.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Skeleton {
    pub points: Vec<(f32, f32)>,
    pub segments: Vec<((f32, f32), (f32, f32))>,
}

const BONES: [(usize, usize); 14] = [
    (mcv_tracking::LEFT_EAR, mcv_tracking::LEFT_EYE),
    (mcv_tracking::LEFT_EYE, mcv_tracking::NOSE),
    (mcv_tracking::NOSE, mcv_tracking::RIGHT_EYE),
    (mcv_tracking::RIGHT_EYE, mcv_tracking::RIGHT_EAR),
    (LEFT_SHOULDER, RIGHT_SHOULDER),
    (LEFT_SHOULDER, LEFT_ELBOW),
    (LEFT_ELBOW, LEFT_WRIST),
    (RIGHT_SHOULDER, RIGHT_ELBOW),
    (RIGHT_ELBOW, RIGHT_WRIST),
    (LEFT_SHOULDER, LEFT_HIP),
    (RIGHT_SHOULDER, RIGHT_HIP),
    (LEFT_HIP, RIGHT_HIP),
    (mcv_tracking::LEFT_EAR, LEFT_SHOULDER),
    (mcv_tracking::RIGHT_EAR, RIGHT_SHOULDER),
];

pub fn debug_skeleton(kp: &Keypoints) -> Skeleton {
    let kp = kp.sanitized();
    let visible = |i: usize| {
        let p = kp.points[i];
        (p.score >= MIN_SCORE).then_some((p.x, p.y))
    };
    Skeleton {
        points: (0..kp.points.len()).filter_map(visible).collect(),
        segments: BONES
            .iter()
            .filter_map(|&(a, b)| Some((visible(a)?, visible(b)?)))
            .collect(),
    }
}

// ---- Smoke -------------------------------------------------------------------

#[cfg(feature = "smoke")]
mod smoke_source {
    use super::*;
    use mcv_tracking::{Keypoint, KP_COUNT, LEFT_EAR, LEFT_EYE, NOSE, RIGHT_EAR, RIGHT_EYE};

    /// Image grise fixe, a environ 30 Hz.
    pub struct SyntheticSource;

    impl FrameSource for SyntheticSource {
        fn read(&mut self, buf: &mut Vec<u8>) -> Result<(u32, u32), CaptureError> {
            std::thread::sleep(Duration::from_millis(25));
            buf.clear();
            buf.resize(640 * 480 * 3, 128);
            Ok((640, 480))
        }
    }

    /// Lance le vrai modele (pour mesurer l'inference) puis remplace son resultat par une
    /// personne assise dont le bras droit est leve.
    pub struct RaisedArm(pub PoseEstimator);

    impl Estimator for RaisedArm {
        fn estimate(&mut self, frame: &RgbFrame<'_>) -> Result<Keypoints, TrackingError> {
            self.0.estimate(frame)?;
            Ok(raised_arm_keypoints())
        }
    }

    pub fn raised_arm_keypoints() -> Keypoints {
        let kp = |x: f32, y: f32| Keypoint { x, y, score: 0.9 };
        let mut points = [kp(0.5, 0.9); KP_COUNT];
        points[NOSE] = kp(0.5, 0.36);
        points[LEFT_EYE] = kp(0.54, 0.32);
        points[RIGHT_EYE] = kp(0.46, 0.32);
        points[LEFT_EAR] = kp(0.60, 0.33);
        points[RIGHT_EAR] = kp(0.40, 0.33);
        points[LEFT_SHOULDER] = kp(0.65, 0.55);
        points[RIGHT_SHOULDER] = kp(0.35, 0.55);
        points[LEFT_ELBOW] = kp(0.65, 0.75);
        points[RIGHT_ELBOW] = kp(0.25, 0.38);
        points[LEFT_WRIST] = kp(0.65, 0.95);
        points[RIGHT_WRIST] = kp(0.20, 0.19);
        Keypoints {
            points,
            aspect: 4.0 / 3.0,
        }
    }
}

// ---- Tests -------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use mcv_tracking::{Keypoint, KP_COUNT, LEFT_EAR, LEFT_EYE, NOSE, RIGHT_EAR, RIGHT_EYE};
    use std::sync::atomic::AtomicU32;

    const CONFIG: TrackerConfig = TrackerConfig {
        camera_index: 0,
        smoothing: 0.5,
        track_head: true,
        track_arms: true,
    };

    #[derive(Clone)]
    struct FakeClock(Arc<Mutex<Instant>>);

    impl FakeClock {
        fn new() -> Self {
            FakeClock(Arc::new(Mutex::new(Instant::now())))
        }
        fn advance(&self, d: Duration) {
            *self.0.lock().unwrap() += d;
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            *self.0.lock().unwrap()
        }
    }

    fn kp(x: f32, y: f32) -> Keypoint {
        Keypoint { x, y, score: 0.9 }
    }

    fn seated(raised: bool) -> Keypoints {
        let mut points = [kp(0.5, 0.9); KP_COUNT];
        points[NOSE] = kp(0.5, 0.36);
        points[LEFT_EYE] = kp(0.54, 0.32);
        points[RIGHT_EYE] = kp(0.46, 0.32);
        points[LEFT_EAR] = kp(0.60, 0.33);
        points[RIGHT_EAR] = kp(0.40, 0.33);
        points[LEFT_SHOULDER] = kp(0.65, 0.55);
        points[RIGHT_SHOULDER] = kp(0.35, 0.55);
        points[LEFT_ELBOW] = kp(0.65, 0.75);
        points[RIGHT_ELBOW] = kp(0.35, 0.75);
        points[LEFT_WRIST] = kp(0.65, 0.95);
        points[RIGHT_WRIST] = kp(0.35, 0.95);
        if raised {
            points[RIGHT_ELBOW] = kp(0.25, 0.38);
            points[RIGHT_WRIST] = kp(0.20, 0.19);
        }
        // Tete tournee : de quoi verifier l'interrupteur "tete".
        points[NOSE] = kp(0.45, 0.36);
        Keypoints {
            points,
            aspect: 1.0,
        }
    }

    /// Source : `queued` images "en file" (lecture rapide), puis une lecture qui attend.
    /// Chaque image porte son numero dans le premier octet.
    struct FakeSource {
        clock: FakeClock,
        queued: Arc<AtomicU32>,
        counter: u8,
        fail: Arc<AtomicBool>,
        released: Arc<AtomicBool>,
        drops: Arc<AtomicU32>,
    }

    impl FrameSource for FakeSource {
        fn read(&mut self, buf: &mut Vec<u8>) -> Result<(u32, u32), CaptureError> {
            if self.fail.load(Ordering::Relaxed) {
                buf.clear();
                return Err(CaptureError::Failed);
            }
            let queued = self.queued.load(Ordering::Relaxed);
            if queued > 0 {
                self.queued.store(queued - 1, Ordering::Relaxed);
                self.clock.advance(Duration::from_millis(1));
            } else {
                self.clock.advance(Duration::from_millis(30));
            }
            buf.clear();
            buf.resize(8 * 8 * 3, 0);
            buf[0] = self.counter;
            self.counter = self.counter.wrapping_add(1);
            Ok((8, 8))
        }
    }

    impl Drop for FakeSource {
        fn drop(&mut self) {
            self.released.store(true, Ordering::Relaxed);
            self.drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    struct FakeEstimator {
        clock: FakeClock,
        infer: Duration,
        output: Keypoints,
        seen: Arc<Mutex<Vec<u8>>>,
        fail: Arc<AtomicBool>,
    }

    impl Estimator for FakeEstimator {
        fn estimate(&mut self, frame: &RgbFrame<'_>) -> Result<Keypoints, TrackingError> {
            self.seen.lock().unwrap().push(frame.data[0]);
            self.clock.advance(self.infer);
            if self.fail.load(Ordering::Relaxed) {
                return Err(TrackingError::Inference);
            }
            Ok(self.output)
        }
    }

    struct Rig {
        clock: FakeClock,
        shared: Arc<Shared>,
        core: Core,
        opens: Arc<AtomicU32>,
        open_times: Arc<Mutex<Vec<Instant>>>,
        queued: Arc<AtomicU32>,
        camera_fails: Arc<AtomicBool>,
        released: Arc<AtomicBool>,
        drops: Arc<AtomicU32>,
        seen: Arc<Mutex<Vec<u8>>>,
        est_fails: Arc<AtomicBool>,
        notified: Arc<AtomicU32>,
    }

    struct RigOptions {
        open_error: Option<fn() -> CaptureError>,
        runtime_error: bool,
        stop_during_open: bool,
        output: Keypoints,
        infer: Duration,
    }

    impl Default for RigOptions {
        fn default() -> Self {
            RigOptions {
                open_error: None,
                runtime_error: false,
                stop_during_open: false,
                output: seated(false),
                infer: Duration::from_millis(5),
            }
        }
    }

    fn make_rig(options: RigOptions) -> Rig {
        let clock = FakeClock::new();
        let shared = Arc::new(Shared {
            control: Mutex::new(Control {
                config: CONFIG,
                recenter: false,
            }),
            snapshot: Mutex::new(TrackerSnapshot::off()),
            stop: AtomicBool::new(false),
        });
        let opens = Arc::new(AtomicU32::new(0));
        let open_times = Arc::new(Mutex::new(Vec::new()));
        let queued = Arc::new(AtomicU32::new(0));
        let camera_fails = Arc::new(AtomicBool::new(false));
        let released = Arc::new(AtomicBool::new(false));
        let drops = Arc::new(AtomicU32::new(0));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let est_fails = Arc::new(AtomicBool::new(false));
        let notified = Arc::new(AtomicU32::new(0));

        let open: OpenFn = {
            let (clock, opens, times) = (clock.clone(), opens.clone(), open_times.clone());
            let (queued, fail, released) = (queued.clone(), camera_fails.clone(), released.clone());
            let error = options.open_error;
            let (drops, shared, stop_during_open) =
                (drops.clone(), shared.clone(), options.stop_during_open);
            Box::new(move |_| {
                opens.fetch_add(1, Ordering::Relaxed);
                times.lock().unwrap().push(clock.now());
                if let Some(make) = error {
                    return Err(make());
                }
                released.store(false, Ordering::Relaxed);
                if stop_during_open {
                    shared.stop.store(true, Ordering::Relaxed);
                }
                Ok(Box::new(FakeSource {
                    clock: clock.clone(),
                    queued: queued.clone(),
                    counter: 0,
                    fail: fail.clone(),
                    released: released.clone(),
                    drops: drops.clone(),
                }) as Box<dyn FrameSource>)
            })
        };
        let factory: EstimatorFn = {
            let (clock, seen, fail) = (clock.clone(), seen.clone(), est_fails.clone());
            let (output, infer, broken) = (options.output, options.infer, options.runtime_error);
            Box::new(move || {
                if broken {
                    return Err(TrackingError::RuntimeMissing);
                }
                Ok(Box::new(FakeEstimator {
                    clock,
                    infer,
                    output,
                    seen,
                    fail,
                }) as Box<dyn Estimator>)
            })
        };
        let count = notified.clone();
        let core = Core::new(
            Box::new(clock.clone()),
            shared.clone(),
            CONFIG,
            open,
            factory,
            Arc::new(move || {
                count.fetch_add(1, Ordering::Relaxed);
            }),
        );
        Rig {
            clock,
            shared,
            core,
            opens,
            open_times,
            queued,
            camera_fails,
            released,
            drops,
            seen,
            est_fails,
            notified,
        }
    }

    impl Rig {
        /// Avance le temps fictif de ce que la boucle demande, `steps` fois.
        fn run(&mut self, steps: usize) {
            for _ in 0..steps {
                let wait = self.core.step();
                self.clock.advance(wait.max(Duration::from_millis(1)));
            }
        }

        fn snapshot(&self) -> TrackerSnapshot {
            lock(&self.shared.snapshot).clone()
        }
    }

    fn camera_error() -> CaptureError {
        CaptureError::Unavailable
    }

    #[test]
    fn tracking_unavailable_keeps_neutral_pose() {
        for error in [camera_error as fn() -> CaptureError, || {
            CaptureError::NoCamera
        }] {
            let mut rig = make_rig(RigOptions {
                open_error: Some(error),
                ..RigOptions::default()
            });
            rig.run(50);
            let snapshot = rig.snapshot();
            assert_eq!(snapshot.pose, Pose::NEUTRAL);
            assert!(snapshot.keypoints.is_none());
            assert!(matches!(
                snapshot.status,
                TrackerStatus::NoCamera | TrackerStatus::CameraUnavailable
            ));
        }
        let mut rig = make_rig(RigOptions {
            open_error: Some(|| CaptureError::NoCamera),
            ..RigOptions::default()
        });
        rig.run(3);
        assert_eq!(rig.snapshot().status, TrackerStatus::NoCamera);
    }

    #[test]
    fn capture_error_triggers_retry_with_backoff() {
        let mut rig = make_rig(RigOptions {
            open_error: Some(camera_error),
            ..RigOptions::default()
        });
        let start = rig.clock.now();
        while rig.clock.now() < start + Duration::from_secs(7) {
            rig.run(1);
        }
        let times = rig.open_times.lock().unwrap().clone();
        assert!((3..=4).contains(&times.len()), "{} tentatives", times.len());
        for pair in times.windows(2) {
            assert!(pair[1] - pair[0] >= RETRY_INTERVAL, "{pair:?}");
        }

        // Camera debranchee en cours de route : meme regle, pose vers le neutre.
        let mut rig = make_rig(RigOptions::default());
        rig.run(30);
        assert!(matches!(
            rig.snapshot().status,
            TrackerStatus::Running { .. }
        ));
        rig.camera_fails.store(true, Ordering::Relaxed);
        let lost_at = rig.clock.now();
        while rig.clock.now() < lost_at + Duration::from_secs(5) {
            rig.run(1);
        }
        assert_eq!(rig.snapshot().status, TrackerStatus::CameraUnavailable);
        assert!(rig.released.load(Ordering::Relaxed), "webcam liberee");
        // 1 ouverture initiale + au plus 1 tentative par 2 s ensuite.
        assert!(rig.opens.load(Ordering::Relaxed) <= 4);
    }

    #[test]
    fn runtime_missing_reports_status() {
        let mut rig = make_rig(RigOptions {
            runtime_error: true,
            ..RigOptions::default()
        });
        rig.run(20);
        assert_eq!(rig.snapshot().status, TrackerStatus::RuntimeUnavailable);
        assert_eq!(rig.snapshot().pose, Pose::NEUTRAL);
        assert_eq!(rig.opens.load(Ordering::Relaxed), 0, "aucune capture");
        // La boucle attend au lieu de tourner a vide.
        assert!(rig.core.step() >= Duration::from_millis(50));
    }

    #[test]
    fn loop_publishes_pose_from_fake_keypoints() {
        let raised = seated(true);
        let mut rig = make_rig(RigOptions {
            output: raised,
            ..RigOptions::default()
        });
        rig.run(120);
        let snapshot = rig.snapshot();
        let TrackerStatus::Running {
            fps,
            capture_fps,
            inference_ms,
            confidence,
        } = snapshot.status
        else {
            panic!("{:?}", snapshot.status);
        };
        assert!(fps > 10.0 && fps <= 31.0, "{fps}");
        assert!(capture_fps >= fps, "{capture_fps} {fps}");
        assert!((inference_ms - 5.0).abs() < 0.5, "{inference_ms}");
        assert!(confidence > 0.5);
        assert!(snapshot.keypoints.is_some());

        let mut calibrator = Calibrator::new();
        calibrator.observe(&raised);
        let expected = Solver::new().solve(&raised, &calibrator.calibration().unwrap());
        assert!(expected.right_arm != ArmPose::NEUTRAL);
        let got = snapshot.pose.right_arm;
        assert!(
            (got.pitch - expected.right_arm.pitch).abs() < 0.1,
            "{got:?} {expected:?}"
        );
        assert!(
            (got.elbow - expected.right_arm.elbow).abs() < 0.1,
            "{got:?} {expected:?}"
        );
        assert!(
            rig.notified.load(Ordering::Relaxed) > 0,
            "l'UI est reveillee"
        );
    }

    #[test]
    fn lost_detection_returns_to_neutral() {
        let mut rig = make_rig(RigOptions {
            output: seated(true),
            ..RigOptions::default()
        });
        rig.run(60);
        assert!(rig.snapshot().pose.right_arm != ArmPose::NEUTRAL);
        // Un resultat d'inference en erreur (valeurs non finies...) = image perdue, pas de crash.
        rig.est_fails.store(true, Ordering::Relaxed);
        rig.run(120);
        let snapshot = rig.snapshot();
        assert!(snapshot.keypoints.is_none());
        // Des echecs persistants sont signales (et la pose revient quand meme au neutre).
        assert_eq!(snapshot.status, TrackerStatus::InferenceError);
        let arm = snapshot.pose.right_arm;
        assert!(arm.pitch.abs() < 0.05 && arm.elbow.abs() < 0.05, "{arm:?}");
    }

    #[test]
    fn disabling_head_or_arms_zeroes_them() {
        let mut rig = make_rig(RigOptions {
            output: seated(true),
            ..RigOptions::default()
        });
        rig.run(90);
        let on = rig.snapshot().pose;
        assert!(on.head_yaw.abs() > 0.05, "{on:?}");
        assert!(on.right_arm != ArmPose::NEUTRAL);

        lock(&rig.shared.control).config.track_head = false;
        rig.run(2);
        let pose = rig.snapshot().pose;
        assert_eq!(
            (pose.head_yaw, pose.head_pitch, pose.head_roll),
            (0.0, 0.0, 0.0)
        );
        assert!(pose.right_arm != ArmPose::NEUTRAL, "les bras continuent");

        lock(&rig.shared.control).config.track_arms = false;
        rig.run(2);
        let pose = rig.snapshot().pose;
        assert_eq!(pose.right_arm, ArmPose::NEUTRAL);
        assert_eq!(pose.left_arm, ArmPose::NEUTRAL);
    }

    #[test]
    fn config_change_reopens_camera_once() {
        let mut rig = make_rig(RigOptions::default());
        rig.run(10);
        assert_eq!(rig.opens.load(Ordering::Relaxed), 1);
        // Les autres reglages ne rouvrent pas la webcam.
        lock(&rig.shared.control).config.smoothing = 0.9;
        lock(&rig.shared.control).config.track_arms = false;
        rig.run(10);
        assert_eq!(rig.opens.load(Ordering::Relaxed), 1);
        // Meme webcam redemandee : rien.
        lock(&rig.shared.control).config.camera_index = 0;
        rig.run(10);
        assert_eq!(rig.opens.load(Ordering::Relaxed), 1);
        // Autre webcam : une reouverture, l'ancienne est liberee.
        lock(&rig.shared.control).config.camera_index = 2;
        rig.run(30);
        assert_eq!(rig.opens.load(Ordering::Relaxed), 2);
        assert_eq!(
            rig.drops.load(Ordering::Relaxed),
            1,
            "l'ancienne webcam est liberee"
        );
        assert!(matches!(
            rig.snapshot().status,
            TrackerStatus::Running { .. }
        ));
    }

    #[test]
    fn late_frames_are_dropped_not_queued() {
        let mut rig = make_rig(RigOptions::default());
        rig.queued.store(3, Ordering::Relaxed);
        rig.run(1);
        // 3 images en file jetees : l'estimateur voit la 4e, la plus recente.
        assert_eq!(*rig.seen.lock().unwrap(), vec![3]);
        assert_eq!(rig.core.dropped, 3);
        // Une file plus longue que la borne : au plus MAX_DRAIN images jetees par tour.
        rig.queued.store(50, Ordering::Relaxed);
        rig.run(3);
        assert!(rig.core.dropped <= 3 + 3 * MAX_DRAIN);
    }

    #[test]
    fn recenter_request_is_consumed() {
        let mut rig = make_rig(RigOptions::default());
        rig.run(5);
        lock(&rig.shared.control).recenter = true;
        rig.run(2);
        assert!(!lock(&rig.shared.control).recenter);
    }

    fn real_handle(open_fails: bool, released: Arc<AtomicBool>) -> TrackerHandle {
        let clock = FakeClock::new();
        TrackerHandle::spawn_with(
            CONFIG,
            Box::new(SystemClock),
            Box::new(move |_| {
                if open_fails {
                    return Err(CaptureError::NoCamera);
                }
                Ok(Box::new(FakeSource {
                    clock: clock.clone(),
                    queued: Arc::new(AtomicU32::new(0)),
                    counter: 0,
                    fail: Arc::new(AtomicBool::new(false)),
                    released: released.clone(),
                    drops: Arc::new(AtomicU32::new(0)),
                }) as Box<dyn FrameSource>)
            }),
            Box::new(|| {
                Ok(Box::new(FakeEstimator {
                    clock: FakeClock::new(),
                    infer: Duration::ZERO,
                    output: seated(true),
                    seen: Arc::new(Mutex::new(Vec::new())),
                    fail: Arc::new(AtomicBool::new(false)),
                }) as Box<dyn Estimator>)
            }),
            Arc::new(|| {}),
        )
    }

    #[test]
    fn drop_stops_the_thread() {
        let released = Arc::new(AtomicBool::new(false));
        let handle = real_handle(false, released.clone());
        // Laisse tourner un peu : la webcam est ouverte puis lue.
        let deadline = Instant::now() + Duration::from_secs(30);
        while !matches!(handle.snapshot().status, TrackerStatus::Running { .. }) {
            assert!(Instant::now() < deadline, "le suivi ne demarre pas");
            std::thread::sleep(Duration::from_millis(5));
        }
        handle.recenter();
        handle.set_config(TrackerConfig {
            smoothing: 0.2,
            ..CONFIG
        });
        let start = Instant::now();
        drop(handle);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
        assert!(released.load(Ordering::Relaxed), "webcam liberee a l'arret");

        // Sans webcam : meme arret rapide.
        let handle = real_handle(true, Arc::new(AtomicBool::new(false)));
        std::thread::sleep(Duration::from_millis(100));
        let start = Instant::now();
        drop(handle);
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    /// Source bloquee (pilote fige) tant que `gate` n'est pas ouverte.
    struct BlockingSource {
        gate: Arc<AtomicBool>,
        drops: Arc<AtomicU32>,
    }

    impl FrameSource for BlockingSource {
        fn read(&mut self, buf: &mut Vec<u8>) -> Result<(u32, u32), CaptureError> {
            while !self.gate.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(2));
            }
            buf.clear();
            buf.resize(8 * 8 * 3, 0);
            std::thread::sleep(Duration::from_millis(5));
            Ok((8, 8))
        }
    }

    impl Drop for BlockingSource {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    struct PanickingSource;

    impl FrameSource for PanickingSource {
        fn read(&mut self, _: &mut Vec<u8>) -> Result<(u32, u32), CaptureError> {
            panic!("pilote en panne (test)");
        }
    }

    type Opener = Box<dyn FnMut(u32) -> Result<Box<dyn FrameSource>, CaptureError> + Send>;

    fn handle_with(open: Opener, notified: Arc<AtomicU32>) -> TrackerHandle {
        TrackerHandle::spawn_with(
            CONFIG,
            Box::new(SystemClock),
            open,
            Box::new(|| {
                Ok(Box::new(FakeEstimator {
                    clock: FakeClock::new(),
                    infer: Duration::ZERO,
                    output: seated(false),
                    seen: Arc::new(Mutex::new(Vec::new())),
                    fail: Arc::new(AtomicBool::new(false)),
                }) as Box<dyn Estimator>)
            }),
            Arc::new(move || {
                notified.fetch_add(1, Ordering::Relaxed);
            }),
        )
    }

    fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !condition() {
            assert!(Instant::now() < deadline, "delai depasse : {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn slot_never_stacks_threads_behind_a_stuck_driver() {
        let gate = Arc::new(AtomicBool::new(false));
        let drops = Arc::new(AtomicU32::new(0));
        let spawns = Arc::new(AtomicU32::new(0));
        let make = || {
            spawns.fetch_add(1, Ordering::Relaxed);
            let (gate, drops) = (gate.clone(), drops.clone());
            handle_with(
                Box::new(move |_| {
                    Ok(Box::new(BlockingSource {
                        gate: gate.clone(),
                        drops: drops.clone(),
                    }) as Box<dyn FrameSource>)
                }),
                Arc::new(AtomicU32::new(0)),
            )
        };
        let mut slot = TrackerSlot::default();
        assert_eq!(slot.sync(false, make), SlotState::Idle);
        assert_eq!(spawns.load(Ordering::Relaxed), 0);
        assert_eq!(slot.sync(true, make), SlotState::Running);
        // Le thread est maintenant (ou sera) bloque dans la lecture : on desactive.
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(slot.sync(false, make), SlotState::Stopping);
        // Rebasculer dix fois : aucun nouveau thread tant que l'ancien n'a pas fini.
        for _ in 0..10 {
            assert_eq!(slot.sync(true, make), SlotState::Stopping);
            assert_eq!(slot.sync(false, make), SlotState::Stopping);
        }
        assert_eq!(spawns.load(Ordering::Relaxed), 1, "un seul thread cree");
        assert!(slot.active().is_none());
        // Le pilote se debloque : le thread s'arrete, la webcam est liberee, le suivi repart.
        gate.store(true, Ordering::Relaxed);
        wait_until("arret du thread bloque", || {
            slot.sync(false, make) == SlotState::Idle
        });
        assert_eq!(drops.load(Ordering::Relaxed), 1, "webcam liberee");
        assert_eq!(slot.sync(true, make), SlotState::Running);
        assert_eq!(spawns.load(Ordering::Relaxed), 2);
        slot.shutdown();
    }

    #[test]
    fn request_stop_returns_at_once_and_finishes_when_the_read_returns() {
        let gate = Arc::new(AtomicBool::new(false));
        let drops = Arc::new(AtomicU32::new(0));
        let (g, d) = (gate.clone(), drops.clone());
        let handle = handle_with(
            Box::new(move |_| {
                Ok(Box::new(BlockingSource {
                    gate: g.clone(),
                    drops: d.clone(),
                }) as Box<dyn FrameSource>)
            }),
            Arc::new(AtomicU32::new(0)),
        );
        std::thread::sleep(Duration::from_millis(50));
        let start = Instant::now();
        handle.request_stop();
        assert!(start.elapsed() < Duration::from_millis(500));
        assert!(!handle.is_finished(), "lecture bloquee");
        gate.store(true, Ordering::Relaxed);
        wait_until("fin du thread", || handle.is_finished());
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn drop_detaches_after_two_seconds_when_the_read_is_stuck() {
        struct Sleepy;
        impl FrameSource for Sleepy {
            fn read(&mut self, buf: &mut Vec<u8>) -> Result<(u32, u32), CaptureError> {
                std::thread::sleep(Duration::from_millis(3500));
                buf.clear();
                buf.resize(8 * 8 * 3, 0);
                Ok((8, 8))
            }
        }
        let handle = handle_with(
            Box::new(|_| Ok(Box::new(Sleepy) as Box<dyn FrameSource>)),
            Arc::new(AtomicU32::new(0)),
        );
        std::thread::sleep(Duration::from_millis(100));
        let start = Instant::now();
        drop(handle);
        let waited = start.elapsed();
        assert!(
            waited >= Duration::from_millis(1900) && waited < Duration::from_millis(3300),
            "{waited:?}"
        );
    }

    #[test]
    fn a_panic_in_the_thread_publishes_an_error_and_wakes_the_ui() {
        let notified = Arc::new(AtomicU32::new(0));
        let handle = handle_with(
            Box::new(|_| Ok(Box::new(PanickingSource) as Box<dyn FrameSource>)),
            notified.clone(),
        );
        wait_until("statut apres panique", || {
            handle.snapshot().status == TrackerStatus::RuntimeUnavailable
        });
        assert_eq!(handle.snapshot().pose, Pose::NEUTRAL);
        assert!(notified.load(Ordering::Relaxed) > 0, "l'UI est reveillee");
        wait_until("thread termine", || handle.is_finished());
        let start = Instant::now();
        drop(handle);
        assert!(start.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn runtime_failure_ends_the_thread() {
        let handle = TrackerHandle::spawn_with(
            CONFIG,
            Box::new(SystemClock),
            Box::new(|_| Err(CaptureError::NoCamera)),
            Box::new(|| Err(TrackingError::RuntimeMissing)),
            Arc::new(|| {}),
        );
        wait_until("moteur indisponible", || {
            handle.snapshot().status == TrackerStatus::RuntimeUnavailable && handle.is_finished()
        });
    }

    #[test]
    fn persistent_estimate_failures_show_an_error_and_recover() {
        let mut rig = make_rig(RigOptions::default());
        rig.run(10);
        assert!(matches!(
            rig.snapshot().status,
            TrackerStatus::Running { .. }
        ));
        rig.est_fails.store(true, Ordering::Relaxed);
        rig.run(10);
        assert!(
            matches!(rig.snapshot().status, TrackerStatus::Running { .. }),
            "quelques images perdues ne sont pas une erreur"
        );
        rig.run(60);
        assert_eq!(rig.snapshot().status, TrackerStatus::InferenceError);
        rig.est_fails.store(false, Ordering::Relaxed);
        rig.run(3);
        assert!(matches!(
            rig.snapshot().status,
            TrackerStatus::Running { .. }
        ));
    }

    #[test]
    fn missing_camera_does_not_wake_the_thread_for_ever() {
        let mut rig = make_rig(RigOptions {
            open_error: Some(camera_error),
            ..RigOptions::default()
        });
        let start = rig.clock.now();
        let mut steps = 0;
        while rig.clock.now() < start + Duration::from_secs(60) {
            rig.run(1);
            steps += 1;
        }
        // ~35 tours le temps que la pose revienne au neutre, puis un par tentative (30).
        assert!(steps < 100, "{steps} reveils en 60 s");
    }

    #[test]
    fn stop_is_checked_before_and_after_opening_the_camera() {
        let mut rig = make_rig(RigOptions::default());
        rig.shared.stop.store(true, Ordering::Relaxed);
        assert_eq!(rig.core.step(), Duration::ZERO);
        assert_eq!(rig.opens.load(Ordering::Relaxed), 0, "avant l'ouverture");

        let mut rig = make_rig(RigOptions {
            stop_during_open: true,
            ..RigOptions::default()
        });
        assert_eq!(rig.core.step(), Duration::ZERO);
        assert_eq!(rig.opens.load(Ordering::Relaxed), 1);
        assert_eq!(rig.drops.load(Ordering::Relaxed), 1, "webcam liberee");
        assert!(rig.core.source.is_none());
    }

    #[test]
    fn camera_is_found_by_name_never_replaced_by_another() {
        let cam = |index: u32, name: &str| CameraInfo {
            index,
            name: name.to_string(),
        };
        let list = [cam(0, "Integree"), cam(1, "Logitech C920")];
        // Sans nom memorise (reglages anciens) : l'indice.
        assert_eq!(resolve_camera(&list, 1, None), CameraChoice::Index(1));
        // Nom et indice concordent.
        assert_eq!(
            resolve_camera(&list, 1, Some("Logitech C920")),
            CameraChoice::Index(1)
        );
        // L'ordre a change : le nom gagne.
        assert_eq!(
            resolve_camera(&list, 0, Some("Logitech C920")),
            CameraChoice::Index(1)
        );
        // La webcam memorisee a disparu : rien n'est ouvert, meme si l'indice existe.
        assert_eq!(
            resolve_camera(&list, 1, Some("Autre webcam")),
            CameraChoice::NotFound
        );
        assert_eq!(
            resolve_camera(&[], 0, Some("Integree")),
            CameraChoice::NotFound
        );
    }

    #[test]
    fn debug_view_draws_only_points() {
        let skeleton = debug_skeleton(&seated(true));
        assert_eq!(skeleton.points.len(), KP_COUNT);
        assert_eq!(skeleton.segments.len(), BONES.len());
        for (a, b) in &skeleton.segments {
            assert!(skeleton.points.contains(a) && skeleton.points.contains(b));
        }
        // Un point peu fiable n'est ni dessine ni relie.
        let mut weak = seated(false);
        weak.points[RIGHT_WRIST].score = 0.0;
        let skeleton = debug_skeleton(&weak);
        assert_eq!(skeleton.points.len(), KP_COUNT - 1);
        assert_eq!(skeleton.segments.len(), BONES.len() - 1);
        // Valeurs non finies : assainies, jamais dessinees hors cadre.
        let mut bad = seated(false);
        bad.points[NOSE] = Keypoint {
            x: f32::NAN,
            y: f32::INFINITY,
            score: f32::NAN,
        };
        let skeleton = debug_skeleton(&bad);
        for (x, y) in &skeleton.points {
            assert!(x.is_finite() && y.is_finite());
            assert!((-0.5..=1.5).contains(x) && (-0.5..=1.5).contains(y));
        }
    }

    /// Dossier de `onnxruntime.dll` pour les mesures (memes variables que `mcv-tracking`).
    fn ort_dir() -> PathBuf {
        PathBuf::from(std::env::var_os("MCV_ORT_DIR").expect("MCV_ORT_DIR must be set"))
    }

    fn wait_and_print(handle: &TrackerHandle, seconds: u64, label: &str) -> TrackerStatus {
        let mut last = TrackerStatus::Starting;
        for second in 1..=seconds {
            std::thread::sleep(Duration::from_secs(1));
            last = handle.snapshot().status;
            eprintln!("{label} t={second}s {last:?}");
        }
        last
    }

    /// Mesure de bout en bout sans webcam : image grise, vrai modele, vraie DLL.
    /// `MCV_ORT_DIR=<dossier> cargo test -p mcv-app --release e2e_synthetic -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn e2e_synthetic_frames_real_model() {
        struct Gray;
        impl FrameSource for Gray {
            fn read(&mut self, buf: &mut Vec<u8>) -> Result<(u32, u32), CaptureError> {
                std::thread::sleep(Duration::from_millis(25));
                buf.clear();
                buf.resize(640 * 480 * 3, 128);
                Ok((640, 480))
            }
        }
        let dir = ort_dir();
        let handle = TrackerHandle::spawn_with(
            CONFIG,
            Box::new(SystemClock),
            Box::new(|_| Ok(Box::new(Gray) as Box<dyn FrameSource>)),
            Box::new(move || PoseEstimator::new(&dir).map(|e| Box::new(e) as Box<dyn Estimator>)),
            Arc::new(|| {}),
        );
        let status = wait_and_print(&handle, 6, "synthetic");
        let TrackerStatus::Running { inference_ms, .. } = status else {
            panic!("{status:?}");
        };
        assert!(inference_ms > 0.0);
    }

    /// Mesure avec la vraie webcam (aucune image n'est ecrite ni affichee, seulement les compteurs).
    /// `MCV_ORT_DIR=<dossier> cargo test -p mcv-app --release e2e_real_webcam -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn e2e_real_webcam_steady_state() {
        let handle = TrackerHandle::spawn(CONFIG, ort_dir(), egui::Context::default());
        let seconds = std::env::var("MCV_E2E_SECONDS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(10);
        let status = wait_and_print(&handle, seconds, "webcam");
        eprintln!("webcam final {status:?} pose {:?}", handle.snapshot().pose);
    }

    #[test]
    fn status_names_are_stable() {
        assert_eq!(TrackerStatus::Off.name(), "Off");
        assert_eq!(
            TrackerStatus::RuntimeUnavailable.name(),
            "RuntimeUnavailable"
        );
    }
}

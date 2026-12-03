//! Thread de rendu : dessine l'avatar hors de la trame egui, pour que la sortie
//! continue fenetre reduite ou masquee, et livre les images lues du GPU a un
//! puits (`FrameSink`, la camera virtuelle) et a l'apercu.
//!
//! Le thread rend sur son propre device wgpu (voir `dedicated_device`), jamais
//! sur celui d'egui : wgpu refuse de reconfigurer la surface de la fenetre
//! (`Surface::configure`, a chaque redimensionnement) si un autre thread soumet
//! du travail au meme device a ce moment-la, et cette erreur arrete l'app. Les
//! textures ne se partagent pas entre devices : l'apercu recoit donc les memes
//! octets que le puits, par la lecture GPU, et l'interface les envoie dans sa
//! propre texture.
//!
//! Le rendu n'est jamais inverse : le miroir est un reglage d'affichage de
//! l'apercu, il n'existe pas ici.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::ui::{FpsMeter, FrameLimiter};
use eframe::egui_wgpu::wgpu;
use mcv_avatar::Pose;
use mcv_render::{Background, Readback, Renderer, MAX_BACKGROUND_DIM};
use mcv_skin::Skin;
use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::task::{Context, Poll, Waker};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Cadence maximale quand un puits est actif (camera virtuelle).
pub const SINK_MAX_FPS: u32 = 30;
/// Cadence par defaut, avant le premier `SetFps`.
pub const DEFAULT_FPS: u32 = 30;
/// Bornes de la cadence demandee.
const MAX_FPS: u32 = 240;
/// Bornes de la taille de sortie demandee par `Resize`.
pub const MIN_OUTPUT_DIM: u32 = 16;
pub const MAX_OUTPUT_DIM: u32 = 4096;
/// L'interface est consideree visible si elle a battu depuis moins longtemps.
pub const UI_HEARTBEAT_MAX_AGE: Duration = Duration::from_millis(250);
/// La boucle ne dort jamais plus longtemps (commande, battement, arret).
pub const MAX_WAIT: Duration = Duration::from_millis(100);
/// Attente entre deux interrogations du GPU quand une image est en cours de lecture.
const READBACK_POLL: Duration = Duration::from_millis(4);
/// Attente maximale de l'arret du thread.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
/// Commandes en attente au plus : au-dela, `send` refuse.
const COMMAND_QUEUE: usize = 64;
/// Attente maximale de la creation du device du thread de rendu.
const DEVICE_TIMEOUT: Duration = Duration::from_secs(10);

/// Source de la pose a dessiner, appelee sur le thread de rendu a chaque image.
/// Ne doit pas bloquer.
pub type PoseSource = Arc<dyn Fn() -> Pose + Send + Sync>;

/// Destinataire des images rendues (toujours a l'endroit, jamais inversees).
pub trait FrameSink: Send {
    /// `false` : aucune image n'est livree (et, fenetre masquee, aucun rendu
    /// ni lecture GPU n'a lieu).
    /// Appele a chaque tour de boucle du thread de rendu (au moins toutes les
    /// 100 ms) : le puits peut y tenir un battement de coeur.
    fn wants_frame(&mut self) -> bool;
    /// Image RGBA 8 bits (octets sRGB, lignes serrees, `width * height * 4`
    /// octets). Appele sur le thread de rendu : ne doit pas bloquer.
    fn frame(&mut self, rgba: &[u8], width: u32, height: u32);
}

pub enum RenderCommand {
    SetSkin(Skin),
    SetBackground(Background),
    Resize {
        width: u32,
        height: u32,
    },
    SetFps(u32),
    /// Branche ou retire le puits. L'ancien puits est detruit sur le thread de rendu.
    #[cfg_attr(not(test), allow(dead_code))]
    SetSink(Option<Box<dyn FrameSink>>),
    Shutdown,
}

/// Sortie courante du rendu : taille des images livrees, et compteur qui
/// augmente a chaque changement de taille.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputInfo {
    pub size: (u32, u32),
    pub generation: u64,
}

/// Image d'apercu (RGBA 8 bits, octets sRGB, lignes serrees), reutilisee d'une
/// trame a l'autre par l'interface.
#[derive(Debug, Default)]
pub struct PreviewImage {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WorkerStats {
    /// Cadence reelle du rendu (0 au repos).
    pub render_fps: f32,
    /// Images non lues du GPU (anneau plein, taille changee, mappage en echec).
    pub dropped_frames: u64,
    /// Images livrees au puits.
    pub frames_to_sink: u64,
    /// Images rendues depuis le demarrage.
    pub frames_rendered: u64,
    /// Puits retires apres une panique.
    pub sink_panics: u64,
}

/// Decision unique : rendre quand le puits veut des images (camera active) ou
/// quand l'interface a battu recemment (fenetre visible).
pub fn should_render(sink_wants: bool, ui_recent: bool) -> bool {
    sink_wants || ui_recent
}

/// Cadence effective : `fps` borne, et au plus `SINK_MAX_FPS` avec un puits actif.
pub fn effective_fps(fps: u32, sink_active: bool) -> u32 {
    let fps = fps.clamp(1, MAX_FPS);
    if sink_active {
        fps.min(SINK_MAX_FPS)
    } else {
        fps
    }
}

/// Vrai si le dernier battement de l'interface (`last`, `None` : jamais) date
/// de moins de `UI_HEARTBEAT_MAX_AGE` a l'instant `now` (meme horloge).
pub fn heartbeat_recent(now: Duration, last: Option<Duration>) -> bool {
    last.is_some_and(|last| now.saturating_sub(last) < UI_HEARTBEAT_MAX_AGE)
}

/// Cree le device reserve au thread de rendu, sur l'adaptateur de la fenetre.
/// `None` si l'adaptateur le refuse ou ne repond pas a temps.
pub fn dedicated_device(adapter: &wgpu::Adapter) -> Option<(wgpu::Device, wgpu::Queue)> {
    let descriptor = wgpu::DeviceDescriptor {
        label: Some("mcv render thread"),
        ..Default::default()
    };
    wait_ready(adapter.request_device(&descriptor), DEVICE_TIMEOUT)?.ok()
}

/// Attend un futur qui n'a pas besoin d'etre reveille (wgpu natif repond des le
/// premier appel), au plus `timeout`.
fn wait_ready<F: Future>(future: F, timeout: Duration) -> Option<F::Output> {
    let mut future = std::pin::pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    let deadline = Instant::now() + timeout;
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Derniere image d'apercu publiee par le thread de rendu.
#[derive(Default)]
struct PreviewSlot {
    image: PreviewImage,
    /// Pas encore reprise par l'interface.
    fresh: bool,
}

/// Etat partage entre le thread de rendu et l'interface. Les verrous ne sont
/// tenus que le temps d'une copie, jamais pendant un rendu ou une interrogation
/// du GPU.
struct Shared {
    output: Mutex<OutputInfo>,
    preview: Mutex<PreviewSlot>,
    epoch: Instant,
    /// Dernier battement de l'interface, en microsecondes depuis `epoch` plus 1 (0 : jamais).
    heartbeat: AtomicU64,
    stop: AtomicBool,
    render_fps: AtomicU32,
    dropped_frames: AtomicU64,
    frames_to_sink: AtomicU64,
    frames_rendered: AtomicU64,
    sink_panics: AtomicU64,
}

impl Shared {
    fn last_heartbeat(&self) -> Option<Duration> {
        match self.heartbeat.load(Ordering::Relaxed) {
            0 => None,
            micros => Some(Duration::from_micros(micros - 1)),
        }
    }

    /// Publie une image d'apercu sans jamais attendre l'interface : si elle
    /// tient le verrou, cette image est sautee. `true` si l'image est publiee.
    fn publish_preview(&self, rgba: &[u8], width: u32, height: u32) -> bool {
        let mut slot = match self.preview.try_lock() {
            Ok(slot) => slot,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return false,
        };
        // Pas d'allocation en regime etabli : les deux tampons echanges avec
        // l'interface ont deja la bonne capacite.
        slot.image.rgba.clear();
        slot.image.rgba.extend_from_slice(rgba);
        slot.image.width = width;
        slot.image.height = height;
        slot.fresh = true;
        true
    }
}

/// Etat du thread de rendu.
struct Worker {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    readback: Readback,
    sink: Option<Box<dyn FrameSink>>,
    fps: u32,
    limiter: FrameLimiter,
    meter: FpsMeter,
    frame: u64,
    pose: PoseSource,
    ctx: egui::Context,
    shared: Arc<Shared>,
}

impl Worker {
    fn run(mut self, commands: &Receiver<RenderCommand>) {
        let mut wait = Duration::ZERO;
        'outer: loop {
            match commands.recv_timeout(wait) {
                Ok(command) => {
                    if !self.handle(command) {
                        break;
                    }
                    // La file est bornee : cette vidange aussi.
                    loop {
                        match commands.try_recv() {
                            Ok(command) => {
                                if !self.handle(command) {
                                    break 'outer;
                                }
                            }
                            Err(TryRecvError::Empty) => break,
                            Err(TryRecvError::Disconnected) => break 'outer,
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if self.shared.stop.load(Ordering::Relaxed) {
                break;
            }
            wait = self.tick(Instant::now());
        }
        self.remove_sink();
    }

    /// Applique une commande. `false` : arret demande.
    fn handle(&mut self, command: RenderCommand) -> bool {
        match command {
            // Un skin ou un decor invalide est ignore par le rendu.
            RenderCommand::SetSkin(skin) => {
                let _ = self.renderer.set_skin(&self.device, &self.queue, &skin);
            }
            RenderCommand::SetBackground(background) => {
                let _ = self
                    .renderer
                    .set_background(&self.device, &self.queue, &background);
            }
            RenderCommand::Resize { width, height } => self.resize(width, height),
            RenderCommand::SetFps(fps) => self.fps = fps.clamp(1, MAX_FPS),
            RenderCommand::SetSink(sink) => {
                self.remove_sink();
                self.sink = sink;
            }
            RenderCommand::Shutdown => return false,
        }
        true
    }

    fn resize(&mut self, width: u32, height: u32) {
        let width = width.clamp(MIN_OUTPUT_DIM, MAX_OUTPUT_DIM);
        let height = height.clamp(MIN_OUTPUT_DIM, MAX_OUTPUT_DIM);
        let before = self.renderer.size();
        self.renderer.resize(&self.device, width, height);
        let size = self.renderer.size();
        if size == before {
            return;
        }
        // Les images en vol a l'ancienne taille sont abandonnees.
        self.readback.resize(&self.device, size.0, size.1);
        {
            let mut output = lock(&self.shared.output);
            output.size = size;
            output.generation = output.generation.wrapping_add(1);
        }
        self.publish_dropped();
    }

    /// Une iteration : rend si une image est due, livre les images lues, et
    /// renvoie l'attente avant la prochaine iteration (au plus `MAX_WAIT`).
    fn tick(&mut self, now: Instant) -> Duration {
        let sink_wants = self.sink_wants();
        let ui_recent = heartbeat_recent(
            now.saturating_duration_since(self.shared.epoch),
            self.shared.last_heartbeat(),
        );
        let mut wait = MAX_WAIT;
        if should_render(sink_wants, ui_recent) {
            let fps = effective_fps(self.fps, sink_wants);
            let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
            if self.limiter.due(now, interval) {
                self.render();
                self.meter.tick(now);
                self.shared
                    .render_fps
                    .store(self.meter.value().to_bits(), Ordering::Relaxed);
            }
            wait = wait.min(self.limiter.until_due(Instant::now()));
        } else {
            // Repos : aucun rendu, aucune lecture.
            self.limiter = FrameLimiter::default();
            self.meter = FpsMeter::new(now);
            self.shared
                .render_fps
                .store(0f32.to_bits(), Ordering::Relaxed);
        }
        self.deliver(sink_wants, ui_recent);
        if self.readback.pending() > 0 {
            wait = wait.min(READBACK_POLL);
        }
        wait
    }

    /// Dessine une image, jamais inversee, et lance sa lecture.
    fn render(&mut self) {
        let pose = (self.pose)();
        self.renderer
            .render(&self.device, &self.queue, &pose, false);
        self.frame = self.frame.wrapping_add(1);
        self.shared.frames_rendered.fetch_add(1, Ordering::Relaxed);
        // Anneau plein : l'image n'est pas lue (comptee dans `dropped_frames`).
        let _ = self.readback.submit(
            &self.device,
            &self.queue,
            self.renderer.output_texture(),
            self.frame,
        );
        self.publish_dropped();
    }

    /// Livre les images dont la lecture est terminee : au puits s'il en veut, a
    /// l'apercu si la fenetre est visible.
    fn deliver(&mut self, sink_wants: bool, ui_recent: bool) {
        if self.readback.pending() == 0 {
            return;
        }
        let shared = &self.shared;
        let mut sink = self.sink.as_mut().filter(|_| sink_wants);
        let mut delivered = 0u64;
        let mut panicked = false;
        let mut preview = false;
        self.readback
            .poll(&self.device, &mut |rgba, width, height, _frame| {
                if ui_recent && shared.publish_preview(rgba, width, height) {
                    preview = true;
                }
                if panicked {
                    return;
                }
                if let Some(sink) = sink.as_mut() {
                    // Une panique du puits ne doit pas arreter le rendu.
                    let call = catch_unwind(AssertUnwindSafe(|| sink.frame(rgba, width, height)));
                    if call.is_ok() {
                        delivered += 1;
                    } else {
                        panicked = true;
                    }
                }
            });
        self.shared
            .frames_to_sink
            .fetch_add(delivered, Ordering::Relaxed);
        self.publish_dropped();
        if preview {
            self.ctx.request_repaint();
        }
        if panicked {
            self.sink_panicked();
        }
    }

    fn sink_wants(&mut self) -> bool {
        let Some(sink) = self.sink.as_mut() else {
            return false;
        };
        match catch_unwind(AssertUnwindSafe(|| sink.wants_frame())) {
            Ok(wants) => wants,
            Err(_) => {
                self.sink_panicked();
                false
            }
        }
    }

    /// Un puits qui a panique est dans un etat inconnu : il est retire. L'app le
    /// voit dans `WorkerStats::sink_panics` et peut en brancher un nouveau.
    fn sink_panicked(&mut self) {
        self.shared.sink_panics.fetch_add(1, Ordering::Relaxed);
        self.remove_sink();
    }

    fn remove_sink(&mut self) {
        if let Some(sink) = self.sink.take() {
            let _ = catch_unwind(AssertUnwindSafe(move || drop(sink)));
        }
    }

    fn publish_dropped(&self) {
        self.shared
            .dropped_frames
            .store(self.readback.dropped_frames(), Ordering::Relaxed);
    }
}

/// Poignee du thread de rendu. `Drop` l'arrete (attente bornee a 2 s).
pub struct RenderWorker {
    commands: SyncSender<RenderCommand>,
    shared: Arc<Shared>,
    /// Limite de texture du device du rendu.
    max_texture_dim: u32,
    thread: Option<JoinHandle<()>>,
}

impl RenderWorker {
    /// Cree le rendu (decor et skin par defaut) et demarre le thread. `device`
    /// et `queue` doivent etre reserves a ce thread (`dedicated_device`), pas
    /// ceux d'egui. `size` est borne comme `RenderCommand::Resize`. `ctx` est
    /// reveille a chaque image d'apercu publiee. Si le thread ne demarre pas,
    /// `is_alive` renvoie `false` et aucune image n'est produite.
    pub fn spawn(
        device: wgpu::Device,
        queue: wgpu::Queue,
        size: (u32, u32),
        pose: PoseSource,
        ctx: egui::Context,
    ) -> Self {
        let width = size.0.clamp(MIN_OUTPUT_DIM, MAX_OUTPUT_DIM);
        let height = size.1.clamp(MIN_OUTPUT_DIM, MAX_OUTPUT_DIM);
        let max_texture_dim = device.limits().max_texture_dimension_2d;
        let renderer = Renderer::new(&device, &queue, width, height);
        let (width, height) = renderer.size();
        let readback = Readback::new(&device, width, height);
        let now = Instant::now();
        let shared = Arc::new(Shared {
            output: Mutex::new(OutputInfo {
                size: (width, height),
                generation: 0,
            }),
            preview: Mutex::new(PreviewSlot::default()),
            epoch: now,
            heartbeat: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            render_fps: AtomicU32::new(0f32.to_bits()),
            dropped_frames: AtomicU64::new(0),
            frames_to_sink: AtomicU64::new(0),
            frames_rendered: AtomicU64::new(0),
            sink_panics: AtomicU64::new(0),
        });
        let worker = Worker {
            device,
            queue,
            renderer,
            readback,
            sink: None,
            fps: DEFAULT_FPS,
            limiter: FrameLimiter::default(),
            meter: FpsMeter::new(now),
            frame: 0,
            pose,
            ctx,
            shared: Arc::clone(&shared),
        };
        let (commands, receiver) = mpsc::sync_channel(COMMAND_QUEUE);
        let thread = std::thread::Builder::new()
            .name("render".to_string())
            .spawn(move || worker.run(&receiver))
            .ok();
        RenderWorker {
            commands,
            shared,
            max_texture_dim,
            thread,
        }
    }

    /// Envoie une commande sans bloquer. `false` si elle n'a pas pu etre remise
    /// (file pleine ou thread arrete) : elle est alors detruite ici.
    pub fn send(&self, command: RenderCommand) -> bool {
        self.commands.try_send(command).is_ok()
    }

    /// Vrai si le rendu acceptera ce decor (memes regles que
    /// `Renderer::set_background`) : il est applique plus tard par le thread,
    /// l'interface doit savoir tout de suite s'il sera refuse.
    pub fn accepts_background(&self, background: &Background) -> bool {
        let max = self.max_texture_dim.min(MAX_BACKGROUND_DIM);
        let expected = u64::from(background.width) * u64::from(background.height) * 4;
        background.width != 0
            && background.height != 0
            && background.width <= max
            && background.height <= max
            && background.rgba.len() as u64 == expected
    }

    /// Taille courante des images livrees.
    // Lu par l'integration de la camera virtuelle (et par les tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn output(&self) -> OutputInfo {
        *lock(&self.shared.output)
    }

    /// Reprend la derniere image d'apercu si elle est nouvelle : son tampon est
    /// echange avec celui de `image` (aucune copie, aucune allocation). `false`
    /// si rien de nouveau, `image` est alors inchangee.
    pub fn take_preview(&self, image: &mut PreviewImage) -> bool {
        let mut slot = lock(&self.shared.preview);
        if !slot.fresh {
            return false;
        }
        std::mem::swap(&mut slot.image, image);
        slot.fresh = false;
        true
    }

    pub fn stats(&self) -> WorkerStats {
        let shared = &self.shared;
        WorkerStats {
            render_fps: f32::from_bits(shared.render_fps.load(Ordering::Relaxed)),
            dropped_frames: shared.dropped_frames.load(Ordering::Relaxed),
            frames_to_sink: shared.frames_to_sink.load(Ordering::Relaxed),
            frames_rendered: shared.frames_rendered.load(Ordering::Relaxed),
            sink_panics: shared.sink_panics.load(Ordering::Relaxed),
        }
    }

    /// A appeler a chaque trame de l'interface quand la fenetre est visible :
    /// le rendu et l'apercu continuent tant que le dernier battement est recent.
    pub fn ui_heartbeat(&self) {
        let micros = u64::try_from(self.shared.epoch.elapsed().as_micros()).unwrap_or(u64::MAX - 1);
        self.shared
            .heartbeat
            .store(micros.saturating_add(1), Ordering::Relaxed);
    }

    /// Vrai tant que le thread de rendu tourne.
    // Lu par l'integration de la camera virtuelle (et par les tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Arrete le thread et attend sa fin, au plus 2 s (au-dela il est detache).
    /// Sans effet au second appel.
    pub fn shutdown(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        // Le drapeau suffit (la boucle le lit au moins toutes les 100 ms) ; la
        // commande reveille le thread tout de suite si la file n'est pas pleine.
        self.shared.stop.store(true, Ordering::Relaxed);
        let _ = self.commands.try_send(RenderCommand::Shutdown);
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        while !thread.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        if thread.is_finished() {
            let _ = thread.join();
        }
    }
}

impl Drop for RenderWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    const W: u32 = 320;
    const H: u32 = 180;

    #[test]
    fn should_render_policy_table() {
        assert!(!should_render(false, false));
        assert!(should_render(true, false));
        assert!(should_render(false, true));
        assert!(should_render(true, true));
    }

    #[test]
    fn rate_is_capped_at_30_with_active_sink() {
        assert_eq!(effective_fps(60, true), 30);
        assert_eq!(effective_fps(30, true), 30);
        assert_eq!(effective_fps(15, true), 15);
        assert_eq!(effective_fps(60, false), 60);
        assert_eq!(effective_fps(15, false), 15);
        // Valeurs hors bornes : jamais 0, jamais demesure.
        assert_eq!(effective_fps(0, false), 1);
        assert_eq!(effective_fps(0, true), 1);
        assert_eq!(effective_fps(u32::MAX, false), MAX_FPS);
        assert_eq!(effective_fps(u32::MAX, true), 30);
    }

    #[test]
    fn heartbeat_age_policy_250ms() {
        let ms = Duration::from_millis;
        assert!(!heartbeat_recent(ms(0), None));
        assert!(!heartbeat_recent(ms(10_000), None));
        assert!(heartbeat_recent(ms(1000), Some(ms(1000))));
        assert!(heartbeat_recent(ms(1249), Some(ms(1000))));
        assert!(!heartbeat_recent(ms(1250), Some(ms(1000))));
        assert!(!heartbeat_recent(ms(5000), Some(ms(1000))));
        // Battement pose juste apres la lecture de l'horloge : recent.
        assert!(heartbeat_recent(ms(1000), Some(ms(1001))));
    }

    #[test]
    fn wait_ready_gives_up_after_the_timeout() {
        assert_eq!(
            wait_ready(std::future::ready(7), Duration::from_secs(1)),
            Some(7)
        );
        let start = Instant::now();
        assert_eq!(
            wait_ready(std::future::pending::<u8>(), Duration::from_millis(30)),
            None
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    // ---- Tests avec GPU (adaptateur materiel, sinon logiciel WARP) ------------

    static ADAPTER: OnceLock<Option<wgpu::Adapter>> = OnceLock::new();

    /// Un device par test, comme dans l'app (device reserve au thread de rendu).
    /// Sans adaptateur : echec en CI (variable `CI` definie), sinon le test est
    /// ignore.
    fn gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
        let gpu = ADAPTER
            .get_or_init(init_adapter)
            .as_ref()
            .and_then(dedicated_device);
        if gpu.is_none() {
            assert!(
                std::env::var_os("CI").is_none(),
                "no wgpu adapter available in CI: render worker tests must not be skipped"
            );
            println!("skipped: no adapter");
        }
        gpu
    }

    fn init_adapter() -> Option<wgpu::Adapter> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        for fallback in [false, true] {
            let options = wgpu::RequestAdapterOptions {
                force_fallback_adapter: fallback,
                ..Default::default()
            };
            let adapter = wait_ready(instance.request_adapter(&options), DEVICE_TIMEOUT);
            if let Some(Ok(adapter)) = adapter {
                // Un adaptateur qui refuse le device par defaut ne sert a rien.
                if dedicated_device(&adapter).is_some() {
                    return Some(adapter);
                }
            }
        }
        None
    }

    fn spawn_worker(device: wgpu::Device, queue: wgpu::Queue) -> RenderWorker {
        RenderWorker::spawn(
            device,
            queue,
            (W, H),
            Arc::new(|| Pose::NEUTRAL),
            egui::Context::default(),
        )
    }

    /// Attend que `done` soit vrai, au plus `timeout`.
    fn wait_until(timeout: Duration, mut done: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        done()
    }

    /// Derniere image recue par un puits de test.
    #[derive(Default)]
    struct Seen {
        frames: u64,
        last: Vec<u8>,
        size: (u32, u32),
        dropped: bool,
    }

    struct TestSink {
        seen: Arc<Mutex<Seen>>,
        wants: Arc<AtomicBool>,
        panic_on_frame: bool,
    }

    impl TestSink {
        fn new() -> (Box<Self>, Arc<Mutex<Seen>>) {
            let seen = Arc::new(Mutex::new(Seen::default()));
            let sink = TestSink {
                seen: Arc::clone(&seen),
                wants: Arc::new(AtomicBool::new(true)),
                panic_on_frame: false,
            };
            (Box::new(sink), seen)
        }
    }

    impl FrameSink for TestSink {
        fn wants_frame(&mut self) -> bool {
            self.wants.load(Ordering::Relaxed)
        }

        fn frame(&mut self, rgba: &[u8], width: u32, height: u32) {
            assert!(!self.panic_on_frame, "test sink panic");
            let mut seen = lock(&self.seen);
            seen.frames += 1;
            seen.last.clear();
            seen.last.extend_from_slice(rgba);
            seen.size = (width, height);
        }
    }

    impl Drop for TestSink {
        fn drop(&mut self) {
            lock(&self.seen).dropped = true;
        }
    }

    fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * width + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    /// Decor asymetrique : rouge a gauche, bleu a droite.
    fn red_blue_background() -> Background {
        Background {
            rgba: [[255u8, 0, 0, 255], [0, 0, 255, 255]].concat(),
            width: 2,
            height: 1,
        }
    }

    fn assert_red_left_blue_right(rgba: &[u8], width: u32) {
        let left = pixel(rgba, width, 4, 4);
        let right = pixel(rgba, width, width - 5, 4);
        assert!(left[0] > 200 && left[2] < 50, "left = {left:?}");
        assert!(right[2] > 200 && right[0] < 50, "right = {right:?}");
    }

    #[test]
    fn worker_renders_with_ui_hidden() {
        let Some((device, queue)) = gpu() else { return };
        let worker = spawn_worker(device, queue);
        let (sink, seen) = TestSink::new();
        assert!(worker.send(RenderCommand::SetSink(Some(sink))));
        // Aucun battement de l'interface : seul le puits demande des images.
        std::thread::sleep(Duration::from_secs(1));
        let frames = lock(&seen).frames;
        // Seuil bas : l adaptateur logiciel de la CI est lent.
        assert!(frames >= 5, "only {frames} frames in 1 s");
        // Jamais plus de 30 images par seconde vers le puits.
        assert!(frames <= 34, "{frames} frames in 1 s");
        let stats = worker.stats();
        assert!(stats.frames_to_sink >= frames);
        assert_eq!(lock(&seen).size, (W, H));
        assert_eq!(lock(&seen).last.len(), (W * H * 4) as usize);
        // Fenetre masquee : aucune image d'apercu n'est copiee.
        assert!(!worker.take_preview(&mut PreviewImage::default()));
    }

    #[test]
    fn worker_idles_when_nobody_needs_frames() {
        let Some((device, queue)) = gpu() else { return };
        let worker = spawn_worker(device, queue);
        std::thread::sleep(Duration::from_millis(500));
        let stats = worker.stats();
        assert_eq!(stats.frames_rendered, 0);
        assert_eq!(stats.frames_to_sink, 0);
        assert_eq!(stats.render_fps, 0.0);
        assert!(worker.is_alive());

        // Un puits qui ne veut pas d'image ne declenche ni rendu ni lecture.
        let (sink, seen) = TestSink::new();
        sink.wants.store(false, Ordering::Relaxed);
        assert!(worker.send(RenderCommand::SetSink(Some(sink))));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(worker.stats().frames_rendered, 0);
        assert_eq!(lock(&seen).frames, 0);
    }

    #[test]
    fn preview_follows_the_ui_heartbeat() {
        let Some((device, queue)) = gpu() else { return };
        let worker = spawn_worker(device, queue);
        assert!(worker.send(RenderCommand::SetFps(60)));
        assert!(worker.send(RenderCommand::SetBackground(red_blue_background())));
        // Un puits qui ne veut rien ne recoit rien, meme fenetre visible.
        let (sink, seen) = TestSink::new();
        sink.wants.store(false, Ordering::Relaxed);
        assert!(worker.send(RenderCommand::SetSink(Some(sink))));

        let mut image = PreviewImage::default();
        let mut previews = 0;
        let start = Instant::now();
        // Borne en temps large : l'adaptateur logiciel de la CI est lent. On
        // verifie que l'apercu suit le battement, pas une cadence precise.
        while previews < 5 && start.elapsed() < Duration::from_secs(10) {
            worker.ui_heartbeat();
            if worker.take_preview(&mut image) {
                previews += 1;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let rendered = worker.stats().frames_rendered;
        assert!(rendered >= 5, "only {rendered} frames in 10 s");
        assert!(previews >= 5, "only {previews} previews in 10 s");
        assert_eq!((image.width, image.height), (W, H));
        assert_eq!(image.rgba.len(), (W * H * 4) as usize);
        assert_red_left_blue_right(&image.rgba, W);
        assert_eq!(lock(&seen).frames, 0);
        assert_eq!(worker.stats().frames_to_sink, 0);

        // Plus de battement : le rendu s'arrete apres 250 ms.
        std::thread::sleep(Duration::from_millis(500));
        let settled = worker.stats().frames_rendered;
        while worker.take_preview(&mut image) {}
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(worker.stats().frames_rendered, settled);
        assert!(!worker.take_preview(&mut image));
    }

    #[test]
    fn output_is_never_mirrored() {
        let Some((device, queue)) = gpu() else { return };
        let worker = spawn_worker(device, queue);
        assert!(worker.send(RenderCommand::SetBackground(red_blue_background())));
        let (sink, seen) = TestSink::new();
        assert!(worker.send(RenderCommand::SetSink(Some(sink))));
        assert!(wait_until(Duration::from_secs(5), || lock(&seen).frames >= 3));
        // L'API du thread n'a aucun reglage de miroir : celui de l'apercu
        // (coordonnees UV a l'affichage) ne peut pas atteindre la sortie.
        let seen = lock(&seen);
        assert_red_left_blue_right(&seen.last, seen.size.0);
    }

    #[test]
    fn output_generation_increments_on_resize() {
        let Some((device, queue)) = gpu() else { return };
        let worker = spawn_worker(device, queue);
        assert_eq!(
            worker.output(),
            OutputInfo {
                size: (W, H),
                generation: 0
            }
        );
        let (sink, seen) = TestSink::new();
        assert!(worker.send(RenderCommand::SetSink(Some(sink))));

        assert!(worker.send(RenderCommand::Resize {
            width: 641,
            height: 359
        }));
        assert!(wait_until(Duration::from_secs(5), || {
            worker.output().generation != 0
        }));
        assert_eq!(
            worker.output(),
            OutputInfo {
                size: (641, 359),
                generation: 1
            }
        );
        // Le puits recoit des images a la nouvelle taille.
        assert!(wait_until(Duration::from_secs(5), || {
            lock(&seen).size == (641, 359)
        }));
        assert_eq!(lock(&seen).last.len(), 641 * 359 * 4);

        // Meme taille : rien ne change. Taille absurde : bornee.
        assert!(worker.send(RenderCommand::Resize {
            width: 641,
            height: 359
        }));
        assert!(worker.send(RenderCommand::Resize {
            width: 0,
            height: u32::MAX
        }));
        assert!(wait_until(Duration::from_secs(5), || {
            worker.output().generation == 2
        }));
        std::thread::sleep(Duration::from_millis(200));
        let third = worker.output();
        assert_eq!(third.generation, 2);
        assert_eq!(third.size, (MIN_OUTPUT_DIM, MAX_OUTPUT_DIM));
        assert!(worker.is_alive());
    }

    #[test]
    fn background_is_checked_before_it_is_sent() {
        let Some((device, queue)) = gpu() else { return };
        let worker = spawn_worker(device, queue);
        assert!(worker.accepts_background(&red_blue_background()));
        let mut wrong_len = red_blue_background();
        wrong_len.rgba.pop();
        assert!(!worker.accepts_background(&wrong_len));
        let empty = Background {
            rgba: Vec::new(),
            width: 0,
            height: 0,
        };
        assert!(!worker.accepts_background(&empty));
        let huge = Background {
            rgba: Vec::new(),
            width: MAX_BACKGROUND_DIM + 1,
            height: 1,
        };
        assert!(!worker.accepts_background(&huge));
    }

    #[test]
    fn drop_stops_the_thread_within_two_seconds() {
        let Some((device, queue)) = gpu() else { return };
        let worker = spawn_worker(device, queue);
        let (sink, seen) = TestSink::new();
        assert!(worker.send(RenderCommand::SetSink(Some(sink))));
        assert!(wait_until(Duration::from_secs(5), || lock(&seen).frames >= 1));
        let start = Instant::now();
        drop(worker);
        assert!(start.elapsed() < Duration::from_secs(2));
        // Le thread est termine : le puits a ete detruit.
        assert!(lock(&seen).dropped);

        // Au repos (attente de 100 ms au plus), l'arret est aussi rapide.
        let Some((device, queue)) = gpu() else { return };
        let mut idle = spawn_worker(device, queue);
        std::thread::sleep(Duration::from_millis(50));
        let start = Instant::now();
        idle.shutdown();
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(!idle.is_alive());
        assert!(!idle.send(RenderCommand::SetFps(30)));
    }

    #[test]
    fn sink_panic_does_not_kill_the_worker() {
        let Some((device, queue)) = gpu() else { return };
        let worker = spawn_worker(device, queue);
        let (mut bad, bad_seen) = TestSink::new();
        bad.panic_on_frame = true;
        assert!(worker.send(RenderCommand::SetSink(Some(bad))));
        assert!(wait_until(Duration::from_secs(5), || {
            worker.stats().sink_panics == 1
        }));
        // Le puits fautif est retire, le thread continue.
        assert!(wait_until(Duration::from_secs(5), || lock(&bad_seen).dropped));
        assert!(worker.is_alive());
        assert_eq!(lock(&bad_seen).frames, 0);

        let (good, seen) = TestSink::new();
        assert!(worker.send(RenderCommand::SetSink(Some(good))));
        assert!(wait_until(Duration::from_secs(5), || lock(&seen).frames >= 3));
        assert_eq!(worker.stats().sink_panics, 1);
    }
}

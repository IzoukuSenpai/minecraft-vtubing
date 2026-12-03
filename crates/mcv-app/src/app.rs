//! Application eframe : apercu du rendu (fait par le thread de rendu), chargements
//! en thread, sauvegarde.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::i18n::{t, Key};
use crate::link::FrameLink;
use crate::render_worker::{
    dedicated_device, PoseSource, PreviewImage, RenderCommand, RenderWorker,
};
use crate::settings::{is_safe_local_path, Settings};
use crate::skin_loader::{read_file_limited, spawn_load_file, spawn_resolve, SkinMessage};
use crate::tracker::{
    resolve_camera, CameraChoice, SlotState, TrackerConfig, TrackerHandle, TrackerSlot,
    TrackerSnapshot, TrackerStatus,
};
use crate::ui::{AppState, SkinRequest, UiAction};
use crate::vcam_ui::VcamAction;
use eframe::egui_wgpu::{self, wgpu};
use mcv_avatar::Pose;
use mcv_capture::CameraInfo;
use mcv_render::{decode_background, default_background, Background, RenderError};
use mcv_skin::SkinError;
use mcv_vcam_client::{VcamController, VcamError, VcamStatus, VirtualCameraBackend};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Intervalle de reveil de l'interface tant que la fenetre est visible : il
/// entretient le battement lu par le thread de rendu (qui, lui, reveille
/// l'interface a chaque image d'apercu).
const HEARTBEAT_INTERVAL: Duration = Duration::from_millis(100);

/// Taille maximale d'une image de decor lue (au-dela, elle est refusee).
const MAX_BACKGROUND_BYTES: usize = 64 * 1024 * 1024;

/// Resultat d'un chargement de decor : chemin, puis image ou motif de l'echec.
type BackgroundMessage = (PathBuf, Result<Background, Key>);

/// Lit et decode une image de decor. Le chemin est controle avant tout acces
/// disque, la lecture est bornee. L'erreur est un texte d'interface, sans detail
/// technique ni chemin.
pub(crate) fn load_background_file(path: &Path, max_bytes: usize) -> Result<Background, Key> {
    if !is_safe_local_path(path) {
        return Err(Key::BgPathRefused);
    }
    let bytes = read_file_limited(path, max_bytes).map_err(|e| match e {
        SkinError::TooLarge => Key::BgTooLarge,
        _ => Key::BgUnreadable,
    })?;
    decode_background(&bytes).map_err(|e| match e {
        RenderError::TooLarge(..) => Key::BgTooLarge,
        _ => Key::BgInvalid,
    })
}

/// Charge le decor dans un thread ; l'interface recoit le resultat par le canal.
fn spawn_background_load(path: PathBuf, ctx: egui::Context) -> Receiver<BackgroundMessage> {
    let (tx, rx) = mpsc::channel();
    // Si le thread ne demarre pas, le canal est deconnecte sans message.
    let _ = std::thread::Builder::new()
        .name("background-load".to_string())
        .spawn(move || {
            let result = load_background_file(&path, MAX_BACKGROUND_BYTES);
            let _ = tx.send((path, result));
            ctx.request_repaint();
        });
    rx
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reglages de suivi transmis au thread.
fn tracker_config(settings: &Settings) -> TrackerConfig {
    TrackerConfig {
        camera_index: settings.camera_index,
        smoothing: settings.smoothing,
        track_head: settings.track_head,
        track_arms: settings.track_arms,
    }
}

/// Dossier de l'exe : seul endroit d'ou `onnxruntime.dll` est chargee. Vide (donc refuse
/// par le chargeur, qui exige un chemin absolu) si l'exe est introuvable.
fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

/// Demarre le suivi (la vraie webcam, ou la source synthetique du test de fumee).
fn spawn_tracker(
    config: TrackerConfig,
    dll_dir: &Path,
    ctx: &egui::Context,
    smoke_mode: bool,
) -> TrackerHandle {
    #[cfg(feature = "smoke")]
    {
        if smoke_mode {
            return TrackerHandle::spawn_smoke(config, dll_dir.to_path_buf(), ctx.clone());
        }
    }
    let _ = smoke_mode;
    TrackerHandle::spawn(config, dll_dir.to_path_buf(), ctx.clone())
}

/// Liste les webcams dans un thread : l'enumeration Media Foundation peut etre lente.
fn spawn_camera_list(ctx: egui::Context) -> Receiver<Vec<CameraInfo>> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("camera-list".to_string())
        .spawn(move || {
            let cameras = mcv_capture::list_cameras().unwrap_or_default();
            let _ = tx.send(cameras);
            ctx.request_repaint();
        });
    rx
}

/// Camera virtuelle factice : test de fumee (CI) et systemes autres que Windows.
/// Ne touche jamais `MFCreateVirtualCamera` ; l'interface affiche "non geree".
struct NoCamera;

impl VirtualCameraBackend for NoCamera {
    fn is_supported(&self) -> bool {
        false
    }
    fn is_installed(&self) -> bool {
        false
    }
    fn start(&mut self) -> Result<(), VcamError> {
        Err(VcamError::Hresult(mcv_vcam_client::hresult::E_FAIL))
    }
    fn stop(&mut self) {}
    fn remove_stale(&mut self) {}
}

/// Le vrai backend Media Foundation n'est utilise que hors test de fumee.
fn use_real_camera(smoke_mode: bool) -> bool {
    cfg!(windows) && !smoke_mode
}

/// Controleur de la camera virtuelle (thread dedie, jamais d'appel bloquant
/// depuis l'interface). `wake` reveille l'interface a chaque changement d'etat.
fn spawn_vcam(smoke_mode: bool, ctx: &egui::Context) -> VcamController {
    let ctx = ctx.clone();
    let wake: Box<dyn Fn() + Send> = Box::new(move || ctx.request_repaint());
    #[cfg(windows)]
    {
        if use_real_camera(smoke_mode) {
            return VcamController::spawn(mcv_vcam_client::MfBackend::new(), wake);
        }
    }
    let _ = smoke_mode;
    VcamController::spawn(NoCamera, wake)
}

/// Lien vers la section partagee de la camera et son puits d'images. Hors
/// Windows et en test de fumee, l'ouverture echoue toujours (rien n'est ecrit).
fn frame_link(smoke_mode: bool) -> (FrameLink, Box<dyn crate::render_worker::FrameSink>) {
    #[cfg(windows)]
    {
        if use_real_camera(smoke_mode) {
            return FrameLink::new(crate::link::VerifiedOpener);
        }
    }
    let _ = smoke_mode;
    FrameLink::new(crate::link::NoSection)
}

/// Source de pose du thread de rendu : le lecteur du suivi quand il tourne
/// (independant de l'interface), sinon la pose posee par l'interface.
struct PoseLink {
    fallback: Pose,
    live: Option<PoseSource>,
}

/// Apercu : texture `Rgba8Unorm` sur le device d'egui, remplie avec les octets
/// (deja sRGB) lus du rendu par son thread. Le rendu a son propre device : rien
/// n'est soumis au device d'egui depuis un autre thread.
#[derive(Default)]
struct PreviewTexture {
    /// Tampon echange avec le thread de rendu (aucune allocation par image).
    image: PreviewImage,
    texture: Option<(wgpu::Texture, egui::TextureId)>,
}

impl PreviewTexture {
    /// `None` tant qu'aucune image n'est arrivee.
    fn id(&self) -> Option<egui::TextureId> {
        self.texture.as_ref().map(|(_, id)| *id)
    }

    /// Reprend la derniere image du thread de rendu, s'il y en a une nouvelle,
    /// et l'envoie dans la texture (recreee si la taille a change, sous le
    /// meme identifiant egui).
    fn refresh(&mut self, rs: &egui_wgpu::RenderState, worker: &RenderWorker) {
        if !worker.take_preview(&mut self.image) {
            return;
        }
        let (width, height) = (self.image.width, self.image.height);
        let max = rs.device.limits().max_texture_dimension_2d;
        let expected = u64::from(width) * u64::from(height) * 4;
        if width == 0
            || height == 0
            || width > max
            || height > max
            || self.image.rgba.len() as u64 != expected
        {
            return;
        }
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let reusable = self
            .texture
            .as_ref()
            .is_some_and(|(texture, _)| texture.size() == extent);
        if !reusable {
            let texture = rs.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("mcv preview"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                // Octets affiches tels quels : aucune conversion sRGB.
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let id = match self.texture.take() {
                Some((_, id)) => {
                    rs.renderer.write().update_egui_texture_from_wgpu_texture(
                        &rs.device,
                        &view,
                        wgpu::FilterMode::Linear,
                        id,
                    );
                    id
                }
                None => rs.renderer.write().register_native_texture(
                    &rs.device,
                    &view,
                    wgpu::FilterMode::Linear,
                ),
            };
            self.texture = Some((texture, id));
        }
        if let Some((texture, _)) = &self.texture {
            rs.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &self.image.rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(height),
                },
                extent,
            );
        }
    }
}

/// Ouvre la page Confidentialite > Camera de Windows (chaine fixe, hors du
/// thread d'interface).
fn open_privacy_settings() {
    #[cfg(windows)]
    mcv_vcam_client::open_privacy_settings(|_| {});
}

pub struct McvApp {
    state: AppState,
    render_state: egui_wgpu::RenderState,
    /// Le rendu vit dans son thread : l'interface n'en garde que l'apercu.
    worker: RenderWorker,
    preview: PreviewTexture,
    /// Pose lue par le thread de rendu a chaque image (verrou tenu le temps d'une copie).
    pose: Arc<Mutex<PoseLink>>,
    /// Camera virtuelle : cycle de vie cote Windows, et lien vers sa section partagee.
    vcam: VcamController,
    link: FrameLink,
    /// Cadence transmise au thread de rendu.
    sent_fps: Option<u32>,
    skin_rx: Option<Receiver<SkinMessage>>,
    background_rx: Option<Receiver<BackgroundMessage>>,
    camera_rx: Option<Receiver<Vec<CameraInfo>>>,
    slot: TrackerSlot,
    tracker_config: Option<TrackerConfig>,
    /// La premiere enumeration des webcams est terminee.
    cameras_known: bool,
    /// Test de fumee : pas d'enumeration, source synthetique, suivi active d'office.
    smoke_mode: bool,
    snapshot: TrackerSnapshot,
    dll_dir: PathBuf,
    settings_path: Option<PathBuf>,
    #[cfg(feature = "smoke")]
    smoke: Option<crate::smoke::Smoke>,
}

impl McvApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        settings: Settings,
        settings_path: Option<PathBuf>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let render_state = cc
            .wgpu_render_state
            .clone()
            .ok_or("wgpu render state unavailable")?;
        let pose = Arc::new(Mutex::new(PoseLink {
            fallback: Pose::NEUTRAL,
            live: None,
        }));
        let pose_source: PoseSource = {
            let pose = Arc::clone(&pose);
            Arc::new(move || {
                // Le lecteur est clone hors du verrou du suivi : jamais deux verrous a la fois.
                let (live, fallback) = {
                    let link = lock(&pose);
                    (link.live.clone(), link.fallback)
                };
                live.map_or(fallback, |read| read())
            })
        };
        // Le thread de rendu a son propre device, sur l'adaptateur de la fenetre :
        // wgpu refuse de reconfigurer la surface (redimensionnement) pendant
        // qu'un autre thread soumet du travail au meme device.
        let (device, queue) =
            dedicated_device(&render_state.adapter).ok_or("render device unavailable")?;
        let worker = RenderWorker::spawn(
            device,
            queue,
            (settings.output_width, settings.output_height),
            pose_source,
            cc.egui_ctx.clone(),
        );
        #[cfg(feature = "smoke")]
        let smoke = {
            let info = render_state.adapter.get_info();
            crate::smoke::Smoke::from_env(format!("{} ({:?})", info.name, info.backend))
        };
        #[cfg(feature = "smoke")]
        let smoke_mode = smoke.is_some();
        #[cfg(not(feature = "smoke"))]
        let smoke_mode = false;
        // Le puits ne recoit que le rendu synthetique ; il reste inactif tant que la
        // camera n'est pas demarree.
        let (link, sink) = frame_link(smoke_mode);
        let _ = worker.send(RenderCommand::SetSink(Some(sink)));
        let vcam = spawn_vcam(smoke_mode, &cc.egui_ctx);
        // Reste d'une session precedente (plantage) : retrait preventif, asynchrone.
        vcam.cleanup_stale();
        if settings.vcam_autostart && use_real_camera(smoke_mode) {
            vcam.start();
        }
        let mut app = McvApp {
            state: AppState::new(settings),
            render_state,
            worker,
            preview: PreviewTexture::default(),
            pose,
            vcam,
            link,
            sent_fps: None,
            skin_rx: None,
            background_rx: None,
            camera_rx: None,
            slot: TrackerSlot::default(),
            tracker_config: None,
            cameras_known: false,
            smoke_mode: false,
            snapshot: TrackerSnapshot::off(),
            dll_dir: exe_dir(),
            settings_path,
            #[cfg(feature = "smoke")]
            smoke,
        };

        // Pas de webcam sur la CI : le test de fumee n'enumere rien.
        #[cfg(feature = "smoke")]
        let list_cameras = app.smoke.is_none();
        #[cfg(not(feature = "smoke"))]
        let list_cameras = true;
        if list_cameras {
            app.camera_rx = Some(spawn_camera_list(cc.egui_ctx.clone()));
        }
        #[cfg(feature = "smoke")]
        {
            if app.smoke.is_some() {
                // Le suivi est desactive par defaut : le test de fumee l'active explicitement.
                app.state.settings.tracking_enabled = true;
                app.smoke_mode = true;
            }
        }

        let request = app.state.startup_skin_request();
        app.start_skin_load(request, &cc.egui_ctx);
        if let Some(path) = app.state.settings.background.clone() {
            app.start_background_load(path, &cc.egui_ctx);
        }
        Ok(app)
    }

    fn start_skin_load(&mut self, request: SkinRequest, ctx: &egui::Context) {
        self.state.begin_skin_load(&request);
        let settings = Settings {
            skin_username: request.username,
            skin_file: request.file,
            ..self.state.settings.clone()
        };
        // Remplace un chargement en cours : l'ancien thread s'arrete de lui-meme.
        self.skin_rx = Some(spawn_resolve(settings, ctx.clone()));
    }

    /// Fichier choisi par l'utilisateur : ce fichier seul, sans repli sur le
    /// cache ni le reseau.
    fn start_file_load(&mut self, request: SkinRequest, ctx: &egui::Context) {
        let Some(path) = request.file.clone() else {
            return self.start_skin_load(request, ctx);
        };
        self.state.begin_skin_load(&request);
        self.skin_rx = Some(spawn_load_file(path, ctx.clone()));
    }

    fn start_background_load(&mut self, path: PathBuf, ctx: &egui::Context) {
        if let Some(path) = self.state.request_background(path) {
            self.background_rx = Some(spawn_background_load(path, ctx.clone()));
        }
    }

    fn poll_skin(&mut self) {
        let mut results = Vec::new();
        let mut closed = false;
        if let Some(rx) = &self.skin_rx {
            loop {
                match rx.try_recv() {
                    Ok(resolved) => results.push(resolved),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        closed = true;
                        break;
                    }
                }
            }
        }
        if closed {
            self.skin_rx = None;
            if results.is_empty() {
                // Le thread s'est arrete sans resultat (panique) : message visible.
                self.state.skin_worker_gone();
            }
        }
        for message in results {
            match message {
                SkinMessage::Resolved(resolved) => {
                    if self.state.on_skin_resolved(&resolved) {
                        // Le decodeur garantit 64x64 RGBA : le rendu ne le refuse pas.
                        let _ = self.worker.send(RenderCommand::SetSkin(resolved.skin));
                    }
                }
                SkinMessage::FileRejected(warning) => self.state.skin_file_rejected(warning),
            }
        }
    }

    fn poll_background(&mut self) {
        let mut results = Vec::new();
        let mut closed = false;
        if let Some(rx) = &self.background_rx {
            loop {
                match rx.try_recv() {
                    Ok(message) => results.push(message),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        closed = true;
                        break;
                    }
                }
            }
        }
        if closed {
            self.background_rx = None;
            if results.is_empty() {
                self.state.background_worker_gone();
            }
        }
        for (path, result) in results {
            match result {
                Ok(background) => {
                    let applied = self.worker.accepts_background(&background)
                        && self.worker.send(RenderCommand::SetBackground(background));
                    self.state.background_applied(path, applied);
                }
                Err(reason) => self.state.background_failed(reason),
            }
        }
    }

    fn poll_cameras(&mut self) {
        if let Some(rx) = &self.camera_rx {
            match rx.try_recv() {
                Ok(cameras) => {
                    self.state.set_cameras(cameras);
                    self.camera_rx = None;
                    self.cameras_known = true;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.camera_rx = None;
                    self.cameras_known = true;
                }
            }
        }
        self.state.set_cameras_loading(self.camera_rx.is_some());
    }

    /// Demarre ou arrete le suivi, transmet les reglages au thread et recupere la derniere
    /// pose. Le suivi ne demarre que sur demande explicite (reglage), seulement quand la
    /// webcam memorisee est retrouvee par son nom (jamais une autre a sa place), et jamais
    /// tant que l'arret precedent n'est pas termine. La webcam est liberee des la
    /// desactivation (des que le pilote rend la main).
    fn sync_tracker(&mut self, ctx: &egui::Context) {
        let enabled = self.state.settings.tracking_enabled;
        let list_known = self.cameras_known || self.smoke_mode;
        let choice = if self.smoke_mode {
            Some(CameraChoice::Index(self.state.settings.camera_index))
        } else if list_known {
            Some(resolve_camera(
                self.state.cameras(),
                self.state.settings.camera_index,
                self.state.settings.camera_name.as_deref(),
            ))
        } else {
            None
        };
        let mut config = tracker_config(&self.state.settings);
        if let Some(CameraChoice::Index(index)) = choice {
            config.camera_index = index;
            // Le nom prime : indice et nom des reglages suivent la webcam retrouvee.
            let name = self
                .state
                .cameras()
                .iter()
                .find(|c| c.index == index)
                .map(|c| c.name.clone());
            if let (Some(name), false) = (name, self.smoke_mode) {
                self.state.adopt_camera(index, &name);
            }
        }
        let wanted = enabled && matches!(choice, Some(CameraChoice::Index(_)));

        let (dll_dir, smoke_mode) = (&self.dll_dir, self.smoke_mode);
        let slot_state = self
            .slot
            .sync(wanted, || spawn_tracker(config, dll_dir, ctx, smoke_mode));

        match self.slot.active() {
            Some(tracker) => {
                if self.tracker_config != Some(config) {
                    tracker.set_config(config);
                }
                if self.tracker_config.is_none() {
                    // Nouveau suivi : le thread de rendu lit sa pose directement.
                    lock(&self.pose).live = Some(tracker.pose_reader());
                }
                self.tracker_config = Some(config);
                self.snapshot = tracker.snapshot();
            }
            None => {
                if self.tracker_config.is_some() {
                    lock(&self.pose).live = None;
                }
                self.tracker_config = None;
                self.snapshot = TrackerSnapshot::off();
            }
        }
        let status = if slot_state == SlotState::Stopping {
            TrackerStatus::Stopping
        } else if !enabled {
            TrackerStatus::Off
        } else if !list_known {
            TrackerStatus::Starting
        } else if choice == Some(CameraChoice::NotFound) {
            TrackerStatus::CameraNotFound
        } else {
            self.snapshot.status
        };
        self.snapshot.status = status;
        // Pose::NEUTRAL quand le suivi est coupe (le snapshot "off" la porte).
        lock(&self.pose).fallback = self.snapshot.pose;
        self.state
            .set_tracker(self.snapshot.status, self.snapshot.keypoints);
    }

    fn handle(&mut self, action: UiAction, ctx: &egui::Context) {
        let lang = self.state.language();
        match action {
            UiAction::LoadSkin(request) => self.start_skin_load(request, ctx),
            UiAction::PickSkinFile => {
                let picked = rfd::FileDialog::new()
                    .add_filter(t(lang, Key::FileDialogPng), &["png"])
                    .pick_file();
                if let Some(request) = picked.and_then(|p| self.state.skin_file_chosen(p)) {
                    self.start_file_load(request, ctx);
                }
            }
            UiAction::PickBackground => {
                let picked = rfd::FileDialog::new()
                    .add_filter(t(lang, Key::FileDialogImages), &["png", "jpg", "jpeg"])
                    .pick_file();
                if let Some(path) = picked {
                    self.start_background_load(path, ctx);
                }
            }
            UiAction::DefaultBackground => {
                // Le decor par defaut est toujours valide.
                let _ = self
                    .worker
                    .send(RenderCommand::SetBackground(default_background()));
                self.background_rx = None;
                self.state.background_reset();
            }
            UiAction::RefreshCameras => {
                // Une seule enumeration a la fois.
                if self.camera_rx.is_none() {
                    self.camera_rx = Some(spawn_camera_list(ctx.clone()));
                }
            }
            UiAction::Recenter => {
                if let Some(tracker) = self.slot.active() {
                    tracker.recenter();
                }
            }
            UiAction::Vcam(action) => match action {
                VcamAction::Start => self.vcam.start(),
                VcamAction::Stop => {
                    self.link.set_enabled(false);
                    self.vcam.stop();
                }
                VcamAction::SetPaused(paused) => self.link.set_paused(paused),
                VcamAction::OpenPrivacySettings => open_privacy_settings(),
            },
            UiAction::ResizeOutput { width, height } => {
                // Les images suivantes arrivent a la nouvelle taille : `sync_preview`
                // recree alors la texture de l'apercu.
                let _ = self.worker.send(RenderCommand::Resize { width, height });
            }
        }
    }

    /// Sauvegarde des reglages (au plus une fois par seconde) et reveil pour la
    /// derniere ecriture en attente.
    fn persist(&mut self, now: Instant, ctx: &egui::Context) {
        if let Some(settings) = self.state.save_due(now) {
            self.write_settings(&settings);
        }
        if let Some(wait) = self.state.save_wait(now) {
            ctx.request_repaint_after(wait.max(Duration::from_millis(10)));
        }
    }

    fn write_settings(&self, settings: &Settings) {
        if let Some(path) = &self.settings_path {
            // Un echec d'ecriture ne doit pas gener l'utilisation.
            let _ = settings.save(path);
        }
    }

    /// Etat de la camera virtuelle : le lien n'ecrit dans la section que lorsque
    /// Windows a reellement demarre la camera.
    fn sync_vcam(&mut self) {
        let status = self.vcam.status();
        self.link.set_enabled(status == VcamStatus::Started);
        self.state.vcam.link = self.link.status();
        self.state.vcam.status = status;
    }

    /// Tient l'apercu a jour : cadence transmise au thread de rendu, derniere
    /// image envoyee dans la texture, battement "fenetre visible".
    fn sync_preview(&mut self, ctx: &egui::Context) {
        let fps = self.state.settings.fps.max(1);
        if self.sent_fps != Some(fps) && self.worker.send(RenderCommand::SetFps(fps)) {
            self.sent_fps = Some(fps);
        }
        self.preview.refresh(&self.render_state, &self.worker);
        let stats = self.worker.stats();
        self.state.preview_fps = stats.render_fps;
        #[cfg(feature = "smoke")]
        {
            if let Some(smoke) = self.smoke.as_mut() {
                smoke.set_frames(stats.frames_rendered);
            }
        }
        // Fenetre reduite ou masquee : pas de battement, donc ni rendu ni copie
        // pour l'apercu (le thread ne rend alors que si un puits veut des images).
        if ctx.input(|i| i.viewport().visible()) == Some(false) {
            return;
        }
        self.worker.ui_heartbeat();
        ctx.request_repaint_after(HEARTBEAT_INTERVAL);
    }
}

impl eframe::App for McvApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        self.poll_skin();
        self.poll_background();
        self.poll_cameras();
        self.sync_tracker(&ctx);
        self.sync_vcam();
        self.sync_preview(&ctx);

        let preview = self.preview.id();
        for action in self.state.show(ui, preview) {
            self.handle(action, &ctx);
        }
        self.persist(now, &ctx);

        #[cfg(feature = "smoke")]
        {
            if let Some(smoke) = self.smoke.as_mut() {
                smoke.step(
                    &ctx,
                    self.state.skin_summary(),
                    self.state.preview_fps,
                    &self.snapshot,
                );
            }
        }
    }

    fn on_exit(&mut self) {
        // Camera virtuelle : plus aucune image, puis retrait (le `Drop` du controleur
        // attend au plus 3 s). Un plantage la fait disparaitre de lui-meme (duree de
        // vie Session).
        self.link.set_enabled(false);
        self.vcam.stop();
        // Libere la webcam avant de quitter (attente bornee a 2 s).
        self.slot.shutdown();
        // Arrete le thread de rendu (attente bornee a 2 s).
        self.worker.shutdown();
        if let Some(settings) = self.state.save_flush() {
            self.write_settings(&settings);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn smoke_mode_never_uses_the_real_backend() {
        assert!(!use_real_camera(true));
        assert_eq!(use_real_camera(false), cfg!(windows));
        // Le backend factice ne demarre jamais rien.
        let mut none = NoCamera;
        assert!(!none.is_supported() && !none.is_installed());
        assert!(none.start().is_err());
    }

    fn png_bytes() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 3, image::Rgba([10, 20, 30, 255]));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn background_loader_maps_every_error_to_a_text() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("decor.png");
        std::fs::write(&good, png_bytes()).unwrap();
        let bg = load_background_file(&good, MAX_BACKGROUND_BYTES).unwrap();
        assert_eq!((bg.width, bg.height), (4, 3));

        assert_eq!(
            load_background_file(&good, 10).unwrap_err(),
            Key::BgTooLarge
        );
        let garbage = dir.path().join("pas_une_image.png");
        std::fs::write(&garbage, b"ceci n'est pas une image").unwrap();
        assert_eq!(
            load_background_file(&garbage, MAX_BACKGROUND_BYTES).unwrap_err(),
            Key::BgInvalid
        );
        assert_eq!(
            load_background_file(&dir.path().join("absent.png"), MAX_BACKGROUND_BYTES).unwrap_err(),
            Key::BgUnreadable
        );
        assert_eq!(
            load_background_file(
                Path::new(r"\\serveur\partage\decor.png"),
                MAX_BACKGROUND_BYTES
            )
            .unwrap_err(),
            Key::BgPathRefused
        );
    }
}

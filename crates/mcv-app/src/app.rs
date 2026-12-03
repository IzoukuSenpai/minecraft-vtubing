//! Application eframe : rendu de l'apercu, chargements en thread, sauvegarde.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::i18n::{t, Key};
use crate::settings::{is_safe_local_path, Settings};
use crate::skin_loader::{read_file_limited, spawn_load_file, spawn_resolve, SkinMessage};
use crate::tracker::{
    resolve_camera, CameraChoice, SlotState, TrackerConfig, TrackerHandle, TrackerSlot,
    TrackerSnapshot, TrackerStatus,
};
use crate::ui::{AppState, FpsMeter, FrameLimiter, SkinRequest, UiAction};
use eframe::egui_wgpu::{self, wgpu};
use mcv_capture::CameraInfo;
use mcv_render::{decode_background, default_background, Background, RenderError, Renderer};
use mcv_skin::SkinError;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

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

/// Identifiant egui de l'apercu : egui lit directement la vue `Rgba8Unorm` de la
/// texture de sortie du rendu (memes octets, aucune conversion sRGB, aucune copie).
struct PreviewTexture {
    id: egui::TextureId,
}

impl PreviewTexture {
    fn new(rs: &egui_wgpu::RenderState, view: &wgpu::TextureView) -> Self {
        let id =
            rs.renderer
                .write()
                .register_native_texture(&rs.device, view, wgpu::FilterMode::Linear);
        PreviewTexture { id }
    }

    /// Nouvelle vue (apres un redimensionnement) sous le meme identifiant egui.
    fn update(&self, rs: &egui_wgpu::RenderState, view: &wgpu::TextureView) {
        rs.renderer.write().update_egui_texture_from_wgpu_texture(
            &rs.device,
            view,
            wgpu::FilterMode::Linear,
            self.id,
        );
    }
}

pub struct McvApp {
    state: AppState,
    render_state: egui_wgpu::RenderState,
    renderer: Renderer,
    preview: PreviewTexture,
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
    limiter: FrameLimiter,
    fps: FpsMeter,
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
        let renderer = Renderer::new(
            &render_state.device,
            &render_state.queue,
            settings.output_width,
            settings.output_height,
        );
        let preview = PreviewTexture::new(&render_state, renderer.output_view_unorm());
        let now = Instant::now();
        #[cfg(feature = "smoke")]
        let smoke = {
            let info = render_state.adapter.get_info();
            crate::smoke::Smoke::from_env(format!("{} ({:?})", info.name, info.backend))
        };
        let mut app = McvApp {
            state: AppState::new(settings),
            render_state,
            renderer,
            preview,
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
            limiter: FrameLimiter::default(),
            fps: FpsMeter::new(now),
            #[cfg(feature = "smoke")]
            smoke,
        };
        app.draw_preview(now);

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

    /// Rend une image dans la texture de sortie, que egui affiche directement.
    fn draw_preview(&mut self, now: Instant) {
        let rs = &self.render_state;
        // Pose::NEUTRAL quand le suivi est coupe (le snapshot "off" la porte).
        let pose = self.snapshot.pose;
        // Jamais de miroir dans la texture : elle alimentera aussi la camera
        // virtuelle. Le reglage ne s'applique qu'a l'affichage de l'apercu.
        self.renderer.render(&rs.device, &rs.queue, &pose, false);
        self.fps.tick(now);
        self.state.preview_fps = self.fps.value();
        #[cfg(feature = "smoke")]
        {
            if let Some(smoke) = self.smoke.as_mut() {
                smoke.frame_rendered();
            }
        }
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
                        let rs = &self.render_state;
                        // Le decodeur garantit 64x64 RGBA : le refus n'arrive pas.
                        let _ = self
                            .renderer
                            .set_skin(&rs.device, &rs.queue, &resolved.skin);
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
                    let rs = &self.render_state;
                    let applied = self
                        .renderer
                        .set_background(&rs.device, &rs.queue, &background);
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
                self.tracker_config = Some(config);
                self.snapshot = tracker.snapshot();
            }
            None => {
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
                let rs = &self.render_state;
                // Le decor par defaut est toujours valide.
                let _ = self
                    .renderer
                    .set_background(&rs.device, &rs.queue, &default_background());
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
            UiAction::ResizeOutput { width, height } => {
                self.renderer
                    .resize(&self.render_state.device, width, height);
                self.preview
                    .update(&self.render_state, self.renderer.output_view_unorm());
                // Evite une image de texture non initialisee.
                self.draw_preview(Instant::now());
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

    /// Rend l'apercu si une image est due, et programme la suivante.
    fn render_if_due(&mut self, ctx: &egui::Context, now: Instant) {
        // Fenetre reduite ou masquee : aucun rendu.
        if ctx.input(|i| i.viewport().visible()) == Some(false) {
            return;
        }
        let fps = self.state.settings.fps.max(1);
        let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
        if self.limiter.due(now, interval) {
            self.draw_preview(now);
        }
        let wait = self.limiter.until_due(Instant::now());
        ctx.request_repaint_after(wait.max(Duration::from_millis(1)));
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
        self.render_if_due(&ctx, now);

        let preview = Some(self.preview.id);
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
        // Libere la webcam avant de quitter (attente bornee a 2 s).
        self.slot.shutdown();
        if let Some(settings) = self.state.save_flush() {
            self.write_settings(&settings);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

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

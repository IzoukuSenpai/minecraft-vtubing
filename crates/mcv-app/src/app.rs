//! Application eframe : rendu de l'apercu, chargements en thread, sauvegarde.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::i18n::{t, Key};
use crate::settings::{is_safe_local_path, Settings};
use crate::skin_loader::{read_file_limited, spawn_resolve, ResolvedSkin};
use crate::ui::{AppState, FpsMeter, FrameLimiter, SkinRequest, UiAction, TEST_POSE_AVAILABLE};
use eframe::egui_wgpu::{self, wgpu};
use mcv_avatar::{ArmPose, Pose};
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

/// Pose qui oscille, pour verifier les articulations sans suivi du visage.
fn test_pose(seconds: f32) -> Pose {
    let wave = (seconds * 2.0).sin();
    Pose {
        head_yaw: 0.5 * wave,
        right_arm: ArmPose {
            pitch: -1.6,
            roll: 0.0,
            elbow: 1.0 + 0.4 * wave,
        },
        ..Pose::NEUTRAL
    }
}

fn create_preview_texture(device: &wgpu::Device, (width, height): (u32, u32)) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mcv preview"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        // egui attend des textures non sRGB : la sortie du rendu (sRGB) est copiee
        // octet pour octet dans cette texture, sans conversion.
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn copy_info(texture: &wgpu::Texture) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        texture,
        mip_level: 0,
        origin: wgpu::Origin3d::ZERO,
        aspect: wgpu::TextureAspect::All,
    }
}

/// Texture affichee par egui : copie de la sortie du rendu.
struct PreviewTexture {
    texture: wgpu::Texture,
    id: egui::TextureId,
    size: (u32, u32),
}

impl PreviewTexture {
    fn new(rs: &egui_wgpu::RenderState, size: (u32, u32)) -> Self {
        let texture = create_preview_texture(&rs.device, size);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let id = rs.renderer.write().register_native_texture(
            &rs.device,
            &view,
            wgpu::FilterMode::Linear,
        );
        PreviewTexture { texture, id, size }
    }

    /// Nouvelle taille : nouvelle texture, enregistree sous le meme identifiant
    /// egui (l'ancienne est liberee quand egui lache son groupe de liaison).
    fn resize(&mut self, rs: &egui_wgpu::RenderState, size: (u32, u32)) {
        if size == self.size {
            return;
        }
        self.texture = create_preview_texture(&rs.device, size);
        self.size = size;
        let view = self
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        rs.renderer.write().update_egui_texture_from_wgpu_texture(
            &rs.device,
            &view,
            wgpu::FilterMode::Linear,
            self.id,
        );
    }

    fn copy_from(&self, rs: &egui_wgpu::RenderState, source: &wgpu::Texture) {
        let mut encoder = rs
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("mcv preview copy"),
            });
        encoder.copy_texture_to_texture(
            copy_info(source),
            copy_info(&self.texture),
            wgpu::Extent3d {
                width: self.size.0,
                height: self.size.1,
                depth_or_array_layers: 1,
            },
        );
        rs.queue.submit(Some(encoder.finish()));
    }
}

pub struct McvApp {
    state: AppState,
    render_state: egui_wgpu::RenderState,
    renderer: Renderer,
    preview: PreviewTexture,
    skin_rx: Option<Receiver<ResolvedSkin>>,
    background_rx: Option<Receiver<BackgroundMessage>>,
    settings_path: Option<PathBuf>,
    limiter: FrameLimiter,
    fps: FpsMeter,
    started: Instant,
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
        let preview = PreviewTexture::new(&render_state, renderer.size());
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
            settings_path,
            limiter: FrameLimiter::default(),
            fps: FpsMeter::new(now),
            started: now,
            #[cfg(feature = "smoke")]
            smoke,
        };
        app.draw_preview(now);

        let request = app.state.startup_skin_request();
        app.start_skin_load(request, &cc.egui_ctx);
        if let Some(path) = app.state.settings.background.clone() {
            app.start_background_load(path, &cc.egui_ctx);
        }
        Ok(app)
    }

    /// Rend une image dans la texture de sortie et la copie pour egui.
    fn draw_preview(&mut self, now: Instant) {
        let rs = &self.render_state;
        let pose = if TEST_POSE_AVAILABLE && self.state.test_pose {
            test_pose(self.started.elapsed().as_secs_f32())
        } else {
            Pose::NEUTRAL
        };
        self.renderer
            .render(&rs.device, &rs.queue, &pose, self.state.settings.mirror);
        self.preview.copy_from(rs, self.renderer.output_texture());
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
            self.state.skin_load_finished();
        }
        for resolved in results {
            if self.state.on_skin_resolved(&resolved) {
                let rs = &self.render_state;
                self.renderer
                    .set_skin(&rs.device, &rs.queue, &resolved.skin);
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
                self.state.background_failed(Key::BgUnreadable);
            }
        }
        for (path, result) in results {
            match result {
                Ok(background) => {
                    let rs = &self.render_state;
                    self.renderer
                        .set_background(&rs.device, &rs.queue, &background);
                    self.state.background_loaded(path);
                }
                Err(reason) => self.state.background_failed(reason),
            }
        }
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
                    self.start_skin_load(request, ctx);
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
                self.renderer
                    .set_background(&rs.device, &rs.queue, &default_background());
                self.background_rx = None;
                self.state.background_reset();
            }
            UiAction::ResizeOutput { width, height } => {
                self.renderer
                    .resize(&self.render_state.device, width, height);
                self.preview
                    .resize(&self.render_state, self.renderer.size());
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
        self.render_if_due(&ctx, now);

        let preview = Some(self.preview.id);
        for action in self.state.show(ui, preview) {
            self.handle(action, &ctx);
        }
        self.persist(now, &ctx);

        #[cfg(feature = "smoke")]
        {
            if let Some(smoke) = self.smoke.as_mut() {
                smoke.step(&ctx, self.state.skin_summary(), self.state.preview_fps);
            }
        }
    }

    fn on_exit(&mut self) {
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

    #[test]
    fn test_pose_stays_in_the_pose_limits() {
        for step in 0..100 {
            let pose = test_pose(step as f32 * 0.1);
            assert_eq!(pose, pose.clamped());
        }
    }
}

//! Etat de l'interface et panneaux. Aucun acces a eframe ni au GPU : chaque
//! effet de bord (charger un skin, ouvrir un dialogue, redimensionner la
//! sortie) est renvoye sous forme d'`UiAction` et execute par `app.rs`.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::i18n::{t, warning_text, Key};
use crate::settings::{is_safe_local_path, Language, Settings};
use crate::skin_loader::{ResolvedSkin, SkinSource};
use crate::tracker::{debug_skeleton, resolve_camera, CameraChoice, TrackerStatus};
use crate::vcam_ui::{bar_text, VcamAction, VcamPanel};
use egui::{Color32, Rect};
use mcv_capture::CameraInfo;
use mcv_skin::validate_username;
use mcv_tracking::Keypoints;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Largeur du panneau de reglages (marges comprises).
pub const PANEL_WIDTH: f32 = 300.0;
/// Rapport largeur/hauteur de la sortie.
pub const ASPECT_16_9: f32 = 16.0 / 9.0;
/// Au plus une ecriture des reglages par ce delai.
pub const SAVE_INTERVAL: Duration = Duration::from_secs(1);
/// Taille du cadre de la vue debug.
const DEBUG_VIEW_SIZE: egui::Vec2 = egui::vec2(200.0, 150.0);

/// Resolutions de sortie proposees : (libelle, largeur, hauteur).
pub const RESOLUTIONS: [(&str, u32, u32); 3] = [
    ("360p", 640, 360),
    ("720p", 1280, 720),
    ("1080p", 1920, 1080),
];
/// Cadences proposees.
pub const FPS_CHOICES: [u32; 3] = [15, 30, 60];

/// Demande de chargement d'un skin : un fichier local, sinon un pseudo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinRequest {
    pub username: String,
    pub file: Option<PathBuf>,
}

/// Effet de bord demande par l'interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiAction {
    LoadSkin(SkinRequest),
    PickSkinFile,
    PickBackground,
    DefaultBackground,
    ResizeOutput {
        width: u32,
        height: u32,
    },
    /// Relancer la liste des webcams (hors du thread d'interface).
    RefreshCameras,
    Recenter,
    /// Camera virtuelle : demarrer, arreter, pause, reglages de confidentialite.
    Vcam(VcamAction),
}

/// Coordonnees UV de l'apercu. Le miroir ne concerne que l'apercu : la texture
/// rendue n'est jamais inversee (elle alimentera aussi la camera virtuelle), on
/// echange donc les coordonnees horizontales a l'affichage.
pub fn preview_uv(mirror: bool) -> Rect {
    if mirror {
        Rect::from_min_max(egui::pos2(1.0, 0.0), egui::pos2(0.0, 1.0))
    } else {
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
    }
}

/// Rectangle de l'apercu : le plus grand rectangle de rapport `aspect` qui tient
/// dans `avail`, centre (bandes noires de part et d'autre si besoin).
pub fn fit_aspect(avail: Rect, aspect: f32) -> Rect {
    let (w, h) = (avail.width(), avail.height());
    if w <= 0.0 || h <= 0.0 || aspect <= 0.0 {
        return Rect::from_center_size(avail.center(), egui::Vec2::ZERO);
    }
    let size = if w / h > aspect {
        egui::vec2(h * aspect, h)
    } else {
        egui::vec2(w, w / aspect)
    };
    Rect::from_center_size(avail.center(), size)
}

/// Limite les ecritures des reglages : au plus une par `SAVE_INTERVAL`, plus une
/// derniere a la fermeture (`flush`).
#[derive(Debug, Default)]
pub struct SaveThrottle {
    last_save: Option<Instant>,
    dirty: bool,
}

impl SaveThrottle {
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Vrai si une ecriture doit avoir lieu maintenant.
    pub fn poll(&mut self, now: Instant) -> bool {
        let allowed = self
            .last_save
            .is_none_or(|last| now.saturating_duration_since(last) >= SAVE_INTERVAL);
        if self.dirty && allowed {
            self.dirty = false;
            self.last_save = Some(now);
            return true;
        }
        false
    }

    /// Vrai s'il reste des changements non ecrits (a appeler a la fermeture).
    pub fn flush(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Delai avant la prochaine ecriture possible, s'il y a des changements en attente.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        if !self.dirty {
            return None;
        }
        let last = self.last_save?;
        Some(SAVE_INTERVAL.saturating_sub(now.saturating_duration_since(last)))
    }
}

/// Cadence de rendu : indique quand une nouvelle image est due.
#[derive(Debug, Default)]
pub struct FrameLimiter {
    next_due: Option<Instant>,
}

impl FrameLimiter {
    /// Vrai si une image doit etre rendue maintenant ; programme la suivante.
    pub fn due(&mut self, now: Instant, interval: Duration) -> bool {
        let tolerance = Duration::from_millis(1);
        match self.next_due {
            Some(due) if now + tolerance < due => false,
            Some(due) => {
                // Reste sur la grille, sauf apres un gros retard.
                self.next_due = Some(if now > due + interval {
                    now + interval
                } else {
                    due + interval
                });
                true
            }
            None => {
                self.next_due = Some(now + interval);
                true
            }
        }
    }

    /// Temps restant avant la prochaine image due.
    pub fn until_due(&self, now: Instant) -> Duration {
        self.next_due
            .map_or(Duration::ZERO, |due| due.saturating_duration_since(now))
    }
}

/// Mesure de la cadence reelle de l'apercu (fenetre d'une seconde).
#[derive(Debug)]
pub struct FpsMeter {
    window_start: Instant,
    frames: u32,
    value: f32,
}

impl FpsMeter {
    pub fn new(now: Instant) -> Self {
        FpsMeter {
            window_start: now,
            frames: 0,
            value: 0.0,
        }
    }

    pub fn tick(&mut self, now: Instant) {
        self.frames += 1;
        let elapsed = now.saturating_duration_since(self.window_start);
        if elapsed >= Duration::from_secs(1) {
            self.value = self.frames as f32 / elapsed.as_secs_f32();
            self.frames = 0;
            self.window_start = now;
        }
    }

    pub fn value(&self) -> f32 {
        self.value
    }
}

/// Etat de l'interface : reglages, saisie, messages d'etat.
pub struct AppState {
    pub settings: Settings,
    pub preview_fps: f32,
    /// Etat affiche de la camera virtuelle (tenu a jour par `app.rs`).
    pub vcam: VcamPanel,
    tracker_status: TrackerStatus,
    tracker_keypoints: Option<Keypoints>,
    cameras: Vec<CameraInfo>,
    cameras_loading: bool,
    debug_view: bool,
    username_input: String,
    skin_source: Option<SkinSource>,
    skin_warning: Option<String>,
    skin_message: Option<Key>,
    skin_loading: bool,
    pending_skin: Option<SkinRequest>,
    background_message: Option<Key>,
    save: SaveThrottle,
}

impl AppState {
    pub fn new(settings: Settings) -> Self {
        AppState {
            username_input: settings.skin_username.clone(),
            settings,
            preview_fps: 0.0,
            vcam: VcamPanel::default(),
            tracker_status: TrackerStatus::Off,
            tracker_keypoints: None,
            cameras: Vec::new(),
            cameras_loading: true,
            debug_view: false,
            skin_source: None,
            skin_warning: None,
            skin_message: None,
            skin_loading: false,
            pending_skin: None,
            background_message: None,
            save: SaveThrottle::default(),
        }
    }

    pub fn language(&self) -> Language {
        self.settings.language
    }

    // ---- Skin -------------------------------------------------------------

    /// Skin a charger au demarrage : celui des reglages.
    pub fn startup_skin_request(&self) -> SkinRequest {
        SkinRequest {
            username: self.settings.skin_username.clone(),
            file: self.settings.skin_file.clone(),
        }
    }

    /// Bouton "Charger" : `None` si le pseudo saisi est invalide.
    pub fn load_request(&self) -> Option<SkinRequest> {
        let name = self.username_input.trim();
        validate_username(name).ok()?;
        Some(SkinRequest {
            username: name.to_string(),
            file: None,
        })
    }

    /// Bouton "Revenir au pseudo" : le pseudo enregistre, sans fichier.
    pub fn revert_request(&self) -> SkinRequest {
        SkinRequest {
            username: self.settings.skin_username.clone(),
            file: None,
        }
    }

    /// Fichier de skin choisi dans le dialogue : refuse (message d'etat, aucune
    /// lecture) si le chemin n'est pas un chemin local sur.
    pub fn skin_file_chosen(&mut self, path: PathBuf) -> Option<SkinRequest> {
        if !is_safe_local_path(&path) {
            self.skin_message = Some(Key::SkinPathRefused);
            return None;
        }
        Some(SkinRequest {
            username: self.settings.skin_username.clone(),
            file: Some(path),
        })
    }

    /// Marque le debut d'un chargement. Les reglages ne changent qu'a l'arrivee
    /// d'un resultat accepte.
    pub fn begin_skin_load(&mut self, request: &SkinRequest) {
        self.pending_skin = Some(request.clone());
        self.skin_loading = true;
        self.skin_message = None;
    }

    /// Le fichier choisi dans le dialogue est inutilisable : le skin affiche et
    /// les reglages (`skin_file`, `skin_username`) ne changent pas, seul
    /// l'avertissement est affiche.
    pub fn skin_file_rejected(&mut self, warning: &str) {
        self.skin_loading = false;
        self.pending_skin = None;
        self.skin_warning = Some(warning.to_string());
    }

    /// Le canal du thread de chargement est ferme. Si aucun resultat n'est
    /// arrive (le thread a plante), un message d'etat visible est affiche et le
    /// skin courant est conserve. Renvoie `true` dans ce cas.
    pub fn skin_worker_gone(&mut self) -> bool {
        if !self.skin_loading {
            return false;
        }
        self.skin_loading = false;
        self.pending_skin = None;
        self.skin_message = Some(Key::SkinWorkerDied);
        true
    }

    /// Traite un resultat du chargeur. Renvoie `true` si le skin doit etre
    /// affiche. Un skin par defaut ne remplace jamais un vrai skin deja affiche :
    /// seul l'avertissement change. Il n'enregistre jamais le pseudo demande.
    pub fn on_skin_resolved(&mut self, resolved: &ResolvedSkin) -> bool {
        self.skin_loading = false;
        self.skin_warning.clone_from(&resolved.warning);
        let showing_real = matches!(
            self.skin_source,
            Some(SkinSource::File | SkinSource::Network | SkinSource::Cache)
        );
        if resolved.source == SkinSource::Fallback {
            // Le pseudo demande n'est jamais enregistre pour un skin par defaut
            // (joueur inconnu, hors ligne sans cache...).
            self.pending_skin = None;
            if showing_real {
                return false;
            }
        }
        self.skin_source = Some(resolved.source);
        if let Some(request) = self.pending_skin.take() {
            let file = (resolved.source == SkinSource::File)
                .then_some(request.file)
                .flatten();
            if self.settings.skin_username != request.username || self.settings.skin_file != file {
                self.settings.skin_username = request.username;
                self.settings.skin_file = file;
                self.save.mark_dirty();
            }
        }
        true
    }

    /// Libelle de la ligne d'etat du skin (source, puis avertissement).
    pub fn skin_status(&self) -> String {
        let lang = self.language();
        let mut lines = Vec::new();
        if self.skin_loading {
            lines.push(t(lang, Key::SkinLoading).to_string());
        } else if let Some(source) = self.skin_source {
            lines.push(t(lang, source_key(source)).to_string());
        }
        if let Some(key) = self.skin_message {
            lines.push(t(lang, key).to_string());
        }
        if let Some(warning) = &self.skin_warning {
            lines.push(warning_text(lang, warning));
        }
        lines.join("\n")
    }

    #[cfg(feature = "smoke")]
    pub fn skin_summary(&self) -> (Option<SkinSource>, Option<String>) {
        (self.skin_source, self.skin_warning.clone())
    }

    // ---- Suivi ------------------------------------------------------------

    /// Etat du suivi, copie par l'application a chaque image (jamais une image de webcam :
    /// seulement l'etat et les 17 points).
    pub fn set_tracker(&mut self, status: TrackerStatus, keypoints: Option<Keypoints>) {
        self.tracker_status = status;
        self.tracker_keypoints = keypoints;
    }

    pub fn set_cameras(&mut self, cameras: Vec<CameraInfo>) {
        self.cameras = cameras;
    }

    pub fn cameras(&self) -> &[CameraInfo] {
        &self.cameras
    }

    /// Une enumeration des webcams est en cours (le combo affiche "Recherche...").
    pub fn set_cameras_loading(&mut self, loading: bool) {
        self.cameras_loading = loading;
    }

    /// La webcam memorisee est retrouvee (par son nom) : on garde indice et nom a jour, sans
    /// jamais en choisir une autre. Les reglages ne sont reecrits que s'ils changent.
    pub fn adopt_camera(&mut self, index: u32, name: &str) {
        if self.settings.camera_index != index || self.settings.camera_name.as_deref() != Some(name)
        {
            self.settings.camera_index = index;
            self.settings.camera_name = Some(name.to_string());
            self.save.mark_dirty();
        }
    }

    /// Images traitees par seconde par le suivi (0 hors fonctionnement).
    pub fn tracking_fps(&self) -> f32 {
        match self.tracker_status {
            TrackerStatus::Running { fps, .. } => fps,
            _ => 0.0,
        }
    }

    // ---- Decor ------------------------------------------------------------

    /// Image de decor choisie : refusee (message d'etat, aucune lecture) si le
    /// chemin n'est pas un chemin local sur.
    pub fn request_background(&mut self, path: PathBuf) -> Option<PathBuf> {
        if !is_safe_local_path(&path) {
            self.background_message = Some(Key::BgPathRefused);
            return None;
        }
        self.background_message = Some(Key::BgLoading);
        Some(path)
    }

    /// Decor charge et affiche.
    pub fn background_loaded(&mut self, path: PathBuf) {
        self.background_message = None;
        if self.settings.background.as_ref() != Some(&path) {
            self.settings.background = Some(path);
            self.save.mark_dirty();
        }
    }

    /// Echec du chargement : l'affichage courant reste intact.
    pub fn background_failed(&mut self, reason: Key) {
        self.background_message = Some(reason);
    }

    /// Resultat de l'application du decor au moteur de rendu : si le rendu l'a
    /// refuse (taille incoherente ou au-dela des limites du GPU), l'erreur est
    /// affichee et le chemin n'est pas enregistre.
    pub fn background_applied(&mut self, path: PathBuf, applied: bool) {
        if applied {
            self.background_loaded(path);
        } else {
            self.background_failed(Key::BgInvalid);
        }
    }

    /// Le canal du thread de decor est ferme sans resultat (thread plante) : un
    /// message d'erreur remplace "Chargement du decor...".
    pub fn background_worker_gone(&mut self) {
        if self.background_message == Some(Key::BgLoading) {
            self.background_message = Some(Key::BgUnreadable);
        }
    }

    /// Retour au decor par defaut.
    pub fn background_reset(&mut self) {
        self.background_message = None;
        if self.settings.background.take().is_some() {
            self.save.mark_dirty();
        }
    }

    // ---- Sauvegarde -------------------------------------------------------

    /// Reglages a ecrire maintenant, s'il y en a (au plus un par seconde).
    pub fn save_due(&mut self, now: Instant) -> Option<Settings> {
        self.save.poll(now).then(|| self.settings.clone())
    }

    /// Derniere ecriture, a la fermeture.
    pub fn save_flush(&mut self) -> Option<Settings> {
        self.save.flush().then(|| self.settings.clone())
    }

    /// Delai avant la prochaine ecriture, s'il y a des changements en attente.
    pub fn save_wait(&self, now: Instant) -> Option<Duration> {
        self.save.wait(now)
    }

    // ---- Dessin -----------------------------------------------------------

    /// Dessine la fenetre : barre du bas, panneau de reglages, apercu.
    /// Renvoie les actions demandees par l'utilisateur.
    pub fn show(&mut self, ui: &mut egui::Ui, preview: Option<egui::TextureId>) -> Vec<UiAction> {
        let mut actions = Vec::new();
        let lang = self.language();

        egui::Panel::bottom("status_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!(
                    "{} {:.0} fps - {} {:.0} fps",
                    t(lang, Key::PreviewFpsPrefix),
                    self.preview_fps,
                    t(lang, Key::TrackingFpsPrefix),
                    self.tracking_fps()
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(bar_text(lang, &self.vcam.status, self.vcam.link));
                });
            });
        });

        egui::Panel::right("settings_panel")
            .exact_size(PANEL_WIDTH)
            .resizable(false)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.settings_ui(ui, &mut actions));
            });

        egui::CentralPanel::default().show(ui, |ui| {
            let rect = fit_aspect(ui.available_rect_before_wrap(), ASPECT_16_9);
            match preview {
                Some(id) => {
                    let uv = preview_uv(self.settings.mirror);
                    ui.painter().image(id, rect, uv, Color32::WHITE);
                }
                None => {
                    ui.painter().rect_filled(rect, 0.0, Color32::from_gray(24));
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        t(lang, Key::PreviewUnavailable),
                        egui::FontId::proportional(16.0),
                        Color32::GRAY,
                    );
                }
            }
        });

        actions
    }

    fn tracking_ui(&mut self, ui: &mut egui::Ui, actions: &mut Vec<UiAction>) {
        let lang = self.language();
        ui.heading(t(lang, Key::TrackingHeader));
        if ui
            .checkbox(
                &mut self.settings.tracking_enabled,
                t(lang, Key::TrackingEnable),
            )
            .changed()
        {
            self.save.mark_dirty();
        }
        ui.label(egui::RichText::new(t(lang, Key::TrackingPrivacy)).small());

        ui.label(t(lang, Key::CameraLabel));
        ui.horizontal(|ui| {
            let current = self.settings.camera_index;
            let remembered = self.settings.camera_name.as_deref();
            let shown = match resolve_camera(&self.cameras, current, remembered) {
                CameraChoice::Index(index) => self
                    .cameras
                    .iter()
                    .find(|c| c.index == index)
                    .map(|c| (index, c.name.clone())),
                CameraChoice::NotFound => None,
            };
            let selected = match &shown {
                Some((_, name)) => name.clone(),
                None if self.cameras_loading && self.cameras.is_empty() => {
                    t(lang, Key::CameraSearching).to_string()
                }
                None if self.cameras.is_empty() => t(lang, Key::StatusNoCamera).to_string(),
                None => remembered.map_or_else(
                    || format!("{} {current}", t(lang, Key::CameraName)),
                    str::to_string,
                ),
            };
            let shown_index = shown.map(|(index, _)| index);
            egui::ComboBox::from_id_salt("camera")
                .selected_text(selected)
                .width(150.0)
                .truncate()
                .show_ui(ui, |ui| {
                    for camera in &self.cameras {
                        let is_current = Some(camera.index) == shown_index;
                        if ui.selectable_label(is_current, &camera.name).clicked() && !is_current {
                            // Choix explicite de l'utilisateur : indice et nom memorises.
                            self.settings.camera_index = camera.index;
                            self.settings.camera_name = Some(camera.name.clone());
                            self.save.mark_dirty();
                        }
                    }
                });
            if ui.button(t(lang, Key::RefreshCameras)).clicked() {
                actions.push(UiAction::RefreshCameras);
            }
        });

        ui.horizontal(|ui| {
            if ui
                .checkbox(&mut self.settings.track_head, t(lang, Key::TrackHead))
                .changed()
            {
                self.save.mark_dirty();
            }
            if ui
                .checkbox(&mut self.settings.track_arms, t(lang, Key::TrackArms))
                .changed()
            {
                self.save.mark_dirty();
            }
        });
        ui.horizontal(|ui| {
            ui.label(t(lang, Key::Smoothing));
            if ui
                .add(egui::Slider::new(&mut self.settings.smoothing, 0.0..=1.0).fixed_decimals(2))
                .changed()
            {
                self.save.mark_dirty();
            }
        });
        if ui.button(t(lang, Key::Recenter)).clicked() {
            actions.push(UiAction::Recenter);
        }
        ui.label(tracker_status_text(lang, &self.tracker_status));
        ui.checkbox(&mut self.debug_view, t(lang, Key::DebugView));
        if self.debug_view {
            self.debug_view_ui(ui);
        }
    }

    /// Cadre uni avec les points et segments du squelette. Jamais l'image de la webcam.
    fn debug_view_ui(&self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(DEBUG_VIEW_SIZE, egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4.0, Color32::from_gray(28));
        let Some(keypoints) = &self.tracker_keypoints else {
            return;
        };
        let mirror = self.settings.mirror;
        let to_screen = |(x, y): (f32, f32)| {
            let x = if mirror { 1.0 - x } else { x };
            egui::pos2(
                rect.left() + x.clamp(0.0, 1.0) * rect.width(),
                rect.top() + y.clamp(0.0, 1.0) * rect.height(),
            )
        };
        let skeleton = debug_skeleton(keypoints);
        let stroke = egui::Stroke::new(2.0, Color32::from_rgb(90, 170, 255));
        for (a, b) in skeleton.segments {
            painter.line_segment([to_screen(a), to_screen(b)], stroke);
        }
        for point in skeleton.points {
            painter.circle_filled(to_screen(point), 3.0, Color32::from_rgb(255, 210, 80));
        }
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui, actions: &mut Vec<UiAction>) {
        let lang = self.language();
        // Rien ne doit elargir le panneau : les textes longs passent a la ligne.
        ui.set_max_width(ui.available_width());

        ui.heading(t(lang, Key::SkinHeader));
        ui.label(t(lang, Key::UsernameLabel));
        let edit = ui.add(
            egui::TextEdit::singleline(&mut self.username_input)
                .char_limit(16)
                .desired_width(150.0),
        );
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let request = self.load_request();
        let mut load = false;
        ui.horizontal_wrapped(|ui| {
            load = ui
                .add_enabled(
                    request.is_some(),
                    egui::Button::new(t(lang, Key::LoadButton)),
                )
                .clicked();
            if ui.button(t(lang, Key::PickFileButton)).clicked() {
                actions.push(UiAction::PickSkinFile);
            }
            if self.settings.skin_file.is_some()
                && ui.button(t(lang, Key::BackToUsername)).clicked()
            {
                actions.push(UiAction::LoadSkin(self.revert_request()));
            }
        });
        if let Some(request) = request.filter(|_| load || enter) {
            actions.push(UiAction::LoadSkin(request));
        }
        let status = self.skin_status();
        if !status.is_empty() {
            ui.label(status);
        }

        ui.separator();
        self.tracking_ui(ui, actions);

        ui.separator();
        ui.heading(t(lang, Key::BackgroundHeader));
        ui.horizontal_wrapped(|ui| {
            if ui.button(t(lang, Key::ChooseBackground)).clicked() {
                actions.push(UiAction::PickBackground);
            }
            if ui.button(t(lang, Key::DefaultBackground)).clicked() {
                actions.push(UiAction::DefaultBackground);
            }
        });
        if let Some(key) = self.background_message {
            ui.label(t(lang, key));
        }

        ui.separator();
        ui.heading(t(lang, Key::OutputHeader));
        let current = (self.settings.output_width, self.settings.output_height);
        let current_label = RESOLUTIONS
            .iter()
            .find(|(_, w, h)| (*w, *h) == current)
            .map_or("", |(label, _, _)| *label);
        ui.horizontal(|ui| {
            ui.label(t(lang, Key::ResolutionLabel));
            egui::ComboBox::from_id_salt("resolution")
                .selected_text(current_label)
                .show_ui(ui, |ui| {
                    for (label, width, height) in RESOLUTIONS {
                        let selected = (width, height) == current;
                        if ui.selectable_label(selected, label).clicked() && !selected {
                            self.settings.output_width = width;
                            self.settings.output_height = height;
                            self.save.mark_dirty();
                            actions.push(UiAction::ResizeOutput { width, height });
                        }
                    }
                });
        });
        ui.horizontal(|ui| {
            ui.label(t(lang, Key::FpsLabel));
            egui::ComboBox::from_id_salt("fps")
                .selected_text(format!("{} fps", self.settings.fps))
                .show_ui(ui, |ui| {
                    for fps in FPS_CHOICES {
                        let selected = fps == self.settings.fps;
                        if ui
                            .selectable_label(selected, format!("{fps} fps"))
                            .clicked()
                            && !selected
                        {
                            self.settings.fps = fps;
                            self.save.mark_dirty();
                        }
                    }
                });
        });
        if ui
            .checkbox(&mut self.settings.mirror, t(lang, Key::MirrorCheckbox))
            .changed()
        {
            self.save.mark_dirty();
        }

        ui.separator();
        let (vcam_actions, autostart_changed) =
            self.vcam.show(ui, lang, &mut self.settings.vcam_autostart);
        actions.extend(vcam_actions.into_iter().map(UiAction::Vcam));
        if autostart_changed {
            self.save.mark_dirty();
        }

        ui.separator();
        ui.heading(t(lang, Key::LanguageHeader));
        ui.horizontal(|ui| {
            for (language, name) in [(Language::Fr, "Français"), (Language::En, "English")] {
                if ui
                    .selectable_label(self.settings.language == language, name)
                    .clicked()
                    && self.settings.language != language
                {
                    self.settings.language = language;
                    self.save.mark_dirty();
                }
            }
        });

        ui.separator();
        ui.heading(t(lang, Key::AboutHeader));
        ui.label(
            egui::RichText::new(format!(
                "Minecraft VTubing - {} {}",
                t(lang, Key::AboutVersion),
                env!("CARGO_PKG_VERSION")
            ))
            .small(),
        );
        for key in [
            Key::AboutCredit,
            Key::AboutNiam,
            Key::AboutMojang,
            Key::AboutLicense,
        ] {
            ui.label(egui::RichText::new(t(lang, key)).small());
        }
    }
}

/// Texte (une ou deux lignes) de l'etat du suivi.
pub fn tracker_status_text(lang: Language, status: &TrackerStatus) -> String {
    match *status {
        TrackerStatus::Off => t(lang, Key::StatusOff).to_string(),
        TrackerStatus::Starting => t(lang, Key::StatusStarting).to_string(),
        TrackerStatus::NoCamera => t(lang, Key::StatusNoCamera).to_string(),
        TrackerStatus::CameraUnavailable => t(lang, Key::StatusCameraUnavailable).to_string(),
        TrackerStatus::RuntimeUnavailable => t(lang, Key::StatusRuntimeUnavailable).to_string(),
        TrackerStatus::CameraNotFound => t(lang, Key::StatusCameraNotFound).to_string(),
        TrackerStatus::InferenceError => t(lang, Key::StatusInferenceError).to_string(),
        TrackerStatus::Stopping => t(lang, Key::StatusStopping).to_string(),
        TrackerStatus::Running {
            fps,
            capture_fps,
            inference_ms,
            confidence,
        } => {
            let unit = t(lang, Key::StatusFpsUnit);
            // Ponctuation propre a chaque langue (espace avant ":" et "%" en francais).
            let (colon, percent) = match lang {
                Language::Fr => (" :", " %"),
                Language::En => (":", "%"),
            };
            format!(
                "{}{colon} {} {fps:.0} {unit}, {} {capture_fps:.0} {unit}\n{} {inference_ms:.1} ms, {} {:.0}{percent}",
                t(lang, Key::StatusRunning),
                t(lang, Key::StatusTracking),
                t(lang, Key::StatusCapture),
                t(lang, Key::StatusInference),
                t(lang, Key::StatusConfidence),
                confidence.clamp(0.0, 1.0) * 100.0,
            )
        }
    }
}

fn source_key(source: SkinSource) -> Key {
    match source {
        SkinSource::Network => Key::SkinSourceNetwork,
        SkinSource::Cache => Key::SkinSourceCache,
        SkinSource::File => Key::SkinSourceFile,
        SkinSource::Fallback => Key::SkinSourceFallback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcv_skin::{fallback_skin, Skin};
    use std::path::Path;

    fn skin() -> Skin {
        fallback_skin()
    }

    fn resolved(source: SkinSource, warning: Option<&str>) -> ResolvedSkin {
        ResolvedSkin {
            skin: skin(),
            source,
            warning: warning.map(str::to_string),
        }
    }

    fn run_frames(state: &mut AppState, frames: usize) -> Vec<UiAction> {
        let ctx = egui::Context::default();
        let mut actions = Vec::new();
        for _ in 0..frames {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100.0, 620.0),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                actions.extend(state.show(ui, None));
            });
            output.drop_without_applying_deltas();
        }
        actions
    }

    #[test]
    fn panel_runs_headless_in_both_languages() {
        for language in [Language::Fr, Language::En] {
            let mut state = AppState::new(Settings {
                language,
                ..Settings::default()
            });
            state.on_skin_resolved(&resolved(
                SkinSource::Fallback,
                Some("Fichier de skin invalide - Joueur introuvable"),
            ));
            let actions = run_frames(&mut state, 4);
            assert!(actions.is_empty());
            assert!(!state.skin_status().is_empty());
        }
    }

    #[test]
    fn panel_runs_headless_with_tracking_states() {
        let statuses = [
            TrackerStatus::Off,
            TrackerStatus::Starting,
            TrackerStatus::Running {
                fps: 29.7,
                capture_fps: 30.0,
                inference_ms: 11.2,
                confidence: 0.83,
            },
            TrackerStatus::NoCamera,
            TrackerStatus::CameraUnavailable,
            TrackerStatus::RuntimeUnavailable,
            TrackerStatus::CameraNotFound,
            TrackerStatus::InferenceError,
            TrackerStatus::Stopping,
        ];
        for language in [Language::Fr, Language::En] {
            for status in statuses {
                for debug in [false, true] {
                    let mut state = AppState::new(Settings {
                        language,
                        ..Settings::default()
                    });
                    state.debug_view = debug;
                    state.set_cameras(vec![CameraInfo {
                        index: 0,
                        name: "Webcam de test".to_string(),
                    }]);
                    let keypoints = matches!(status, TrackerStatus::Running { .. }).then(|| {
                        let p = mcv_tracking::Keypoint {
                            x: 0.5,
                            y: 0.5,
                            score: 0.9,
                        };
                        Keypoints {
                            points: [p; mcv_tracking::KP_COUNT],
                            aspect: 1.333,
                        }
                    });
                    state.set_tracker(status, keypoints);
                    let actions = run_frames(&mut state, 3);
                    assert!(actions.is_empty());
                    assert!(!tracker_status_text(language, &status).trim().is_empty());
                }
            }
        }
    }

    #[test]
    fn tracker_status_text_shows_the_real_numbers() {
        let text = tracker_status_text(
            Language::Fr,
            &TrackerStatus::Running {
                fps: 29.7,
                capture_fps: 30.2,
                inference_ms: 11.24,
                confidence: 0.83,
            },
        );
        assert!(text.contains("30 i/s"), "{text}");
        assert!(text.contains("11.2 ms"), "{text}");
        assert!(text.contains("83 %"), "{text}");
        let english = tracker_status_text(
            Language::En,
            &TrackerStatus::Running {
                fps: 29.7,
                capture_fps: 30.2,
                inference_ms: 11.24,
                confidence: 0.83,
            },
        );
        assert!(english.starts_with("Running: tracking 30 fps"), "{english}");
        assert!(
            english.contains("83%") && !english.contains(" %"),
            "{english}"
        );
        assert_eq!(
            tracker_status_text(Language::Fr, &TrackerStatus::NoCamera),
            "Aucune webcam détectée"
        );
        assert_eq!(
            tracker_status_text(Language::Fr, &TrackerStatus::CameraUnavailable),
            "Webcam indisponible"
        );
        assert_eq!(
            tracker_status_text(Language::Fr, &TrackerStatus::RuntimeUnavailable),
            "Moteur de suivi indisponible"
        );
    }

    #[test]
    fn tracking_fps_is_zero_unless_running() {
        let mut state = AppState::new(Settings::default());
        assert_eq!(state.tracking_fps(), 0.0);
        state.set_tracker(
            TrackerStatus::Running {
                fps: 28.0,
                capture_fps: 30.0,
                inference_ms: 10.0,
                confidence: 1.0,
            },
            None,
        );
        assert_eq!(state.tracking_fps(), 28.0);
    }

    #[test]
    fn load_button_disabled_for_invalid_username() {
        let mut state = AppState::new(Settings::default());
        for bad in ["", "ab", "a b", "../etc", "abcdefghijklmnopq", "Iz\u{e9}ku"] {
            state.username_input = bad.to_string();
            assert_eq!(state.load_request(), None, "{bad:?}");
        }
        state.username_input = "  Notch ".to_string();
        assert_eq!(
            state.load_request(),
            Some(SkinRequest {
                username: "Notch".to_string(),
                file: None
            })
        );
    }

    #[test]
    fn unsafe_background_path_is_refused() {
        let mut state = AppState::new(Settings::default());
        for bad in [
            r"\\serveur\partage\decor.png",
            r"\\?\C:\decor.png",
            "decor.png",
            r"C:\a\..\b.png",
        ] {
            assert_eq!(state.request_background(PathBuf::from(bad)), None, "{bad}");
            assert_eq!(state.background_message, Some(Key::BgPathRefused));
        }
        assert_eq!(state.settings.background, None);
        assert_eq!(
            state.skin_file_chosen(PathBuf::from(r"\\h\s\skin.png")),
            None
        );
        assert_eq!(state.skin_message, Some(Key::SkinPathRefused));
    }

    #[test]
    fn safe_path_is_accepted_on_windows_only() {
        let mut state = AppState::new(Settings::default());
        let path = PathBuf::from(r"C:\Users\moi\decor.png");
        let accepted = state.request_background(path.clone());
        assert_eq!(accepted.is_some(), is_safe_local_path(Path::new(&path)));
    }

    #[test]
    fn failed_default_skin_keeps_the_real_skin() {
        let mut state = AppState::new(Settings::default());
        assert!(state.on_skin_resolved(&resolved(SkinSource::Network, None)));
        let request = SkinRequest {
            username: "zzzzzzzzzzzzzzzz".to_string(),
            file: None,
        };
        state.begin_skin_load(&request);
        assert!(
            !state.on_skin_resolved(&resolved(SkinSource::Fallback, Some("Joueur introuvable")))
        );
        // Le pseudo enregistre ne change pas et l'avertissement est affiche.
        assert_eq!(state.settings.skin_username, "Izouku");
        assert!(state.skin_status().contains("Joueur introuvable"));
        assert_eq!(state.skin_source, Some(SkinSource::Network));
    }

    #[test]
    fn fallback_result_never_persists_the_requested_username() {
        let mut state = AppState::new(Settings::default());
        let request = SkinRequest {
            username: "zzzzzzzzzzzzzzzz".to_string(),
            file: None,
        };
        state.begin_skin_load(&request);
        let accepted = state.on_skin_resolved(&resolved(
            SkinSource::Fallback,
            Some("Skin introuvable hors ligne"),
        ));
        assert!(accepted, "le skin par defaut est affiche (aucun vrai skin)");
        assert_eq!(state.settings.skin_username, "Izouku");
        assert!(!state.save.dirty);
        assert!(state.skin_status().contains("Skin introuvable hors ligne"));
    }

    #[test]
    fn accepted_skin_updates_settings_once() {
        let mut state = AppState::new(Settings::default());
        let request = SkinRequest {
            username: "Notch".to_string(),
            file: None,
        };
        state.begin_skin_load(&request);
        assert!(state.on_skin_resolved(&resolved(SkinSource::Network, None)));
        assert_eq!(state.settings.skin_username, "Notch");
        assert!(state.save.dirty);
    }

    #[test]
    fn preview_uv_swaps_the_horizontal_coordinates_when_mirrored() {
        let plain = preview_uv(false);
        assert_eq!(
            (plain.min, plain.max),
            (egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
        );
        let mirrored = preview_uv(true);
        assert_eq!(
            (mirrored.min, mirrored.max),
            (egui::pos2(1.0, 0.0), egui::pos2(0.0, 1.0))
        );
    }

    #[test]
    fn invalid_picked_file_keeps_current_skin_and_settings() {
        let mut state = AppState::new(Settings::default());
        assert!(state.on_skin_resolved(&resolved(SkinSource::Network, None)));
        let before = state.settings.clone();
        state.save.dirty = false;

        let picked = state
            .skin_file_chosen(PathBuf::from(r"C:\Users\moi\skin.png"))
            .or_else(|| {
                // Hors Windows le chemin n'est pas considere comme local.
                Some(SkinRequest {
                    username: state.settings.skin_username.clone(),
                    file: Some(PathBuf::from("/home/moi/skin.png")),
                })
            })
            .unwrap();
        state.begin_skin_load(&picked);
        assert!(state.skin_status().contains("Chargement"));
        state.skin_file_rejected("Fichier de skin invalide");

        assert_eq!(state.settings, before);
        assert_eq!(state.settings.skin_file, None);
        assert_eq!(state.settings.skin_username, "Izouku");
        assert_eq!(state.skin_source, Some(SkinSource::Network));
        assert!(!state.save.dirty);
        assert!(state.pending_skin.is_none());
        let status = state.skin_status();
        assert!(status.contains("Fichier de skin invalide"), "{status}");
        assert!(status.contains("Skin : Mojang"), "{status}");
        // Un resultat ulterieur ne reprend pas l'ancienne requete.
        assert!(state.on_skin_resolved(&resolved(SkinSource::Network, None)));
        assert_eq!(state.settings, before);
    }

    #[test]
    fn invalid_picked_file_keeps_the_previous_file_setting() {
        let previous = PathBuf::from(r"C:\skins\ancien.png");
        let mut state = AppState::new(Settings {
            skin_file: Some(previous.clone()),
            ..Settings::default()
        });
        assert!(state.on_skin_resolved(&resolved(SkinSource::File, None)));
        state.begin_skin_load(&SkinRequest {
            username: "Izouku".to_string(),
            file: Some(PathBuf::from(r"C:\skins\mauvais.png")),
        });
        state.skin_file_rejected("Fichier de skin invalide");
        assert_eq!(state.settings.skin_file, Some(previous));
        assert_eq!(state.skin_source, Some(SkinSource::File));
    }

    #[test]
    fn skin_worker_death_shows_a_message_and_keeps_the_skin() {
        let mut state = AppState::new(Settings::default());
        assert!(state.on_skin_resolved(&resolved(SkinSource::Network, None)));
        let before = state.settings.clone();
        state.begin_skin_load(&SkinRequest {
            username: "Notch".to_string(),
            file: None,
        });
        assert!(state.skin_worker_gone());
        assert_eq!(state.skin_message, Some(Key::SkinWorkerDied));
        assert!(!state.skin_loading);
        let status = state.skin_status();
        assert!(status.contains("Skin : Mojang"), "{status}");
        assert!(
            status.contains(t(Language::Fr, Key::SkinWorkerDied)),
            "{status}"
        );
        assert_eq!(state.settings, before);
        // Un canal ferme apres un resultat normal n'est pas une erreur.
        let mut done = AppState::new(Settings::default());
        done.begin_skin_load(&done.revert_request());
        assert!(done.on_skin_resolved(&resolved(SkinSource::Network, None)));
        assert!(!done.skin_worker_gone());
        assert_eq!(done.skin_message, None);
    }

    #[test]
    fn background_worker_death_shows_a_message_only_while_loading() {
        let mut state = AppState::new(Settings::default());
        state.background_worker_gone();
        assert_eq!(state.background_message, None);
        let accepted = state.request_background(PathBuf::from(r"C:\decor.png"));
        if accepted.is_some() {
            state.background_worker_gone();
            assert_eq!(state.background_message, Some(Key::BgUnreadable));
        }
        state.background_message = None;
        state.background_failed(Key::BgInvalid);
        state.background_worker_gone();
        assert_eq!(state.background_message, Some(Key::BgInvalid));
    }

    #[test]
    fn background_refused_by_the_renderer_is_reported_and_not_persisted() {
        let mut state = AppState::new(Settings::default());
        let path = PathBuf::from(r"C:\decor.png");
        state.background_applied(path.clone(), false);
        assert_eq!(state.settings.background, None);
        assert_eq!(state.background_message, Some(Key::BgInvalid));
        assert!(!state.save.dirty);
        state.background_applied(path.clone(), true);
        assert_eq!(state.settings.background, Some(path));
        assert_eq!(state.background_message, None);
        assert!(state.save.dirty);
    }

    #[test]
    fn settings_save_is_throttled() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut save = SaveThrottle::default();
        assert!(!save.poll(at(0)), "rien a ecrire");
        save.mark_dirty();
        assert!(save.poll(at(10)), "premiere ecriture immediate");
        save.mark_dirty();
        assert!(!save.poll(at(500)), "moins d'une seconde apres");
        assert_eq!(save.wait(at(500)), Some(Duration::from_millis(510)));
        assert!(!save.poll(at(1009)));
        assert!(save.poll(at(1010)), "une seconde plus tard");
        assert!(!save.poll(at(1020)), "plus de changement en attente");
        assert_eq!(save.wait(at(1020)), None);
        save.mark_dirty();
        assert!(!save.poll(at(1500)));
        assert!(save.flush(), "ecriture finale a la fermeture");
        assert!(!save.flush());
    }

    #[test]
    fn fit_16_9_letterboxes() {
        let origin = egui::pos2(300.0, 40.0);
        for (w, h) in [
            (800.0, 600.0),
            (600.0, 800.0),
            (1600.0, 900.0),
            (320.0, 90.0),
        ] {
            let avail = Rect::from_min_size(origin, egui::vec2(w, h));
            let fit = fit_aspect(avail, ASPECT_16_9);
            assert!(
                (fit.width() / fit.height() - ASPECT_16_9).abs() < 1e-3,
                "{w}x{h}"
            );
            assert!(avail.contains_rect(fit.shrink(0.01)), "{w}x{h}");
            assert!(
                (fit.width() - w).abs() < 1e-3 || (fit.height() - h).abs() < 1e-3,
                "touche un bord"
            );
            assert!((fit.center() - avail.center()).length() < 1e-3);
        }
        let empty = fit_aspect(Rect::from_min_size(origin, egui::Vec2::ZERO), ASPECT_16_9);
        assert_eq!(empty.area(), 0.0);
    }

    #[test]
    fn resolution_and_fps_choices_match_spec() {
        let labels: Vec<_> = RESOLUTIONS.iter().map(|(l, _, _)| *l).collect();
        assert_eq!(labels, ["360p", "720p", "1080p"]);
        let sizes: Vec<_> = RESOLUTIONS.iter().map(|(_, w, h)| (*w, *h)).collect();
        assert_eq!(sizes, [(640, 360), (1280, 720), (1920, 1080)]);
        assert_eq!(FPS_CHOICES, [15, 30, 60]);
        // Chaque choix est accepte tel quel par les reglages.
        for (_, w, h) in RESOLUTIONS {
            let s = Settings {
                output_width: w,
                output_height: h,
                ..Settings::default()
            };
            assert_eq!(s.clone().sanitized(), s);
        }
        for fps in FPS_CHOICES {
            let s = Settings {
                fps,
                ..Settings::default()
            };
            assert_eq!(s.clone().sanitized(), s);
        }
    }

    #[test]
    fn frame_limiter_follows_the_requested_rate() {
        let t0 = Instant::now();
        let interval = Duration::from_millis(100);
        let mut limiter = FrameLimiter::default();
        assert!(limiter.due(t0, interval));
        assert!(!limiter.due(t0 + Duration::from_millis(40), interval));
        assert_eq!(
            limiter.until_due(t0 + Duration::from_millis(40)),
            Duration::from_millis(60)
        );
        assert!(limiter.due(t0 + Duration::from_millis(103), interval));
        // Retard important : on repart de maintenant, sans rafale de rattrapage.
        assert!(limiter.due(t0 + Duration::from_millis(900), interval));
        assert!(!limiter.due(t0 + Duration::from_millis(950), interval));
    }

    #[test]
    fn fps_meter_measures_over_one_second() {
        let t0 = Instant::now();
        let mut meter = FpsMeter::new(t0);
        for i in 1..=30u64 {
            meter.tick(t0 + Duration::from_millis(i * 1000 / 30));
        }
        assert!((meter.value() - 30.0).abs() < 1.0, "{}", meter.value());
    }
}

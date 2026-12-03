//! Test de fumee pour la CI (feature `smoke`, jamais activee par defaut ni en
//! release) : l'application tourne normalement, puis une capture de la fenetre
//! et un petit rapport sont ecrits dans `MCV_SMOKE_DIR`, et la fenetre se ferme.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::skin_loader::SkinSource;
use crate::tracker::{TrackerSnapshot, TrackerStatus};
use mcv_avatar::ArmPose;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Nombre d'images rendues avant la capture.
const FRAMES_BEFORE_SCREENSHOT: u32 = 150;
/// Delai apres lequel la capture est demandee meme si le compte n'est pas atteint.
const SCREENSHOT_AFTER: Duration = Duration::from_secs(20);
/// Delai au-dela duquel le test est considere comme echoue.
const GIVE_UP_AFTER: Duration = Duration::from_secs(60);

type ScreenshotResult = Arc<Mutex<Option<Result<(), String>>>>;

/// Dossier de sortie du test de fumee, si `MCV_SMOKE_DIR` est defini.
pub fn dir() -> Option<PathBuf> {
    let dir = std::env::var_os("MCV_SMOKE_DIR")?;
    (!dir.is_empty()).then(|| PathBuf::from(dir))
}

/// Ecrit `smoke.txt` avec un message d'erreur (creation de la fenetre impossible).
pub fn report_failure(message: &str) {
    if let Some(dir) = dir() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("smoke.txt"), format!("error: {message}\n"));
    }
}

pub struct Smoke {
    dir: PathBuf,
    adapter: String,
    start: Instant,
    frames: u32,
    /// Cadence de l'apercu relevee avant la capture (la capture peut suspendre
    /// l'interface assez longtemps pour que le thread de rendu passe au repos).
    preview_fps: f32,
    requested: bool,
    result: ScreenshotResult,
}

impl Smoke {
    pub fn from_env(adapter: String) -> Option<Self> {
        let dir = dir()?;
        let _ = std::fs::create_dir_all(&dir);
        Some(Smoke {
            dir,
            adapter,
            start: Instant::now(),
            frames: 0,
            preview_fps: 0.0,
            requested: false,
            result: Arc::new(Mutex::new(None)),
        })
    }

    /// Nombre d'images rendues par le thread de rendu depuis le demarrage.
    pub fn set_frames(&mut self, frames: u64) {
        self.frames = u32::try_from(frames).unwrap_or(u32::MAX);
    }

    /// A appeler a chaque image : demande la capture, puis ecrit le rapport et ferme.
    pub fn step(
        &mut self,
        ctx: &egui::Context,
        skin: (Option<SkinSource>, Option<String>),
        fps: f32,
        tracker: &TrackerSnapshot,
    ) {
        if !self.requested {
            self.preview_fps = fps;
        }
        let fps = self.preview_fps;
        let elapsed = self.start.elapsed();
        let outcome = self.result.lock().ok().and_then(|mut r| r.take());
        if let Some(outcome) = outcome {
            self.write_report(&skin, fps, tracker, &outcome);
            if outcome.is_ok() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                std::process::exit(1);
            }
            return;
        }
        if !self.requested {
            let skin_ready = skin.0.is_some();
            let enough =
                self.frames >= FRAMES_BEFORE_SCREENSHOT && skin_ready && tracker_settled(tracker);
            if enough || elapsed >= SCREENSHOT_AFTER {
                self.requested = true;
                let path = self.dir.join("window.png");
                let result = Arc::clone(&self.result);
                let repaint = ctx.clone();
                ctx.request_screenshot(move |image| {
                    let outcome = save_png(&path, &image);
                    if let Ok(mut slot) = result.lock() {
                        *slot = Some(outcome);
                    }
                    repaint.request_repaint();
                });
            }
        } else if elapsed >= GIVE_UP_AFTER {
            self.write_report(
                &skin,
                fps,
                tracker,
                &Err("screenshot timed out".to_string()),
            );
            std::process::exit(1);
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn write_report(
        &self,
        skin: &(Option<SkinSource>, Option<String>),
        fps: f32,
        tracker: &TrackerSnapshot,
        outcome: &Result<(), String>,
    ) {
        let source = skin
            .0
            .map_or_else(|| "none".to_string(), |s| format!("{s:?}"));
        let warning = skin.1.as_deref().unwrap_or("none");
        let screenshot = match outcome {
            Ok(()) => "ok".to_string(),
            Err(e) => format!("error: {e}"),
        };
        let (capture_fps, tracking_fps, inference_ms) = match tracker.status {
            TrackerStatus::Running {
                fps,
                capture_fps,
                inference_ms,
                ..
            } => (capture_fps, fps, inference_ms),
            _ => (0.0, 0.0, 0.0),
        };
        let arm = tracker.pose.right_arm;
        let text = format!(
            "adapter: {}\nskin_source: {source}\nskin_warning: {warning}\npreview_fps: {fps:.1}\nframes: {}\ntracker_status: {}\ninference_ms: {inference_ms:.2}\ncapture_fps: {capture_fps:.1}\ntracking_fps: {tracking_fps:.1}\nright_arm_pitch: {:.3}\nright_arm_neutral: {}\nscreenshot: {screenshot}\n",
            self.adapter,
            self.frames,
            tracker.status.name(),
            arm.pitch,
            arm == ArmPose::NEUTRAL,
        );
        let _ = std::fs::write(self.dir.join("smoke.txt"), text);
    }
}

/// Le suivi a fini de demarrer : en marche avec un bras non neutre (la chaine complete a
/// converge), ou dans un etat d'echec definitif (la capture montre alors cet etat).
fn tracker_settled(tracker: &TrackerSnapshot) -> bool {
    match tracker.status {
        TrackerStatus::Starting => false,
        TrackerStatus::Running { .. } => tracker.pose.right_arm != ArmPose::NEUTRAL,
        _ => true,
    }
}

fn save_png(path: &Path, image: &egui::ColorImage) -> Result<(), String> {
    let width = u32::try_from(image.width()).map_err(|e| e.to_string())?;
    let height = u32::try_from(image.height()).map_err(|e| e.to_string())?;
    image::save_buffer(
        path,
        image.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| e.to_string())
}

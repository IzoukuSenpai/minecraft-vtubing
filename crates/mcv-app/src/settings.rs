//! Reglages persistants de l'application.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::skin_loader::read_file_limited;
use directories::BaseDirs;
use mcv_skin::validate_username;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Taille maximale d'un fichier de reglages lu (au-dela, il est ignore).
const MAX_SETTINGS_BYTES: usize = 64 * 1024;
const DEFAULT_USERNAME: &str = "Izouku";
const DEFAULT_RESOLUTION: (u32, u32) = (1280, 720);
const DEFAULT_FPS: u32 = 30;
const ALLOWED_RESOLUTIONS: [(u32, u32); 3] = [(640, 360), (1280, 720), (1920, 1080)];
const ALLOWED_FPS: [u32; 3] = [15, 30, 60];
/// Nombre maximal de webcams listees par la capture : au-dela, l'indice est ramene a 0.
pub const MAX_CAMERA_INDEX: u32 = 15;
pub const DEFAULT_SMOOTHING: f32 = 0.5;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub skin_username: String,
    /// Prioritaire sur le pseudo si present.
    pub skin_file: Option<PathBuf>,
    pub background: Option<PathBuf>,
    pub mirror: bool,
    pub output_width: u32,
    pub output_height: u32,
    pub fps: u32,
    pub language: Language,
    /// Suivi du corps par la webcam (la webcam n'est ouverte que si vrai).
    /// Faux par defaut : la webcam ne s'ouvre jamais sans action explicite de l'utilisateur
    /// (fichier absent, illisible ou issu de la v0.1.0 compris).
    pub tracking_enabled: bool,
    pub camera_index: u32,
    /// Nom de la webcam choisie : l'indice seul peut changer apres un rebranchement.
    pub camera_name: Option<String>,
    /// 0.0 (reactif) a 1.0 (tres lisse).
    pub smoothing: f32,
    pub track_head: bool,
    pub track_arms: bool,
    /// Demarrer la camera virtuelle au lancement. Faux par defaut : la camera n'est jamais
    /// demarree sans action explicite de l'utilisateur. L'etat marche/arret courant n'est
    /// pas persiste.
    pub vcam_autostart: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Language {
    Fr,
    En,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            skin_username: DEFAULT_USERNAME.to_string(),
            skin_file: None,
            background: None,
            mirror: true,
            output_width: DEFAULT_RESOLUTION.0,
            output_height: DEFAULT_RESOLUTION.1,
            fps: DEFAULT_FPS,
            language: Language::Fr,
            tracking_enabled: false,
            camera_index: 0,
            camera_name: None,
            smoothing: DEFAULT_SMOOTHING,
            track_head: true,
            track_arms: true,
            vcam_autostart: false,
        }
    }
}

impl Settings {
    /// `%APPDATA%\MinecraftVTubing\settings.toml`.
    pub fn default_path() -> Option<PathBuf> {
        let base = BaseDirs::new()?;
        Some(
            base.config_dir()
                .join("MinecraftVTubing")
                .join("settings.toml"),
        )
    }

    /// Charge les reglages. Ne renvoie jamais d'erreur : fichier absent, vide,
    /// illisible, trop gros ou corrompu donne les valeurs par defaut, et les
    /// valeurs hors limites sont corrigees.
    pub fn load(path: &Path) -> Settings {
        let Ok(bytes) = read_file_limited(path, MAX_SETTINGS_BYTES) else {
            return Settings::default();
        };
        let Ok(text) = String::from_utf8(bytes) else {
            return Settings::default();
        };
        toml::from_str::<Settings>(&text)
            .unwrap_or_default()
            .sanitized()
    }

    /// Ecriture atomique (fichier temporaire puis renommage). Cree le dossier si besoin.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        tmp.push(format!(".{}.{n}.tmp", std::process::id()));
        let tmp = PathBuf::from(tmp);
        // create_new : n'ouvre jamais un fichier ou lien deja present a ce chemin.
        let result = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
            .and_then(|()| fs::rename(&tmp, path));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// Ramene les valeurs hors limites a des valeurs sures.
    pub fn sanitized(mut self) -> Settings {
        if !ALLOWED_RESOLUTIONS.contains(&(self.output_width, self.output_height)) {
            (self.output_width, self.output_height) = DEFAULT_RESOLUTION;
        }
        if !ALLOWED_FPS.contains(&self.fps) {
            self.fps = DEFAULT_FPS;
        }
        let name = self.skin_username.trim();
        self.skin_username = if validate_username(name).is_ok() {
            name.to_string()
        } else {
            DEFAULT_USERNAME.to_string()
        };
        self.smoothing = if self.smoothing.is_finite() {
            self.smoothing.clamp(0.0, 1.0)
        } else {
            DEFAULT_SMOOTHING
        };
        if self.camera_index > MAX_CAMERA_INDEX {
            self.camera_index = 0;
        }
        self.camera_name = self
            .camera_name
            .take()
            .map(|name| mcv_capture::sanitize_name(&name))
            .filter(|name| !name.is_empty());
        for path in [&mut self.skin_file, &mut self.background] {
            if path.as_deref().is_some_and(|p| !is_safe_local_path(p)) {
                *path = None;
            }
        }
        self
    }
}

const RESERVED_DEVICE_NAMES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

fn is_reserved_device_name(component: &std::ffi::OsStr) -> bool {
    let text = component.to_string_lossy();
    let stem = text.split('.').next().unwrap_or("");
    let stem = stem.trim_end_matches([' ', '.']).to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
    };
    // Windows traite aussi COM/LPT suivis d'un exposant 1, 2 ou 3 comme des peripheriques.
    let superscript = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| matches!(n, "\u{b9}" | "\u{b2}" | "\u{b3}"))
    };
    RESERVED_DEVICE_NAMES.contains(&stem.as_str())
        || numbered("COM")
        || numbered("LPT")
        || superscript("COM")
        || superscript("LPT")
}

/// Vrai pour un chemin local absolu sur un lecteur (`C:\...`). Aucun acces disque.
/// Refuse UNC, chemins verbatim, peripheriques, chemins relatifs, `..`, noms
/// reserves de Windows (dont COM/LPT avec exposants), flux alternatifs (`:`),
/// NUL et caracteres de controle ASCII.
pub fn is_safe_local_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let text = path.to_string_lossy();
    if text.chars().any(|c| (c as u32) < 0x20) {
        return false;
    }
    if text.starts_with("//") || text.starts_with(r"\\") || !path.is_absolute() {
        return false;
    }
    let mut components = path.components();
    match components.next() {
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)) => {}
        _ => return false,
    }
    components.all(|c| match c {
        Component::RootDir => true,
        Component::Normal(name) => {
            !is_reserved_device_name(name) && !name.to_string_lossy().contains(':')
        }
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn settings_file(content: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, content).unwrap();
        (dir, path)
    }

    #[test]
    fn defaults_match_spec() {
        let s = Settings::default();
        assert_eq!(s.skin_username, "Izouku");
        assert_eq!(s.skin_file, None);
        assert_eq!(s.background, None);
        assert!(s.mirror);
        assert_eq!((s.output_width, s.output_height), (1280, 720));
        assert_eq!(s.fps, 30);
        assert_eq!(s.language, Language::Fr);
        assert!(!s.tracking_enabled, "la webcam ne s'ouvre jamais d'office");
        assert_eq!(s.camera_name, None);
        assert_eq!(s.camera_index, 0);
        assert_eq!(s.smoothing, 0.5);
        assert!(s.track_head && s.track_arms);
    }

    #[test]
    fn tracking_is_off_without_an_explicit_choice() {
        // Aucun fichier.
        let dir = tempfile::tempdir().unwrap();
        assert!(!Settings::load(&dir.path().join("absent.toml")).tracking_enabled);
        // Fichier de la v0.1.0 : pas de champ de suivi.
        let (_dir, path) = settings_file(
            b"skin_username = \"Notch\"\nmirror = false\noutput_width = 1280\noutput_height = 720\nfps = 30\nlanguage = \"En\"\n",
        );
        let s = Settings::load(&path);
        assert_eq!(s.skin_username, "Notch");
        assert!(!s.tracking_enabled);
        // Fichier corrompu.
        let (_dir, path) = settings_file(b"{{{{ tracking_enabled = true");
        assert!(!Settings::load(&path).tracking_enabled);
        // Un choix explicite est conserve.
        let (_dir, path) = settings_file(b"tracking_enabled = true\n");
        assert!(Settings::load(&path).tracking_enabled);
    }

    #[test]
    fn camera_name_is_sanitized() {
        let named = |name: &str| {
            Settings {
                camera_name: Some(name.to_string()),
                ..Settings::default()
            }
            .sanitized()
            .camera_name
        };
        assert_eq!(
            named("  Ma webcam \u{202e}\n"),
            Some("Ma webcam".to_string())
        );
        assert_eq!(named(" \u{200b} "), None);
        assert_eq!(named(&"x".repeat(500)).unwrap().chars().count(), 128);
    }

    #[test]
    fn settings_tracking_fields_are_sanitized() {
        let clean = |s: Settings| s.sanitized();
        let at = |smoothing: f32| {
            clean(Settings {
                smoothing,
                ..Settings::default()
            })
            .smoothing
        };
        assert_eq!(at(7.0), 1.0);
        assert_eq!(at(-3.0), 0.0);
        assert_eq!(at(f32::NAN), 0.5);
        assert_eq!(at(f32::INFINITY), 0.5);
        assert_eq!(at(0.25), 0.25);
        let cam = |camera_index: u32| {
            clean(Settings {
                camera_index,
                ..Settings::default()
            })
            .camera_index
        };
        assert_eq!(cam(3), 3);
        assert_eq!(cam(4_000_000_000), 0);
        // Un fichier de reglages hostile est assaini au chargement.
        let (_dir, path) = settings_file(
            b"smoothing = nan
camera_index = 99999
",
        );
        let s = Settings::load(&path);
        assert_eq!((s.smoothing, s.camera_index), (0.5, 0));
        let (_dir, path) = settings_file(
            b"smoothing = 7.0
",
        );
        assert_eq!(Settings::load(&path).smoothing, 1.0);
    }

    #[test]
    fn save_then_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        // Le dossier parent n'existe pas encore : save doit le creer.
        let path = dir.path().join("MinecraftVTubing").join("settings.toml");
        let s = Settings {
            skin_username: "Notch".to_string(),
            skin_file: Some(PathBuf::from(r"C:\Users\moi\Mon Skin.png")),
            background: Some(PathBuf::from(r"C:\decor.png")),
            mirror: false,
            output_width: 1920,
            output_height: 1080,
            fps: 60,
            language: Language::En,
            tracking_enabled: true,
            camera_index: 2,
            camera_name: Some("HD Webcam C920".to_string()),
            smoothing: 0.8,
            track_head: false,
            track_arms: false,
            vcam_autostart: true,
        };
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
        // Aucun fichier temporaire ne doit rester a cote du fichier final.
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("settings.toml")]);
    }

    #[test]
    fn save_overwrites_existing_file() {
        let (_dir, path) = settings_file(b"mirror = false\n");
        Settings::default().save(&path).unwrap();
        assert!(Settings::load(&path).mirror);
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Settings::load(&dir.path().join("absent.toml")),
            Settings::default()
        );
    }

    #[test]
    fn corrupt_settings_fall_back_to_defaults() {
        for content in [&b"{{{{"[..], &b""[..], &[0xff, 0xfe, 0x00, 0x9f][..]] {
            let (_dir, path) = settings_file(content);
            assert_eq!(Settings::load(&path), Settings::default());
        }
    }

    #[test]
    fn wrong_types_fall_back_to_defaults() {
        let (_dir, path) = settings_file(b"fps = \"vite\"\nmirror = 3\n");
        assert_eq!(Settings::load(&path), Settings::default());
    }

    #[test]
    fn directory_instead_of_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
    }

    #[test]
    fn oversized_settings_file_is_ignored() {
        let mut content = b"mirror = false\n# ".to_vec();
        content.resize(70 * 1024, b'x');
        let (_dir, path) = settings_file(&content);
        assert!(Settings::load(&path).mirror);
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let (_dir, path) = settings_file(b"future_option = 3\nfps = 60\n");
        let s = Settings::load(&path);
        assert_eq!(s.fps, 60);
    }

    #[test]
    fn partial_file_keeps_other_defaults() {
        let (_dir, path) = settings_file(b"mirror = false\n");
        let expected = Settings {
            mirror: false,
            ..Settings::default()
        };
        assert_eq!(Settings::load(&path), expected);
    }

    #[test]
    fn settings_vcam_fields_are_sanitized() {
        // Absent (fichier d'une version precedente) ou de mauvais type : la
        // camera ne demarre jamais toute seule.
        let (_dir, path) = settings_file(b"mirror = false\n");
        assert!(!Settings::load(&path).vcam_autostart);
        let (_dir, path) = settings_file(b"vcam_autostart = \"oui\"\n");
        assert!(!Settings::load(&path).vcam_autostart);
        let (_dir, path) = settings_file(b"vcam_autostart = true\n");
        assert!(Settings::load(&path).vcam_autostart);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let (_dir, path) = settings_file(
            b"output_width = 99999\noutput_height = 1\nfps = 1000\nskin_username = \"../x\"\n",
        );
        let s = Settings::load(&path);
        assert_eq!((s.output_width, s.output_height), (1280, 720));
        assert_eq!(s.fps, 30);
        assert_eq!(s.skin_username, "Izouku");
    }

    #[test]
    fn sanitized_keeps_valid_values() {
        for (w, h) in [(640, 360), (1280, 720), (1920, 1080)] {
            for fps in [15, 30, 60] {
                let s = Settings {
                    output_width: w,
                    output_height: h,
                    fps,
                    skin_username: "Notch".to_string(),
                    ..Settings::default()
                }
                .sanitized();
                assert_eq!((s.output_width, s.output_height, s.fps), (w, h, fps));
                assert_eq!(s.skin_username, "Notch");
            }
        }
    }

    #[test]
    fn sanitized_rejects_mixed_resolution() {
        let s = Settings {
            output_width: 1920,
            output_height: 720,
            ..Settings::default()
        }
        .sanitized();
        assert_eq!((s.output_width, s.output_height), (1280, 720));
    }

    #[test]
    fn sanitized_trims_username() {
        let s = Settings {
            skin_username: "  Notch ".to_string(),
            ..Settings::default()
        }
        .sanitized();
        assert_eq!(s.skin_username, "Notch");
    }

    #[test]
    fn safe_path_accepts_plain_drive_paths() {
        for p in [
            r"C:\Users\a\skin.png",
            r"D:\x.png",
            r"C:\Mon Dossier\a b.png",
        ] {
            assert!(is_safe_local_path(Path::new(p)), "{p}");
        }
    }

    #[test]
    fn safe_path_refuses_network_device_and_relative_paths() {
        for p in [
            r"\\server\share\a.png",
            "//server/share/a.png",
            r"\\?\C:\a.png",
            r"\\?\UNC\server\share\a.png",
            r"\\.\pipe\x",
            r"\\.\COM1",
            r"C:\dir\..\a.png",
            "a.png",
            r".\a.png",
            "C:a.png",
            r"C:\dir\NUL",
            r"C:\dir\con.png",
            r"C:\COM1\a.png",
            r"C:\dir\lpt9 .txt",
            r"C:\dir\a.png:stream",
            r"C:\dir\COM¹",
            r"C:\dir\com².png",
            r"C:\dir\LPT³.txt",
            "C:\\dir\\a\0b.png",
            "C:\\dir\\a\x1fb.png",
            "",
        ] {
            assert!(!is_safe_local_path(Path::new(p)), "{p:?}");
        }
    }

    #[test]
    fn safe_path_accepts_forward_slashes_and_trailing_dot_or_space() {
        // Win32 retire le point et l'espace finaux : `a.png.` designe le fichier
        // ordinaire `a.png`, ni un peripherique ni un flux, donc c'est sur.
        for p in ["C:/x.png", r"C:\a.png.", r"C:\a.png "] {
            assert!(is_safe_local_path(Path::new(p)), "{p}");
        }
    }

    #[test]
    fn sanitized_drops_unsafe_paths() {
        let s = Settings {
            skin_file: Some(PathBuf::from(r"\\server\share\a.png")),
            background: Some(PathBuf::from(r"\\.\pipe\x")),
            ..Settings::default()
        }
        .sanitized();
        assert_eq!((s.skin_file, s.background), (None, None));
        let ok = Settings {
            skin_file: Some(PathBuf::from(r"C:\a.png")),
            background: Some(PathBuf::from(r"D:\b.png")),
            ..Settings::default()
        }
        .sanitized();
        assert!(ok.skin_file.is_some() && ok.background.is_some());
    }

    #[test]
    fn default_path_ends_with_app_folder() {
        let Some(p) = Settings::default_path() else {
            eprintln!("SKIP: BaseDirs indisponible dans cet environnement");
            return;
        };
        assert!(p.ends_with(std::path::Path::new("MinecraftVTubing").join("settings.toml")));
    }
}

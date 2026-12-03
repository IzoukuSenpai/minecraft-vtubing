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
        self
    }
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
    fn default_path_ends_with_app_folder() {
        let Some(p) = Settings::default_path() else {
            eprintln!("SKIP: BaseDirs indisponible dans cet environnement");
            return;
        };
        assert!(p.ends_with(std::path::Path::new("MinecraftVTubing").join("settings.toml")));
    }
}

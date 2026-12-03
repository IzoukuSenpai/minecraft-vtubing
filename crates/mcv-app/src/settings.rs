//! Reglages persistants de l'application.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use std::path::{Path, PathBuf};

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
            skin_username: "Izouku".to_string(),
            skin_file: None,
            background: None,
            mirror: true,
            output_width: 1280,
            output_height: 720,
            fps: 30,
            language: Language::Fr,
        }
    }
}

impl Settings {
    pub fn default_path() -> Option<PathBuf> {
        None
    }

    pub fn load(_path: &Path) -> Settings {
        Settings {
            fps: 0,
            ..Settings::default()
        }
    }

    pub fn save(&self, _path: &Path) -> std::io::Result<()> {
        Ok(())
    }

    pub fn sanitized(self) -> Settings {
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

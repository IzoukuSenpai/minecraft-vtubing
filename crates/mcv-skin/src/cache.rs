//! Cache local des skins.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::{Skin, SkinError, SkinModel};
use std::path::PathBuf;

/// Cache de skins sur disque (`<pseudo>.png` et `<pseudo>.model`).
pub struct SkinCache {
    dir: PathBuf,
}

impl SkinCache {
    pub fn new(dir: PathBuf) -> Self {
        SkinCache { dir }
    }

    /// `%LOCALAPPDATA%\MinecraftVTubing\skins`.
    pub fn default_dir() -> Option<PathBuf> {
        None
    }

    pub fn load(&self, name: &str) -> Option<Skin> {
        let _ = (&self.dir, name);
        None
    }

    pub fn store(&self, name: &str, png: &[u8], model: SkinModel) -> Result<(), SkinError> {
        let _ = (name, png, model);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SKIN_SIZE;
    use std::io::Cursor;

    fn png(pixel: [u8; 4]) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(SKIN_SIZE, SKIN_SIZE, image::Rgba(pixel));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn store_then_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let cache = SkinCache::new(dir.path().to_path_buf());
        let bytes = png([1, 2, 3, 255]);
        cache.store("Izouku", &bytes, SkinModel::Slim).unwrap();
        let skin = cache.load("Izouku").unwrap();
        assert_eq!(skin.model, SkinModel::Slim);
        assert_eq!(
            skin,
            crate::decode_skin_png(&bytes, Some(SkinModel::Slim)).unwrap()
        );
    }

    #[test]
    fn load_is_case_insensitive() {
        let dir = tempfile::tempdir().unwrap();
        let cache = SkinCache::new(dir.path().to_path_buf());
        cache
            .store("Izouku", &png([1, 2, 3, 255]), SkinModel::Classic)
            .unwrap();
        assert!(cache.load("izouku").is_some());
        assert!(cache.load("IZOUKU").is_some());
    }

    #[test]
    fn load_missing_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let cache = SkinCache::new(dir.path().to_path_buf());
        assert!(cache.load("Izouku").is_none());
        assert!(cache.load("../x").is_none());
    }

    #[test]
    fn load_corrupt_file_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let cache = SkinCache::new(dir.path().to_path_buf());
        cache
            .store("Izouku", &png([1, 2, 3, 255]), SkinModel::Classic)
            .unwrap();
        std::fs::write(dir.path().join("izouku.png"), b"definitely not a png").unwrap();
        assert!(cache.load("Izouku").is_none());
    }

    #[test]
    fn store_rejects_invalid_username() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("skins");
        let cache = SkinCache::new(sub.clone());
        let r = cache.store("../x", &png([1, 2, 3, 255]), SkinModel::Classic);
        assert!(matches!(r, Err(SkinError::InvalidUsername)));
        assert!(!dir.path().join("x.png").exists());
        assert!(!sub.exists() || std::fs::read_dir(&sub).unwrap().next().is_none());
    }

    #[test]
    fn store_rejects_non_png() {
        let dir = tempfile::tempdir().unwrap();
        let cache = SkinCache::new(dir.path().to_path_buf());
        let r = cache.store("Izouku", b"nope", SkinModel::Classic);
        assert!(r.is_err());
        assert!(cache.load("Izouku").is_none());
    }

    #[test]
    fn default_dir_ends_with_app_folder() {
        if let Some(d) = SkinCache::default_dir() {
            assert!(d.ends_with("MinecraftVTubing/skins"));
        }
    }
}

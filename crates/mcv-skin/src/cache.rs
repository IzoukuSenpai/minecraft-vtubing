//! Cache local des skins.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::{decode_skin_png, validate_username, Skin, SkinError, SkinModel, MAX_SKIN_BYTES};
use directories::BaseDirs;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Cache de skins sur disque (`<pseudo>.png` et `<pseudo>.model`).
pub struct SkinCache {
    dir: PathBuf,
}

fn io_err(e: std::io::Error) -> SkinError {
    SkinError::Io(e.to_string())
}

/// Ecriture atomique : fichier temporaire dans le meme dossier, puis renommage.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), SkinError> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let result = File::create(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(io_err)
}

/// Lit un fichier ordinaire (ni lien, ni dossier) de `MAX_SKIN_BYTES` au plus.
fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_SKIN_BYTES as u64 {
        return None;
    }
    let mut buf = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_SKIN_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() <= MAX_SKIN_BYTES).then_some(buf)
}

impl SkinCache {
    pub fn new(dir: PathBuf) -> Self {
        SkinCache { dir }
    }

    /// `%LOCALAPPDATA%\MinecraftVTubing\skins`.
    pub fn default_dir() -> Option<PathBuf> {
        let base = BaseDirs::new()?;
        Some(base.data_local_dir().join("MinecraftVTubing").join("skins"))
    }

    /// Chemin de base (sans extension) pour un pseudo valide, en minuscules.
    fn stem(&self, name: &str) -> Result<PathBuf, SkinError> {
        validate_username(name)?;
        Ok(self.dir.join(name.to_ascii_lowercase()))
    }

    /// Charge un skin du cache. Tout probleme (absent, corrompu, trop gros) donne `None`.
    pub fn load(&self, name: &str) -> Option<Skin> {
        let stem = self.stem(name).ok()?;
        let png = read_bounded(&stem.with_extension("png"))?;
        let model = read_bounded(&stem.with_extension("model")).and_then(|b| match b.as_slice() {
            b"slim" => Some(SkinModel::Slim),
            b"classic" => Some(SkinModel::Classic),
            _ => None,
        });
        decode_skin_png(&png, model).ok()
    }

    /// Enregistre un skin. Le PNG est verifie avant toute ecriture.
    pub fn store(&self, name: &str, png: &[u8], model: SkinModel) -> Result<(), SkinError> {
        let stem = self.stem(name)?;
        decode_skin_png(png, Some(model))?;
        fs::create_dir_all(&self.dir).map_err(io_err)?;
        let model_text: &[u8] = match model {
            SkinModel::Slim => b"slim",
            SkinModel::Classic => b"classic",
        };
        write_atomic(&stem.with_extension("png"), png)?;
        write_atomic(&stem.with_extension("model"), model_text)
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

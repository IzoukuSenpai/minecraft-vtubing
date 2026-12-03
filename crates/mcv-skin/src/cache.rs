//! Cache local des skins.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::{decode_skin_png, validate_username, Skin, SkinError, SkinModel, MAX_SKIN_BYTES};
use directories::BaseDirs;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Cache de skins sur disque (`skin_<pseudo>.png` et `skin_<pseudo>.model`).
///
/// Le prefixe `skin_` evite les noms de peripheriques reserves de Windows
/// (`con`, `nul`, `aux`, `com1`...).
pub struct SkinCache {
    dir: PathBuf,
}

fn io_err(e: std::io::Error) -> SkinError {
    SkinError::Io(e.to_string())
}

/// Ecriture atomique : fichier temporaire dans le meme dossier, puis renommage.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), SkinError> {
    let mut tmp = path.as_os_str().to_owned();
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    tmp.push(format!(".{}.{n}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    // create_new : n'ouvre jamais un fichier ou lien deja present a ce chemin.
    let result = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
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

    /// Chemin d'un fichier du cache pour un pseudo valide (minuscules, prefixe `skin_`).
    fn path(&self, name: &str, ext: &str) -> Result<PathBuf, SkinError> {
        validate_username(name)?;
        Ok(self
            .dir
            .join(format!("skin_{}.{ext}", name.to_ascii_lowercase())))
    }

    /// Charge un skin du cache. Tout probleme (absent, corrompu, trop gros) donne `None`.
    pub fn load(&self, name: &str) -> Option<Skin> {
        let png = read_bounded(&self.path(name, "png").ok()?)?;
        let model = match read_bounded(&self.path(name, "model").ok()?)?.as_slice() {
            b"slim" => SkinModel::Slim,
            b"classic" => SkinModel::Classic,
            _ => return None,
        };
        decode_skin_png(&png, Some(model)).ok()
    }

    /// Enregistre un skin. Le PNG est verifie avant toute ecriture.
    pub fn store(&self, name: &str, png: &[u8], model: SkinModel) -> Result<(), SkinError> {
        let png_path = self.path(name, "png")?;
        let model_path = self.path(name, "model")?;
        decode_skin_png(png, Some(model))?;
        fs::create_dir_all(&self.dir).map_err(io_err)?;
        let model_text: &[u8] = match model {
            SkinModel::Slim => b"slim",
            SkinModel::Classic => b"classic",
        };
        // Modele d'abord : un PNG present n'est jamais associe a un modele absent.
        write_atomic(&model_path, model_text)?;
        write_atomic(&png_path, png)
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
        std::fs::write(dir.path().join("skin_izouku.png"), b"definitely not a png").unwrap();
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
    fn load_without_model_file_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let cache = SkinCache::new(dir.path().to_path_buf());
        cache
            .store("Izouku", &png([1, 2, 3, 255]), SkinModel::Classic)
            .unwrap();
        assert!(cache.load("Izouku").is_some());
        std::fs::write(dir.path().join("skin_izouku.model"), b"garbage").unwrap();
        assert!(cache.load("Izouku").is_none());
        std::fs::remove_file(dir.path().join("skin_izouku.model")).unwrap();
        assert!(cache.load("Izouku").is_none());
    }

    #[test]
    fn reserved_device_names_are_stored_as_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let cache = SkinCache::new(dir.path().to_path_buf());
        let bytes = png([4, 5, 6, 255]);
        let expected = crate::decode_skin_png(&bytes, Some(SkinModel::Classic)).unwrap();
        for name in ["con", "NUL", "aux", "com1", "lpt1"] {
            cache.store(name, &bytes, SkinModel::Classic).unwrap();
            assert_eq!(cache.load(name), Some(expected.clone()), "{name}");
            let file = dir
                .path()
                .join(format!("skin_{}.png", name.to_ascii_lowercase()));
            assert!(file.is_file(), "{name}");
        }
    }

    #[test]
    fn default_dir_ends_with_app_folder() {
        let Some(d) = SkinCache::default_dir() else {
            eprintln!("SKIP: BaseDirs indisponible dans cet environnement");
            return;
        };
        assert!(d.ends_with(Path::new("MinecraftVTubing").join("skins")));
    }
}

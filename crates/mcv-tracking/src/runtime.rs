//! Chargement verifie d'ONNX Runtime (AzurHOSTS).
//!
//! La `onnxruntime.dll` n'est jamais cherchee par le chemin de recherche Windows : seul le chemin
//! absolu `dossier/onnxruntime.dll` est utilise, apres verification de son SHA-256.
//!
//! Invariants de securite :
//! - Aucun appel a `ort` ne doit avoir lieu avant `load_runtime` : sans initialisation prealable,
//!   `ort` chargerait la DLL par son simple nom, via le chemin de recherche Windows. Tout passe donc
//!   par `load_runtime` (voir `PoseEstimator::new`) et `ort` reste une dependance privee du crate.
//! - Le dossier de l'exe est la frontiere de confiance : seule `onnxruntime.dll` est verifiee par
//!   hash ; ses propres dependances (runtime VC, DLL systeme) sont resolues par Windows avec la
//!   recherche par defaut. Pas de `SetDefaultDllDirectories` ici (le crate interdit `unsafe`).
//! - Le dossier doit etre un chemin local absolu (lecteur `C:` ou `\\?\C:`) : les chemins relatifs
//!   et reseau (UNC) sont refuses. La DLL doit etre un fichier ordinaire : lien symbolique,
//!   jonction ou autre point d'analyse sont refuses.

use std::fs::OpenOptions;
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, Prefix};
use std::sync::{Mutex, OnceLock};

use sha2::{Digest, Sha256};

pub const ORT_DLL_NAME: &str = "onnxruntime.dll";
/// Empreinte de la DLL epinglee (`dll_sha256` de `third_party/onnxruntime.lock`).
pub const ORT_DLL_SHA256: &str = "348c3d29d6995eee37e3451825eaddb7ea7400be3afda6ca2286b12bc775f042";

/// `FILE_SHARE_READ` (winnt.h). Seul ce partage est accorde : sans `FILE_SHARE_WRITE` ni
/// `FILE_SHARE_DELETE`, personne ne peut modifier, supprimer ni renommer la DLL (ni ses dossiers
/// parents) tant que le fichier est ouvert, donc entre la verification et le chargement.
#[cfg(windows)]
const FILE_SHARE_READ: u32 = 1;

/// Taille maximale lue pour la DLL (la vraie fait environ 20 Mio).
const MAX_DLL_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum TrackingError {
    #[error("tracking runtime not found")]
    RuntimeMissing,
    #[error("tracking runtime failed verification")]
    RuntimeTampered,
    #[error("tracking runtime failed to load")]
    RuntimeLoad,
    #[error("pose model failed to load")]
    Model,
    #[error("inference failed")]
    Inference,
    #[error("invalid frame")]
    BadFrame,
}

/// Vrai pour tout prefixe autre qu'un lecteur local : UNC (reseau), peripherique, etc.
fn is_network_path(dir: &Path) -> bool {
    match dir.components().next() {
        Some(Component::Prefix(p)) => {
            !matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        }
        _ => false,
    }
}

#[cfg(windows)]
fn is_reparse_point(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_: &std::fs::Metadata) -> bool {
    false
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `ort` n'autorise qu'un seul environnement par process, pour toute la duree du process.
static ENVIRONMENT: OnceLock<ort::environment::Environment> = OnceLock::new();
static ENVIRONMENT_LOCK: Mutex<()> = Mutex::new(());

/// Verifie la DLL de `dll_dir` (a chaque appel), puis initialise `ort` avec ce chemin exact et
/// renvoie l'environnement du process (cree une seule fois).
pub(crate) fn load_runtime(
    dll_dir: &Path,
) -> Result<&'static ort::environment::Environment, TrackingError> {
    if !dll_dir.is_absolute() || is_network_path(dll_dir) {
        return Err(TrackingError::RuntimeLoad);
    }
    let path = dll_dir.join(ORT_DLL_NAME);

    // Fichier ordinaire uniquement : ni lien symbolique, ni jonction, ni autre point d'analyse.
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() && !m.file_type().is_symlink() && !is_reparse_point(&m) => {}
        Ok(_) => return Err(TrackingError::RuntimeTampered),
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(TrackingError::RuntimeMissing),
        Err(_) => return Err(TrackingError::RuntimeLoad),
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(FILE_SHARE_READ);
    }
    let file = match options.open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(TrackingError::RuntimeMissing),
        Err(_) => return Err(TrackingError::RuntimeLoad),
    };
    match file.metadata() {
        Ok(m) if m.is_file() => {}
        _ => return Err(TrackingError::RuntimeTampered),
    }

    let mut bytes = Vec::new();
    (&file)
        .take(MAX_DLL_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| TrackingError::RuntimeLoad)?;
    if bytes.len() as u64 > MAX_DLL_BYTES || hex(&Sha256::digest(&bytes)) != ORT_DLL_SHA256 {
        return Err(TrackingError::RuntimeTampered);
    }
    drop(bytes);

    // Le chargement se fait pendant que `file` reste ouvert (voir share_mode ci-dessus).
    let _guard = ENVIRONMENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let result = match ENVIRONMENT.get() {
        Some(env) => Ok(env),
        None => ort::init_from(&path)
            .map_err(|_| TrackingError::RuntimeLoad)
            .and_then(|b| {
                b.with_name("mcv-tracking")
                    .with_telemetry(false)
                    .build()
                    .map_err(|_| TrackingError::RuntimeLoad)
            })
            .map(|env| ENVIRONMENT.get_or_init(|| env)),
    };
    drop(file);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("mcv-rt-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn rejects_missing_dll() {
        let d = temp_dir("missing");
        assert!(matches!(
            load_runtime(&d),
            Err(TrackingError::RuntimeMissing)
        ));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn rejects_dll_with_wrong_hash() {
        let d = temp_dir("tampered");
        std::fs::write(d.join(ORT_DLL_NAME), vec![0x4du8; 1024]).unwrap();
        assert!(matches!(
            load_runtime(&d),
            Err(TrackingError::RuntimeTampered)
        ));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn rejects_oversized_dll() {
        let d = temp_dir("big");
        let f = std::fs::File::create(d.join(ORT_DLL_NAME)).unwrap();
        f.set_len(MAX_DLL_BYTES + 1).unwrap();
        drop(f);
        assert!(matches!(
            load_runtime(&d),
            Err(TrackingError::RuntimeTampered)
        ));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn rejects_relative_dir_and_directory_in_place_of_dll() {
        assert!(matches!(
            load_runtime(Path::new("relative/dir")),
            Err(TrackingError::RuntimeLoad)
        ));
        let d = temp_dir("dirdll");
        std::fs::create_dir_all(d.join(ORT_DLL_NAME)).unwrap();
        assert!(load_runtime(&d).is_err());
        std::fs::remove_dir_all(d).ok();
    }

    #[cfg(windows)]
    #[test]
    fn rejects_unc_dirs() {
        let unc = Path::new(r"\\server\share\ort");
        assert!(is_network_path(unc));
        assert!(is_network_path(Path::new(r"\\?\UNC\server\share\ort")));
        assert!(!is_network_path(Path::new(r"C:\ort")));
        assert!(!is_network_path(Path::new(r"\\?\C:\ort")));
        assert!(matches!(load_runtime(unc), Err(TrackingError::RuntimeLoad)));
    }

    #[cfg(windows)]
    #[test]
    fn rejects_symlinked_dll() {
        let d = temp_dir("symlink");
        let target = d.join("real.bin");
        std::fs::write(&target, vec![1u8; 16]).unwrap();
        // Sans privilege de creation de lien symbolique, il n'y a rien a verifier.
        if std::os::windows::fs::symlink_file(&target, d.join(ORT_DLL_NAME)).is_err() {
            eprintln!("symlink creation not permitted: skipping");
            std::fs::remove_dir_all(d).ok();
            return;
        }
        assert!(matches!(
            load_runtime(&d),
            Err(TrackingError::RuntimeTampered)
        ));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn pinned_hash_matches_lock_file() {
        let lock = include_str!("../../../third_party/onnxruntime.lock");
        let line = lock
            .lines()
            .find_map(|l| l.strip_prefix("dll_sha256="))
            .expect("dll_sha256 in lock file");
        assert_eq!(line.trim(), ORT_DLL_SHA256);
    }
}

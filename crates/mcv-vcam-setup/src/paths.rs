//! Resolution et validation des chemins : le dossier de l'exe et la DLL.
//!
//! Aucun chemin ne vient de l'appelant : le dossier est celui de l'exe
//! elle-meme, le nom de la DLL est une constante. Chaque chemin est resolu
//! par le systeme a travers un handle ouvert (liens symboliques et jonctions
//! suivis), puis compare a la forme attendue : toute redirection est refusee,
//! pas seulement celles qui sortent de Program Files.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use std::io;
use std::path::{Path, PathBuf};

use mcv_ipc::path_policy::{is_inside, strip_verbatim};

use crate::error::{DirReason, DllReason, SetupError};

/// Nom de la DLL, dans le meme dossier que l'exe.
pub const DLL_FILE_NAME: &str = "mcv_vcam.dll";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
    Other,
}

/// Resultat de l'ouverture d'un chemin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inspected {
    /// Chemin final donne par le systeme pour le handle (liens resolus).
    pub final_path: PathBuf,
    /// Nature de la cible finale.
    pub kind: EntryKind,
    /// Le dernier composant du chemin, ouvert sans suivre les liens, est un
    /// point d'analyse (lien symbolique, jonction, point de montage...).
    pub is_reparse_point: bool,
}

/// Acces au disque (production : `platform`, tests : reel sur un dossier
/// temporaire, ou faux).
pub trait FileSystem {
    fn inspect(&self, path: &Path) -> io::Result<Inspected>;
}

/// Deux chemins designent le meme endroit (composants, casse ASCII ignoree).
fn same_path(a: &Path, b: &Path) -> bool {
    is_inside(a, b) && is_inside(b, a)
}

/// Dossier d'installation verifie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallDir {
    /// Dossier de l'exe, chemin final, forme `X:\...`.
    pub dir: PathBuf,
    /// Program Files, chemin final, forme `X:\...`.
    pub program_files: PathBuf,
}

impl InstallDir {
    /// Chemin attendu de la DLL (sans toucher au disque).
    pub fn dll_path(&self) -> PathBuf {
        self.dir.join(DLL_FILE_NAME)
    }
}

/// `exe_path` : chemin de l'exe (donne par le systeme, jamais par l'appelant).
/// `program_files` : dossier connu Program Files (jamais une variable
/// d'environnement). Le dossier de l'exe doit etre un vrai dossier, non
/// redirige, strictement sous Program Files.
pub fn resolve_install_dir(
    fs: &dyn FileSystem,
    exe_path: &Path,
    program_files: &Path,
) -> Result<InstallDir, SetupError> {
    let fail = |r| Err(SetupError::InstallDir(r));
    let Some(exe_dir) = exe_path.parent() else {
        return fail(DirReason::NoParent);
    };
    let (Some(exe_dir), Some(_)) = (strip_verbatim(exe_dir), strip_verbatim(program_files)) else {
        return fail(DirReason::BadForm);
    };

    let pf = match fs.inspect(program_files) {
        Ok(i) if i.kind == EntryKind::Directory && !i.is_reparse_point => i,
        Ok(i) if i.kind != EntryKind::Directory => return fail(DirReason::NotDirectory),
        Ok(_) => return fail(DirReason::ReparsePoint),
        Err(_) => return fail(DirReason::Unreadable),
    };
    let Some(pf_final) = strip_verbatim(&pf.final_path) else {
        return fail(DirReason::BadForm);
    };

    let d = match fs.inspect(&exe_dir) {
        Ok(i) => i,
        Err(_) => return fail(DirReason::Unreadable),
    };
    if d.kind != EntryKind::Directory {
        return fail(DirReason::NotDirectory);
    }
    if d.is_reparse_point {
        return fail(DirReason::ReparsePoint);
    }
    let Some(dir_final) = strip_verbatim(&d.final_path) else {
        return fail(DirReason::BadForm);
    };
    if !same_path(&dir_final, &exe_dir) {
        return fail(DirReason::Redirected);
    }
    // Strictement sous Program Files : ni en dehors, ni la racine elle-meme.
    if !is_inside(&pf_final, &dir_final) || same_path(&pf_final, &dir_final) {
        return fail(DirReason::OutsideProgramFiles);
    }
    Ok(InstallDir {
        dir: dir_final,
        program_files: pf_final,
    })
}

/// Chemin final de la DLL, verifie : fichier ordinaire existant, pas un point
/// d'analyse, non redirige, sous Program Files.
pub fn resolve_dll_path(fs: &dyn FileSystem, install: &InstallDir) -> Result<PathBuf, SetupError> {
    let fail = |r| Err(SetupError::Dll(r));
    let expected = install.dll_path();
    let i = match fs.inspect(&expected) {
        Ok(i) => i,
        Err(_) => return fail(DllReason::Missing),
    };
    if i.is_reparse_point {
        return fail(DllReason::ReparsePoint);
    }
    if i.kind != EntryKind::File {
        return fail(DllReason::NotRegularFile);
    }
    let Some(final_path) = strip_verbatim(&i.final_path) else {
        return fail(DllReason::Redirected);
    };
    if !same_path(&final_path, &expected) {
        return fail(DllReason::Redirected);
    }
    if !is_inside(&install.program_files, &final_path) {
        return fail(DllReason::OutsideProgramFiles);
    }
    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Faux disque : chemin (minuscule) -> Inspected.
    #[derive(Default)]
    struct FakeFs(HashMap<String, Inspected>);
    impl FakeFs {
        fn put(&mut self, path: &str, final_path: &str, kind: EntryKind, reparse: bool) {
            self.0.insert(
                path.to_ascii_lowercase(),
                Inspected {
                    final_path: PathBuf::from(final_path),
                    kind,
                    is_reparse_point: reparse,
                },
            );
        }
    }
    impl FileSystem for FakeFs {
        fn inspect(&self, path: &Path) -> io::Result<Inspected> {
            self.0
                .get(&path.to_string_lossy().to_ascii_lowercase())
                .cloned()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
    }

    const PF: &str = "C:\\Program Files";
    const DIR: &str = "C:\\Program Files\\MinecraftVTubing";
    const EXE: &str = "C:\\Program Files\\MinecraftVTubing\\mcv-vcam-setup.exe";
    const DLL: &str = "C:\\Program Files\\MinecraftVTubing\\mcv_vcam.dll";

    fn good_fs() -> FakeFs {
        let mut f = FakeFs::default();
        f.put(PF, "\\\\?\\C:\\Program Files", EntryKind::Directory, false);
        f.put(
            DIR,
            "\\\\?\\C:\\Program Files\\MinecraftVTubing",
            EntryKind::Directory,
            false,
        );
        f.put(
            DLL,
            "\\\\?\\C:\\Program Files\\MinecraftVTubing\\mcv_vcam.dll",
            EntryKind::File,
            false,
        );
        f
    }

    fn install(fs: &FakeFs) -> Result<InstallDir, SetupError> {
        resolve_install_dir(fs, Path::new(EXE), Path::new(PF))
    }

    #[test]
    fn plain_file_under_program_files_is_accepted() {
        let fs = good_fs();
        let inst = install(&fs).unwrap();
        assert_eq!(inst.dir, Path::new(DIR));
        assert_eq!(inst.program_files, Path::new(PF));
        // Le chemin rendu est sans prefixe verbatim.
        assert_eq!(resolve_dll_path(&fs, &inst).unwrap(), Path::new(DLL));
    }

    fn install_err(fs: &FakeFs, exe: &str) -> Option<DirReason> {
        match resolve_install_dir(fs, Path::new(exe), Path::new(PF)) {
            Err(SetupError::InstallDir(r)) => Some(r),
            _ => None,
        }
    }

    #[test]
    fn setup_refuses_unc_and_relative_paths() {
        let fs = good_fs();
        for exe in [
            "mcv-vcam-setup.exe",
            "..\\mcv-vcam-setup.exe",
            "\\\\server\\share\\MinecraftVTubing\\mcv-vcam-setup.exe",
            "\\\\?\\UNC\\server\\share\\x\\mcv-vcam-setup.exe",
            "C:mcv-vcam-setup.exe",
            "\\\\.\\C:\\Program Files\\x\\a.exe",
        ] {
            assert_eq!(install_err(&fs, exe), Some(DirReason::BadForm), "{exe}");
        }
        // Racine sans parent.
        assert!(install_err(&fs, "").is_some());
    }

    #[test]
    fn setup_refuses_exe_outside_program_files() {
        let mut fs = good_fs();
        fs.put(
            "C:\\Users\\u\\Desktop",
            "C:\\Users\\u\\Desktop",
            EntryKind::Directory,
            false,
        );
        fs.put(
            "C:\\Program Files (x86)\\M",
            "C:\\Program Files (x86)\\M",
            EntryKind::Directory,
            false,
        );
        assert_eq!(
            install_err(&fs, "C:\\Users\\u\\Desktop\\mcv-vcam-setup.exe"),
            Some(DirReason::OutsideProgramFiles)
        );
        assert_eq!(
            install_err(&fs, "C:\\Program Files (x86)\\M\\mcv-vcam-setup.exe"),
            Some(DirReason::OutsideProgramFiles)
        );
        // L'exe directement dans Program Files : refuse (strictement dessous).
        assert_eq!(
            install_err(&fs, "C:\\Program Files\\mcv-vcam-setup.exe"),
            Some(DirReason::OutsideProgramFiles)
        );
    }

    #[test]
    fn setup_refuses_redirected_or_linked_install_dir() {
        // Jonction : le dossier de l'exe est un point d'analyse vers hors racine.
        let mut fs = good_fs();
        fs.put(DIR, "\\\\?\\C:\\Users\\u\\evil", EntryKind::Directory, true);
        assert_eq!(install_err(&fs, EXE), Some(DirReason::ReparsePoint));
        // Un composant parent est une jonction : le dernier ne l'est pas, mais le
        // chemin final differe.
        let mut fs = good_fs();
        fs.put(
            DIR,
            "\\\\?\\C:\\Users\\u\\evil",
            EntryKind::Directory,
            false,
        );
        assert_eq!(install_err(&fs, EXE), Some(DirReason::Redirected));
        // Redirection qui reste sous Program Files : refusee aussi.
        let mut fs = good_fs();
        fs.put(
            DIR,
            "\\\\?\\C:\\Program Files\\Other",
            EntryKind::Directory,
            false,
        );
        assert_eq!(install_err(&fs, EXE), Some(DirReason::Redirected));
        // Dossier absent, ou fichier a la place d'un dossier.
        let mut fs = good_fs();
        fs.0.remove(&DIR.to_ascii_lowercase());
        assert_eq!(install_err(&fs, EXE), Some(DirReason::Unreadable));
        fs.put(DIR, DIR, EntryKind::File, false);
        assert_eq!(install_err(&fs, EXE), Some(DirReason::NotDirectory));
        // Program Files lui-meme redirige.
        let mut fs = good_fs();
        fs.put(PF, "\\\\?\\C:\\Program Files", EntryKind::Directory, true);
        assert_eq!(install_err(&fs, EXE), Some(DirReason::ReparsePoint));
    }

    fn dll_err(fs: &FakeFs) -> Option<DllReason> {
        let inst = install(fs).ok()?;
        match resolve_dll_path(fs, &inst) {
            Err(SetupError::Dll(r)) => Some(r),
            _ => None,
        }
    }

    #[test]
    fn setup_refuses_missing_or_directory_dll() {
        let mut fs = good_fs();
        fs.0.remove(&DLL.to_ascii_lowercase());
        assert_eq!(dll_err(&fs), Some(DllReason::Missing));
        fs.put(DLL, DLL, EntryKind::Directory, false);
        assert_eq!(dll_err(&fs), Some(DllReason::NotRegularFile));
        fs.put(DLL, DLL, EntryKind::Other, false);
        assert_eq!(dll_err(&fs), Some(DllReason::NotRegularFile));
    }

    #[test]
    fn setup_refuses_symlink_dll_outside_root() {
        let mut fs = good_fs();
        fs.put(DLL, "\\\\?\\C:\\Users\\u\\evil.dll", EntryKind::File, true);
        assert_eq!(dll_err(&fs), Some(DllReason::ReparsePoint));
        // Lien dont la cible est dans Program Files : refuse aussi (redirection).
        fs.put(
            DLL,
            "\\\\?\\C:\\Program Files\\Other\\mcv_vcam.dll",
            EntryKind::File,
            true,
        );
        assert_eq!(dll_err(&fs), Some(DllReason::ReparsePoint));
        // Redirection sans drapeau (parent redirige) : chemin final different.
        fs.put(DLL, "\\\\?\\C:\\Users\\u\\evil.dll", EntryKind::File, false);
        assert_eq!(dll_err(&fs), Some(DllReason::Redirected));
        // Chemin final UNC.
        fs.put(
            DLL,
            "\\\\?\\UNC\\srv\\share\\mcv_vcam.dll",
            EntryKind::File,
            false,
        );
        assert_eq!(dll_err(&fs), Some(DllReason::Redirected));
    }

    // --- Disque reel : dossiers temporaires et jonctions (aucune ecriture ailleurs) ---

    #[cfg(windows)]
    mod real {
        use super::*;
        use crate::platform::WinPlatform;
        use std::fs;
        use std::process::Command;

        /// Dossier temporaire unique, supprime a la fin.
        struct Tmp(PathBuf);
        impl Tmp {
            fn new(tag: &str) -> Tmp {
                let p = std::env::temp_dir().join(format!(
                    "mcv-vcam-setup-test-{tag}-{}-{:?}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_nanos())
                        .unwrap_or(0)
                ));
                fs::create_dir_all(&p).unwrap();
                // Chemin final (le temp peut etre en nom court 8.3).
                Tmp(fs::canonicalize(&p)
                    .and_then(|c| strip_verbatim(&c).ok_or_else(|| io::Error::other("verbatim")))
                    .unwrap())
            }
        }
        impl Drop for Tmp {
            fn drop(&mut self) {
                // Retire d'abord les jonctions (sans suivre), puis le reste.
                if let Ok(rd) = fs::read_dir(&self.0) {
                    for e in rd.flatten() {
                        if let Ok(m) = fs::symlink_metadata(e.path()) {
                            use std::os::windows::fs::MetadataExt;
                            if m.file_attributes() & 0x400 != 0 {
                                let _ = fs::remove_dir(e.path());
                            }
                        }
                    }
                }
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        fn junction(link: &Path, target: &Path) -> bool {
            Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        }

        #[test]
        fn setup_accepts_plain_file_under_root() {
            let t = Tmp::new("plain");
            let dir = t.0.join("App");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(DLL_FILE_NAME), b"x").unwrap();
            let exe = dir.join("mcv-vcam-setup.exe");
            let p = WinPlatform;
            let inst = resolve_install_dir(&p, &exe, &t.0).unwrap();
            assert_eq!(inst.dir, dir);
            assert_eq!(
                resolve_dll_path(&p, &inst).unwrap(),
                dir.join(DLL_FILE_NAME)
            );
        }

        #[test]
        fn setup_refuses_junction_outside_program_files() {
            let t = Tmp::new("junc");
            let outside = Tmp::new("outside");
            fs::write(outside.0.join(DLL_FILE_NAME), b"x").unwrap();
            let root = t.0.join("PF");
            fs::create_dir_all(&root).unwrap();
            let link = root.join("App");
            assert!(junction(&link, &outside.0), "mklink /J indisponible");
            let exe = link.join("mcv-vcam-setup.exe");
            let p = WinPlatform;
            // Le dossier lui-meme est une jonction.
            assert_eq!(
                resolve_install_dir(&p, &exe, &root),
                Err(SetupError::InstallDir(DirReason::ReparsePoint))
            );
        }

        #[test]
        fn setup_refuses_junction_in_a_parent_component() {
            let t = Tmp::new("junc-parent");
            let outside = Tmp::new("outside2");
            fs::create_dir_all(outside.0.join("App")).unwrap();
            fs::write(outside.0.join("App").join(DLL_FILE_NAME), b"x").unwrap();
            let root = t.0.join("PF");
            fs::create_dir_all(&root).unwrap();
            let link = root.join("Parent");
            assert!(junction(&link, &outside.0), "mklink /J indisponible");
            let exe = link.join("App").join("mcv-vcam-setup.exe");
            let p = WinPlatform;
            assert_eq!(
                resolve_install_dir(&p, &exe, &root),
                Err(SetupError::InstallDir(DirReason::Redirected))
            );
        }

        #[test]
        fn setup_refuses_dll_that_is_a_junction_or_a_directory() {
            let t = Tmp::new("dlljunc");
            let outside = Tmp::new("outside3");
            let dir = t.0.join("App");
            fs::create_dir_all(&dir).unwrap();
            let p = WinPlatform;
            let exe = dir.join("mcv-vcam-setup.exe");
            let inst = resolve_install_dir(&p, &exe, &t.0).unwrap();
            // Absente.
            assert_eq!(
                resolve_dll_path(&p, &inst),
                Err(SetupError::Dll(DllReason::Missing))
            );
            // Dossier ordinaire a la place de la DLL.
            fs::create_dir_all(dir.join(DLL_FILE_NAME)).unwrap();
            assert_eq!(
                resolve_dll_path(&p, &inst),
                Err(SetupError::Dll(DllReason::NotRegularFile))
            );
            fs::remove_dir(dir.join(DLL_FILE_NAME)).unwrap();
            // Jonction a la place de la DLL.
            assert!(junction(&dir.join(DLL_FILE_NAME), &outside.0));
            assert_eq!(
                resolve_dll_path(&p, &inst),
                Err(SetupError::Dll(DllReason::ReparsePoint))
            );
            let _ = fs::remove_dir(dir.join(DLL_FILE_NAME));
        }

        #[test]
        fn setup_refuses_exe_dir_outside_the_given_root_on_real_disk() {
            let t = Tmp::new("outroot");
            let other = Tmp::new("otherroot");
            let dir = other.0.join("App");
            fs::create_dir_all(&dir).unwrap();
            let exe = dir.join("mcv-vcam-setup.exe");
            let p = WinPlatform;
            assert_eq!(
                resolve_install_dir(&p, &exe, &t.0),
                Err(SetupError::InstallDir(DirReason::OutsideProgramFiles))
            );
        }
    }
}

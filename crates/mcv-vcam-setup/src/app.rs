//! Orchestration : l'ordre des verifications avant toute ecriture. Pure :
//! tout acces au systeme passe par `Platform` et `RegistryOps`.
//!
//! Ordre pour `install` : jeton eleve, dossier de l'exe (vrai dossier, non
//! redirige, sous Program Files), droits d'acces de Program Files, du dossier
//! et de l'exe, DLL (fichier ordinaire, non redirige) et ses droits, puis
//! seulement le registre. Tout refus arrete avant la moindre ecriture.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::args::Command;
use crate::error::{exit, SetupError};
use crate::paths::{resolve_dll_path, resolve_install_dir, FileSystem, InstallDir};
use crate::registry::{
    register, status, unregister, RegisterOutcome, RegistryOps, Status, UnregisterOutcome,
};
use crate::security::{check_chain, SecurityReader};

/// Ce que le systeme fournit : jamais l'appelant.
pub trait Platform: FileSystem + SecurityReader {
    fn is_elevated(&self) -> Result<bool, SetupError>;
    fn current_exe(&self) -> Result<PathBuf, SetupError>;
    /// Dossier connu Program Files (pas une variable d'environnement).
    fn program_files(&self) -> Result<PathBuf, SetupError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Registered,
    AlreadyRegistered,
    Unregistered,
    NotPresent,
    Verified,
    /// `verify` : pas enregistre.
    NotRegistered,
    /// `verify` : enregistre differemment de l'attendu.
    Mismatch,
}

impl Outcome {
    pub fn exit_code(self) -> i32 {
        match self {
            Self::NotRegistered | Self::Mismatch => exit::NOT_REGISTERED,
            _ => exit::OK,
        }
    }
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Registered => "camera virtuelle enregistree",
            Self::AlreadyRegistered => "camera virtuelle deja enregistree",
            Self::Unregistered => "camera virtuelle retiree",
            Self::NotPresent => "camera virtuelle non enregistree, rien a retirer",
            Self::Verified => "enregistrement conforme",
            Self::NotRegistered => "non enregistree",
            Self::Mismatch => "enregistrement different de l'attendu",
        })
    }
}

/// Decision pure sur le booleen "eleve".
pub fn require_elevated(elevated: bool) -> Result<(), SetupError> {
    if elevated {
        Ok(())
    } else {
        Err(SetupError::NotElevated)
    }
}

/// Dossier verifie et droits d'acces du chemin de confiance (Program Files
/// jusqu'au dossier, l'exe elle-meme, et `extra_files`).
fn verified_install(
    platform: &dyn Platform,
    extra_files: &dyn Fn(&InstallDir) -> Vec<PathBuf>,
) -> Result<InstallDir, SetupError> {
    let exe = platform.current_exe()?;
    let pf = platform.program_files()?;
    let inst = resolve_install_dir(platform, &exe, &pf)?;
    let mut files: Vec<PathBuf> = Vec::new();
    if let Some(name) = exe.file_name() {
        files.push(inst.dir.join(name));
    }
    files.extend(extra_files(&inst));
    let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
    check_chain(platform, &inst.program_files, &inst.dir, &refs)?;
    Ok(inst)
}

fn path_str(p: &Path) -> Result<&str, SetupError> {
    // `strip_verbatim` a deja exige de l'UTF-8 valide.
    p.to_str()
        .ok_or(SetupError::Platform("chemin non UTF-8", 0))
}

pub fn run(
    command: Command,
    platform: &dyn Platform,
    registry: &mut dyn RegistryOps,
) -> Result<Outcome, SetupError> {
    match command {
        Command::Install => {
            require_elevated(platform.is_elevated()?)?;
            let dll = resolve_dll_path_checked(platform)?;
            Ok(match register(registry, path_str(&dll)?)? {
                RegisterOutcome::Registered => Outcome::Registered,
                RegisterOutcome::AlreadyRegistered => Outcome::AlreadyRegistered,
            })
        }
        Command::Uninstall => {
            require_elevated(platform.is_elevated()?)?;
            // La DLL peut deja etre absente a ce stade : seul le dossier est verifie.
            let inst = verified_install(platform, &|_| Vec::new())?;
            let expected = inst.dll_path();
            Ok(match unregister(registry, path_str(&expected)?)? {
                UnregisterOutcome::Removed => Outcome::Unregistered,
                UnregisterOutcome::NotPresent => Outcome::NotPresent,
            })
        }
        Command::Verify => {
            let dll = resolve_dll_path_checked(platform)?;
            Ok(match status(registry, path_str(&dll)?)? {
                Status::Registered => Outcome::Verified,
                Status::NotRegistered => Outcome::NotRegistered,
                Status::Mismatch => Outcome::Mismatch,
            })
        }
    }
}

/// Dossier + DLL resolus, droits verifies sur toute la chaine.
fn resolve_dll_path_checked(platform: &dyn Platform) -> Result<PathBuf, SetupError> {
    let exe = platform.current_exe()?;
    let pf = platform.program_files()?;
    let inst = resolve_install_dir(platform, &exe, &pf)?;
    let dll = resolve_dll_path(platform, &inst)?;
    let mut files: Vec<&Path> = vec![dll.as_path()];
    let exe_in_dir = exe.file_name().map(|n| inst.dir.join(n));
    if let Some(p) = exe_in_dir.as_deref() {
        files.push(p);
    }
    check_chain(platform, &inst.program_files, &inst.dir, &files)?;
    Ok(dll)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{AclReason, DirReason, DllReason};
    use crate::paths::{EntryKind, Inspected};
    use crate::registry::{Existing, KeyId, RegError, RegString, ValueName};
    use crate::security::{
        Ace, SecurityInfo, SID_ADMINISTRATORS, SID_SYSTEM, SID_TRUSTED_INSTALLER,
    };
    use std::collections::HashMap;
    use std::io;

    const PF: &str = "C:\\Program Files";
    const DIR: &str = "C:\\Program Files\\MinecraftVTubing";
    const EXE: &str = "C:\\Program Files\\MinecraftVTubing\\mcv-vcam-setup.exe";
    const DLL: &str = "C:\\Program Files\\MinecraftVTubing\\mcv_vcam.dll";

    fn locked_down() -> SecurityInfo {
        SecurityInfo {
            owner: SID_TRUSTED_INSTALLER.into(),
            dacl: Some(vec![
                Ace::Allow {
                    sid: SID_SYSTEM.into(),
                    mask: 0x1f01ff,
                    inherit_only: false,
                },
                Ace::Allow {
                    sid: SID_ADMINISTRATORS.into(),
                    mask: 0x1f01ff,
                    inherit_only: false,
                },
                Ace::Allow {
                    sid: "S-1-5-32-545".into(),
                    mask: 0x1200a9,
                    inherit_only: false,
                },
            ]),
        }
    }

    struct Fake {
        elevated: bool,
        exe: &'static str,
        entries: HashMap<String, Inspected>,
        security: HashMap<String, SecurityInfo>,
    }
    impl Fake {
        fn good() -> Fake {
            let mut f = Fake {
                elevated: true,
                exe: EXE,
                entries: HashMap::new(),
                security: HashMap::new(),
            };
            for (p, k) in [
                (PF, EntryKind::Directory),
                (DIR, EntryKind::Directory),
                (DLL, EntryKind::File),
            ] {
                f.entries.insert(
                    p.to_ascii_lowercase(),
                    Inspected {
                        final_path: format!("\\\\?\\{p}").into(),
                        kind: k,
                        is_reparse_point: false,
                    },
                );
            }
            for p in [PF, DIR, EXE, DLL] {
                f.security.insert(p.to_ascii_lowercase(), locked_down());
            }
            f
        }
    }
    impl FileSystem for Fake {
        fn inspect(&self, path: &Path) -> io::Result<Inspected> {
            self.entries
                .get(&path.to_string_lossy().to_ascii_lowercase())
                .cloned()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
    }
    impl SecurityReader for Fake {
        fn read_security(&self, path: &Path) -> io::Result<SecurityInfo> {
            self.security
                .get(&path.to_string_lossy().to_ascii_lowercase())
                .cloned()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
    }
    impl Platform for Fake {
        fn is_elevated(&self) -> Result<bool, SetupError> {
            Ok(self.elevated)
        }
        fn current_exe(&self) -> Result<PathBuf, SetupError> {
            Ok(PathBuf::from(self.exe))
        }
        fn program_files(&self) -> Result<PathBuf, SetupError> {
            Ok(PathBuf::from(PF))
        }
    }

    /// Registre qui journalise tout appel et rend un etat fixe.
    struct Rec {
        existing: Existing,
        log: Vec<String>,
    }
    impl Rec {
        fn empty() -> Rec {
            Rec {
                existing: Existing {
                    clsid_exists: false,
                    inproc_exists: false,
                    clsid_subkeys: 0,
                    default: RegString::Absent,
                    threading_model: RegString::Absent,
                },
                log: Vec::new(),
            }
        }
        fn registered(path: &str) -> Rec {
            let mut r = Rec::empty();
            r.existing = Existing {
                clsid_exists: true,
                inproc_exists: true,
                clsid_subkeys: 1,
                default: RegString::Text(path.into()),
                threading_model: RegString::Text("Both".into()),
            };
            r
        }
    }
    impl RegistryOps for Rec {
        fn inspect(&mut self) -> Result<Existing, RegError> {
            self.log.push("inspect".into());
            Ok(self.existing.clone())
        }
        fn create_key(&mut self, key: KeyId) -> Result<bool, RegError> {
            self.log.push(format!("create {key:?}"));
            Ok(true)
        }
        fn set_string(&mut self, key: KeyId, name: ValueName, value: &str) -> Result<(), RegError> {
            self.log.push(format!("set {key:?} {name:?} {value}"));
            Ok(())
        }
        fn delete_key(&mut self, key: KeyId) -> Result<(), RegError> {
            self.log.push(format!("delete {key:?}"));
            Ok(())
        }
    }

    fn untouched(r: &Rec) -> bool {
        r.log.is_empty()
    }

    #[test]
    fn refuses_when_not_elevated() {
        assert_eq!(require_elevated(true), Ok(()));
        assert_eq!(require_elevated(false), Err(SetupError::NotElevated));
        for cmd in [Command::Install, Command::Uninstall] {
            let mut p = Fake::good();
            p.elevated = false;
            let mut r = Rec::empty();
            assert_eq!(run(cmd, &p, &mut r), Err(SetupError::NotElevated));
            assert!(untouched(&r), "{cmd:?} ne doit pas toucher au registre");
        }
    }

    #[test]
    fn install_writes_the_verified_dll_path_only() {
        let p = Fake::good();
        let mut r = Rec::empty();
        assert_eq!(run(Command::Install, &p, &mut r), Ok(Outcome::Registered));
        assert_eq!(
            r.log,
            [
                "inspect".to_string(),
                "create Clsid".into(),
                "create Inproc".into(),
                format!("set Inproc Default {DLL}"),
                "set Inproc ThreadingModel Both".into(),
            ]
        );
    }

    #[test]
    fn install_is_idempotent_and_writes_nothing_the_second_time() {
        let p = Fake::good();
        let mut r = Rec::registered(DLL);
        assert_eq!(
            run(Command::Install, &p, &mut r),
            Ok(Outcome::AlreadyRegistered)
        );
        assert_eq!(r.log, ["inspect"]);
    }

    #[test]
    fn install_refuses_before_any_registry_access() {
        // Dossier hors Program Files.
        let mut p = Fake::good();
        p.exe = "C:\\Users\\u\\Desktop\\mcv-vcam-setup.exe";
        p.entries.insert(
            "c:\\users\\u\\desktop".into(),
            Inspected {
                final_path: "C:\\Users\\u\\Desktop".into(),
                kind: EntryKind::Directory,
                is_reparse_point: false,
            },
        );
        let mut r = Rec::empty();
        assert_eq!(
            run(Command::Install, &p, &mut r),
            Err(SetupError::InstallDir(DirReason::OutsideProgramFiles))
        );
        assert!(untouched(&r));

        // DLL absente.
        let mut p = Fake::good();
        p.entries.remove(&DLL.to_ascii_lowercase());
        let mut r = Rec::empty();
        assert_eq!(
            run(Command::Install, &p, &mut r),
            Err(SetupError::Dll(DllReason::Missing))
        );
        assert!(untouched(&r));

        // DLL remplacee par un lien symbolique.
        let mut p = Fake::good();
        p.entries.insert(
            DLL.to_ascii_lowercase(),
            Inspected {
                final_path: "\\\\?\\C:\\Users\\u\\evil.dll".into(),
                kind: EntryKind::File,
                is_reparse_point: true,
            },
        );
        let mut r = Rec::empty();
        assert_eq!(
            run(Command::Install, &p, &mut r),
            Err(SetupError::Dll(DllReason::ReparsePoint))
        );
        assert!(untouched(&r));
    }

    fn make_writable(p: &mut Fake, path: &str) {
        if let Some(Some(d)) = p
            .security
            .get_mut(&path.to_ascii_lowercase())
            .map(|s| s.dacl.as_mut())
        {
            d.push(Ace::Allow {
                sid: "S-1-5-32-545".into(),
                mask: 0x1301bf,
                inherit_only: false,
            });
        }
    }

    #[test]
    fn install_refuses_when_dll_dir_exe_or_root_is_writable_by_users() {
        for path in [PF, DIR, EXE, DLL] {
            for cmd in [Command::Install, Command::Verify, Command::Uninstall] {
                if cmd == Command::Uninstall && path == DLL {
                    continue; // l'uninstall ne depend pas de la DLL
                }
                let mut p = Fake::good();
                make_writable(&mut p, path);
                let mut r = Rec::registered(DLL);
                let res = run(cmd, &p, &mut r);
                assert!(
                    matches!(
                        res,
                        Err(SetupError::Acl {
                            reason: AclReason::WritableBy { .. },
                            ..
                        })
                    ),
                    "{cmd:?} {path}: {res:?}"
                );
                assert!(untouched(&r), "{cmd:?} {path}");
            }
        }
    }

    #[test]
    fn uninstall_works_even_if_the_dll_is_already_gone() {
        let mut p = Fake::good();
        p.entries.remove(&DLL.to_ascii_lowercase());
        let mut r = Rec::registered(DLL);
        assert_eq!(
            run(Command::Uninstall, &p, &mut r),
            Ok(Outcome::Unregistered)
        );
        assert_eq!(r.log, ["inspect", "delete Inproc", "delete Clsid"]);
    }

    #[test]
    fn uninstall_refuses_a_key_that_points_elsewhere() {
        let p = Fake::good();
        let mut r = Rec::registered("C:\\Users\\u\\evil.dll");
        assert_eq!(
            run(Command::Uninstall, &p, &mut r),
            Err(SetupError::ForeignRegistration)
        );
        assert_eq!(r.log, ["inspect"]);
    }

    #[test]
    fn verify_reports_without_writing() {
        let p = Fake::good();
        let mut r = Rec::registered(DLL);
        assert_eq!(run(Command::Verify, &p, &mut r), Ok(Outcome::Verified));
        let mut r = Rec::empty();
        let o = run(Command::Verify, &p, &mut r).unwrap();
        assert_eq!(o, Outcome::NotRegistered);
        assert_eq!(o.exit_code(), exit::NOT_REGISTERED);
        let mut r = Rec::registered("C:\\other.dll");
        let o = run(Command::Verify, &p, &mut r).unwrap();
        assert_eq!(o, Outcome::Mismatch);
        assert_eq!(o.exit_code(), exit::NOT_REGISTERED);
        assert!(r.log.iter().all(|l| l == "inspect"));
        // Verify ne demande pas l'elevation.
        let mut p = Fake::good();
        p.elevated = false;
        assert_eq!(
            run(Command::Verify, &p, &mut Rec::registered(DLL)),
            Ok(Outcome::Verified)
        );
    }

    #[test]
    fn exit_codes_are_distinct_per_refusal_reason() {
        let errors = [
            SetupError::Usage,
            SetupError::NotElevated,
            SetupError::Platform("x", 1),
            SetupError::InstallDir(DirReason::Redirected),
            SetupError::Dll(DllReason::Missing),
            SetupError::Acl {
                path: "p".into(),
                reason: AclReason::NoDacl,
            },
            SetupError::Registry(5),
            SetupError::ForeignRegistration,
            SetupError::RollbackFailed(5),
        ];
        let mut codes: Vec<i32> = errors.iter().map(SetupError::exit_code).collect();
        codes.push(exit::OK);
        codes.push(exit::NOT_REGISTERED);
        codes.push(exit::INTERNAL);
        let n = codes.len();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), n);
    }
}

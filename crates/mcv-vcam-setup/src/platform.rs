//! Implementations de production des traits (Windows). Safe : tout `unsafe`
//! est dans `sys`.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use std::fs::{self, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::app::Platform;
use crate::error::SetupError;
use crate::paths::{EntryKind, FileSystem, Inspected};
use crate::registry::{
    clsid_key_path, inproc_key_path, Existing, KeyId, RegError, RegString, RegistryOps, ValueName,
};
use crate::security::{SecurityInfo, SecurityReader};
use crate::sys;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const READ_CONTROL: u32 = 0x0002_0000;
const SHARE_ALL: u32 = 0x7;

/// Systeme reel : disque, jeton, dossiers connus.
pub struct WinPlatform;

impl FileSystem for WinPlatform {
    fn inspect(&self, path: &Path) -> io::Result<Inspected> {
        // Le dernier composant, ouvert sans suivre les liens (std ouvre avec
        // FILE_FLAG_OPEN_REPARSE_POINT) : est-ce un point d'analyse ?
        let own = fs::symlink_metadata(path)?;
        let is_reparse_point = own.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        // Chemin final par un handle ouvert (GetFinalPathNameByHandleW dans std) :
        // liens symboliques et jonctions de tous les composants resolus.
        let final_path = fs::canonicalize(path)?;
        let target = fs::metadata(&final_path)?;
        let kind = if target.is_dir() {
            EntryKind::Directory
        } else if target.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        Ok(Inspected {
            final_path,
            kind,
            is_reparse_point,
        })
    }
}

impl SecurityReader for WinPlatform {
    fn read_security(&self, path: &Path) -> io::Result<SecurityInfo> {
        // READ_CONTROL seulement : on ne demande aucun droit de modification.
        let file = OpenOptions::new()
            .access_mode(READ_CONTROL)
            .share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        sys::read_security(&file).map_err(|c| io::Error::from_raw_os_error(c as i32))
    }
}

impl Platform for WinPlatform {
    fn is_elevated(&self) -> Result<bool, SetupError> {
        sys::is_elevated().map_err(|c| SetupError::Platform("jeton du processus", c))
    }
    fn current_exe(&self) -> Result<PathBuf, SetupError> {
        std::env::current_exe().map_err(|e| {
            SetupError::Platform("chemin de l'exe", e.raw_os_error().unwrap_or(0) as u32)
        })
    }
    fn program_files(&self) -> Result<PathBuf, SetupError> {
        sys::program_files_dir().map_err(|c| SetupError::Platform("dossier Program Files", c))
    }
}

/// Registre reel : HKLM, vue 64 bits, cles fixes. Aucun test ne l'appelle.
pub struct HklmRegistry;

impl HklmRegistry {
    fn path(key: KeyId) -> String {
        match key {
            KeyId::Clsid => clsid_key_path(),
            KeyId::Inproc => inproc_key_path(),
        }
    }
}

fn read_value(key: &sys::RegKey, name: &str) -> Result<RegString, RegError> {
    Ok(match sys::reg_get_string(key, name).map_err(RegError)? {
        sys::Value::Absent => RegString::Absent,
        sys::Value::Text(t) => RegString::Text(t),
        sys::Value::Other => RegString::Other,
    })
}

impl RegistryOps for HklmRegistry {
    fn inspect(&mut self) -> Result<Existing, RegError> {
        let clsid = sys::reg_open(&clsid_key_path(), false).map_err(RegError)?;
        let inproc = sys::reg_open(&inproc_key_path(), false).map_err(RegError)?;
        let clsid_subkeys = match &clsid {
            Some(k) => sys::reg_subkey_count(k).map_err(RegError)?,
            None => 0,
        };
        let (default, threading_model) = match &inproc {
            Some(k) => (read_value(k, "")?, read_value(k, "ThreadingModel")?),
            None => (RegString::Absent, RegString::Absent),
        };
        Ok(Existing {
            clsid_exists: clsid.is_some(),
            inproc_exists: inproc.is_some(),
            clsid_subkeys,
            default,
            threading_model,
        })
    }

    fn create_key(&mut self, key: KeyId) -> Result<bool, RegError> {
        sys::reg_create(&Self::path(key))
            .map(|(_, created)| created)
            .map_err(RegError)
    }

    fn set_string(&mut self, key: KeyId, name: ValueName, value: &str) -> Result<(), RegError> {
        let k = sys::reg_open(&Self::path(key), true)
            .map_err(RegError)?
            .ok_or(RegError(2))?;
        let n = match name {
            ValueName::Default => "",
            ValueName::ThreadingModel => "ThreadingModel",
        };
        sys::reg_set_string(&k, n, value).map_err(RegError)
    }

    fn delete_key(&mut self, key: KeyId) -> Result<(), RegError> {
        sys::reg_delete(&Self::path(key)).map_err(RegError)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AclReason;
    use crate::security::{check_path, evaluate};

    #[test]
    fn program_files_comes_from_the_known_folder_api() {
        let pf = WinPlatform.program_files().unwrap();
        assert!(pf.is_absolute());
        assert!(pf.is_dir());
        assert!(pf.file_name().is_some_and(|n| n
            .to_string_lossy()
            .to_ascii_lowercase()
            .contains("program files")));
    }

    #[test]
    fn elevation_query_works_without_elevation() {
        // Quelle que soit la valeur (le runner CI est administrateur), l'appel reussit.
        assert!(WinPlatform.is_elevated().is_ok());
    }

    #[test]
    fn real_program_files_acl_is_accepted_read_only() {
        let pf = WinPlatform.program_files().unwrap();
        let info = WinPlatform.read_security(&pf).unwrap();
        assert_eq!(evaluate(&info), Ok(()), "{info:?}");
        assert_eq!(check_path(&WinPlatform, &pf), Ok(()));
    }

    #[test]
    fn real_temp_directory_with_default_acl_is_refused() {
        // Un dossier temporaire cree par l'utilisateur, ACL par defaut : le compte
        // utilisateur (non liste blanche) y a le controle total.
        let dir = std::env::temp_dir().join(format!("mcv-vcam-setup-acl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let r = check_path(&WinPlatform, &dir);
        let _ = std::fs::remove_dir(&dir);
        match r {
            Err(SetupError::Acl { reason, .. }) => assert!(matches!(
                reason,
                AclReason::WritableBy { .. } | AclReason::UntrustedOwner(_)
            )),
            other => panic!("attendu un refus ACL, obtenu {other:?}"),
        }
    }

    #[test]
    fn unreadable_security_is_a_refusal() {
        let missing = std::env::temp_dir().join("mcv-vcam-setup-does-not-exist-xyz");
        assert!(matches!(
            check_path(&WinPlatform, &missing),
            Err(SetupError::Acl { .. })
        ));
    }
}

//! Frontiere `unsafe` du crate : tous les appels Windows, et seulement eux.
//!
//! Aucune logique de decision ici : ce module lit (jeton, dossier connu,
//! descripteur de securite, registre) et ecrit (registre HKLM, vue 64 bits,
//! cles fixes passees par `registry`). Les octets bruts sont rendus a la
//! logique pure de `security` pour analyse. Les erreurs sont des codes bruts.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use std::ffi::c_void;
use std::fs::File;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, HLOCAL, WIN32_ERROR,
};
use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
use windows::Win32::Security::{
    AclSizeInformation, GetAce, GetAclInformation, GetLengthSid, GetTokenInformation, IsValidSid,
    TokenElevation, ACL, ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyExW, RegOpenKeyExW, RegQueryInfoKeyW,
    RegQueryValueExW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY,
    KEY_WRITE, REG_CREATED_NEW_KEY, REG_CREATE_KEY_DISPOSITION, REG_OPTION_NON_VOLATILE, REG_SZ,
    REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{FOLDERID_ProgramFilesX64, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

use crate::security::{parse_ace, parse_sid, SecurityInfo};

/// Code d'erreur brut (HRESULT ou Win32).
pub type Code = u32;

fn hr_code(e: windows::core::Error) -> Code {
    e.code().0 as u32
}

fn win32(e: WIN32_ERROR) -> Code {
    e.0
}

/// Ferme un handle a la sortie de portee.
struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: le handle a ete obtenu par OpenProcessToken, il est valide,
        // possede par cette garde uniquement, et ferme une seule fois ici.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Le jeton du processus est-il eleve ?
pub fn is_elevated() -> Result<bool, Code> {
    let mut token = HANDLE::default();
    // SAFETY: GetCurrentProcess rend un pseudo-handle toujours valide ;
    // `token` est une destination valide pour un handle, ecrite seulement en
    // cas de succes.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.map_err(hr_code)?;
    let token = OwnedHandle(token);
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0u32;
    // SAFETY: `token.0` est un handle de jeton ouvert avec TOKEN_QUERY ;
    // le tampon est un TOKEN_ELEVATION de la taille annoncee ; `returned` est
    // une destination valide.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some(std::ptr::from_mut(&mut elevation).cast::<c_void>()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    }
    .map_err(hr_code)?;
    Ok(elevation.TokenIsElevated != 0)
}

/// Dossier Program Files 64 bits par l'API de dossiers connus (jamais une
/// variable d'environnement).
pub fn program_files_dir() -> Result<PathBuf, Code> {
    // SAFETY: l'identifiant de dossier est une constante statique valide ;
    // pas de jeton (dossier de la machine) ; la chaine rendue est allouee par
    // le systeme (CoTaskMemAlloc), terminee par un zero.
    let ptr = unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFilesX64, KF_FLAG_DEFAULT, None) }
        .map_err(hr_code)?;
    // SAFETY: `ptr` est une chaine large terminee par un zero, valide jusqu'au
    // CoTaskMemFree ci-dessous ; copiee avant liberation.
    let text = unsafe { ptr.to_string() };
    // SAFETY: `ptr` vient de SHGetKnownFolderPath, n'a pas encore ete libere,
    // et n'est plus lu apres cet appel.
    unsafe { CoTaskMemFree(Some(ptr.0 as *const c_void)) };
    text.map(PathBuf::from).map_err(|_| 0x8007_000D)
}

/// Libere un descripteur de securite alloue par le systeme.
struct LocalGuard(*mut c_void);
impl Drop for LocalGuard {
    fn drop(&mut self) {
        // SAFETY: le pointeur est le descripteur rendu par GetSecurityInfo
        // (alloue par LocalAlloc), non libere ailleurs, et libere une seule
        // fois ici. Les pointeurs SID/ACL qui en dependent ne sont plus lus
        // apres la fin de `read_security`.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0)));
        }
    }
}

/// Proprietaire et DACL d'un fichier ou dossier ouvert (handle `file`).
pub fn read_security(file: &File) -> Result<SecurityInfo, Code> {
    let mut owner = PSID::default();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `file` est ouvert (donc son handle est valide pendant l'appel,
    // avec READ_CONTROL) ; les trois destinations sont des variables locales
    // valides ; les pointeurs rendus pointent dans `sd`, libere par la garde.
    let rc = unsafe {
        GetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut sd),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(win32(rc));
    }
    let _guard = LocalGuard(sd.0);

    let owner_sid = sid_to_string(owner).ok_or(0x8007_0539u32)?;
    if dacl.is_null() {
        return Ok(SecurityInfo {
            owner: owner_sid,
            dacl: None,
        });
    }

    let mut size = ACL_SIZE_INFORMATION::default();
    // SAFETY: `dacl` est non nul et pointe sur une ACL valide dans `sd` ;
    // `size` est une ACL_SIZE_INFORMATION de la taille annoncee.
    unsafe {
        GetAclInformation(
            dacl,
            std::ptr::from_mut(&mut size).cast::<c_void>(),
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    }
    .map_err(hr_code)?;

    let mut aces = Vec::new();
    for i in 0..size.AceCount {
        let mut p: *mut c_void = std::ptr::null_mut();
        // SAFETY: `i` < AceCount ; `dacl` valide ; `p` destination valide.
        unsafe { GetAce(dacl, i, &mut p) }.map_err(hr_code)?;
        if p.is_null() {
            return Err(0x8007_0539);
        }
        // SAFETY: GetAce rend un pointeur sur un ACE dans l'ACL ; les quatre
        // premiers octets (en-tete : type, drapeaux, taille) sont toujours
        // presents dans une ACL valide.
        let head = unsafe { std::slice::from_raw_parts(p.cast::<u8>(), 4) };
        let ace_size = usize::from(u16::from_le_bytes([head[2], head[3]]));
        if ace_size < 4 {
            return Err(0x8007_0539);
        }
        // SAFETY: la taille de l'ACE est celle de son propre en-tete et reste
        // dans l'ACL (le systeme a valide l'ACL) ; la tranche est lue avant la
        // liberation de `sd` et copiee dans des types possedes par `parse_ace`.
        let raw = unsafe { std::slice::from_raw_parts(p.cast::<u8>(), ace_size) };
        let ace = parse_ace(raw).map_err(|_| 0x8007_0539u32)?;
        aces.push(ace);
    }
    Ok(SecurityInfo {
        owner: owner_sid,
        dacl: Some(aces),
    })
}

fn sid_to_string(sid: PSID) -> Option<String> {
    if sid.0.is_null() {
        return None;
    }
    // SAFETY: `sid` est non nul et pointe sur un SID rendu par GetSecurityInfo,
    // encore valide (descripteur non libere) ; IsValidSid n'ecrit rien.
    if !unsafe { IsValidSid(sid) }.as_bool() {
        return None;
    }
    // SAFETY: le SID vient d'etre valide par IsValidSid.
    let len = unsafe { GetLengthSid(sid) } as usize;
    // SAFETY: un SID valide occupe exactement `len` octets lisibles.
    let bytes = unsafe { std::slice::from_raw_parts(sid.0.cast::<u8>(), len) };
    parse_sid(bytes)
}

// ---------------------------------------------------------------- registre

/// Cle HKLM ouverte, fermee a la sortie de portee.
pub struct RegKey(HKEY);
impl Drop for RegKey {
    fn drop(&mut self) {
        // SAFETY: `self.0` est une cle ouverte par RegOpenKeyExW ou
        // RegCreateKeyExW, possedee par cette valeur et fermee une seule fois.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

/// Ouvre `subkey` (sous HKLM, vue 64 bits). `None` si elle n'existe pas.
pub fn reg_open(subkey: &str, write: bool) -> Result<Option<RegKey>, Code> {
    let name = HSTRING::from(subkey);
    let access = if write {
        KEY_READ | KEY_WRITE | KEY_WOW64_64KEY
    } else {
        KEY_READ | KEY_WOW64_64KEY
    };
    let mut key = HKEY::default();
    // SAFETY: `name` est une chaine large terminee par un zero, valide
    // pendant l'appel ; `key` est une destination valide.
    let rc = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &name, None, access, &mut key) };
    match rc {
        ERROR_SUCCESS => Ok(Some(RegKey(key))),
        ERROR_FILE_NOT_FOUND => Ok(None),
        other => Err(win32(other)),
    }
}

/// Cree `subkey` si absente. Rend la cle et `true` si elle vient d'etre creee.
/// DACL par defaut heritee du parent (aucun descripteur personnalise).
pub fn reg_create(subkey: &str) -> Result<(RegKey, bool), Code> {
    let name = HSTRING::from(subkey);
    let mut key = HKEY::default();
    let mut disposition = REG_CREATE_KEY_DISPOSITION(0);
    // SAFETY: `name` est une chaine large terminee par un zero ; pas de classe
    // ni d'attributs de securite (NULL = DACL heritee) ; `key` et
    // `disposition` sont des destinations valides.
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            &name,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WRITE | KEY_WOW64_64KEY,
            None,
            &mut key,
            Some(&mut disposition),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(win32(rc));
    }
    Ok((RegKey(key), disposition == REG_CREATED_NEW_KEY))
}

/// Ecrit une valeur `REG_SZ` ; `name` vide = valeur par defaut.
pub fn reg_set_string(key: &RegKey, name: &str, value: &str) -> Result<(), Code> {
    let wname = HSTRING::from(name);
    let mut data: Vec<u8> = Vec::with_capacity((value.len() + 1) * 2);
    for unit in value.encode_utf16().chain(std::iter::once(0)) {
        data.extend_from_slice(&unit.to_le_bytes());
    }
    // SAFETY: `key` est ouverte en ecriture ; `wname` est terminee par un
    // zero ; `data` est un tampon valide contenant la chaine large et son zero
    // final, de la taille passee.
    let rc = unsafe { RegSetValueExW(key.0, &wname, None, REG_SZ, Some(&data)) };
    if rc == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(win32(rc))
    }
}

/// Resultat de la lecture d'une valeur.
pub enum Value {
    Absent,
    Text(String),
    Other,
}

const MAX_VALUE_BYTES: u32 = 32 * 1024;

/// Lit une valeur ; seul `REG_SZ` est reconnu (le reste est `Other`).
pub fn reg_get_string(key: &RegKey, name: &str) -> Result<Value, Code> {
    let wname = HSTRING::from(name);
    let mut ty = REG_VALUE_TYPE(0);
    let mut size = 0u32;
    // SAFETY: `key` est ouverte en lecture ; sans tampon, l'appel ne fait que
    // rendre type et taille dans des destinations valides.
    let rc = unsafe { RegQueryValueExW(key.0, &wname, None, Some(&mut ty), None, Some(&mut size)) };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(Value::Absent);
    }
    if rc != ERROR_SUCCESS {
        return Err(win32(rc));
    }
    if ty != REG_SZ || size > MAX_VALUE_BYTES || size & 1 != 0 {
        return Ok(Value::Other);
    }
    let mut buf = vec![0u8; size as usize];
    let mut size2 = size;
    // SAFETY: `buf` est un tampon valide de `size2` octets ; l'appel n'ecrit
    // jamais plus que `size2`.
    let rc = unsafe {
        RegQueryValueExW(
            key.0,
            &wname,
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut size2),
        )
    };
    if rc != ERROR_SUCCESS {
        // Valeur modifiee entre les deux appels (taille plus grande) : non reconnue.
        return Ok(Value::Other);
    }
    buf.truncate(size2 as usize);
    let units: Vec<u16> = buf
        .iter()
        .step_by(2)
        .zip(buf.iter().skip(1).step_by(2))
        .map(|(lo, hi)| u16::from_le_bytes([*lo, *hi]))
        .collect();
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    Ok(String::from_utf16(&units[..end]).map_or(Value::Other, Value::Text))
}

/// Nombre de sous-cles directes de `key`.
pub fn reg_subkey_count(key: &RegKey) -> Result<u32, Code> {
    let mut count = 0u32;
    // SAFETY: `key` est ouverte en lecture ; seule la destination du nombre de
    // sous-cles est fournie (valide), les autres arguments sont absents.
    let rc = unsafe {
        RegQueryInfoKeyW(
            key.0,
            None,
            None,
            None,
            Some(&mut count),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
    };
    if rc == ERROR_SUCCESS {
        Ok(count)
    } else {
        Err(win32(rc))
    }
}

/// Supprime `subkey` sous HKLM (vue 64 bits), NON recursivement : echoue si la
/// cle a des sous-cles. Une cle absente n'est pas une erreur.
pub fn reg_delete(subkey: &str) -> Result<(), Code> {
    let name = HSTRING::from(subkey);
    // SAFETY: `name` est une chaine large terminee par un zero ; la vue 64
    // bits est fixee par le drapeau ; pas de recursion (API non recursive).
    let rc = unsafe { RegDeleteKeyExW(HKEY_LOCAL_MACHINE, &name, KEY_WOW64_64KEY.0, None) };
    match rc {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        other => Err(win32(other)),
    }
}

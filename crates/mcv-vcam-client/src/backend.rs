//! Frontiere FFI COM / Media Foundation. Seul module du crate autorise a
//! contenir `unsafe` : un bloc par appel, chacun precede d'un `// SAFETY:`.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::thread::ThreadId;

use mcv_ipc::ids::{CAMERA_NAME, VCAM_CLSID_STR};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Media::MediaFoundation::{
    IMFAsyncCallback, IMFVirtualCamera, MFCreateVirtualCamera, MFIsVirtualCameraTypeSupported,
    MFShutdown, MFStartup, MFVirtualCameraAccess_CurrentUser, MFVirtualCameraLifetime_Session,
    MFVirtualCameraType_SoftwareCameraSource, MFSTARTUP_NOSOCKET, MF_VERSION,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY,
};
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, SHGetKnownFolderPath, ShellExecuteW, KF_FLAG_DEFAULT,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::{hresult, is_registered_path_ok, VcamError, VirtualCameraBackend};

/// Taille maximale acceptee pour la valeur de registre (en octets).
const MAX_REG_BYTES: u32 = 32 * 1024;

fn hr_err(e: &windows::core::Error) -> VcamError {
    VcamError::Hresult(e.code().0)
}

/// `GUID` entre accolades, `{8-4-4-4-12}` hexadecimal : forme verifiee avant
/// tout passage a Media Foundation ou au registre.
#[cfg(any(test, feature = "test-clsid"))]
fn is_braced_guid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 38 || b[0] != b'{' || b[37] != b'}' {
        return false;
    }
    b.iter().enumerate().all(|(i, &c)| match i {
        0 | 37 => true,
        9 | 14 | 19 | 24 => c == b'-',
        _ => c.is_ascii_hexdigit(),
    })
}

pub struct MfBackend {
    clsid: String,
    name: HSTRING,
    /// Thread qui a appele `thread_init` : seul autorise a toucher a `cam`.
    owner: Option<ThreadId>,
    com_init: bool,
    mf_init: bool,
    cam: Option<IMFVirtualCamera>,
}

// SAFETY: `IMFVirtualCamera` n'est pas `Send` pour le compilateur (pointeur
// brut), mais `cam` ne devient `Some` que dans `start`, qui refuse de
// s'executer ailleurs que sur le thread `owner` (fixe par `thread_init`).
// Un `MfBackend` deplace vers un autre thread (le thread dedie) a donc
// `cam == None`, et si un objet vivant etait deplace ensuite, toutes les
// methodes refusent d'y toucher hors du thread proprietaire et `Drop` le
// fuit au lieu de le liberer ailleurs. Aucun objet COM ne traverse un thread.
unsafe impl Send for MfBackend {}

impl MfBackend {
    /// Camera de production : CLSID et nom partages (`mcv_ipc::ids`).
    pub fn new() -> Self {
        Self::build(VCAM_CLSID_STR.to_owned())
    }

    /// Variante reservee aux essais (CLSID alternatif). Absente des builds de
    /// production : feature `test-clsid` (non activee par defaut) ou tests.
    /// `None` si la chaine n'est pas un GUID entre accolades.
    #[cfg(any(test, feature = "test-clsid"))]
    pub fn with_clsid(clsid: &str) -> Option<Self> {
        is_braced_guid(clsid).then(|| Self::build(clsid.to_owned()))
    }

    fn build(clsid: String) -> Self {
        Self {
            clsid,
            name: HSTRING::from(CAMERA_NAME),
            owner: None,
            com_init: false,
            mf_init: false,
            cam: None,
        }
    }

    fn on_owner_thread(&self) -> bool {
        self.owner == Some(std::thread::current().id())
    }

    fn create(&self) -> Result<IMFVirtualCamera, VcamError> {
        if !self.on_owner_thread() {
            return Err(VcamError::Hresult(hresult::RPC_E_WRONG_THREAD));
        }
        if !self.mf_init {
            return Err(VcamError::Hresult(hresult::CO_E_NOTINITIALIZED));
        }
        let clsid = HSTRING::from(self.clsid.as_str());
        // SAFETY: appel sur le thread proprietaire apres CoInitializeEx et
        // MFStartup ; `self.name` et `clsid` sont des HSTRING valides et
        // terminees par NUL qui vivent plus longtemps que l'appel ; la
        // categorie est `None`. Le resultat est un objet COM possede.
        unsafe {
            MFCreateVirtualCamera(
                MFVirtualCameraType_SoftwareCameraSource,
                MFVirtualCameraLifetime_Session,
                MFVirtualCameraAccess_CurrentUser,
                &self.name,
                &clsid,
                None,
            )
        }
        .map_err(|e| hr_err(&e))
    }

    /// `Remove` puis `Shutdown`, erreurs ignorees, puis liberation.
    fn discard(cam: IMFVirtualCamera) {
        // SAFETY: `cam` est un objet COM valide possede ici, utilise sur le
        // thread proprietaire (appelants : `start`, `stop`, `remove_stale`,
        // qui verifient le thread). Les erreurs sont volontairement ignorees
        // (Remove renvoie 0xC00D36B2 ou 0xC00D36D5 si rien n'est a retirer).
        unsafe {
            let _ = cam.Remove();
        }
        // SAFETY: meme invariant ; `Shutdown` libere les ressources de la camera.
        unsafe {
            let _ = cam.Shutdown();
        }
        drop(cam);
    }

    fn registered_dll_path(&self) -> Option<PathBuf> {
        let subkey = HSTRING::from(format!(
            "Software\\Classes\\CLSID\\{}\\InprocServer32",
            self.clsid
        ));
        // REG_SZ seulement, jamais d'expansion de variables d'environnement.
        let flags = RRF_RT_REG_SZ | RRF_NOEXPAND | RRF_SUBKEY_WOW6464KEY;
        let mut size = 0u32;
        // SAFETY: `subkey` est une HSTRING valide terminee par NUL ; sans
        // tampon de donnees, la fonction ne fait qu'ecrire la taille requise
        // dans `size`, variable locale valide. Lecture seule de HKLM.
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &subkey,
                PCWSTR::null(),
                flags,
                None,
                None,
                Some(&mut size),
            )
        };
        if rc.0 != 0 || !(2..=MAX_REG_BYTES).contains(&size) {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        let mut cap = size;
        // SAFETY: `buf` offre au moins `cap` octets (arrondi par exces a un
        // nombre pair), `cap` est la capacite annoncee ; le pointeur reste
        // valide pendant l'appel ; `subkey` comme ci-dessus.
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &subkey,
                PCWSTR::null(),
                flags,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut cap),
            )
        };
        if rc.0 != 0 {
            return None;
        }
        // `cap` (octets) est borne par la capacite : prefixe valide de `buf`.
        let units = ((cap as usize) / 2).min(buf.len());
        let slice = buf.get(..units)?;
        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        let text = OsString::from_wide(slice.get(..end)?);
        if text.is_empty() {
            return None;
        }
        Some(PathBuf::from(text))
    }
}

impl Default for MfBackend {
    fn default() -> Self {
        Self::new()
    }
}

fn program_files_dir() -> Option<PathBuf> {
    // SAFETY: `FOLDERID_ProgramFiles` est une constante valide ; sans jeton
    // (`None`) on interroge le dossier connu du systeme. Le PWSTR renvoye est
    // alloue par COM : copie dans une String puis libere par CoTaskMemFree.
    let raw =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) }.ok()?;
    // SAFETY: `raw` est une chaine UTF-16 terminee par NUL fournie par le
    // systeme, valide jusqu'au `CoTaskMemFree` ci-dessous.
    let text = unsafe { raw.to_string() };
    // SAFETY: `raw.0` a ete alloue par `SHGetKnownFolderPath` (doc : a
    // liberer par CoTaskMemFree) et n'est plus utilise apres cet appel.
    unsafe { CoTaskMemFree(Some(raw.0 as *const _)) };
    text.ok().map(PathBuf::from)
}

impl VirtualCameraBackend for MfBackend {
    fn is_supported(&self) -> bool {
        // SAFETY: appel sans pointeur ; renvoie un BOOL. Toute erreur vaut "non supporte".
        unsafe { MFIsVirtualCameraTypeSupported(MFVirtualCameraType_SoftwareCameraSource) }
            .map(|b| b.as_bool())
            .unwrap_or(false)
    }

    fn is_installed(&self) -> bool {
        let Some(registered) = self.registered_dll_path() else {
            return false;
        };
        let Some(root) = program_files_dir() else {
            return false;
        };
        // Forme finale : resout jonctions et liens (et exige que la DLL existe).
        let (Ok(final_dll), Ok(final_root)) = (
            std::fs::canonicalize(&registered),
            std::fs::canonicalize(&root),
        ) else {
            return false;
        };
        is_registered_path_ok(&final_dll, &final_root)
    }

    fn start(&mut self) -> Result<(), VcamError> {
        if self.cam.is_some() {
            return Ok(());
        }
        let cam = self.create()?;
        // SAFETY: `cam` est un objet COM valide, sur le thread proprietaire
        // (verifie par `create`) ; pas de rappel asynchrone (`None`).
        let started = unsafe { cam.Start(None::<&IMFAsyncCallback>) };
        match started {
            Ok(()) => {
                self.cam = Some(cam);
                Ok(())
            }
            Err(e) => {
                // Ne laisse rien de cree apres un echec.
                Self::discard(cam);
                Err(hr_err(&e))
            }
        }
    }

    fn stop(&mut self) {
        if !self.on_owner_thread() {
            return;
        }
        if let Some(cam) = self.cam.take() {
            Self::discard(cam);
        }
    }

    fn remove_stale(&mut self) {
        if self.cam.is_some() {
            return;
        }
        if let Ok(cam) = self.create() {
            Self::discard(cam);
        }
    }

    fn thread_init(&mut self) -> Result<(), VcamError> {
        if self.mf_init && self.on_owner_thread() {
            return Ok(()); // idempotent : un seul appariement init/exit
        }
        if !self.com_init {
            // SAFETY: appel sur le thread dedie, qui ne fait aucun autre COM
            // avant ; MTA, jamais de pompe de messages requise. Le drapeau
            // `com_init` garantit un seul CoInitializeEx par CoUninitialize.
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
                .ok()
                .map_err(|e| hr_err(&e))?;
            self.com_init = true;
            self.owner = Some(std::thread::current().id());
        } else if !self.on_owner_thread() {
            return Err(VcamError::Hresult(hresult::RPC_E_WRONG_THREAD));
        }
        // SAFETY: COM initialise sur ce thread ; sans socket (aucun reseau).
        // Appaire avec `MFShutdown` dans `thread_exit`.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }.map_err(|e| hr_err(&e))?;
        self.mf_init = true;
        Ok(())
    }

    fn thread_exit(&mut self) {
        if !self.on_owner_thread() {
            return;
        }
        if let Some(cam) = self.cam.take() {
            Self::discard(cam);
        }
        if self.mf_init {
            // SAFETY: appaire avec le `MFStartup` reussi de `thread_init`, meme thread.
            unsafe {
                let _ = MFShutdown();
            }
            self.mf_init = false;
        }
        if self.com_init {
            // SAFETY: appaire avec le `CoInitializeEx` reussi de
            // `thread_init`, meme thread ; aucun objet COM ne subsiste
            // (la camera a ete retiree et liberee ci-dessus).
            unsafe { CoUninitialize() };
            self.com_init = false;
        }
    }
}

impl Drop for MfBackend {
    fn drop(&mut self) {
        if let Some(cam) = self.cam.take() {
            if self.on_owner_thread() {
                Self::discard(cam);
            } else {
                // Ne jamais liberer un objet COM sur un autre thread : fuite voulue.
                std::mem::forget(cam);
            }
        }
    }
}

/// Ouvre `ms-settings:privacy-webcam` (chaine fixe, aucun argument libre).
/// Non bloquant : le `ShellExecute` part sur un thread ephemere et `on_done`
/// (appele sur ce thread) recoit `true` si Windows a accepte la demande
/// (code de retour > 32), `false` sinon. Si le thread ne peut pas etre cree,
/// `on_done` n'est pas appele.
pub fn open_privacy_settings(on_done: impl FnOnce(bool) + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("mcv-open-settings".into())
        .spawn(move || {
            // SAFETY: thread ephemere ; STA comme l'exige ShellExecute ; si
            // l'init echoue on n'appelle pas CoUninitialize.
            let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
            // SAFETY: toutes les chaines sont des HSTRING/litteraux valides
            // terminees par NUL et vivantes pendant l'appel ; pas de fenetre
            // parente, pas de parametres, pas de repertoire : seule la
            // constante `ms-settings:privacy-webcam` est transmise.
            let instance = unsafe {
                ShellExecuteW(
                    Some(HWND::default()),
                    &HSTRING::from("open"),
                    &HSTRING::from("ms-settings:privacy-webcam"),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                )
            };
            // Doc ShellExecute : une valeur > 32 signifie le succes.
            let ok = instance.0 as isize > 32;
            if com {
                // SAFETY: appaire avec le CoInitializeEx reussi ci-dessus.
                unsafe { CoUninitialize() };
            }
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| on_done(ok)));
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn braced_guid_validation() {
        assert!(is_braced_guid(VCAM_CLSID_STR));
        assert!(is_braced_guid("{ed53a7fa-3b19-4592-9a3f-07518c2b30de}"));
        assert!(!is_braced_guid("ed53a7fa-3b19-4592-9a3f-07518c2b30de"));
        assert!(!is_braced_guid("{ed53a7fa-3b19-4592-9a3f-07518c2b30d}"));
        assert!(!is_braced_guid("{ed53a7fa-3b19-4592-9a3f-07518c2b30dg}"));
        assert!(!is_braced_guid("{ed53a7fa_3b19-4592-9a3f-07518c2b30de}"));
        assert!(!is_braced_guid("{..\\..\\Software\\x}"));
    }

    #[test]
    fn with_clsid_rejects_non_guid() {
        assert!(MfBackend::with_clsid("not a guid").is_none());
        assert!(MfBackend::with_clsid(VCAM_CLSID_STR).is_some());
    }

    #[test]
    fn thread_init_is_idempotent_and_exit_pairs_once() {
        let mut b = MfBackend::new();
        let first = b.thread_init();
        let second = b.thread_init();
        assert_eq!(first, second, "second call repeats the outcome, no re-init");
        b.thread_exit();
        assert!(!b.com_init && !b.mf_init);
        b.thread_exit(); // deuxieme sortie : sans effet
    }

    #[test]
    fn create_refuses_while_mf_is_not_initialised() {
        let mut b = MfBackend::new();
        b.owner = Some(std::thread::current().id());
        assert_eq!(
            b.start(),
            Err(VcamError::Hresult(hresult::CO_E_NOTINITIALIZED))
        );
    }

    #[test]
    fn backend_refuses_to_create_off_its_owner_thread() {
        // Sans thread_init, aucun thread n'est proprietaire : refus, pas de COM.
        let mut b = MfBackend::new();
        assert_eq!(
            b.start(),
            Err(VcamError::Hresult(hresult::RPC_E_WRONG_THREAD))
        );
        b.stop();
        b.remove_stale();
    }
}

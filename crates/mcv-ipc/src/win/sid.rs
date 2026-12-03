//! SID : conversion chaine <-> binaire, comparaison, identite du token.
//!
//! Mecanisme d'identite retenu : S-A (le SID de l'utilisateur est lu dans le
//! jeton d'usurpation du thread courant). Voir `local_user_sid_from_thread_token`.

use std::ffi::c_void;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSidToSidW};
use windows::Win32::Security::{
    EqualSid, GetTokenInformation, TokenUser, PSID, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken,
};

use super::guard::{LocalPtr, OwnedHandle};
use super::SectionError;
use crate::policy::validate_sid_string;

/// Longueur maximale d'un SID en chaine accepte par `Sid::parse`.
const MAX_SID_STRING: usize = 128;
/// Taille maximale d'un `TOKEN_USER` (SID de 68 octets au plus + structure).
const MAX_TOKEN_USER_BYTES: u32 = 512;

/// SID binaire alloue par le systeme (libere au `Drop`).
pub(super) struct Sid(LocalPtr);

impl Sid {
    /// Convertit un SID en chaine (`S-1-5-19`) en SID binaire. La chaine doit
    /// etre courte, sans NUL ; le systeme refuse le reste.
    pub(super) fn parse(text: &str) -> Result<Self, SectionError> {
        if text.len() > MAX_SID_STRING || text.contains('\0') || !text.is_ascii() {
            return Err(SectionError::InvalidSid);
        }
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sid = PSID::default();
        // SAFETY: `wide` est une chaine UTF-16 terminee par NUL qui vit
        // pendant l'appel ; `sid` est un pointeur de sortie valide. En cas de
        // succes le SID est alloue par `LocalAlloc`, repris par `LocalPtr`.
        let result = unsafe { ConvertStringSidToSidW(PCWSTR(wide.as_ptr()), &mut sid) };
        match result {
            Ok(()) if !sid.0.is_null() => {
                // SAFETY: bloc alloue par `ConvertStringSidToSidW`, a liberer
                // par `LocalFree`, sans autre proprietaire.
                Ok(Self(unsafe { LocalPtr::new(sid.0) }))
            }
            _ => Err(SectionError::InvalidSid),
        }
    }

    pub(super) fn psid(&self) -> PSID {
        PSID(self.0.as_ptr())
    }
}

/// Egalite de deux SID (`EqualSid`).
///
/// # Safety
/// `a` et `b` doivent pointer sur des SID valides (`IsValidSid`) et
/// entierement lisibles, vivants pendant l'appel.
pub(super) unsafe fn sid_equal(a: PSID, b: PSID) -> bool {
    // SAFETY: precondition de la fonction.
    unsafe { EqualSid(a, b) }.is_ok()
}

/// Ecrit un SID binaire valide en chaine `S-1-...`.
pub(super) fn sid_to_string(sid: PSID) -> Result<String, SectionError> {
    let mut text = PWSTR::null();
    // SAFETY: `sid` est un SID valide vivant pendant l'appel ; `text` est un
    // pointeur de sortie valide. La chaine rendue est a liberer par
    // `LocalFree` : reprise par `LocalPtr` juste apres.
    let result = unsafe { ConvertSidToStringSidW(sid, &mut text) };
    // SAFETY: chaine allouee par `ConvertSidToStringSidW`, a liberer par
    // `LocalFree`, sans autre proprietaire.
    let _owner = unsafe { LocalPtr::new(text.0.cast::<c_void>()) };
    result.map_err(|e| SectionError::from_windows(&e))?;
    if text.is_null() {
        return Err(SectionError::BadData);
    }
    // SAFETY: `text` est une chaine UTF-16 terminee par NUL rendue par le
    // systeme, vivante tant que `_owner` n'est pas libere (apres cette ligne).
    unsafe { text.to_string() }.map_err(|_| SectionError::BadData)
}

/// SID de l'utilisateur d'un jeton (`TokenUser`), en chaine.
fn token_user_sid(token: &OwnedHandle) -> Result<String, SectionError> {
    let mut needed = 0u32;
    // SAFETY: premier appel de dimensionnement : aucun tampon (`None`, taille
    // 0), `needed` est un pointeur de sortie valide ; l'echec
    // ERROR_INSUFFICIENT_BUFFER est attendu et ignore.
    let _ = unsafe { GetTokenInformation(token.raw(), TokenUser, None, 0, &mut needed) };
    if needed == 0 || needed > MAX_TOKEN_USER_BYTES {
        return Err(SectionError::BadData);
    }
    // Tampon de u64 : alignement 8, suffisant pour TOKEN_USER.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    let capacity = (buffer.len() * 8) as u32;
    // SAFETY: `buffer` fait `capacity` octets (>= `needed`), aligne et vivant
    // pendant l'appel ; `needed` est un pointeur de sortie valide.
    unsafe {
        GetTokenInformation(
            token.raw(),
            TokenUser,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            capacity,
            &mut needed,
        )
    }
    .map_err(|e| SectionError::from_windows(&e))?;
    let token_user = buffer.as_ptr().cast::<TOKEN_USER>();
    // SAFETY: le tampon vient d'etre rempli par `GetTokenInformation` avec un
    // `TOKEN_USER` valide, aligne ; le pointeur `Sid` rendu pointe dans ce meme
    // tampon, qui vit jusqu'a la fin de la fonction.
    let sid = unsafe { (*token_user).User.Sid };
    sid_to_string(sid)
}

/// SID de l'utilisateur du processus courant (jeton du processus), non
/// valide : l'appelant le passe a `section_name` / `section_sddl`, qui le
/// refusent s'il n'est pas de la forme `S-1-5-21-...-RID>=1000` (compte Entra
/// ID `S-1-12-1-...` par exemple : `InvalidSid`).
pub fn current_user_sid() -> Result<String, SectionError> {
    let mut token = HANDLE::default();
    // SAFETY: `GetCurrentProcess` n'a aucune precondition (pseudo-handle).
    let process = unsafe { GetCurrentProcess() };
    // SAFETY: `process` est un pseudo-handle toujours valide ; `token` est un
    // pointeur de sortie valide. La poignee obtenue est reprise par
    // `OwnedHandle` (fermee au `Drop`).
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }
        .map_err(|e| SectionError::from_windows(&e))?;
    // SAFETY: poignee de jeton que `OpenProcessToken` vient de rendre.
    let token = unsafe { OwnedHandle::new(token) };
    token_user_sid(&token)
}

/// SID brut du jeton d'usurpation du thread courant, sans filtrage de politique.
pub(super) fn thread_token_sid_raw() -> Option<String> {
    let mut token = HANDLE::default();
    // SAFETY: `GetCurrentThread` n'a aucune precondition (pseudo-handle).
    let thread = unsafe { GetCurrentThread() };
    // SAFETY: `thread` est un pseudo-handle toujours valide ; `token` est un
    // pointeur de sortie valide. `OpenAsSelf = true` : le controle d'acces est
    // fait avec le jeton du processus, ce qui permet de lire un jeton
    // d'usurpation de niveau Identification. Poignee reprise par
    // `OwnedHandle` ; un thread qui n'usurpe personne echoue (ERROR_NO_TOKEN).
    unsafe { OpenThreadToken(thread, TOKEN_QUERY, true, &mut token) }.ok()?;
    // SAFETY: poignee de jeton que `OpenThreadToken` vient de rendre.
    let token = unsafe { OwnedHandle::new(token) };
    token_user_sid(&token).ok()
}

/// Mecanisme S-A : SID de l'utilisateur dans le jeton d'usurpation du thread
/// courant (le Frame Server usurpe-t-il l'appelant ? a valider avec la vraie
/// DLL, Tache 5). `None` si le thread n'usurpe personne, si le jeton est
/// illisible, ou si le SID n'est pas un compte utilisateur accepte par
/// `validate_sid_string` (LocalService lui-meme, SYSTEM, anonyme, groupes...).
///
/// **`None` signifie "pas de camera pour ce client" : l'appelant echoue ferme**
/// (ne cree aucune section, sert l'image de remplacement). Ne jamais deduire un
/// SID d'une autre source (processus, session, nom) en repli.
///
/// Niveau d'usurpation : non lu, volontairement. `OpenThreadToken` refuse un
/// jeton de niveau Anonymous, `OpenAsSelf = true` permet de lire le SID d'un
/// jeton de niveau Identification (suffisant : on ne s'en sert que pour
/// l'identite, jamais pour agir au nom du client), et la politique rejette
/// LocalService, SYSTEM et anonyme.
pub fn local_user_sid_from_thread_token() -> Option<String> {
    let sid = thread_token_sid_raw()?;
    validate_sid_string(&sid).then_some(sid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Security::{ImpersonateSelf, RevertToSelf, SecurityImpersonation};

    /// Annule l'usurpation meme si le test panique.
    struct Impersonation;

    impl Impersonation {
        fn start() -> Self {
            // SAFETY: `ImpersonateSelf` n'a pas de precondition ; l'usurpation
            // ne concerne que le thread du test et est annulee par `Drop`.
            unsafe { ImpersonateSelf(SecurityImpersonation) }.unwrap();
            Self
        }
    }

    impl Drop for Impersonation {
        fn drop(&mut self) {
            // SAFETY: annule l'usurpation du thread courant ; sans precondition.
            let _ = unsafe { RevertToSelf() };
        }
    }

    #[test]
    fn no_impersonation_gives_none() {
        assert_eq!(thread_token_sid_raw(), None);
        assert_eq!(local_user_sid_from_thread_token(), None);
    }

    #[test]
    fn impersonated_thread_gives_the_process_user() {
        let me = current_user_sid().unwrap();
        let _imp = Impersonation::start();
        assert_eq!(thread_token_sid_raw().as_deref(), Some(me.as_str()));
        // Le filtre de politique s'applique : un RID < 1000 (compte du
        // runner CI par exemple) ou un compte Entra ID donne `None`.
        assert_eq!(
            local_user_sid_from_thread_token().is_some(),
            validate_sid_string(&me)
        );
    }

    #[test]
    fn sid_parse_rejects_malformed_input() {
        let long = format!("S-1-5-21-{}", "1".repeat(500));
        for bad in [
            "",
            "S-1-5-21-1)(A;;GA;;;WD",
            "S-1-5-19\0",
            "garbage",
            "S-1-\u{e9}",
            long.as_str(),
        ] {
            assert!(Sid::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn sid_roundtrip_and_equality() {
        let a = Sid::parse("S-1-5-19").unwrap();
        let b = Sid::parse("S-1-5-19").unwrap();
        let c = Sid::parse("S-1-5-18").unwrap();
        // SAFETY: SID valides issus de `Sid::parse`, vivants.
        assert!(unsafe { sid_equal(a.psid(), b.psid()) });
        // SAFETY: idem.
        assert!(!unsafe { sid_equal(a.psid(), c.psid()) });
        assert_eq!(sid_to_string(a.psid()).unwrap(), "S-1-5-19");
    }
}

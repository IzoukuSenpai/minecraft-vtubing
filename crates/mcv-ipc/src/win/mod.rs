//! Section partagee nommee Windows : creation (cote DLL, LocalService),
//! ouverture verifiee (cote app) et identite de l'utilisateur.
//!
//! C'est la frontiere de securite entre un processus utilisateur et une DLL
//! chargee dans un service. Regles :
//!
//! - seule la DLL (LocalService) cree la section `Global\` ; son descripteur
//!   est `O:LSD:P` + exactement LocalService et le SID de l'utilisateur ;
//! - l'app ouvre, puis verifie sur la POIGNEE (pas sur le nom, donc sans
//!   course) que le proprietaire est LocalService et que la DACL est
//!   exactement attendue (ni plus, ni moins, ni masque different, ni ACE
//!   herite ou de refus, ni DACL nulle), AVANT de mapper la vue ;
//! - la taille reelle de la vue est mesuree (le systeme arrondit a la page) ;
//! - un seul ecrivain par section : un verrou nomme (`WriterLock`), cree par
//!   l'app, disparait avec le dernier handle donc avec le processus ;
//! - aucune poignee n'est heritable ; aucun nom n'est utilise sans validation
//!   stricte (`prefixe + 32 hexa minuscules`).
//!
//! Tout `unsafe` du crate est ici : un bloc par appel, `// SAFETY:` obligatoire
//! (lints clippy `undocumented_unsafe_blocks` et `multiple_unsafe_ops_per_block`).

mod guard;
mod section;
mod sid;

pub use section::{
    create_section, open_section_for_writing, open_section_verified, Section, WriterSection,
};
pub use sid::{current_user_sid, local_user_sid_from_thread_token};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SectionError {
    #[error("access denied")]
    Denied,
    #[error("not found")]
    NotFound,
    #[error("owner mismatch")]
    WrongOwner,
    #[error("unexpected acl")]
    UnexpectedAcl,
    #[error("too small")]
    TooSmall,
    #[error("os error {0:#x}")]
    Os(u32),
    /// Nom de section refuse par la validation (hors `prefixe + 32 hexa`).
    #[error("invalid section name")]
    InvalidName,
    /// SID refuse par `validate_sid_string` (par exemple un compte Entra ID,
    /// un RID < 1000) ou different de celui du processus pour l'ecrivain.
    #[error("invalid sid")]
    InvalidSid,
    /// Un autre ecrivain tient deja cette section (de la meme session et du
    /// meme utilisateur). Transitoire apres un plantage de l'app (le processus
    /// plante peut rester en vie quelques secondes sous le rapport d'erreurs
    /// Windows) : l'appelant doit reessayer, pas afficher une erreur definitive.
    #[error("writer busy")]
    WriterBusy,
    /// Donnee systeme inattendue (conversion de chaine ou de jeton impossible).
    #[error("unexpected system data")]
    BadData,
}

impl SectionError {
    /// Traduit un code Win32 : les refus attendus ont leur propre variante.
    pub(crate) fn from_win32(code: u32) -> Self {
        match code {
            5 => Self::Denied,
            2 | 3 => Self::NotFound,
            other => Self::Os(other),
        }
    }

    /// Code Win32 d'une erreur `windows` (un `HRESULT` `0x8007xxxx` en porte un).
    pub(crate) fn from_windows(err: &windows::core::Error) -> Self {
        let code = err.code().0 as u32;
        if code >> 16 == 0x8007 {
            Self::from_win32(code & 0xFFFF)
        } else {
            Self::Os(code)
        }
    }
}

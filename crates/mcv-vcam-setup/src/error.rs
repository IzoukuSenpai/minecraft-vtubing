//! Erreurs et codes de sortie (un code distinct par motif de refus).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use thiserror::Error;

/// Codes de sortie du processus. Stables : l'installeur s'appuie dessus.
pub mod exit {
    pub const OK: i32 = 0;
    /// `verify` : pas enregistre, ou enregistrement different de l'attendu.
    pub const NOT_REGISTERED: i32 = 1;
    pub const USAGE: i32 = 2;
    pub const NOT_ELEVATED: i32 = 3;
    pub const PLATFORM: i32 = 4;
    pub const INSTALL_DIR: i32 = 5;
    pub const DLL: i32 = 6;
    pub const ACL: i32 = 7;
    pub const REGISTRY: i32 = 8;
    pub const FOREIGN_REGISTRATION: i32 = 9;
    pub const ROLLBACK_FAILED: i32 = 10;
    /// Panique interne interceptee (aucune sortie de panique, aucun detail).
    pub const INTERNAL: i32 = 11;
}

/// Motif de refus pour le dossier d'installation (le dossier de l'exe).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum DirReason {
    #[error("chemin de l'exe sans dossier parent")]
    NoParent,
    #[error("chemin relatif, UNC ou non standard")]
    BadForm,
    #[error("dossier illisible ou absent")]
    Unreadable,
    #[error("ce n'est pas un dossier")]
    NotDirectory,
    #[error("point d'analyse (lien ou jonction)")]
    ReparsePoint,
    #[error("chemin redirige par un lien ou une jonction")]
    Redirected,
    #[error("hors du dossier Program Files, ou Program Files lui-meme")]
    OutsideProgramFiles,
}

/// Motif de refus pour la DLL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum DllReason {
    #[error("absente ou illisible")]
    Missing,
    #[error("ce n'est pas un fichier ordinaire")]
    NotRegularFile,
    #[error("point d'analyse (lien symbolique)")]
    ReparsePoint,
    #[error("chemin redirige")]
    Redirected,
    #[error("hors du dossier Program Files")]
    OutsideProgramFiles,
}

/// Motif de refus d'une liste de controle d'acces.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AclReason {
    #[error("pas de DACL (acces total pour tous)")]
    NoDacl,
    #[error("proprietaire non approuve ({0})")]
    UntrustedOwner(String),
    #[error("droit d'ecriture accorde a un SID non administrateur ({sid}, masque {mask:#x})")]
    WritableBy { sid: String, mask: u32 },
    #[error("entree de controle d'acces non reconnue (type {0})")]
    UnsupportedAce(u8),
    #[error("descripteur de securite illisible")]
    Malformed,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SetupError {
    #[error("usage : mcv-vcam-setup install | uninstall | verify")]
    Usage,
    #[error("droits d'administrateur requis (processus non eleve)")]
    NotElevated,
    #[error("appel systeme en echec : {0} (code {1:#010x})")]
    Platform(&'static str, u32),
    #[error("dossier d'installation refuse : {0}")]
    InstallDir(DirReason),
    #[error("DLL refusee : {0}")]
    Dll(DllReason),
    #[error("droits d'acces trop ouverts sur {path} : {reason}")]
    Acl { path: String, reason: AclReason },
    #[error("ecriture du registre en echec (code {0:#010x}), annulee")]
    Registry(u32),
    #[error("la cle du CLSID existe deja avec un autre contenu : rien n'a ete modifie")]
    ForeignRegistration,
    #[error("ecriture du registre en echec (code {0:#010x}) et annulation incomplete")]
    RollbackFailed(u32),
}

impl SetupError {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Usage => exit::USAGE,
            Self::NotElevated => exit::NOT_ELEVATED,
            Self::Platform(..) => exit::PLATFORM,
            Self::InstallDir(_) => exit::INSTALL_DIR,
            Self::Dll(_) => exit::DLL,
            Self::Acl { .. } => exit::ACL,
            Self::Registry(_) => exit::REGISTRY,
            Self::ForeignRegistration => exit::FOREIGN_REGISTRATION,
            Self::RollbackFailed(_) => exit::ROLLBACK_FAILED,
        }
    }
}

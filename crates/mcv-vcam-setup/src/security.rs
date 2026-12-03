//! Evaluation des droits d'acces : logique pure sur un descripteur de securite
//! deja lu (le module `sys` fournit les octets bruts).
//!
//! Regle : un dossier ou un fichier auquel l'etape elevee fait confiance
//! (l'exe, son dossier, la DLL chargee ensuite par un service) ne doit pas
//! etre modifiable par un compte non administrateur. Liste blanche : seuls
//! SYSTEM, Administrateurs et TrustedInstaller peuvent detenir l'objet ou
//! avoir un droit d'ecriture. Tout autre SID (Users, Authenticated Users,
//! Everyone, Interactive, un utilisateur nomme, ...) avec un droit
//! d'ecriture est refuse. Un proprietaire non approuve est refuse aussi : il
//! pourrait reecrire la DACL (WRITE_DAC implicite).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use std::io;
use std::path::Path;

use mcv_ipc::path_policy::is_inside;

use crate::error::{AclReason, SetupError};

pub const SID_SYSTEM: &str = "S-1-5-18";
pub const SID_ADMINISTRATORS: &str = "S-1-5-32-544";
pub const SID_TRUSTED_INSTALLER: &str =
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

const TRUSTED: [&str; 3] = [SID_SYSTEM, SID_ADMINISTRATORS, SID_TRUSTED_INSTALLER];

pub const FILE_WRITE_DATA: u32 = 0x0000_0002; // ou FILE_ADD_FILE (dossier)
pub const FILE_APPEND_DATA: u32 = 0x0000_0004; // ou FILE_ADD_SUBDIRECTORY
pub const FILE_WRITE_EA: u32 = 0x0000_0010;
pub const FILE_DELETE_CHILD: u32 = 0x0000_0040;
pub const FILE_WRITE_ATTRIBUTES: u32 = 0x0000_0100;
pub const DELETE: u32 = 0x0001_0000;
pub const WRITE_DAC: u32 = 0x0004_0000;
pub const WRITE_OWNER: u32 = 0x0008_0000;
pub const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
pub const GENERIC_ALL: u32 = 0x1000_0000;
pub const GENERIC_WRITE: u32 = 0x4000_0000;

/// Tout bit qui permet de modifier le contenu, les attributs, la DACL, le
/// proprietaire, ou de supprimer.
pub const WRITE_MASK: u32 = FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_WRITE_EA
    | FILE_DELETE_CHILD
    | FILE_WRITE_ATTRIBUTES
    | DELETE
    | WRITE_DAC
    | WRITE_OWNER
    | MAXIMUM_ALLOWED
    | GENERIC_ALL
    | GENERIC_WRITE;

const INHERIT_ONLY_ACE: u8 = 0x08;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AceKind {
    /// ACCESS_ALLOWED_ACE (0) ou ACCESS_ALLOWED_CALLBACK_ACE (9) : SID a l'offset 8.
    Allow,
    /// Refus, audit, alarme, etiquette d'integrite, attribut : n'accordent rien.
    Ignored,
    /// Autorisation de forme inconnue (compound, objet) ou type inconnu : refus.
    Unsupported,
}

pub fn classify_ace_type(t: u8) -> AceKind {
    match t {
        0 | 9 => AceKind::Allow,
        // 4 : ALLOWED_COMPOUND, 5 : ALLOWED_OBJECT, 11 : ALLOWED_CALLBACK_OBJECT
        4 | 5 | 11 => AceKind::Unsupported,
        // 1 DENIED, 2 AUDIT, 3 ALARM, 6 DENIED_OBJECT, 7 AUDIT_OBJECT, 8 ALARM_OBJECT,
        // 10 DENIED_CALLBACK, 12 DENIED_CALLBACK_OBJECT, 13..16 audit/alarme,
        // 17 MANDATORY_LABEL, 18 RESOURCE_ATTRIBUTE, 19 SCOPED_POLICY_ID
        1 | 2 | 3 | 6 | 7 | 8 | 10 | 12..=19 => AceKind::Ignored,
        _ => AceKind::Unsupported,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ace {
    Allow {
        sid: String,
        mask: u32,
        inherit_only: bool,
    },
    Ignored,
    Unsupported(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecurityInfo {
    pub owner: String,
    /// `None` : pas de DACL (tout le monde a tous les droits).
    pub dacl: Option<Vec<Ace>>,
}

/// SID binaire -> `S-R-I-S...`. `None` si la forme est invalide (longueur,
/// revision, nombre de sous-autorites). `bytes` peut etre plus long que le SID.
pub fn parse_sid(bytes: &[u8]) -> Option<String> {
    let rev = *bytes.first()?;
    let count = usize::from(*bytes.get(1)?);
    if rev != 1 || count == 0 || count > 15 {
        return None;
    }
    let need = 8usize.checked_add(count.checked_mul(4)?)?;
    let b = bytes.get(..need)?;
    let auth = b
        .get(2..8)?
        .iter()
        .fold(0u64, |a, &x| (a << 8) | u64::from(x));
    let mut s = format!("S-1-{auth}");
    for i in 0..count {
        let off = 8 + i * 4;
        let v = u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?);
        s.push('-');
        s.push_str(&v.to_string());
    }
    Some(s)
}

/// ACE brute (en-tete compris) -> `Ace`. Ne lit jamais hors de `raw`.
pub fn parse_ace(raw: &[u8]) -> Result<Ace, AclReason> {
    let (Some(&ty), Some(&flags)) = (raw.first(), raw.get(1)) else {
        return Err(AclReason::Malformed);
    };
    match classify_ace_type(ty) {
        AceKind::Ignored => Ok(Ace::Ignored),
        AceKind::Unsupported => Ok(Ace::Unsupported(ty)),
        AceKind::Allow => {
            let mask = raw
                .get(4..8)
                .and_then(|m| <[u8; 4]>::try_from(m).ok())
                .map(u32::from_le_bytes)
                .ok_or(AclReason::Malformed)?;
            let sid = raw
                .get(8..)
                .and_then(parse_sid)
                .ok_or(AclReason::Malformed)?;
            Ok(Ace::Allow {
                sid,
                mask,
                inherit_only: flags & INHERIT_ONLY_ACE != 0,
            })
        }
    }
}

fn is_trusted(sid: &str) -> bool {
    TRUSTED.iter().any(|t| t.eq_ignore_ascii_case(sid))
}

/// `Ok(())` seulement si personne hors liste blanche ne peut modifier l'objet.
/// Les ACE "heritage seul" ne s'appliquent pas a l'objet lui-meme (ex. CREATOR
/// OWNER sur Program Files) : ignorees ; les fichiers existants du dossier
/// sont controles individuellement.
pub fn evaluate(info: &SecurityInfo) -> Result<(), AclReason> {
    if !is_trusted(&info.owner) {
        return Err(AclReason::UntrustedOwner(info.owner.clone()));
    }
    let Some(dacl) = &info.dacl else {
        return Err(AclReason::NoDacl);
    };
    for ace in dacl {
        match ace {
            Ace::Ignored => {}
            Ace::Unsupported(t) => return Err(AclReason::UnsupportedAce(*t)),
            Ace::Allow {
                sid,
                mask,
                inherit_only,
            } => {
                if !*inherit_only && mask & WRITE_MASK != 0 && !is_trusted(sid) {
                    return Err(AclReason::WritableBy {
                        sid: sid.clone(),
                        mask: *mask & WRITE_MASK,
                    });
                }
            }
        }
    }
    Ok(())
}

/// Lecture du descripteur d'un objet du systeme de fichiers (production :
/// `platform`, tests : faux).
pub trait SecurityReader {
    fn read_security(&self, path: &Path) -> io::Result<SecurityInfo>;
}

/// Controle un chemin ; un echec de lecture est un refus (fail closed).
pub fn check_path(reader: &dyn SecurityReader, path: &Path) -> Result<(), SetupError> {
    let refuse = |reason| SetupError::Acl {
        path: path.display().to_string(),
        reason,
    };
    let info = reader
        .read_security(path)
        .map_err(|_| refuse(AclReason::Malformed))?;
    evaluate(&info).map_err(refuse)
}

/// Controle `root` (Program Files), chaque dossier de `root` jusqu'a `leaf`
/// inclus, puis chacun des `files` : tout parent modifiable par un tiers
/// permettrait de remplacer ce qu'il contient.
pub fn check_chain(
    reader: &dyn SecurityReader,
    root: &Path,
    leaf: &Path,
    files: &[&Path],
) -> Result<(), SetupError> {
    for dir in leaf.ancestors().filter(|a| is_inside(root, a)) {
        check_path(reader, dir)?;
    }
    for f in files {
        check_path(reader, f)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn allow(sid: &str, mask: u32) -> Ace {
        Ace::Allow {
            sid: sid.into(),
            mask,
            inherit_only: false,
        }
    }
    fn info(owner: &str, aces: Vec<Ace>) -> SecurityInfo {
        SecurityInfo {
            owner: owner.into(),
            dacl: Some(aces),
        }
    }
    const READ_EXEC: u32 = 0x0012_00a9;
    const FULL: u32 = 0x001f_01ff;
    const MODIFY: u32 = 0x0013_01bf;

    /// Forme d'un Program Files par defaut.
    fn program_files_like() -> SecurityInfo {
        info(
            SID_TRUSTED_INSTALLER,
            vec![
                allow(SID_TRUSTED_INSTALLER, FULL),
                allow(SID_SYSTEM, MODIFY),
                allow(SID_ADMINISTRATORS, MODIFY),
                allow("S-1-5-32-545", READ_EXEC),
                allow("S-1-15-2-1", READ_EXEC),
                Ace::Allow {
                    sid: "S-1-3-0".into(),
                    mask: GENERIC_ALL,
                    inherit_only: true,
                },
            ],
        )
    }

    fn with_extra(ace: Ace) -> SecurityInfo {
        let mut i = program_files_like();
        if let Some(d) = i.dacl.as_mut() {
            d.push(ace);
        }
        i
    }

    #[test]
    fn default_program_files_acl_is_accepted() {
        assert_eq!(evaluate(&program_files_like()), Ok(()));
    }

    #[test]
    fn dacl_refuses_every_non_admin_writer() {
        for sid in [
            "S-1-5-32-545",        // Users
            "S-1-5-11",            // Authenticated Users
            "S-1-1-0",             // Everyone
            "S-1-5-4",             // Interactive
            "S-1-5-21-1-2-3-1001", // utilisateur
            "S-1-5-32-547",        // Power Users
            "S-1-5-32-546",        // Guests
            "S-1-3-0",             // CREATOR OWNER, non herite seul
            "S-1-5-19",            // Local Service
            "S-1-5-80-0",          // autre service
        ] {
            for mask in [
                FILE_WRITE_DATA,
                FILE_APPEND_DATA,
                FILE_WRITE_EA,
                FILE_DELETE_CHILD,
                FILE_WRITE_ATTRIBUTES,
                DELETE,
                WRITE_DAC,
                WRITE_OWNER,
                GENERIC_ALL,
                GENERIC_WRITE,
                MODIFY,
                FULL,
            ] {
                let r = evaluate(&with_extra(allow(sid, mask)));
                assert!(
                    matches!(r, Err(AclReason::WritableBy { .. })),
                    "{sid} {mask:#x}"
                );
            }
        }
    }

    #[test]
    fn read_only_non_admin_aces_are_fine() {
        let mut i = with_extra(allow("S-1-1-0", READ_EXEC));
        if let Some(d) = i.dacl.as_mut() {
            d.push(allow("S-1-5-11", 0x0012_0089));
        }
        assert_eq!(evaluate(&i), Ok(()));
    }

    #[test]
    fn inherit_only_and_deny_aces_grant_nothing() {
        let i = with_extra(Ace::Allow {
            sid: "S-1-5-32-545".into(),
            mask: FULL,
            inherit_only: true,
        });
        assert_eq!(evaluate(&i), Ok(()));
        assert_eq!(evaluate(&with_extra(Ace::Ignored)), Ok(()));
    }

    #[test]
    fn missing_dacl_untrusted_owner_and_unknown_ace_are_refused() {
        let mut i = program_files_like();
        i.dacl = None;
        assert_eq!(evaluate(&i), Err(AclReason::NoDacl));

        let mut i = program_files_like();
        i.owner = "S-1-5-21-1-2-3-1001".into();
        assert!(matches!(evaluate(&i), Err(AclReason::UntrustedOwner(_))));

        assert_eq!(
            evaluate(&with_extra(Ace::Unsupported(5))),
            Err(AclReason::UnsupportedAce(5))
        );
    }

    #[test]
    fn trusted_sid_comparison_ignores_case() {
        assert_eq!(evaluate(&with_extra(allow("s-1-5-32-544", FULL))), Ok(()));
    }

    fn sid_bytes(auth: u8, subs: &[u32]) -> Vec<u8> {
        let mut v = vec![1, subs.len() as u8, 0, 0, 0, 0, 0, auth];
        for s in subs {
            v.extend_from_slice(&s.to_le_bytes());
        }
        v
    }

    #[test]
    fn sids_are_parsed_and_malformed_ones_rejected() {
        assert_eq!(
            parse_sid(&sid_bytes(5, &[32, 544])).as_deref(),
            Some(SID_ADMINISTRATORS)
        );
        assert_eq!(parse_sid(&sid_bytes(5, &[18])).as_deref(), Some(SID_SYSTEM));
        assert_eq!(parse_sid(&sid_bytes(1, &[0])).as_deref(), Some("S-1-1-0"));
        let ti = sid_bytes(
            5,
            &[
                80, 956008885, 3418522649, 1831038044, 1853292631, 2271478464,
            ],
        );
        assert_eq!(parse_sid(&ti).as_deref(), Some(SID_TRUSTED_INSTALLER));
        // Trop court, revision fausse, zero ou trop de sous-autorites.
        assert_eq!(parse_sid(&[]), None);
        assert_eq!(parse_sid(&[1]), None);
        assert_eq!(parse_sid(&sid_bytes(5, &[32, 544])[..10]), None);
        let mut bad = sid_bytes(5, &[18]);
        bad[0] = 2;
        assert_eq!(parse_sid(&bad), None);
        assert_eq!(parse_sid(&[1, 0, 0, 0, 0, 0, 0, 5]), None);
        let mut many = sid_bytes(5, &[1; 16]);
        many[1] = 16;
        assert_eq!(parse_sid(&many), None);
    }

    fn ace_bytes(ty: u8, flags: u8, mask: u32, sid: &[u8]) -> Vec<u8> {
        let size = (8 + sid.len()) as u16;
        let mut v = vec![ty, flags];
        v.extend_from_slice(&size.to_le_bytes());
        v.extend_from_slice(&mask.to_le_bytes());
        v.extend_from_slice(sid);
        v
    }

    #[test]
    fn aces_are_parsed_without_overreading() {
        let users = sid_bytes(5, &[32, 545]);
        assert_eq!(
            parse_ace(&ace_bytes(0, 0, 0x1f01ff, &users)),
            Ok(allow("S-1-5-32-545", 0x1f01ff))
        );
        assert_eq!(
            parse_ace(&ace_bytes(9, 0x08, 2, &users)),
            Ok(Ace::Allow {
                sid: "S-1-5-32-545".into(),
                mask: 2,
                inherit_only: true
            })
        );
        assert_eq!(parse_ace(&ace_bytes(1, 0, 2, &users)), Ok(Ace::Ignored));
        assert_eq!(parse_ace(&ace_bytes(17, 0, 2, &users)), Ok(Ace::Ignored));
        assert_eq!(
            parse_ace(&ace_bytes(5, 0, 2, &users)),
            Ok(Ace::Unsupported(5))
        );
        assert_eq!(
            parse_ace(&ace_bytes(200, 0, 2, &users)),
            Ok(Ace::Unsupported(200))
        );
        // Tronque a toutes les longueurs : jamais de panique, jamais de SID invente.
        let full = ace_bytes(0, 0, 2, &users);
        for n in 0..full.len() {
            let r = parse_ace(&full[..n]);
            assert!(r.is_err(), "len {n}: {r:?}");
        }
    }

    struct FakeReader(HashMap<String, SecurityInfo>);
    impl SecurityReader for FakeReader {
        fn read_security(&self, path: &Path) -> io::Result<SecurityInfo> {
            self.0
                .get(&path.to_string_lossy().to_ascii_lowercase())
                .cloned()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
    }

    #[test]
    fn chain_checks_every_directory_below_the_root_and_the_files() {
        let good = program_files_like();
        let bad_mid = with_extra(allow("S-1-5-11", MODIFY));
        let mk = |mid: SecurityInfo| {
            FakeReader(
                [
                    ("c:\\program files", good.clone()),
                    ("c:\\program files\\a", mid),
                    ("c:\\program files\\a\\b", good.clone()),
                    ("c:\\program files\\a\\b\\x.dll", good.clone()),
                ]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
            )
        };
        let root = Path::new("C:\\Program Files");
        let leaf = Path::new("C:\\Program Files\\A\\B");
        let dll = Path::new("C:\\Program Files\\A\\B\\x.dll");
        assert_eq!(check_chain(&mk(good.clone()), root, leaf, &[dll]), Ok(()));
        assert!(matches!(
            check_chain(&mk(bad_mid), root, leaf, &[dll]),
            Err(SetupError::Acl { .. })
        ));
        // Un fichier illisible est un refus (fail closed).
        let missing = Path::new("C:\\Program Files\\A\\B\\nope.dll");
        assert!(check_chain(&mk(good.clone()), root, leaf, &[missing]).is_err());
    }
}

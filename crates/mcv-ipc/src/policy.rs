//! Construction de la DACL de la section partagee (chaine SDDL).
//!
//! Seuls LocalService (le service Frame Server) et les SID explicitement
//! autorises (l'utilisateur de l'app) ont acces. Aucune entree pour Everyone,
//! Authenticated Users, Users, Interactive, etc.

pub const MAX_ALLOWED_SIDS: usize = 4;
/// Longueur maximale acceptee pour un SID en chaine (le maximum Windows est 187).
const MAX_SID_LEN: usize = 128;

/// READ_CONTROL | SECTION_MAP_WRITE | SECTION_MAP_READ | SECTION_QUERY.
pub const USER_MASK: u32 = 0x0002_0007;
/// SECTION_ALL_ACCESS. Largeur imposee par le brief : la DLL n'a besoin que
/// de query/read/write, un masque plus etroit serait plus conforme au moindre
/// privilege (a rouvrir si le brief evolue).
pub const SERVICE_MASK: u32 = 0x000F_001F;
/// Premier RID d'un compte utilisateur ordinaire.
const MIN_USER_RID: u32 = 1000;
/// RID de l'Administrateur integre.
const BUILTIN_ADMIN_RID: u32 = 500;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PolicyError {
    #[error("aucun SID autorise")]
    NoSid,
    #[error("trop de SID autorises")]
    TooManySids,
    #[error("SID invalide")]
    BadSid,
}

/// Deux formes strictes, rien d'autre :
///
/// - `S-1-5-21-a-b-c-rid` (compte local, Microsoft ou de domaine) avec
///   `rid >= 1000` ou `rid == 500` (Administrateur integre : le SID vient du
///   jeton du processus, pas d'une saisie ; les autres RID < 1000 et les RID de
///   groupes 512, 513, 514... restent refuses) ;
/// - `S-1-12-1-a-b-c-d` (compte Entra ID) : exactement quatre composantes.
///
/// Composantes decimales canoniques tenant dans un `u32`, longueur bornee. Pas
/// d'espace, de parenthese, de point-virgule ni de caractere non ASCII, donc
/// aucune injection possible dans le SDDL.
pub fn validate_sid_string(sid: &str) -> bool {
    if sid.len() > MAX_SID_LEN || !sid.is_ascii() {
        return false;
    }
    if let Some(rest) = sid.strip_prefix("S-1-5-21-") {
        return match parse_parts(rest) {
            Some(parts) => match parts.as_slice() {
                [_, _, _, rid] => *rid >= MIN_USER_RID || *rid == BUILTIN_ADMIN_RID,
                _ => false,
            },
            None => false,
        };
    }
    if let Some(rest) = sid.strip_prefix("S-1-12-1-") {
        return parse_parts(rest).is_some_and(|parts| parts.len() == 4);
    }
    false
}

/// Composantes decimales canoniques (pas de signe, pas de zero en tete, pas
/// de vide) tenant dans un `u32`, separees par `-`. Au plus 8 composantes.
fn parse_parts(rest: &str) -> Option<Vec<u32>> {
    let mut parts = Vec::new();
    for part in rest.split('-') {
        let canonical = !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'));
        if !canonical || parts.len() >= 8 {
            return None;
        }
        parts.push(part.parse::<u32>().ok()?);
    }
    Some(parts)
}

/// `O:LSD:P(A;;0xF001F;;;LS)(A;;0x20007;;;<SID>)...` : proprietaire
/// LocalService, DACL protegee (pas d'heritage), pas de SACL.
pub fn section_sddl(allowed_sids: &[&str]) -> Result<String, PolicyError> {
    if allowed_sids.is_empty() {
        return Err(PolicyError::NoSid);
    }
    if allowed_sids.len() > MAX_ALLOWED_SIDS {
        return Err(PolicyError::TooManySids);
    }
    if !allowed_sids.iter().all(|s| validate_sid_string(s)) {
        return Err(PolicyError::BadSid);
    }
    let mut sddl = format!("O:LSD:P(A;;{SERVICE_MASK:#X};;;LS)");
    for sid in allowed_sids {
        sddl.push_str(&format!("(A;;{USER_MASK:#X};;;{sid})"));
    }
    Ok(sddl)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SID: &str = "S-1-5-21-1004336348-1177238915-682003330-1001";

    #[test]
    fn dacl_contains_only_expected_aces() {
        assert_eq!(
            section_sddl(&["S-1-5-21-1-2-3-1001"]).unwrap(),
            "O:LSD:P(A;;0xF001F;;;LS)(A;;0x20007;;;S-1-5-21-1-2-3-1001)"
        );
        let two = section_sddl(&[SID, "S-1-5-21-1-2-3-1002"]).unwrap();
        assert_eq!(two.matches("(A;").count(), 3);
        for forbidden in [
            ";WD)", ";AU)", ";BU)", ";IU)", ";BA)", ";SY)", ";AN)", "S-1-1-0", "S-1-5-11",
            "S-1-5-4", "S-1-5-32", ";D;", "(OA;", "(D;",
        ] {
            assert!(!two.contains(forbidden), "{forbidden} dans {two}");
        }
        assert!(!two.contains("S:"), "pas de SACL");
        assert_eq!(USER_MASK, 0x20007);
        assert_eq!(SERVICE_MASK, 0xF001F);
    }

    #[test]
    fn dacl_is_protected_and_owner_is_local_service() {
        let s = section_sddl(&[SID]).unwrap();
        assert!(s.starts_with("O:LSD:P("), "{s}");
        assert!(s.contains("O:LS") && s.contains("D:P"));
        assert!(!s.contains("G:"));
    }

    #[test]
    fn sid_validation_rejects_injection() {
        assert!(validate_sid_string(SID));
        for rid in ["512", "513", "514", "501", "999", "0"] {
            assert!(
                !validate_sid_string(&format!("S-1-5-21-1-2-3-{rid}")),
                "{rid}"
            );
        }
        assert!(validate_sid_string("S-1-5-21-1-2-3-1000"));
        assert!(validate_sid_string("S-1-5-21-1-2-3-500"));
        assert!(validate_sid_string("S-1-5-21-0-0-0-1000"));
        let long_ok_prefix = format!("S-1-5-21-1-2-3-{}", "1".repeat(10_000));
        let bad = [
            "S-1-5-21-1)(A;;GA;;;WD",
            "S-1-5-21-1-2-3-1001)(A;;GA;;;WD)",
            "S-1-5-21-1-2-3-1001 ",
            " S-1-5-21-1-2-3-1001",
            "S-1-5-21-1-2-3-100 1",
            "S-1-5-21-1-2-3",
            "S-1-5-21-1-2-3-4-5",
            "S-1-5-21-1-2-3-",
            "S-1-5-21--2-3-4",
            "S-1-5-21-1-2-3-01",
            "S-1-5-21-1-2-3-+1",
            "S-1-5-21-1-2-3-4294967296",
            "S-1-5-21-1-2-3-99999999999999999999",
            "S-1-1-0",
            "S-1-5-11",
            "S-1-5-32-544",
            "S-1-5-18",
            "s-1-5-21-1-2-3-1001",
            "WD",
            "LS",
            "",
            "S-1-5-21-1-2-3-1001\n",
            "S-1-5-21-1-2-3-1001\0",
            "S-1-5-21-1-2-3-\u{0661}",
            "S-1-5-21-1-2-3-1001\u{e9}",
            "S-1-5-21-\u{ff11}-2-3-1001",
            &long_ok_prefix,
        ];
        for s in bad {
            assert!(!validate_sid_string(s), "accepte a tort : {s:?}");
            assert_eq!(section_sddl(&[s]), Err(PolicyError::BadSid), "{s:?}");
        }
        assert!(!validate_sid_string(&"S".repeat(10_000)));
        assert!(!validate_sid_string(&"\u{e9}".repeat(10_000)));
        // Un seul SID invalide parmi des valides suffit a tout refuser.
        assert_eq!(section_sddl(&[SID, "S-1-1-0"]), Err(PolicyError::BadSid));
    }

    #[test]
    fn zero_or_too_many_sids_rejected() {
        assert_eq!(section_sddl(&[]), Err(PolicyError::NoSid));
        let ok = ["S-1-5-21-1-2-3-1001"; MAX_ALLOWED_SIDS];
        assert!(section_sddl(&ok).is_ok());
        let many = ["S-1-5-21-1-2-3-1001"; MAX_ALLOWED_SIDS + 1];
        assert_eq!(section_sddl(&many), Err(PolicyError::TooManySids));
        let huge = vec![SID; 10_000];
        assert_eq!(section_sddl(&huge), Err(PolicyError::TooManySids));
    }

    #[test]
    fn builtin_administrator_is_accepted_only_as_exact_rid_500() {
        assert!(validate_sid_string("S-1-5-21-1-2-3-500"));
        for bad in [
            "S-1-5-21-1-2-3-0500",
            "S-1-5-21-1-2-3-+500",
            "S-1-5-21-1-2-3-500 ",
            "S-1-5-21-1-2-3-500)(A;;GA;;;WD",
            "S-1-5-21-1-2-3-500-1",
            "S-1-5-21-1-2-500",
            "S-1-5-500",
        ] {
            assert!(!validate_sid_string(bad), "{bad:?}");
        }
        assert!(section_sddl(&["S-1-5-21-1-2-3-500"]).is_ok());
    }

    #[test]
    fn entra_id_sid_is_accepted_in_its_strict_form_only() {
        let ok = "S-1-12-1-1111111111-2222222222-3333333333-4000000000";
        assert!(validate_sid_string(ok));
        assert!(validate_sid_string("S-1-12-1-0-0-0-0"));
        assert!(validate_sid_string("S-1-12-1-4294967295-1-2-3"));
        let sddl = section_sddl(&[ok]).unwrap();
        assert!(sddl.ends_with(&format!("(A;;0x20007;;;{ok})")), "{sddl}");
        let long_tail = format!("S-1-12-1-1-2-3-{}", "1".repeat(10_000));
        let bad = [
            "S-1-12-1",
            "S-1-12-1-",
            "S-1-12-1-1",
            "S-1-12-1-1-2-3",
            "S-1-12-1-1-2-3-4-5",
            "S-1-12-1-1-2-3-4-",
            "S-1-12-1--2-3-4",
            "S-1-12-1-01-2-3-4",
            "S-1-12-1-+1-2-3-4",
            "S-1-12-1--1-2-3-4",
            "S-1-12-1-1-2-3-4294967296",
            "S-1-12-1-1-2-3-99999999999999999999",
            "S-1-12-1-1-2-3-4 ",
            " S-1-12-1-1-2-3-4",
            "S-1-12-1-1-2-3-4\n",
            "S-1-12-1-1-2-3-4\0",
            "S-1-12-1-1-2-3-4)(A;;GA;;;WD",
            "S-1-12-1-1)(A;;GA;;;WD-2-3-4",
            "S-1-12-1-1-2-3-\u{0661}",
            "S-1-12-1-\u{ff11}-2-3-4",
            "S-1-12-2-1-2-3-4",
            "S-1-12-0-1-2-3-4",
            "S-1-11-1-1-2-3-4",
            "s-1-12-1-1-2-3-4",
            long_tail.as_str(),
        ];
        for s in bad {
            assert!(!validate_sid_string(s), "accepte a tort : {s:?}");
            assert_eq!(section_sddl(&[s]), Err(PolicyError::BadSid), "{s:?}");
        }
    }

    #[test]
    fn well_known_and_group_sids_stay_refused() {
        for bad in [
            "S-1-1-0",
            "S-1-5-4",
            "S-1-5-7",
            "S-1-5-11",
            "S-1-5-18",
            "S-1-5-19",
            "S-1-5-20",
            "S-1-5-32-544",
            "S-1-5-21-1-2-3-512",
            "S-1-5-21-1-2-3-513",
            "S-1-5-21-1-2-3-501",
            "S-1-5-21-1-2-3-999",
        ] {
            assert!(!validate_sid_string(bad), "{bad}");
        }
    }
}

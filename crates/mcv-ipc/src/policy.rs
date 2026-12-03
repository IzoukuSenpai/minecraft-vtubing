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

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PolicyError {
    #[error("aucun SID autorise")]
    NoSid,
    #[error("trop de SID autorises")]
    TooManySids,
    #[error("SID invalide")]
    BadSid,
}

/// Forme `S-1-5-21-a-b-c-rid` uniquement (compte utilisateur local ou de
/// domaine), composantes decimales canoniques tenant dans un `u32`, longueur
/// bornee. Rien d'autre : pas d'espace, de parenthese, de point-virgule ni de
/// caractere non ASCII, donc aucune injection possible dans le SDDL.
///
/// Les comptes Entra ID (`S-1-12-1-...`) sont refuses pour l'instant : decision
/// reportee aux Taches 4 et 9.
pub fn validate_sid_string(sid: &str) -> bool {
    if sid.len() > MAX_SID_LEN || !sid.is_ascii() {
        return false;
    }
    let Some(rest) = sid.strip_prefix("S-1-5-21-") else {
        return false;
    };
    let mut count = 0usize;
    let mut last = 0u32;
    for part in rest.split('-') {
        count += 1;
        let canonical = !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'));
        match part.parse::<u32>() {
            Ok(v) if canonical => last = v,
            _ => return false,
        }
    }
    // RID d'utilisateur (>= 1000) : refuse les RID de groupes (512 Admins de
    // domaine, 513 "None" = tous les comptes locaux, 514...) et le compte
    // integre 500, qui ne sont pas "l'utilisateur de l'app".
    count == 4 && last >= MIN_USER_RID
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
        for rid in ["500", "512", "513", "514", "999", "0"] {
            assert!(
                !validate_sid_string(&format!("S-1-5-21-1-2-3-{rid}")),
                "{rid}"
            );
        }
        assert!(validate_sid_string("S-1-5-21-1-2-3-1000"));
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
}

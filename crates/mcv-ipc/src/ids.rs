//! Identifiants et constantes partages (source unique).

use sha2::{Digest, Sha256};

use crate::policy::{validate_sid_string, PolicyError};

pub const CAMERA_NAME: &str = "Minecraft VTubing";
/// GUID genere une fois puis fige. Meme valeur dans la DLL, le client, le
/// setup et l'installeur.
pub const VCAM_CLSID_STR: &str = "{D70BF222-594A-4E9D-B960-86E17ACF209F}";
pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_WIDTH: u32 = 1920;
pub const MAX_HEIGHT: u32 = 1080;
pub const MIN_DIM: u32 = 16;
pub const SLOT_COUNT: usize = 3;
pub const HEARTBEAT_TIMEOUT_MS: u64 = 500;
/// Prefixe de l'espace de noms des sections (session de service : `Global\`).
pub const SECTION_PREFIX: &str = "Global\\MCV-v1-";

/// Nom de la section partagee : prefixe + 32 hex de sha256 de
/// `sid || 0x00 || (0x00 | 0x01 || nonce)` : l'octet nul separe le SID, et le
/// marqueur (0x00 sans nonce, 0x01 avec) evite toute ambiguite entre "SID
/// seul" et "SID + nonce". Toute reimplementation (installeur, script) doit
/// reproduire exactement cette formule. Le SID est valide (forme
/// `S-1-5-21-...`, voir `validate_sid_string`), sinon `Err(BadSid)`.
pub fn section_name(user_sid: &str, nonce: Option<&[u8; 16]>) -> Result<String, PolicyError> {
    if !validate_sid_string(user_sid) {
        return Err(PolicyError::BadSid);
    }
    let mut hasher = Sha256::new();
    hasher.update(user_sid.as_bytes());
    hasher.update([0u8]);
    match nonce {
        Some(n) => {
            hasher.update([1u8]);
            hasher.update(n);
        }
        None => hasher.update([0u8]),
    }
    let digest = hasher.finalize();
    let mut name = String::with_capacity(SECTION_PREFIX.len() + 32);
    name.push_str(SECTION_PREFIX);
    for byte in digest.iter().take(16) {
        name.push_str(&format!("{byte:02x}"));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    const _: () =
        assert!(super::MIN_DIM <= super::MAX_WIDTH && super::MIN_DIM <= super::MAX_HEIGHT);
    const _: () = assert!(super::PROTOCOL_VERSION == 1 && super::SLOT_COUNT == 3);
    use super::*;

    #[test]
    fn ids_are_consistent() {
        let s = VCAM_CLSID_STR;
        let b = s.as_bytes();
        assert_eq!(b.len(), 38);
        assert_eq!((b[0], b[37]), (b'{', b'}'));
        for (i, c) in b[1..37].iter().enumerate() {
            if matches!(i, 8 | 13 | 18 | 23) {
                assert_eq!(*c, b'-');
            } else {
                assert!(matches!(c, b'0'..=b'9' | b'A'..=b'F'), "pos {i}: {c}");
            }
        }
        assert_ne!(&s[1..37], "00000000-0000-0000-0000-000000000000");
    }

    #[test]
    fn section_name_is_stable_and_nonce_changes_it() {
        let sid = "S-1-5-21-1-2-3-1001";
        let section_name = |s, n| super::section_name(s, n).unwrap();
        let a = section_name(sid, None);
        assert_eq!(a, section_name(sid, None));
        assert!(a.starts_with("Global\\MCV-v1-"));
        let hex = &a["Global\\MCV-v1-".len()..];
        assert_eq!(hex.len(), 32);
        assert!(hex
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        let n1 = [1u8; 16];
        let n2 = [2u8; 16];
        let b = section_name(sid, Some(&n1));
        assert_ne!(a, b);
        assert_ne!(b, section_name(sid, Some(&n2)));
        assert_ne!(a, section_name("S-1-5-21-1-2-3-1002", None));
        // Un SID forge qui imite "SID + nonce" ne collisionne pas.
        let mut forged = sid.as_bytes().to_vec();
        forged.push(0);
        forged.push(1);
        forged.extend_from_slice(&n1);
        let forged = String::from_utf8_lossy(&forged).into_owned();
        assert_eq!(
            super::section_name(&forged, None),
            Err(crate::policy::PolicyError::BadSid)
        );
        assert!(super::section_name("", None).is_err());
        assert!(super::section_name("S-1-1-0", Some(&n1)).is_err());
    }
}

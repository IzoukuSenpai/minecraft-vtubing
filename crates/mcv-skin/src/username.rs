use crate::SkinError;

/// Valide un pseudo Minecraft Java : 3 a 16 octets parmi `A-Z a-z 0-9 _`.
pub fn validate_username(name: &str) -> Result<(), SkinError> {
    let bytes = name.as_bytes();
    let ok = (3..=16).contains(&bytes.len())
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_');
    if ok {
        Ok(())
    } else {
        Err(SkinError::InvalidUsername)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_izouku() {
        assert!(validate_username("Izouku").is_ok());
    }

    #[test]
    fn accepts_bounds() {
        assert!(validate_username("abc").is_ok());
        assert!(validate_username("a_b_c_d_e_f_g_h1").is_ok());
    }

    #[test]
    fn rejects_bad() {
        for n in [
            "",
            "ab",
            "abcdefghijklmnopq",
            "izou ku",
            "izou-ku",
            "../etc",
            "izouku\n",
            "ïzouku",
            "a/b",
        ] {
            assert!(
                matches!(validate_username(n), Err(SkinError::InvalidUsername)),
                "{n:?}"
            );
        }
    }
}

//! Politique de chemin : logique pure sur des chemins deja "finaux" (apres
//! resolution des liens par l'appelant). Travaille sur la chaine, sans toucher
//! au disque, et de la meme facon sur toute plateforme.
//!
//! Choix volontairement stricts (un refus a tort est sans risque, une
//! acceptation a tort non) : seules les formes `X:\...` (ou `\\?\X:\...`) sont
//! acceptees ; `.` et `..`, les composantes finissant par un point ou une
//! espace (Windows les ignore : `Program Files.` designe `Program Files`),
//! contenant `:` (flux de donnees alternatif), des caracteres interdits ou de
//! controle sont refuses. La casse n'est pliee que pour l'ASCII : un caractere
//! non ASCII doit correspondre exactement (le repliement Unicode differe de
//! celui de NTFS, ex. le signe Kelvin).

use std::path::{Path, PathBuf};

const VERBATIM: &str = "\\\\?\\";

fn is_sep(c: char) -> bool {
    c == '\\' || c == '/'
}

/// Retire le prefixe `\\?\`. Refuse `\\?\UNC\`, les autres espaces de noms
/// (`\\.\`, `\\?\Volume{..}`, partages UNC), les chemins relatifs et les
/// chemins relatifs a un lecteur (`C:x`). Renvoie le chemin `X:\...`.
pub fn strip_verbatim(path: &Path) -> Option<PathBuf> {
    let s = path.to_str()?;
    let rest = match s.get(..VERBATIM.len()) {
        // En forme verbatim, `/` n'est pas un separateur pour Windows : refuse.
        Some(prefix) if prefix == VERBATIM => {
            let rest = s.get(VERBATIM.len()..)?;
            if rest.contains('/') {
                return None;
            }
            rest
        }
        // Le slash avant est normalise par Win32 mais ne donne pas un chemin verbatim : refuse.
        _ if s.starts_with("\\\\") || s.starts_with("//") => return None,
        _ => s,
    };
    let b = rest.as_bytes();
    let drive_ok =
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && is_sep(b[2] as char);
    if !drive_ok {
        return None;
    }
    Some(PathBuf::from(rest))
}

/// Noms de peripheriques DOS reserves (`NUL`, `CON`, `COM1`, `LPT` + exposant
/// 1, 2 ou 3...), avec ou sans extension, points ou espaces finaux : Windows
/// les resout vers le peripherique quel que soit le suffixe.
fn is_dos_device(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or("").trim_end_matches(' ');
    let up = stem.to_ascii_uppercase();
    if matches!(
        up.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) {
        return true;
    }
    let mut chars = up.chars();
    let head: String = chars.by_ref().take(3).collect();
    if head != "COM" && head != "LPT" {
        return false;
    }
    match (chars.next(), chars.next()) {
        (Some(c), None) => c.is_ascii_digit() || matches!(c, '\u{b9}' | '\u{b2}' | '\u{b3}'),
        _ => false,
    }
}

/// Lecteur (majuscule) et composantes (minuscules ASCII) d'un chemin final.
fn normalize(path: &Path) -> Option<(u8, Vec<String>)> {
    let clean = strip_verbatim(path)?;
    let s = clean.to_str()?;
    let drive = s.as_bytes().first()?.to_ascii_uppercase();
    let rest = s.get(3..)?;
    let mut comps = Vec::new();
    for part in rest.split(is_sep) {
        if part.is_empty() {
            continue;
        }
        if part == "." || part == ".." {
            return None;
        }
        if part.ends_with('.') || part.ends_with(' ') || is_dos_device(part) {
            return None;
        }
        if part
            .chars()
            .any(|c| c.is_control() || matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*'))
        {
            return None;
        }
        comps.push(part.to_ascii_lowercase());
    }
    Some((drive, comps))
}

/// Vrai si `candidate` est exactement `root` ou en dessous. Comparaison par
/// composants, insensible a la casse ASCII, sans `..`. Les deux chemins
/// doivent etre valides au sens de la politique, sinon faux.
pub fn is_inside(root: &Path, candidate: &Path) -> bool {
    let (Some((rd, rc)), Some((cd, cc))) = (normalize(root), normalize(candidate)) else {
        return false;
    };
    // Une racine sans composante (`C:\`) accepterait tout le lecteur : refusee.
    !rc.is_empty()
        && rd == cd
        && cc.len() >= rc.len()
        && cc.iter().zip(rc.iter()).all(|(a, b)| a == b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inside(root: &str, cand: &str) -> bool {
        is_inside(Path::new(root), Path::new(cand))
    }

    #[test]
    fn path_policy_accepts_program_files_children() {
        let root = "C:\\Program Files";
        assert!(inside(root, "C:\\Program Files"));
        assert!(inside(root, "C:\\Program Files\\"));
        assert!(inside(root, "C:\\Program Files\\MCV\\mcv-vcam.dll"));
        assert!(inside(root, "C:\\Program Files\\MCV\\sub\\a.dll"));
        // Casse melangee, lecteur en minuscule, separateurs mixtes.
        assert!(inside(root, "c:\\PROGRAM FILES\\mcv\\X.DLL"));
        assert!(inside(root, "C:/Program Files/MCV/x.dll"));
        assert!(inside(root, "\\\\?\\C:\\Program Files\\MCV\\x.dll"));
        assert!(inside("\\\\?\\C:\\Program Files", "C:\\Program Files\\MCV"));
        // Doubles separateurs.
        assert!(inside(root, "C:\\Program Files\\\\MCV\\\\x.dll"));
    }

    #[test]
    fn path_policy_rejects_prefix_tricks() {
        let root = "C:\\Program Files";
        for cand in [
            "C:\\Program Files Evil\\x",
            "C:\\Program FilesX",
            "C:\\Program Files\\..\\Users\\x",
            "C:\\Program Files\\MCV\\..\\..\\Users\\x",
            "C:\\Program Files\\.\\MCV",
            "C:\\Program Files.\\x",
            "C:\\Program Files \\x",
            "C:\\Program Files\\MCV.\\x",
            "C:\\Program Files::$DATA\\x",
            "C:\\Program Files\\MCV\\x.dll:stream",
            "C:\\Program Files\\MC*V",
            "C:\\Program Files\\a\u{0}b",
            "C:\\Program Files\\a\nb",
            "C:\\Users\\x\\Program Files\\y",
            "C:\\",
            "C:\\Program",
            "D:\\Program Files\\MCV",
            "C:\\Progra\u{212A}m Files\\x",
        ] {
            assert!(!inside(root, cand), "accepte a tort : {cand:?}");
        }
        // Le signe Kelvin n'est pas un "k" : il ne correspond pas a un dossier en k.
        assert!(!inside(
            "C:\\Program Files\\mck",
            "C:\\Program Files\\mc\u{212A}"
        ));
        // Une racine invalide ne valide rien.
        assert!(!inside("C:\\Program Files\\..", "C:\\Users"));
        assert!(!inside("Program Files", "Program Files\\x"));
        assert!(!inside("", ""));
        // Racine sans composante : tout le lecteur, refuse.
        for root in ["C:\\", "C:/", "c:\\", "\\\\?\\C:\\", "C:\\\\"] {
            assert!(!inside(root, "C:\\Windows\\x"), "{root:?}");
            assert!(!inside(root, root), "{root:?}");
        }
    }

    #[test]
    fn path_policy_rejects_dos_device_names() {
        let root = "C:\\Program Files";
        for name in [
            "NUL",
            "nul",
            "CON",
            "PRN",
            "AUX",
            "COM1",
            "com9",
            "LPT1",
            "lpt9",
            "COM\u{b9}",
            "COM\u{b2}",
            "COM\u{b3}",
            "LPT\u{b9}",
            "LPT\u{b2}",
            "LPT\u{b3}",
            "NUL.txt",
            "aux.dll",
            "COM1.tar.gz",
            "CON ",
            "NUL .txt",
            "CONIN$",
            "CONOUT$",
            "COM0",
        ] {
            let cand = format!("C:\\Program Files\\MCV\\{name}");
            assert!(!inside(root, &cand), "accepte a tort : {cand:?}");
            let dir = format!("C:\\Program Files\\{name}\\x.dll");
            assert!(!inside(root, &dir), "accepte a tort : {dir:?}");
        }
        for ok in [
            "COM10",
            "COMX",
            "console",
            "NULL",
            "LPT",
            "AUXILIARY.dll",
            "xCON",
        ] {
            let cand = format!("C:\\Program Files\\MCV\\{ok}");
            assert!(inside(root, &cand), "refuse a tort : {cand:?}");
        }
    }

    #[test]
    fn path_policy_rejects_slash_after_verbatim_prefix() {
        assert_eq!(strip_verbatim(Path::new("\\\\?\\C:/x")), None);
        assert_eq!(strip_verbatim(Path::new("\\\\?\\C:\\x/y")), None);
        assert!(!inside("C:\\Program Files", "\\\\?\\C:\\Program Files/MCV"));
        // Hors prefixe verbatim, le slash reste un separateur Win32 valide.
        assert!(inside("C:\\Program Files", "C:/Program Files/MCV"));
    }

    #[test]
    fn path_policy_rejects_unc_and_relative() {
        let root = "C:\\Program Files";
        for cand in [
            "\\\\?\\UNC\\srv\\share\\x",
            "\\\\?\\unc\\srv\\share",
            "\\\\srv\\share\\Program Files\\x",
            "//srv/share/x",
            "\\\\.\\C:\\Program Files\\x",
            "\\\\?\\Volume{01234567-89ab-cdef-0123-456789abcdef}\\Program Files\\x",
            "..\\x",
            "Program Files\\x",
            "C:x",
            "C:Program Files\\x",
            "\\Program Files\\x",
            "",
            "C:",
            "1:\\Program Files",
        ] {
            assert!(!inside(root, cand), "accepte a tort : {cand:?}");
            assert_eq!(strip_verbatim(Path::new(cand)), None, "{cand:?}");
        }
    }

    #[test]
    fn strip_verbatim_cases() {
        let some = |s: &str| strip_verbatim(Path::new(s));
        assert_eq!(
            some("\\\\?\\C:\\Program Files\\x"),
            Some(PathBuf::from("C:\\Program Files\\x"))
        );
        assert_eq!(some("C:\\a\\b"), Some(PathBuf::from("C:\\a\\b")));
        assert_eq!(some("\\\\?\\d:\\"), Some(PathBuf::from("d:\\")));
        assert_eq!(some("\\\\?\\UNC\\srv\\share"), None);
        assert_eq!(some("\\\\?\\C:"), None);
        assert_eq!(some("\\\\?\\"), None);
        assert_eq!(some("\\\\?\\\\\\?\\C:\\x"), None);
        assert_eq!(some("..\\x"), None);
        assert_eq!(some("C:x"), None);
    }
}

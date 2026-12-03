//! La DLL exporte exactement `DllGetClassObject` et `DllCanUnloadNow`.
//!
//! La table d'exports du fichier PE est lue a la main (aucune dependance) :
//! toute lecture est bornee, un fichier malforme fait echouer le test.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

#![cfg(windows)]

use std::path::PathBuf;

fn u16_at(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(data[offset..offset + 2].try_into().unwrap())
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

/// Sections : (adresse virtuelle, taille virtuelle, position dans le fichier).
fn sections(data: &[u8], pe: usize) -> Vec<(u32, u32, u32)> {
    let count = u16_at(data, pe + 6) as usize;
    let optional_len = u16_at(data, pe + 20) as usize;
    let table = pe + 24 + optional_len;
    (0..count)
        .map(|i| {
            let s = table + i * 40;
            let raw_size = u32_at(data, s + 16);
            let virtual_size = u32_at(data, s + 8).max(raw_size);
            (u32_at(data, s + 12), virtual_size, u32_at(data, s + 20))
        })
        .collect()
}

fn file_offset(sections: &[(u32, u32, u32)], rva: u32) -> usize {
    let (va, _, raw) = sections
        .iter()
        .find(|(va, size, _)| rva >= *va && rva < va + size)
        .expect("adresse hors de toute section");
    (rva - va + raw) as usize
}

fn export_names(data: &[u8]) -> Vec<String> {
    assert_eq!(&data[..2], b"MZ");
    let pe = u32_at(data, 0x3c) as usize;
    assert_eq!(&data[pe..pe + 4], b"PE\0\0");
    let optional = pe + 24;
    assert_eq!(u16_at(data, optional), 0x20b, "PE32+ attendu (64 bits)");
    // Repertoire d'exports : premiere entree du tableau de repertoires.
    let export_rva = u32_at(data, optional + 112);
    assert_ne!(export_rva, 0, "aucune table d'exports");
    let sections = sections(data, pe);
    let dir = file_offset(&sections, export_rva);
    let functions = u32_at(data, dir + 20) as usize;
    let names = u32_at(data, dir + 24) as usize;
    // Aucun export par ordinal seul.
    assert_eq!(functions, names, "exports sans nom");
    let name_table = file_offset(&sections, u32_at(data, dir + 32));
    (0..names)
        .map(|i| {
            let start = file_offset(&sections, u32_at(data, name_table + i * 4));
            let end = start + data[start..].iter().position(|b| *b == 0).unwrap();
            String::from_utf8(data[start..end].to_vec()).unwrap()
        })
        .collect()
}

/// DLL a verifier. `MCV_VCAM_DLL` (chemin complet) permet a la CI de viser la
/// DLL de release ; sinon, la DLL compilee avec ce test est cherchee a cote du
/// binaire de test, quelle que soit la disposition du dossier cible de cargo.
fn dll_path() -> PathBuf {
    if let Some(path) = std::env::var_os("MCV_VCAM_DLL") {
        return PathBuf::from(path);
    }
    let exe = std::env::current_exe().unwrap();
    let mut found: Vec<PathBuf> = Vec::new();
    for dir in exe.ancestors().skip(1).take(4) {
        found.push(dir.join("mcv_vcam.dll"));
        // Disposition recente : <profil>/build/mcv-vcam/<hash>/out/.
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                found.push(entry.path().join("out").join("mcv_vcam.dll"));
                found.push(entry.path().join("mcv_vcam.dll"));
            }
        }
    }
    found
        .into_iter()
        .filter(|p| p.is_file())
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .expect("mcv_vcam.dll introuvable a cote du binaire de test")
}

#[test]
fn exports_are_exactly_the_allowed_set() {
    let data = std::fs::read(dll_path()).unwrap();
    let mut names = export_names(&data);
    names.sort();
    assert_eq!(names, ["DllCanUnloadNow", "DllGetClassObject"]);
}

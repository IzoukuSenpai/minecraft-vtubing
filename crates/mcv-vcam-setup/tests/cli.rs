//! Lance le vrai binaire, sans elevation et sans rien ecrire : seulement les
//! refus d'arguments et `verify` (lecture seule). `install` et `uninstall` ne
//! sont volontairement jamais lances ici (le runner CI est administrateur).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mcv-vcam-setup"))
        .args(args)
        .output()
        .expect("lancement du binaire")
}

#[test]
fn no_argument_or_unknown_verb_exits_with_usage_code() {
    for args in [
        &[][..],
        &["register"],
        &["install", r"C:\evil.dll"],
        &["verify", "extra"],
        &["--help"],
    ] {
        let o = run(args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(o.stdout.is_empty());
        assert!(!o.stderr.is_empty());
    }
}

#[cfg(windows)]
#[test]
fn verify_from_outside_program_files_is_refused_with_the_install_dir_code() {
    // Le binaire de test est dans `target\...`, pas sous Program Files.
    let o = run(&["verify"]);
    assert_eq!(
        o.status.code(),
        Some(5),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(o.stdout.is_empty());
}

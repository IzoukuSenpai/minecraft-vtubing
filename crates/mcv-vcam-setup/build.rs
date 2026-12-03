//! Embarque un manifeste `asInvoker` : l'exe ne demande jamais l'elevation
//! elle-meme (c'est l'installeur, deja eleve, qui la lance), et la
//! virtualisation du registre et des fichiers est desactivee (pas de
//! detection heuristique d'installeur).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=mcv-vcam-setup.manifest");
    let windows_msvc = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|v| v == "windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|v| v == "msvc");
    if !windows_msvc {
        return;
    }
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{dir}/mcv-vcam-setup.manifest");
}

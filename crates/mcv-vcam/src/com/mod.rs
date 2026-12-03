//! Frontiere COM / Media Foundation : seul module du crate ou `unsafe` est
//! autorise (un bloc par appel, `// SAFETY:` obligatoire, impose par clippy).
//!
//! Aucune API de fichier, de reseau ou de processus ici. Aucune panique ne
//! sort d'une methode COM : tout corps non trivial passe par `guard`.

#![allow(non_snake_case)]

#[macro_use]
mod macros;
mod exports;
mod mf;
mod source;
mod stream;
#[cfg(test)]
mod tests;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicI32, Ordering};

use windows::core::{Result, GUID};
use windows::Win32::Foundation::E_UNEXPECTED;

/// CLSID de la source (meme valeur que `mcv_ipc::ids::VCAM_CLSID_STR`, verifie
/// par le test `clsid_matches_shared_constant`).
pub(crate) const VCAM_CLSID: GUID = GUID::from_u128(0xD70BF222_594A_4E9D_B960_86E17ACF209F);

/// Objets COM vivants et verrous de serveur : pilotent `DllCanUnloadNow`.
pub(crate) static OBJECTS: AtomicI32 = AtomicI32::new(0);
pub(crate) static LOCKS: AtomicI32 = AtomicI32::new(0);

/// Compte un objet COM vivant pendant sa duree de vie.
pub(crate) struct CountGuard;

impl CountGuard {
    pub(crate) fn new() -> Self {
        OBJECTS.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for CountGuard {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Interface COM utilisable depuis plusieurs threads. `windows-implement`
/// exige `Send + Sync` pour les objets implementes.
pub(crate) struct Agile<T>(pub(crate) T);

// SAFETY: `Agile` n'enveloppe que des objets Media Foundation documentes comme
// libres de thread (files d'evenements, magasins d'attributs, descripteurs, la
// source et le flux de ce crate) ou des jetons opaques du pipeline, jamais
// dereferences ici (seulement `AddRef` / `Release`, atomiques par contrat COM
// dans l'appartement multithread ou le Frame Server nous charge).
unsafe impl<T> Send for Agile<T> {}
// SAFETY: voir `Send` ci-dessus.
unsafe impl<T> Sync for Agile<T> {}

impl<T> core::ops::Deref for Agile<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

/// Execute `f` ; une panique devient `E_UNEXPECTED` au lieu de traverser COM.
pub(crate) fn guard<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(result) => result,
        Err(_) => Err(E_UNEXPECTED.into()),
    }
}

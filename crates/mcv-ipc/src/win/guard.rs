//! Gardes RAII : poignee noyau et memoire `LocalAlloc` rendues au systeme.

use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};

/// Poignee noyau possedee, fermee au `Drop`. Jamais heritable : toutes les
/// poignees de ce module sont creees avec `bInheritHandle = FALSE`.
pub(super) struct OwnedHandle(HANDLE);

// SAFETY: une poignee noyau est une valeur de process, utilisable depuis
// n'importe quel thread ; l'unique possesseur la ferme une seule fois.
unsafe impl Send for OwnedHandle {}
// SAFETY: la structure n'expose que la valeur de la poignee en lecture ; les
// appels systeme qui l'utilisent sont thread-safe.
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    /// Prend possession de `handle`.
    ///
    /// # Safety
    /// `handle` doit etre une poignee valide, obtenue d'un appel qui vient de
    /// reussir, dont l'appelant cede la propriete (aucune autre fermeture).
    pub(super) unsafe fn new(handle: HANDLE) -> Self {
        Self(handle)
    }

    pub(super) fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` est une poignee valide dont on est l'unique
        // possesseur (voir `new`) ; elle n'est fermee qu'ici, une seule fois.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Bloc alloue par le systeme avec `LocalAlloc` (descripteur de securite, SID,
/// chaine) et rendu par `LocalFree` au `Drop`.
pub(super) struct LocalPtr(*mut c_void);

impl LocalPtr {
    /// Prend possession de `ptr` (nul accepte : alors rien n'est libere).
    ///
    /// # Safety
    /// `ptr` doit etre nul ou un bloc alloue par `LocalAlloc` (ou une API Win32
    /// dont la doc demande `LocalFree`), sans autre proprietaire.
    pub(super) unsafe fn new(ptr: *mut c_void) -> Self {
        Self(ptr)
    }

    pub(super) fn as_ptr(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for LocalPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: le pointeur a ete alloue par une API Win32 documentee
            // comme a liberer avec `LocalFree`, et `LocalPtr` en est l'unique
            // possesseur ; il n'est libere qu'ici.
            let _ = unsafe { LocalFree(Some(HLOCAL(self.0))) };
        }
    }
}

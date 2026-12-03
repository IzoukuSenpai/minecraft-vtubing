//! Les deux exports de la DLL et la fabrique de classe. Rien d'autre n'est
//! exporte (verifie par `tests/exports.rs`) : pas de `DllRegisterServer`,
//! l'enregistrement est fait par `mcv-vcam-setup`.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::Ordering;

use windows::core::{implement, IUnknown, Interface, Ref, Result, BOOL, GUID, HRESULT};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_POINTER, E_UNEXPECTED, S_FALSE, S_OK,
};
use windows::Win32::Media::MediaFoundation::IMFActivate;
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};

use super::source::Activate;
use super::{guard, CountGuard, LOCKS, OBJECTS, VCAM_CLSID};

#[implement(IClassFactory)]
struct Factory {
    _count: CountGuard,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        riid: *const GUID,
        ppv: *mut *mut core::ffi::c_void,
    ) -> Result<()> {
        guard(|| {
            if riid.is_null() || ppv.is_null() {
                return Err(E_POINTER.into());
            }
            // SAFETY: `ppv` verifie non nul ; contrat COM : pointeur de sortie
            // inscriptible.
            unsafe { *ppv = core::ptr::null_mut() };
            if outer.is_some() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            #[cfg(test)]
            super::tests::panic_if_requested();
            let activate: IMFActivate = Activate::new()?.into();
            // SAFETY: `riid` et `ppv` verifies non nuls ; `query` ecrit un
            // pointeur deja reference ou echoue.
            unsafe { activate.query(riid, ppv) }.ok()
        })
    }

    fn LockServer(&self, lock: BOOL) -> Result<()> {
        if lock.as_bool() {
            LOCKS.fetch_add(1, Ordering::SeqCst);
        } else {
            LOCKS.fetch_sub(1, Ordering::SeqCst);
        }
        Ok(())
    }
}

fn class_object(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` verifie non nul ; contrat COM : pointeur de sortie inscriptible.
    unsafe { *ppv = core::ptr::null_mut() };
    // SAFETY: `rclsid` verifie non nul ; contrat COM : GUID lisible pendant l'appel.
    let clsid = unsafe { *rclsid };
    if clsid != VCAM_CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory {
        _count: CountGuard::new(),
    }
    .into();
    // SAFETY: `riid` et `ppv` verifies non nuls ; `query` ecrit un pointeur
    // deja reference ou echoue.
    unsafe { factory.query(riid, ppv) }
}

/// Export COM standard : rend la fabrique de la classe `VCAM_CLSID`.
///
/// # Safety
/// Contrat COM : `rclsid` et `riid` pointent sur des GUID lisibles, `ppv` sur
/// un pointeur inscriptible (les trois sont verifies non nuls).
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut core::ffi::c_void,
) -> HRESULT {
    catch_unwind(AssertUnwindSafe(|| class_object(rclsid, riid, ppv))).unwrap_or(E_UNEXPECTED)
}

/// Export COM standard : `S_OK` seulement si aucun objet ni verrou ne reste.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    catch_unwind(|| {
        if OBJECTS.load(Ordering::SeqCst) == 0 && LOCKS.load(Ordering::SeqCst) == 0 {
            S_OK
        } else {
            S_FALSE
        }
    })
    .unwrap_or(S_FALSE)
}

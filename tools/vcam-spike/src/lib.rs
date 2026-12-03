//! Throwaway spike for milestone 3, task 1: a Media Foundation virtual camera source
//! that serves a GENERATED NV12 test pattern (never the webcam).
//!
//! Rules of this spike (see task brief): no network, no disk write from the DLL
//! (diagnostics go to OutputDebugString only), only `DllGetClassObject` and
//! `DllCanUnloadNow` are exported, no panic crosses an FFI/COM boundary.
//! `unsafe` is tolerated here because the whole crate is deleted at the end of
//! milestone 3; every block carries a SAFETY comment.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
#![allow(non_snake_case, clippy::missing_safety_doc)]

mod pattern;
mod source;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicI32, Ordering};

use windows::core::{implement, Ref, Result, BOOL, GUID, HRESULT, IUnknown, Interface};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_POINTER, E_UNEXPECTED, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};

/// CLSID of the spike media source. Spike-only value, not the production CLSID.
pub const SPIKE_CLSID_STR: &str = "{ed53a7fa-3b19-4592-9a3f-07518c2b30de}";
pub const SPIKE_CLSID: GUID = GUID::from_u128(0xed53a7fa_3b19_4592_9a3f_07518c2b30de);

/// Live COM objects and server locks: drive `DllCanUnloadNow`.
pub(crate) static OBJ_COUNT: AtomicI32 = AtomicI32::new(0);
static LOCK_COUNT: AtomicI32 = AtomicI32::new(0);

/// Runs `f`, converting a panic into `E_UNEXPECTED` so nothing unwinds into COM.
pub(crate) fn guard<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(_) => Err(E_UNEXPECTED.into()),
    }
}

/// Diagnostic line to the debugger only (visible with DebugView, no file, no network).
pub(crate) fn dbg(msg: &str) {
    use windows::core::HSTRING;
    use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
    let line = HSTRING::from(format!("[mcv-spike] {msg}\n"));
    // SAFETY: `line` is a valid NUL-terminated UTF-16 string that outlives the call.
    unsafe { OutputDebugStringW(&line) };
}

#[implement(IClassFactory)]
struct Factory;

impl Factory {
    fn new() -> Self {
        OBJ_COUNT.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Factory {
    fn drop(&mut self) {
        OBJ_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut core::ffi::c_void,
    ) -> Result<()> {
        guard(|| {
            if ppvobject.is_null() || riid.is_null() {
                return Err(E_POINTER.into());
            }
            // SAFETY: ppvobject checked non-null above; COM contract: writable out pointer.
            unsafe { *ppvobject = core::ptr::null_mut() };
            if punkouter.is_some() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let activate: windows::Win32::Media::MediaFoundation::IMFActivate =
                source::Activate::new().into();
            // SAFETY: riid/ppvobject validated above; `query` writes an AddRef'd pointer or fails.
            unsafe { activate.query(riid, ppvobject).ok() }
        })
    }

    fn LockServer(&self, flock: BOOL) -> Result<()> {
        if flock.as_bool() {
            LOCK_COUNT.fetch_add(1, Ordering::SeqCst);
        } else {
            LOCK_COUNT.fetch_sub(1, Ordering::SeqCst);
        }
        Ok(())
    }
}

#[no_mangle]
pub extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut core::ffi::c_void,
) -> HRESULT {
    let r = catch_unwind(AssertUnwindSafe(|| -> HRESULT {
        if rclsid.is_null() || riid.is_null() || ppv.is_null() {
            return E_POINTER;
        }
        // SAFETY: ppv checked non-null; COM contract: writable out pointer.
        unsafe { *ppv = core::ptr::null_mut() };
        // SAFETY: rclsid checked non-null; points to a GUID for the call duration.
        if unsafe { *rclsid } != SPIKE_CLSID {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let f: IClassFactory = Factory::new().into();
        // SAFETY: riid/ppv validated above.
        unsafe { f.query(riid, ppv) }
    }));
    r.unwrap_or(E_UNEXPECTED)
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    let r = catch_unwind(|| {
        if OBJ_COUNT.load(Ordering::SeqCst) == 0 && LOCK_COUNT.load(Ordering::SeqCst) == 0 {
            S_OK
        } else {
            S_FALSE
        }
    });
    r.unwrap_or(S_FALSE)
}

//! Delegations mecaniques : les 30 methodes de `IMFAttributes` et les 4 de
//! `IMFMediaEventGenerator` sont renvoyees telles quelles a l'objet Media
//! Foundation correspondant. Chaque methode est un unique appel FFI sans
//! logique Rust (rien qui puisse paniquer) : pas de `guard` ici.

/// Delegue `IMFAttributes` de `$ty` au `IMFAttributes` du champ `$f`.
macro_rules! delegate_attributes {
    ($ty:ident, $f:ident) => {
        impl IMFAttributes_Impl for $ty {
            fn GetItem(&self, k: *const GUID, v: *mut PROPVARIANT) -> Result<()> {
                // SAFETY: arguments transmis tels quels, sous le contrat COM de l'appelant.
                unsafe { self.$f.GetItem(k, Some(v)) }
            }
            fn GetItemType(&self, k: *const GUID) -> Result<MF_ATTRIBUTE_TYPE> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.GetItemType(k) }
            }
            fn CompareItem(&self, k: *const GUID, v: *const PROPVARIANT) -> Result<BOOL> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.CompareItem(k, v) }
            }
            fn Compare(&self, t: Ref<IMFAttributes>, m: MF_ATTRIBUTES_MATCH_TYPE) -> Result<BOOL> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.Compare(t.as_ref(), m) }
            }
            fn GetUINT32(&self, k: *const GUID) -> Result<u32> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.GetUINT32(k) }
            }
            fn GetUINT64(&self, k: *const GUID) -> Result<u64> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.GetUINT64(k) }
            }
            fn GetDouble(&self, k: *const GUID) -> Result<f64> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.GetDouble(k) }
            }
            fn GetGUID(&self, k: *const GUID) -> Result<GUID> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.GetGUID(k) }
            }
            fn GetStringLength(&self, k: *const GUID) -> Result<u32> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.GetStringLength(k) }
            }
            fn GetString(&self, k: *const GUID, b: PWSTR, c: u32, l: *mut u32) -> Result<()> {
                let s: &mut [u16] = if b.is_null() {
                    &mut []
                } else {
                    // SAFETY: contrat COM : `b` pointe sur `c` caracteres
                    // inscriptibles pendant l'appel.
                    unsafe { core::slice::from_raw_parts_mut(b.0, c as usize) }
                };
                let l = if l.is_null() { None } else { Some(l) };
                // SAFETY: tranche valide ci-dessus ; `l` nul ou valide (contrat COM).
                unsafe { self.$f.GetString(k, s, l) }
            }
            fn GetAllocatedString(&self, k: *const GUID, p: *mut PWSTR, l: *mut u32) -> Result<()> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.GetAllocatedString(k, p, l) }
            }
            fn GetBlobSize(&self, k: *const GUID) -> Result<u32> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.GetBlobSize(k) }
            }
            fn GetBlob(&self, k: *const GUID, b: *mut u8, c: u32, s: *mut u32) -> Result<()> {
                let sl: &mut [u8] = if b.is_null() {
                    &mut []
                } else {
                    // SAFETY: contrat COM : `b` pointe sur `c` octets
                    // inscriptibles pendant l'appel.
                    unsafe { core::slice::from_raw_parts_mut(b, c as usize) }
                };
                let s = if s.is_null() { None } else { Some(s) };
                // SAFETY: tranche valide ci-dessus ; `s` nul ou valide (contrat COM).
                unsafe { self.$f.GetBlob(k, sl, s) }
            }
            fn GetAllocatedBlob(&self, k: *const GUID, b: *mut *mut u8, s: *mut u32) -> Result<()> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.GetAllocatedBlob(k, b, s) }
            }
            fn GetUnknown(
                &self,
                k: *const GUID,
                r: *const GUID,
                p: *mut *mut core::ffi::c_void,
            ) -> Result<()> {
                let inner: &IMFAttributes = &self.$f;
                let get = Interface::vtable(inner).GetUnknown;
                // SAFETY: appel direct de la methode de l'objet delegue, avec
                // son propre pointeur `this` et les arguments de l'appelant.
                unsafe { get(Interface::as_raw(inner), k, r, p) }.ok()
            }
            fn SetItem(&self, k: *const GUID, v: *const PROPVARIANT) -> Result<()> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.SetItem(k, v) }
            }
            fn DeleteItem(&self, k: *const GUID) -> Result<()> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.DeleteItem(k) }
            }
            fn DeleteAllItems(&self) -> Result<()> {
                // SAFETY: appel sans argument sur un objet vivant.
                unsafe { self.$f.DeleteAllItems() }
            }
            fn SetUINT32(&self, k: *const GUID, v: u32) -> Result<()> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.SetUINT32(k, v) }
            }
            fn SetUINT64(&self, k: *const GUID, v: u64) -> Result<()> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.SetUINT64(k, v) }
            }
            fn SetDouble(&self, k: *const GUID, v: f64) -> Result<()> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.SetDouble(k, v) }
            }
            fn SetGUID(&self, k: *const GUID, v: *const GUID) -> Result<()> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.SetGUID(k, v) }
            }
            fn SetString(&self, k: *const GUID, v: &PCWSTR) -> Result<()> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.SetString(k, *v) }
            }
            fn SetBlob(&self, k: *const GUID, b: *const u8, c: u32) -> Result<()> {
                let sl: &[u8] = if b.is_null() {
                    &[]
                } else {
                    // SAFETY: contrat COM : `b` pointe sur `c` octets lisibles
                    // pendant l'appel.
                    unsafe { core::slice::from_raw_parts(b, c as usize) }
                };
                // SAFETY: tranche valide ci-dessus.
                unsafe { self.$f.SetBlob(k, sl) }
            }
            fn SetUnknown(&self, k: *const GUID, u: Ref<IUnknown>) -> Result<()> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.SetUnknown(k, u.as_ref()) }
            }
            fn LockStore(&self) -> Result<()> {
                // SAFETY: appel sans argument sur un objet vivant.
                unsafe { self.$f.LockStore() }
            }
            fn UnlockStore(&self) -> Result<()> {
                // SAFETY: appel sans argument sur un objet vivant.
                unsafe { self.$f.UnlockStore() }
            }
            fn GetCount(&self) -> Result<u32> {
                // SAFETY: appel sans argument sur un objet vivant.
                unsafe { self.$f.GetCount() }
            }
            fn GetItemByIndex(&self, i: u32, k: *mut GUID, v: *mut PROPVARIANT) -> Result<()> {
                let v = if v.is_null() { None } else { Some(v) };
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.GetItemByIndex(i, k, v) }
            }
            fn CopyAllItems(&self, d: Ref<IMFAttributes>) -> Result<()> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$f.CopyAllItems(d.as_ref()) }
            }
        }
    };
}

/// Delegue `IMFMediaEventGenerator` de `$ty` a la file du champ `$q`.
macro_rules! delegate_events {
    ($ty:ident, $q:ident) => {
        impl IMFMediaEventGenerator_Impl for $ty {
            fn GetEvent(&self, f: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS) -> Result<IMFMediaEvent> {
                // SAFETY: transmis a la file d'evenements, objet vivant.
                unsafe { self.$q.GetEvent(f.0) }
            }
            fn BeginGetEvent(&self, cb: Ref<IMFAsyncCallback>, st: Ref<IUnknown>) -> Result<()> {
                // SAFETY: transmis ; la file prend ses propres references.
                unsafe { self.$q.BeginGetEvent(cb.as_ref(), st.as_ref()) }
            }
            fn EndGetEvent(&self, r: Ref<IMFAsyncResult>) -> Result<IMFMediaEvent> {
                // SAFETY: transmis a la file d'evenements, objet vivant.
                unsafe { self.$q.EndGetEvent(r.as_ref()) }
            }
            fn QueueEvent(
                &self,
                met: u32,
                ext: *const GUID,
                hr: HRESULT,
                v: *const PROPVARIANT,
            ) -> Result<()> {
                // SAFETY: transmis sous le contrat COM de l'appelant.
                unsafe { self.$q.QueueEventParamVar(met, ext, hr, v) }
            }
        }
    };
}

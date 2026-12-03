//! IMFActivate + IMFMediaSourceEx + IMFMediaStream2 for the spike. Test pattern only.
//! Structure follows the Frame Server custom media source contract and VCamSample (MIT).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{implement, AsImpl, ComObjectInterface, Interface, Ref, Result, BOOL, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, E_POINTER, E_UNEXPECTED, S_OK};
use windows::Win32::Media::KernelStreaming::{
    IKsControl, IKsControl_Impl, KSIDENTIFIER, PINNAME_VIDEO_CAPTURE,
};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

use crate::{dbg, guard, pattern, OBJ_COUNT};

const FRAME_100NS: i64 = 333_333;
const FRAME_PERIOD: Duration = Duration::from_micros(33_333);
/// HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND)
const E_SET_NOT_FOUND: HRESULT = HRESULT(0x8007_0492_u32 as i32);
/// MF_E_INVALIDREQUEST
const E_INVALID_REQUEST: HRESULT = HRESULT(0xC00D_36B2_u32 as i32);

/// Counters for P13 (are these called by consumers? only counted, never implemented).
static SET_D3D_CALLS: AtomicU32 = AtomicU32::new(0);

/// (width, height): first entry is the default type.
const SIZES: [(u32, u32); 3] = [(1280, 720), (640, 360), (1920, 1080)];

/// MF objects used here are free-threaded (agile); windows-implement 0.101 requires Send + Sync.
/// SAFETY of the impls: every wrapped interface is a Media Foundation object that is
/// documented as thread-safe (event queues, attribute stores, descriptors, the source/stream).
pub struct Agile<T>(pub T);
// SAFETY: see above.
unsafe impl<T> Send for Agile<T> {}
// SAFETY: see above.
unsafe impl<T> Sync for Agile<T> {}
impl<T> core::ops::Deref for Agile<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

struct CountGuard;
impl CountGuard {
    fn new() -> Self {
        OBJ_COUNT.fetch_add(1, Ordering::SeqCst);
        Self
    }
}
impl Drop for CountGuard {
    fn drop(&mut self) {
        OBJ_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
}

fn new_attrs() -> Result<IMFAttributes> {
    let mut a: Option<IMFAttributes> = None;
    // SAFETY: out pointer to a valid Option; MF allocates and returns an AddRef'd object.
    unsafe { MFCreateAttributes(&mut a, 8)? };
    a.ok_or_else(|| E_UNEXPECTED.into())
}

fn nv12_type(w: u32, h: u32) -> Result<IMFMediaType> {
    // SAFETY: plain MF calls on objects owned by this function.
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)?;
        t.SetUINT64(&MF_MT_FRAME_RATE, (30u64 << 32) | 1)?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, 2)?; // MFVideoInterlace_Progressive
        t.SetUINT32(&MF_MT_DEFAULT_STRIDE, w)?;
        t.SetUINT32(&MF_MT_SAMPLE_SIZE, w * h * 3 / 2)?;
        t.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        t.SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, 1)?;
        t.SetUINT32(&MF_MT_AVG_BITRATE, w * h * 12)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT601.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(t.cast()?)
    }
}

fn set_stream_attrs(a: &IMFAttributes) -> Result<()> {
    // SAFETY: plain MF attribute setters on a live object.
    unsafe {
        a.SetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY, &PINNAME_VIDEO_CAPTURE)?;
        a.SetUINT32(&MF_DEVICESTREAM_STREAM_ID, 0)?;
        a.SetUINT32(
            &MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES,
            MFFrameSourceTypes_Color.0 as u32,
        )?;
        a.SetUINT32(&MF_DEVICESTREAM_FRAMESERVER_SHARED, 1)?;
    }
    Ok(())
}

/// Identity probe (P6 / mechanism S-A): who are we, and does the Frame Server impersonate the caller?
fn log_identity(tag: &str) {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{
        GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER,
    };
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetCurrentThread, OpenProcessToken,
        OpenThreadToken,
    };

    fn sid_of(tok: HANDLE) -> String {
        let mut len = 0u32;
        // SAFETY: first call only queries the needed size (null buffer, zero length).
        let _ = unsafe { GetTokenInformation(tok, TokenUser, None, 0, &mut len) };
        if len == 0 || len > 4096 {
            return "<no size>".into();
        }
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: buf is at least `len` bytes, 8-aligned; handle is a live token handle.
        let ok = unsafe {
            GetTokenInformation(tok, TokenUser, Some(buf.as_mut_ptr().cast()), len, &mut len)
        };
        if ok.is_err() {
            return "<GetTokenInformation failed>".into();
        }
        // SAFETY: on success buf starts with a TOKEN_USER whose Sid points inside buf.
        let sid = unsafe { (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid };
        let mut s = PWSTR::null();
        // SAFETY: sid is valid for the call; on success s is LocalAlloc'd and freed below.
        if unsafe { ConvertSidToStringSidW(sid, &mut s) }.is_err() {
            return "<ConvertSid failed>".into();
        }
        // SAFETY: s is a valid NUL-terminated string until LocalFree.
        let out = unsafe { s.to_string() }.unwrap_or_default();
        // SAFETY: s was allocated by ConvertSidToStringSidW (LocalAlloc).
        unsafe { LocalFree(Some(HLOCAL(s.0.cast()))) };
        out
    }

    // SAFETY: documented token APIs; every opened handle is closed.
    unsafe {
        let pid = GetCurrentProcessId();
        let mut sess = 0u32;
        let _ = ProcessIdToSessionId(pid, &mut sess);
        let mut ptok = HANDLE::default();
        let psid = if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut ptok).is_ok() {
            let s = sid_of(ptok);
            let _ = CloseHandle(ptok);
            s
        } else {
            "<OpenProcessToken failed>".into()
        };
        let mut ttok = HANDLE::default();
        let tsid = match OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, false, &mut ttok) {
            Ok(()) => {
                let s = sid_of(ttok);
                let _ = CloseHandle(ttok);
                s
            }
            Err(e) => format!("no thread token ({:#010x})", e.code().0),
        };
        dbg(&format!(
            "IDENTITY[{tag}] pid={pid} session={sess} process_sid={psid} thread_sid={tsid}"
        ));
    }
}

fn dump_attrs(tag: &str, a: &IMFAttributes) {
    // SAFETY: attribute enumeration on a live object; out params are local variables.
    unsafe {
        let n = a.GetCount().unwrap_or(0);
        dbg(&format!("ATTRS[{tag}] count={n}"));
        for i in 0..n.min(64) {
            let mut g = GUID::zeroed();
            let _ = a.GetItemByIndex(i, &mut g, None);
            let ty = a.GetItemType(&g).map(|t| t.0).unwrap_or(-1);
            dbg(&format!("ATTRS[{tag}] #{i} key={g:?} type={ty}"));
        }
    }
}

/// Delegates the 30 IMFAttributes methods of `$ty` to the IMFAttributes in field `$f`.
macro_rules! delegate_attributes {
    ($ty:ident, $f:ident) => {
        impl IMFAttributes_Impl for $ty {
            fn GetItem(&self, k: *const GUID, v: *mut PROPVARIANT) -> Result<()> {
                // SAFETY: arguments are forwarded unchanged under the caller's COM contract.
                unsafe { self.$f.GetItem(k, Some(v)) }
            }
            fn GetItemType(&self, k: *const GUID) -> Result<MF_ATTRIBUTE_TYPE> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.GetItemType(k) }
            }
            fn CompareItem(&self, k: *const GUID, v: *const PROPVARIANT) -> Result<BOOL> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.CompareItem(k, v) }
            }
            fn Compare(&self, t: Ref<IMFAttributes>, m: MF_ATTRIBUTES_MATCH_TYPE) -> Result<BOOL> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.Compare(t.as_ref(), m) }
            }
            fn GetUINT32(&self, k: *const GUID) -> Result<u32> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.GetUINT32(k) }
            }
            fn GetUINT64(&self, k: *const GUID) -> Result<u64> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.GetUINT64(k) }
            }
            fn GetDouble(&self, k: *const GUID) -> Result<f64> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.GetDouble(k) }
            }
            fn GetGUID(&self, k: *const GUID) -> Result<GUID> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.GetGUID(k) }
            }
            fn GetStringLength(&self, k: *const GUID) -> Result<u32> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.GetStringLength(k) }
            }
            fn GetString(&self, k: *const GUID, b: PWSTR, c: u32, l: *mut u32) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe {
                    let s = if b.is_null() { &mut [][..] } else { core::slice::from_raw_parts_mut(b.0, c as usize) };
                    self.$f.GetString(k, s, if l.is_null() { None } else { Some(l) })
                }
            }
            fn GetAllocatedString(&self, k: *const GUID, p: *mut PWSTR, l: *mut u32) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.GetAllocatedString(k, p, l) }
            }
            fn GetBlobSize(&self, k: *const GUID) -> Result<u32> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.GetBlobSize(k) }
            }
            fn GetBlob(&self, k: *const GUID, b: *mut u8, c: u32, s: *mut u32) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe {
                    let sl = if b.is_null() { &mut [][..] } else { core::slice::from_raw_parts_mut(b, c as usize) };
                    self.$f.GetBlob(k, sl, if s.is_null() { None } else { Some(s) })
                }
            }
            fn GetAllocatedBlob(&self, k: *const GUID, b: *mut *mut u8, s: *mut u32) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.GetAllocatedBlob(k, b, s) }
            }
            fn GetUnknown(&self, k: *const GUID, r: *const GUID, p: *mut *mut core::ffi::c_void) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { (Interface::vtable(&*self.$f).GetUnknown)(Interface::as_raw(&*self.$f), k, r, p).ok() }
            }
            fn SetItem(&self, k: *const GUID, v: *const PROPVARIANT) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.SetItem(k, v) }
            }
            fn DeleteItem(&self, k: *const GUID) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.DeleteItem(k) }
            }
            fn DeleteAllItems(&self) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.DeleteAllItems() }
            }
            fn SetUINT32(&self, k: *const GUID, v: u32) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.SetUINT32(k, v) }
            }
            fn SetUINT64(&self, k: *const GUID, v: u64) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.SetUINT64(k, v) }
            }
            fn SetDouble(&self, k: *const GUID, v: f64) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.SetDouble(k, v) }
            }
            fn SetGUID(&self, k: *const GUID, v: *const GUID) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.SetGUID(k, v) }
            }
            fn SetString(&self, k: *const GUID, v: &PCWSTR) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.SetString(k, *v) }
            }
            fn SetBlob(&self, k: *const GUID, b: *const u8, c: u32) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe {
                    let sl = if b.is_null() { &[][..] } else { core::slice::from_raw_parts(b, c as usize) };
                    self.$f.SetBlob(k, sl)
                }
            }
            fn SetUnknown(&self, k: *const GUID, u: Ref<windows::core::IUnknown>) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.SetUnknown(k, u.as_ref()) }
            }
            fn LockStore(&self) -> Result<()> {
                // SAFETY: forwarded.
                unsafe { self.$f.LockStore() }
            }
            fn UnlockStore(&self) -> Result<()> {
                // SAFETY: forwarded.
                unsafe { self.$f.UnlockStore() }
            }
            fn GetCount(&self) -> Result<u32> {
                // SAFETY: forwarded.
                unsafe { self.$f.GetCount() }
            }
            fn GetItemByIndex(&self, i: u32, k: *mut GUID, v: *mut PROPVARIANT) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.GetItemByIndex(i, k, if v.is_null() { None } else { Some(v) }) }
            }
            fn CopyAllItems(&self, d: Ref<IMFAttributes>) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$f.CopyAllItems(d.as_ref()) }
            }
        }
    };
}

/// Delegates IMFMediaEventGenerator to the IMFMediaEventQueue in field `$q`.
macro_rules! delegate_events {
    ($ty:ident, $q:ident) => {
        impl IMFMediaEventGenerator_Impl for $ty {
            fn GetEvent(&self, f: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS) -> Result<IMFMediaEvent> {
                // SAFETY: forwarded to the event queue.
                unsafe { self.$q.GetEvent(f.0) }
            }
            fn BeginGetEvent(&self, cb: Ref<IMFAsyncCallback>, st: Ref<windows::core::IUnknown>) -> Result<()> {
                // SAFETY: forwarded; the queue AddRefs what it keeps.
                unsafe { self.$q.BeginGetEvent(cb.as_ref(), st.as_ref()) }
            }
            fn EndGetEvent(&self, r: Ref<IMFAsyncResult>) -> Result<IMFMediaEvent> {
                // SAFETY: forwarded to the event queue.
                unsafe { self.$q.EndGetEvent(r.as_ref()) }
            }
            fn QueueEvent(&self, met: u32, ext: *const GUID, hr: HRESULT, v: *const PROPVARIANT) -> Result<()> {
                // SAFETY: forwarded under the caller's COM contract.
                unsafe { self.$q.QueueEventParamVar(met, ext, hr, v) }
            }
        }
    };
}

// ---------------------------------------------------------------- Activate

#[implement(IMFActivate)]
pub struct Activate {
    attrs: Agile<IMFAttributes>,
    _count: CountGuard,
}

impl Activate {
    pub fn new() -> Self {
        let attrs = new_attrs().unwrap_or_else(|_| {
            // Cannot happen unless MF is unusable; fall back to a failing placeholder is not
            // possible without an object, so retry once and otherwise keep the panic contained
            // by the `guard` in the caller (CreateInstance).
            panic!("MFCreateAttributes failed")
        });
        Self { attrs: Agile(attrs), _count: CountGuard::new() }
    }
}

delegate_attributes!(Activate_Impl, attrs);

impl IMFActivate_Impl for Activate_Impl {
    fn ActivateObject(&self, riid: *const GUID, ppv: *mut *mut core::ffi::c_void) -> Result<()> {
        guard(|| {
            if riid.is_null() || ppv.is_null() {
                return Err(E_POINTER.into());
            }
            // SAFETY: ppv checked non-null above.
            unsafe { *ppv = core::ptr::null_mut() };
            // SAFETY: riid checked non-null.
            dbg(&format!("ActivateObject riid={:?}", unsafe { *riid }));
            log_identity("ActivateObject");
            dump_attrs("activate", &self.attrs);
            let src: IMFMediaSourceEx = Source::new()?.into();
            // SAFETY: riid/ppv validated; query writes an AddRef'd pointer or fails.
            unsafe { src.query(riid, ppv).ok() }
        })
    }
    fn ShutdownObject(&self) -> Result<()> {
        Ok(())
    }
    fn DetachObject(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

// ---------------------------------------------------------------- Source

struct SourceState {
    shutdown: bool,
    started: bool,
    stream: Option<Agile<IMFMediaStream2>>,
}

#[implement(IMFMediaSourceEx, IMFGetService, IKsControl)]
pub struct Source {
    queue: Agile<IMFMediaEventQueue>,
    attrs: Agile<IMFAttributes>,
    sd: Agile<IMFStreamDescriptor>,
    state: Mutex<SourceState>,
    _count: CountGuard,
}

impl Source {
    pub fn new() -> Result<Self> {
        // SAFETY: plain MF object creation; everything is owned by the returned struct.
        unsafe {
            let queue = MFCreateEventQueue()?;
            let attrs = new_attrs()?;
            let mut types = Vec::new();
            for (w, h) in SIZES {
                types.push(Some(nv12_type(w, h)?));
            }
            let sd = MFCreateStreamDescriptor(0, &types)?;
            let sda: IMFAttributes = sd.cast()?;
            set_stream_attrs(&sda)?;
            let handler = sd.GetMediaTypeHandler()?;
            if let Some(Some(first)) = types.first() {
                handler.SetCurrentMediaType(first)?;
            }
            Ok(Self {
                queue: Agile(queue),
                attrs: Agile(attrs),
                sd: Agile(sd),
                state: Mutex::new(SourceState { shutdown: false, started: false, stream: None }),
                _count: CountGuard::new(),
            })
        }
    }
}

delegate_events!(Source_Impl, queue);

impl IMFMediaSource_Impl for Source_Impl {
    fn GetCharacteristics(&self) -> Result<u32> {
        Ok(MFMEDIASOURCE_IS_LIVE.0 as u32)
    }

    fn CreatePresentationDescriptor(&self) -> Result<IMFPresentationDescriptor> {
        guard(|| {
            let st = self.state.lock().map_err(|_| E_FAIL)?;
            if st.shutdown {
                return Err(MF_E_SHUTDOWN.into());
            }
            // SAFETY: MF calls on objects owned by self.
            unsafe {
                let pd = MFCreatePresentationDescriptor(Some(&[Some(self.sd.0.clone())]))?;
                pd.SelectStream(0)?;
                Ok(pd)
            }
        })
    }

    fn Start(
        &self,
        ppd: Ref<IMFPresentationDescriptor>,
        _timefmt: *const GUID,
        _startpos: *const PROPVARIANT,
    ) -> Result<()> {
        guard(|| {
            log_identity("Source::Start");
            let mut st = self.state.lock().map_err(|_| E_FAIL)?;
            if st.shutdown {
                return Err(MF_E_SHUTDOWN.into());
            }
            // Frame size comes from the type the consumer selected on the stream descriptor.
            let (mut w, mut h) = SIZES[0];
            // SAFETY: MF calls on objects owned by self or provided by the caller.
            unsafe {
                if let Ok(t) = self.sd.GetMediaTypeHandler().and_then(|hd| hd.GetCurrentMediaType()) {
                    if let Ok(v) = t.GetUINT64(&MF_MT_FRAME_SIZE) {
                        let (cw, ch) = ((v >> 32) as u32, v as u32);
                        if SIZES.contains(&(cw, ch)) {
                            (w, h) = (cw, ch);
                        }
                    }
                }
                let _ = ppd; // selection is ignored: single stream.
            }
            dbg(&format!("Source::Start size={w}x{h}"));
            let first = st.stream.is_none();
            if first {
                let ex: IMFMediaSourceEx = ComObjectInterface::<IMFMediaSourceEx>::as_interface_ref(self).to_owned();
                let me: IMFMediaSource = ex.cast()?;
                let s: IMFMediaStream2 = Stream::new(me, self.sd.0.clone())?.into();
                st.stream = Some(Agile(s));
            }
            let stream = st.stream.as_ref().map(|s| s.0.clone()).ok_or(E_UNEXPECTED)?;
            // SAFETY: event queueing on live objects; `stream` outlives the calls.
            unsafe {
                let sunk: windows::core::IUnknown = stream.cast()?;
                if first {
                    self.queue.QueueEventParamUnk(MENewStream.0 as u32, &GUID::zeroed(), S_OK, &sunk)?;
                } else {
                    self.queue.QueueEventParamUnk(MEUpdatedStream.0 as u32, &GUID::zeroed(), S_OK, &sunk)?;
                }
                self.queue.QueueEventParamVar(MESourceStarted.0 as u32, &GUID::zeroed(), S_OK, core::ptr::null())?;
            }
            Stream::start_from(&stream, w, h)?;
            st.started = true;
            Ok(())
        })
    }

    fn Stop(&self) -> Result<()> {
        guard(|| {
            let st = self.state.lock().map_err(|_| E_FAIL)?;
            if st.shutdown {
                return Err(MF_E_SHUTDOWN.into());
            }
            if let Some(s) = &st.stream {
                Stream::stop_from(s);
            }
            // SAFETY: event queueing on a live queue.
            unsafe { self.queue.QueueEventParamVar(MESourceStopped.0 as u32, &GUID::zeroed(), S_OK, core::ptr::null()) }
        })
    }

    fn Pause(&self) -> Result<()> {
        Err(MF_E_INVALID_STATE_TRANSITION.into())
    }

    fn Shutdown(&self) -> Result<()> {
        guard(|| {
            let mut st = self.state.lock().map_err(|_| E_FAIL)?;
            if st.shutdown {
                return Ok(());
            }
            st.shutdown = true;
            if let Some(s) = st.stream.take() {
                Stream::shutdown_from(&s);
            }
            // SAFETY: shutting down our own queue.
            unsafe { self.queue.Shutdown() }
        })
    }
}

impl IMFMediaSourceEx_Impl for Source_Impl {
    fn GetSourceAttributes(&self) -> Result<IMFAttributes> {
        Ok(self.attrs.clone())
    }
    fn GetStreamAttributes(&self, id: u32) -> Result<IMFAttributes> {
        if id != 0 {
            return Err(MF_E_INVALIDSTREAMNUMBER.into());
        }
        Ok(self.sd.cast()?)
    }
    fn SetD3DManager(&self, _m: Ref<windows::core::IUnknown>) -> Result<()> {
        let n = SET_D3D_CALLS.fetch_add(1, Ordering::Relaxed) + 1;
        dbg(&format!("SetD3DManager called (count={n}), ignored"));
        Ok(())
    }
}

impl IMFGetService_Impl for Source_Impl {
    fn GetService(&self, svc: *const GUID, riid: *const GUID, _ppv: *mut *mut core::ffi::c_void) -> Result<()> {
        if !svc.is_null() && !riid.is_null() {
            // SAFETY: both checked non-null, valid for the call.
            dbg(&format!("Source::GetService svc={:?} riid={:?}", unsafe { *svc }, unsafe { *riid }));
        }
        Err(MF_E_UNSUPPORTED_SERVICE.into())
    }
}

impl IKsControl_Impl for Source_Impl {
    fn KsProperty(&self, _p: *const KSIDENTIFIER, _pl: u32, _d: *mut core::ffi::c_void, _dl: u32, _b: *mut u32) -> Result<()> {
        Err(E_SET_NOT_FOUND.into())
    }
    fn KsMethod(&self, _p: *const KSIDENTIFIER, _pl: u32, _d: *mut core::ffi::c_void, _dl: u32, _b: *mut u32) -> Result<()> {
        Err(E_SET_NOT_FOUND.into())
    }
    fn KsEvent(&self, _p: *const KSIDENTIFIER, _pl: u32, _d: *mut core::ffi::c_void, _dl: u32, _b: *mut u32) -> Result<()> {
        Err(E_SET_NOT_FOUND.into())
    }
}

// ---------------------------------------------------------------- Stream

/// State shared with the pacing thread (no COM object cycle: only the queue is shared).
struct Shared {
    queue: Agile<IMFMediaEventQueue>,
    tokens: Mutex<VecDeque<Option<Agile<windows::core::IUnknown>>>>,
    stop: AtomicBool,
}

struct StreamRun {
    thread: Option<JoinHandle<()>>,
}

#[implement(IMFMediaStream2, IKsControl)]
pub struct Stream {
    source: Mutex<Option<Agile<IMFMediaSource>>>,
    sd: Agile<IMFStreamDescriptor>,
    #[allow(dead_code)]
    attrs: Agile<IMFAttributes>,
    queue: Agile<IMFMediaEventQueue>,
    shared: Arc<Shared>,
    run: Mutex<StreamRun>,
    stream_state: Mutex<i32>,
    _count: CountGuard,
}

impl Stream {
    fn new(source: IMFMediaSource, sd: IMFStreamDescriptor) -> Result<Self> {
        // SAFETY: plain MF object creation.
        let queue = unsafe { MFCreateEventQueue()? };
        let attrs = new_attrs()?;
        set_stream_attrs(&attrs)?;
        Ok(Self {
            source: Mutex::new(Some(Agile(source))),
            sd: Agile(sd),
            attrs: Agile(attrs),
            queue: Agile(queue.clone()),
            shared: Arc::new(Shared { queue: Agile(queue), tokens: Mutex::new(VecDeque::new()), stop: AtomicBool::new(false) }),
            run: Mutex::new(StreamRun { thread: None }),
            stream_state: Mutex::new(MF_STREAM_STATE_RUNNING.0),
            _count: CountGuard::new(),
        })
    }

    fn start_from(s: &IMFMediaStream2, w: u32, h: u32) -> Result<()> {
        let inner = Self::inner(s)?;
        inner.start(w, h)
    }
    fn stop_from(s: &IMFMediaStream2) {
        if let Ok(inner) = Self::inner(s) {
            inner.stop(true);
        }
    }
    fn shutdown_from(s: &IMFMediaStream2) {
        if let Ok(inner) = Self::inner(s) {
            inner.stop(false);
            // SAFETY: shutting down our own queue; also drop the strong ref to the source.
            unsafe {
                let _ = inner.shared.queue.Shutdown();
            }
            if let Ok(mut g) = inner.source.lock() {
                *g = None;
            }
        }
    }
    fn inner(s: &IMFMediaStream2) -> Result<&Stream> {
        // SAFETY: `s` was created from `Stream` by this module; `as_impl` is valid for that type.
        Ok(unsafe { s.as_impl() })
    }

    fn start(&self, w: u32, h: u32) -> Result<()> {
        let mut run = self.run.lock().map_err(|_| E_FAIL)?;
        if run.thread.is_some() {
            return Ok(());
        }
        self.shared.stop.store(false, Ordering::SeqCst);
        let shared = self.shared.clone();
        run.thread = Some(std::thread::spawn(move || {
            let _ = std::panic::catch_unwind(|| pace(&shared, w, h));
        }));
        // SAFETY: queueing an event on our own live queue.
        unsafe {
            self.shared.queue.QueueEventParamVar(MEStreamStarted.0 as u32, &GUID::zeroed(), S_OK, core::ptr::null())
        }
    }

    /// Stops and JOINS the pacing thread (no thread may outlive Stop/Shutdown).
    fn stop(&self, notify: bool) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let handle = self.run.lock().ok().and_then(|mut r| r.thread.take());
        if let Some(h) = handle {
            let _ = h.join();
        }
        if let Ok(mut t) = self.shared.tokens.lock() {
            t.clear();
        }
        if notify {
            // SAFETY: queueing an event on our own live queue.
            unsafe {
                let _ = self.shared.queue.QueueEventParamVar(MEStreamStopped.0 as u32, &GUID::zeroed(), S_OK, core::ptr::null());
            }
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop(false);
    }
}

delegate_events!(Stream_Impl, queue);

/// Pacing thread body: every 1/30 s, answer one outstanding `RequestSample` if any.
fn pace(sh: &Shared, w: u32, h: u32) {
    let t0 = Instant::now();
    let mut frame: u64 = 0;
    while !sh.stop.load(Ordering::SeqCst) {
        frame += 1;
        let deadline = t0 + FRAME_PERIOD * (frame as u32);
        let now = Instant::now();
        if deadline > now {
            std::thread::sleep(deadline - now);
        }
        if sh.stop.load(Ordering::SeqCst) {
            break;
        }
        let token = match sh.tokens.lock() {
            Ok(mut q) => q.pop_front(),
            Err(_) => break,
        };
        let Some(token) = token else { continue };
        match make_sample(w, h, frame, token.as_ref().map(|t| &t.0)) {
            Ok(sample) => {
                // SAFETY: queueing on a live queue; `sample` outlives the call.
                unsafe {
                    let unk: windows::core::IUnknown = match sample.cast() {
                        Ok(u) => u,
                        Err(_) => continue,
                    };
                    let _ = sh.queue.QueueEventParamUnk(MEMediaSample.0 as u32, &GUID::zeroed(), S_OK, &unk);
                }
            }
            Err(e) => dbg(&format!("make_sample failed: {e}")),
        }
    }
}

fn make_sample(w: u32, h: u32, frame: u64, token: Option<&windows::core::IUnknown>) -> Result<IMFSample> {
    // SAFETY: MF buffer/sample creation; the 2D buffer is locked, written within the bounds
    // reported by Lock2D (pitch * height * 3 / 2) and unlocked before use.
    unsafe {
        let buf = MFCreate2DMediaBuffer(w, h, 0x3231_564e /* NV12 */, false)?;
        let b2: IMF2DBuffer = buf.cast()?;
        let mut data: *mut u8 = core::ptr::null_mut();
        let mut pitch: i32 = 0;
        b2.Lock2D(&mut data, &mut pitch)?;
        if data.is_null() || pitch <= 0 {
            let _ = b2.Unlock2D();
            return Err(E_UNEXPECTED.into());
        }
        let len = (pitch as usize) * (h as usize) * 3 / 2;
        let slice = core::slice::from_raw_parts_mut(data, len);
        pattern::fill_nv12(slice, pitch as usize, w as usize, h as usize, frame);
        b2.Unlock2D()?;
        buf.SetCurrentLength(len as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buf)?;
        sample.SetSampleTime(MFGetSystemTime())?;
        sample.SetSampleDuration(FRAME_100NS)?;
        if let Some(t) = token {
            sample.SetUnknown(&MFSampleExtension_Token, t)?;
        }
        Ok(sample)
    }
}

impl IMFMediaStream_Impl for Stream_Impl {
    fn GetMediaSource(&self) -> Result<IMFMediaSource> {
        self.source.lock().map_err(|_| E_FAIL)?.as_ref().map(|s| s.0.clone()).ok_or_else(|| MF_E_SHUTDOWN.into())
    }
    fn GetStreamDescriptor(&self) -> Result<IMFStreamDescriptor> {
        Ok(self.sd.clone())
    }
    fn RequestSample(&self, token: Ref<windows::core::IUnknown>) -> Result<()> {
        guard(|| {
            if self.run.lock().map_err(|_| E_FAIL)?.thread.is_none() {
                return Err(E_INVALID_REQUEST.into());
            }
            let mut q = self.shared.tokens.lock().map_err(|_| E_FAIL)?;
            if q.len() < 16 {
                q.push_back(token.as_ref().map(|t| Agile(t.clone())));
            }
            Ok(())
        })
    }
}

impl IMFMediaStream2_Impl for Stream_Impl {
    fn SetStreamState(&self, v: MF_STREAM_STATE) -> Result<()> {
        *self.stream_state.lock().map_err(|_| E_FAIL)? = v.0;
        Ok(())
    }
    fn GetStreamState(&self) -> Result<MF_STREAM_STATE> {
        Ok(MF_STREAM_STATE(*self.stream_state.lock().map_err(|_| E_FAIL)?))
    }
}

impl IKsControl_Impl for Stream_Impl {
    fn KsProperty(&self, _p: *const KSIDENTIFIER, _pl: u32, _d: *mut core::ffi::c_void, _dl: u32, _b: *mut u32) -> Result<()> {
        Err(E_SET_NOT_FOUND.into())
    }
    fn KsMethod(&self, _p: *const KSIDENTIFIER, _pl: u32, _d: *mut core::ffi::c_void, _dl: u32, _b: *mut u32) -> Result<()> {
        Err(E_SET_NOT_FOUND.into())
    }
    fn KsEvent(&self, _p: *const KSIDENTIFIER, _pl: u32, _d: *mut core::ffi::c_void, _dl: u32, _b: *mut u32) -> Result<()> {
        Err(E_SET_NOT_FOUND.into())
    }
}

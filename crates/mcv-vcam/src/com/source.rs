//! `IMFActivate` (classe enregistree) et la source `IMFMediaSourceEx`.
//!
//! Rien de lourd a la creation : le Frame Server instancie aussi la source
//! pendant l'enumeration des cameras. La section, le thread de cadence et
//! l'image de remplacement n'existent qu'apres `Start`.

use std::sync::Mutex;

use mcv_ipc::win::local_user_sid_from_thread_token;
use windows::core::{
    implement, ComObjectInterface, IUnknown, Interface, Ref, Result, BOOL, GUID, HRESULT, PCWSTR,
    PWSTR,
};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, E_POINTER};
use windows::Win32::Media::KernelStreaming::{IKsControl, IKsControl_Impl, KSIDENTIFIER};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFActivate_Impl, IMFAsyncCallback, IMFAsyncResult, IMFAttributes,
    IMFAttributes_Impl, IMFGetService, IMFGetService_Impl, IMFMediaEvent,
    IMFMediaEventGenerator_Impl, IMFMediaEventQueue, IMFMediaSource, IMFMediaSourceEx,
    IMFMediaSourceEx_Impl, IMFMediaSource_Impl, IMFMediaStream2, IMFPresentationDescriptor,
    IMFStreamDescriptor, MENewStream, MESourceStarted, MESourceStopped, MEUpdatedStream,
    MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, MFMEDIASOURCE_IS_LIVE, MF_ATTRIBUTES_MATCH_TYPE,
    MF_ATTRIBUTE_TYPE, MF_E_INVALIDSTREAMNUMBER, MF_E_INVALID_STATE_TRANSITION, MF_E_SHUTDOWN,
    MF_E_UNSUPPORTED_SERVICE,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

use super::stream::Stream;
use super::{guard, mf, Agile, CountGuard};

/// `HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND)` : aucune propriete KS geree.
pub(super) const E_SET_NOT_FOUND: HRESULT = HRESULT(0x8007_0492_u32 as i32);

// ---------------------------------------------------------------- Activate

#[implement(IMFActivate)]
pub(super) struct Activate {
    attrs: Agile<IMFAttributes>,
    _count: CountGuard,
}

impl Activate {
    pub(super) fn new() -> Result<Self> {
        Ok(Self {
            attrs: Agile(mf::new_attributes()?),
            _count: CountGuard::new(),
        })
    }
}

delegate_attributes!(Activate_Impl, attrs);

impl IMFActivate_Impl for Activate_Impl {
    fn ActivateObject(&self, riid: *const GUID, ppv: *mut *mut core::ffi::c_void) -> Result<()> {
        guard(|| {
            if riid.is_null() || ppv.is_null() {
                return Err(E_POINTER.into());
            }
            // SAFETY: `ppv` verifie non nul ; contrat COM : pointeur de sortie
            // inscriptible.
            unsafe { *ppv = core::ptr::null_mut() };
            // Identite S-A : seul le thread de l'appel COM porte le jeton
            // d'usurpation. `None` : la source ne creera aucune section.
            let sid = local_user_sid_from_thread_token();
            let source: IMFMediaSourceEx = Source::new(sid)?.into();
            // SAFETY: `riid` et `ppv` verifies non nuls ; `query` ecrit un
            // pointeur deja reference ou echoue.
            unsafe { source.query(riid, ppv) }.ok()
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
    stream: Option<Agile<IMFMediaStream2>>,
    /// SID de l'utilisateur servi (jeton d'usurpation), jamais deduit d'une
    /// autre source. `None` : image de remplacement seulement.
    sid: Option<String>,
}

#[implement(IMFMediaSourceEx, IMFGetService, IKsControl)]
pub(super) struct Source {
    queue: Agile<IMFMediaEventQueue>,
    attrs: Agile<IMFAttributes>,
    sd: Agile<IMFStreamDescriptor>,
    state: Mutex<SourceState>,
    _count: CountGuard,
}

impl Source {
    fn new(sid: Option<String>) -> Result<Self> {
        Ok(Self {
            queue: Agile(mf::new_event_queue()?),
            attrs: Agile(mf::new_attributes()?),
            sd: Agile(mf::stream_descriptor()?),
            state: Mutex::new(SourceState {
                shutdown: false,
                stream: None,
                sid,
            }),
            _count: CountGuard::new(),
        })
    }

    /// Flux courant (tests seulement).
    #[cfg(test)]
    pub(super) fn stream_for_tests(source: &IMFMediaSourceEx) -> Option<IMFMediaStream2> {
        use windows::core::AsImpl;
        // SAFETY: `source` a ete cree a partir de `Source` par ce module.
        let inner: &Source = unsafe { source.as_impl() };
        let state = inner.state.lock().ok()?;
        state.stream.as_ref().map(|s| s.0.clone())
    }
}

delegate_events!(Source_Impl, queue);

impl IMFMediaSource_Impl for Source_Impl {
    fn GetCharacteristics(&self) -> Result<u32> {
        guard(|| {
            if self.state.lock().map_err(|_| E_FAIL)?.shutdown {
                return Err(MF_E_SHUTDOWN.into());
            }
            Ok(MFMEDIASOURCE_IS_LIVE.0 as u32)
        })
    }

    fn CreatePresentationDescriptor(&self) -> Result<IMFPresentationDescriptor> {
        guard(|| {
            if self.state.lock().map_err(|_| E_FAIL)?.shutdown {
                return Err(MF_E_SHUTDOWN.into());
            }
            mf::presentation_descriptor(&self.sd)
        })
    }

    fn Start(
        &self,
        _descriptor: Ref<IMFPresentationDescriptor>,
        _time_format: *const GUID,
        _start_position: *const PROPVARIANT,
    ) -> Result<()> {
        guard(|| {
            // A lire sur CE thread (celui de l'appel COM), avant tout le reste.
            let caller_sid = local_user_sid_from_thread_token();
            // La taille vient du type que le consommateur a choisi sur le
            // descripteur ; seule une taille annoncee est acceptee.
            let dims = mf::selected_dims(&self.sd);
            let (stream, first, sid) = {
                let mut state = self.state.lock().map_err(|_| E_FAIL)?;
                if state.shutdown {
                    return Err(MF_E_SHUTDOWN.into());
                }
                if caller_sid.is_some() {
                    state.sid = caller_sid;
                }
                let first = state.stream.is_none();
                if first {
                    let me: IMFMediaSourceEx =
                        ComObjectInterface::<IMFMediaSourceEx>::as_interface_ref(self).to_owned();
                    let me: IMFMediaSource = me.cast()?;
                    let stream: IMFMediaStream2 = Stream::new(me, self.sd.0.clone())?.into();
                    state.stream = Some(Agile(stream));
                }
                let stream = state.stream.as_ref().map(|s| s.0.clone()).ok_or(E_FAIL)?;
                (stream, first, state.sid.clone())
            };
            // Aucun verrou tenu pendant les appels sortants.
            let object: IUnknown = stream.cast()?;
            let kind = if first { MENewStream } else { MEUpdatedStream };
            mf::queue_event_object(&self.queue, kind, &object)?;
            mf::queue_event(&self.queue, MESourceStarted)?;
            Stream::start_from(&stream, dims, sid)
        })
    }

    fn Stop(&self) -> Result<()> {
        guard(|| {
            let stream = {
                let state = self.state.lock().map_err(|_| E_FAIL)?;
                if state.shutdown {
                    return Err(MF_E_SHUTDOWN.into());
                }
                state.stream.as_ref().map(|s| s.0.clone())
            };
            if let Some(stream) = stream {
                Stream::stop_from(&stream);
            }
            mf::queue_event(&self.queue, MESourceStopped)
        })
    }

    fn Pause(&self) -> Result<()> {
        Err(MF_E_INVALID_STATE_TRANSITION.into())
    }

    fn Shutdown(&self) -> Result<()> {
        guard(|| {
            let stream = {
                let mut state = self.state.lock().map_err(|_| E_FAIL)?;
                if state.shutdown {
                    return Ok(());
                }
                state.shutdown = true;
                state.sid = None;
                state.stream.take()
            };
            // Arrete et JOINT le thread de cadence avant de repondre, et rompt
            // le cycle de references source <-> flux.
            if let Some(stream) = stream {
                Stream::shutdown_from(&stream.0);
            }
            mf::shutdown_queue(&self.queue)
        })
    }
}

impl IMFMediaSourceEx_Impl for Source_Impl {
    fn GetSourceAttributes(&self) -> Result<IMFAttributes> {
        Ok(self.attrs.0.clone())
    }

    fn GetStreamAttributes(&self, stream_id: u32) -> Result<IMFAttributes> {
        guard(|| {
            if stream_id != 0 {
                return Err(MF_E_INVALIDSTREAMNUMBER.into());
            }
            self.sd.cast()
        })
    }

    /// Ignore : les images sont en memoire systeme, jamais des textures.
    fn SetD3DManager(&self, _manager: Ref<IUnknown>) -> Result<()> {
        Ok(())
    }
}

impl IMFGetService_Impl for Source_Impl {
    fn GetService(
        &self,
        _service: *const GUID,
        _riid: *const GUID,
        ppv: *mut *mut core::ffi::c_void,
    ) -> Result<()> {
        if !ppv.is_null() {
            // SAFETY: `ppv` verifie non nul ; contrat COM : pointeur de sortie
            // inscriptible.
            unsafe { *ppv = core::ptr::null_mut() };
        }
        Err(MF_E_UNSUPPORTED_SERVICE.into())
    }
}

impl IKsControl_Impl for Source_Impl {
    fn KsProperty(
        &self,
        _property: *const KSIDENTIFIER,
        _property_len: u32,
        _data: *mut core::ffi::c_void,
        _data_len: u32,
        _returned: *mut u32,
    ) -> Result<()> {
        Err(E_SET_NOT_FOUND.into())
    }

    fn KsMethod(
        &self,
        _method: *const KSIDENTIFIER,
        _method_len: u32,
        _data: *mut core::ffi::c_void,
        _data_len: u32,
        _returned: *mut u32,
    ) -> Result<()> {
        Err(E_SET_NOT_FOUND.into())
    }

    fn KsEvent(
        &self,
        _event: *const KSIDENTIFIER,
        _event_len: u32,
        _data: *mut core::ffi::c_void,
        _data_len: u32,
        _returned: *mut u32,
    ) -> Result<()> {
        Err(E_SET_NOT_FOUND.into())
    }
}

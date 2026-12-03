//! Flux video unique (`IMFMediaStream2`) et son thread de cadence.
//!
//! Le thread ne partage avec l'objet COM que `Shared` (file d'evenements,
//! demandes en attente, drapeau d'arret) : aucun cycle de references, et il
//! est toujours arrete ET joint par `Stop` / `Shutdown` / `Drop` avant que
//! l'appel ne reponde. Il ne survit donc jamais au dechargement de la DLL.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mcv_ipc::ids::section_name;
use mcv_ipc::layout::Dims;
use mcv_ipc::win::create_section;
use windows::core::{implement, AsImpl, IUnknown, Interface, Ref, Result, GUID, HRESULT};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::KernelStreaming::{IKsControl, IKsControl_Impl, KSIDENTIFIER};
use windows::Win32::Media::MediaFoundation::{
    IMFAsyncCallback, IMFAsyncResult, IMFMediaEvent, IMFMediaEventGenerator_Impl,
    IMFMediaEventQueue, IMFMediaSource, IMFMediaStream2, IMFMediaStream2_Impl, IMFMediaStream_Impl,
    IMFStreamDescriptor, MEMediaSample, MEStreamStarted, MEStreamStopped,
    MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, MF_E_INVALIDREQUEST, MF_E_SHUTDOWN, MF_STREAM_STATE,
    MF_STREAM_STATE_RUNNING,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

use super::source::E_SET_NOT_FOUND;
use super::{guard, mf, Agile, CountGuard};
use crate::frames::{FrameProvider, PlaceholderImage, SharedProvider};
use crate::pacer::{Pacer, StreamState, Transition, FRAME_PERIOD};

/// Delai entre deux tentatives de creation de la section quand elle a echoue.
const SECTION_RETRY: Duration = Duration::from_secs(1);
/// Sommeil minimal de la boucle (jamais d'attente active).
const MIN_SLEEP: Duration = Duration::from_millis(1);

/// Jeton opaque d'un `RequestSample`, rendu tel quel avec l'echantillon.
type Token = Option<Agile<IUnknown>>;

/// Etat partage avec le thread de cadence.
struct Shared {
    queue: Agile<IMFMediaEventQueue>,
    pacer: Mutex<Pacer<Token>>,
    stop: AtomicBool,
}

struct Run {
    state: StreamState,
    thread: Option<JoinHandle<()>>,
}

#[implement(IMFMediaStream2, IKsControl)]
pub(super) struct Stream {
    source: Mutex<Option<Agile<IMFMediaSource>>>,
    sd: Agile<IMFStreamDescriptor>,
    queue: Agile<IMFMediaEventQueue>,
    shared: Arc<Shared>,
    /// Un seul verrou pour l'etat ET le thread : `Start` et `Stop` concurrents
    /// ne peuvent pas laisser un thread vivant dans l'etat `Stopped`. Le thread
    /// de cadence ne prend jamais ce verrou (pas d'interblocage au `join`).
    run: Mutex<Run>,
    mf_state: AtomicI32,
    _count: CountGuard,
}

impl Stream {
    pub(super) fn new(source: IMFMediaSource, sd: IMFStreamDescriptor) -> Result<Self> {
        let queue = mf::new_event_queue()?;
        Ok(Self {
            source: Mutex::new(Some(Agile(source))),
            sd: Agile(sd),
            queue: Agile(queue.clone()),
            shared: Arc::new(Shared {
                queue: Agile(queue),
                pacer: Mutex::new(Pacer::new(FRAME_PERIOD)),
                stop: AtomicBool::new(false),
            }),
            run: Mutex::new(Run {
                state: StreamState::Stopped,
                thread: None,
            }),
            mf_state: AtomicI32::new(MF_STREAM_STATE_RUNNING.0),
            _count: CountGuard::new(),
        })
    }

    fn inner(stream: &IMFMediaStream2) -> &Stream {
        // SAFETY: tout `IMFMediaStream2` manipule par ce module a ete cree a
        // partir de `Stream` (`Stream::new(..).into()` dans `Source::Start`).
        unsafe { stream.as_impl() }
    }

    pub(super) fn start_from(
        stream: &IMFMediaStream2,
        dims: Dims,
        sid: Option<String>,
    ) -> Result<()> {
        Self::inner(stream).start(dims, sid)
    }

    pub(super) fn stop_from(stream: &IMFMediaStream2) {
        Self::inner(stream).stop(true);
    }

    pub(super) fn shutdown_from(stream: &IMFMediaStream2) {
        Self::inner(stream).shutdown();
    }

    fn start(&self, dims: Dims, sid: Option<String>) -> Result<()> {
        {
            let mut run = self.run.lock().map_err(|_| E_FAIL)?;
            match run.state.start() {
                Err(_) => return Err(MF_E_SHUTDOWN.into()),
                Ok(Transition::Unchanged) => return Ok(()),
                Ok(Transition::Changed) => {}
            }
            self.shared.stop.store(false, Ordering::SeqCst);
            let shared = self.shared.clone();
            let spawned = std::thread::Builder::new()
                .name("mcv-vcam-pace".into())
                .spawn(move || {
                    // Une panique du thread ne doit ni tuer le service ni
                    // traverser une frontiere : elle arrete seulement le flux.
                    let _ = catch_unwind(AssertUnwindSafe(|| run_stream(&shared, dims, sid)));
                });
            match spawned {
                Ok(handle) => run.thread = Some(handle),
                Err(_) => {
                    let _ = run.state.stop();
                    return Err(E_FAIL.into());
                }
            }
        }
        mf::queue_event(&self.shared.queue, MEStreamStarted)
    }

    /// Arrete et JOINT le thread de cadence. Sans effet si deja arrete.
    fn stop(&self, notify: bool) {
        let changed = match self.run.lock() {
            Ok(mut run) => {
                let changed = matches!(run.state.stop(), Ok(Transition::Changed));
                Self::join(&self.shared, &mut run);
                changed
            }
            Err(_) => false,
        };
        if changed && notify {
            let _ = mf::queue_event(&self.shared.queue, MEStreamStopped);
        }
    }

    fn shutdown(&self) {
        if let Ok(mut run) = self.run.lock() {
            let _ = run.state.shutdown();
            Self::join(&self.shared, &mut run);
        }
        let _ = mf::shutdown_queue(&self.shared.queue);
        // Rompt le cycle source <-> flux.
        if let Ok(mut source) = self.source.lock() {
            *source = None;
        }
    }

    fn join(shared: &Shared, run: &mut Run) {
        shared.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = run.thread.take() {
            let _ = handle.join();
        }
        if let Ok(mut pacer) = shared.pacer.lock() {
            pacer.clear();
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // Filet de securite : aucun thread ne survit a l'objet.
        self.shutdown();
    }
}

delegate_events!(Stream_Impl, queue);

impl IMFMediaStream_Impl for Stream_Impl {
    fn GetMediaSource(&self) -> Result<IMFMediaSource> {
        guard(|| {
            self.source
                .lock()
                .map_err(|_| E_FAIL)?
                .as_ref()
                .map(|s| s.0.clone())
                .ok_or_else(|| MF_E_SHUTDOWN.into())
        })
    }

    fn GetStreamDescriptor(&self) -> Result<IMFStreamDescriptor> {
        Ok(self.sd.0.clone())
    }

    fn RequestSample(&self, token: Ref<IUnknown>) -> Result<()> {
        guard(|| {
            match self.run.lock().map_err(|_| E_FAIL)?.state {
                StreamState::Started => {}
                StreamState::Stopped => return Err(MF_E_INVALIDREQUEST.into()),
                StreamState::Shutdown => return Err(MF_E_SHUTDOWN.into()),
            }
            let token: Token = token.as_ref().map(|t| Agile(t.clone()));
            // File bornee : une rafale de demandes est ignoree au-dela de la
            // limite, sans erreur (le consommateur redemandera).
            let _ = self.shared.pacer.lock().map_err(|_| E_FAIL)?.push(token);
            Ok(())
        })
    }
}

impl IMFMediaStream2_Impl for Stream_Impl {
    fn SetStreamState(&self, value: MF_STREAM_STATE) -> Result<()> {
        self.mf_state.store(value.0, Ordering::SeqCst);
        Ok(())
    }

    fn GetStreamState(&self) -> Result<MF_STREAM_STATE> {
        Ok(MF_STREAM_STATE(self.mf_state.load(Ordering::SeqCst)))
    }
}

impl IKsControl_Impl for Stream_Impl {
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

// ---------------------------------------------------------------- thread

#[derive(PartialEq, Eq)]
enum Exit {
    Stop,
    Retry,
}

/// Corps du thread de cadence : sert la section de l'utilisateur `sid` quand
/// elle existe et est saine, l'image de remplacement sinon.
fn run_stream(shared: &Shared, dims: Dims, sid: Option<String>) {
    let mut placeholder = PlaceholderImage::new(dims);
    // Sans SID valide : jamais de section (echec ferme).
    let target = sid.and_then(|sid| section_name(&sid, None).ok().map(|name| (sid, name)));
    while !shared.stop.load(Ordering::SeqCst) {
        let section = target
            .as_ref()
            .and_then(|(sid, name)| create_section(name, &[sid.as_str()]).ok());
        let exit = {
            let mut live = section
                .as_ref()
                .and_then(|s| SharedProvider::new(s.words(), dims, s.was_created()));
            match live.as_mut() {
                Some(provider) => pace(shared, dims, provider, None),
                None => pace(
                    shared,
                    dims,
                    &mut placeholder,
                    Some(Instant::now() + SECTION_RETRY),
                ),
            }
        };
        if exit == Exit::Stop {
            break;
        }
    }
}

/// A chaque periode, repond a une demande en attente s'il y en a une.
fn pace(
    shared: &Shared,
    dims: Dims,
    provider: &mut dyn FrameProvider,
    until: Option<Instant>,
) -> Exit {
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            return Exit::Stop;
        }
        let now = Instant::now();
        if until.is_some_and(|limit| now >= limit) {
            return Exit::Retry;
        }
        // Verrou relache avant la copie de l'image et l'appel sortant.
        let (token, wait) = match shared.pacer.lock() {
            Ok(mut pacer) => {
                let token = pacer.due(now);
                (token, pacer.wait(now))
            }
            Err(_) => return Exit::Stop,
        };
        match token {
            Some(token) => {
                let token = token.as_ref().map(|t| &t.0);
                if let Ok(sample) = mf::make_sample(dims, provider, now, token) {
                    if let Ok(object) = sample.cast::<IUnknown>() {
                        let _ = mf::queue_event_object(&shared.queue, MEMediaSample, &object);
                    }
                }
            }
            None => std::thread::sleep(wait.max(MIN_SLEEP)),
        }
    }
}

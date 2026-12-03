//! Tests de la frontiere COM, en processus (sans Frame Server).
//!
//! Les tests marques `#[ignore]` exigent Media Foundation (Windows client) :
//! `cargo test -p mcv-vcam -- --ignored`. Sans jeton d'usurpation, la source
//! ne cree aucune section : elle sert l'image de remplacement, ce que ces
//! tests verifient octet par octet.

#![allow(
    clippy::undocumented_unsafe_blocks,
    clippy::multiple_unsafe_ops_per_block
)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use mcv_ipc::ids::VCAM_CLSID_STR;
use windows::core::{Interface, GUID};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, E_POINTER, E_UNEXPECTED, S_FALSE, S_OK,
};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFMediaSourceEx, IMFMediaStream2, IMFSample, MEMediaSample, MFShutdown,
    MFStartup, MFMEDIASOURCE_IS_LIVE, MFSTARTUP_NOSOCKET, MF_E_INVALIDREQUEST, MF_E_SHUTDOWN,
    MF_VERSION,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, IClassFactory, COINIT_MULTITHREADED,
};

use super::exports::{DllCanUnloadNow, DllGetClassObject};
use super::source::Source;
use super::{OBJECTS, VCAM_CLSID};
use crate::types::default_dims;

static PANIC_IN_FACTORY: AtomicBool = AtomicBool::new(false);
/// Les compteurs d'objets sont globaux : un test COM a la fois.
static SERIAL: Mutex<()> = Mutex::new(());

pub(super) fn panic_if_requested() {
    if PANIC_IN_FACTORY.load(Ordering::SeqCst) {
        panic!("panique injectee par le test");
    }
}

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn factory() -> IClassFactory {
    let mut ppv = core::ptr::null_mut();
    let hr = unsafe { DllGetClassObject(&VCAM_CLSID, &IClassFactory::IID, &mut ppv) };
    assert_eq!(hr, S_OK);
    unsafe { IClassFactory::from_raw(ppv) }
}

/// Media Foundation initialise pour la duree d'un test.
struct Mf;

impl Mf {
    fn start() -> Self {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .unwrap();
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }.unwrap();
        Self
    }
}

impl Drop for Mf {
    fn drop(&mut self) {
        let _ = unsafe { MFShutdown() };
        unsafe { CoUninitialize() };
    }
}

fn started_source() -> (IMFMediaSourceEx, IMFMediaStream2) {
    let activate: IMFActivate = unsafe { factory().CreateInstance(None) }.unwrap();
    let source: IMFMediaSourceEx = unsafe { activate.ActivateObject() }.unwrap();
    assert_eq!(
        unsafe { source.GetCharacteristics() }.unwrap(),
        MFMEDIASOURCE_IS_LIVE.0 as u32
    );
    let pd = unsafe { source.CreatePresentationDescriptor() }.unwrap();
    assert_eq!(unsafe { pd.GetStreamDescriptorCount() }.unwrap(), 1);
    unsafe { source.Start(&pd, core::ptr::null(), core::ptr::null()) }.unwrap();
    let stream = Source::stream_for_tests(&source).unwrap();
    (source, stream)
}

fn next_sample(stream: &IMFMediaStream2) -> IMFSample {
    loop {
        let event = unsafe { stream.GetEvent(Default::default()) }.unwrap();
        if unsafe { event.GetType() }.unwrap() == MEMediaSample.0 as u32 {
            let value = unsafe { event.GetValue() }.unwrap();
            let unknown = windows::core::IUnknown::try_from(&value).unwrap();
            return unknown.cast().unwrap();
        }
    }
}

fn sample_bytes(sample: &IMFSample) -> Vec<u8> {
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }.unwrap();
    let mut data = core::ptr::null_mut();
    let mut len = 0u32;
    unsafe { buffer.Lock(&mut data, None, Some(&mut len)) }.unwrap();
    let bytes = unsafe { core::slice::from_raw_parts(data, len as usize) }.to_vec();
    unsafe { buffer.Unlock() }.unwrap();
    bytes
}

#[test]
fn clsid_matches_shared_constant() {
    assert_eq!(format!("{{{VCAM_CLSID:?}}}"), VCAM_CLSID_STR);
}

#[test]
fn class_object_rejects_bad_arguments_and_unknown_classes() {
    let _serial = serial();
    let mut ppv = core::ptr::null_mut();
    let iid = IClassFactory::IID;
    unsafe {
        assert_eq!(
            DllGetClassObject(core::ptr::null(), &iid, &mut ppv),
            E_POINTER
        );
        assert_eq!(
            DllGetClassObject(&VCAM_CLSID, core::ptr::null(), &mut ppv),
            E_POINTER
        );
        assert_eq!(
            DllGetClassObject(&VCAM_CLSID, &iid, core::ptr::null_mut()),
            E_POINTER
        );
        let other = GUID::from_u128(0x1234);
        assert_eq!(
            DllGetClassObject(&other, &iid, &mut ppv),
            CLASS_E_CLASSNOTAVAILABLE
        );
    }
    assert!(ppv.is_null());
    assert_eq!(DllCanUnloadNow(), S_OK);
}

#[test]
fn factory_lock_blocks_unload() {
    let _serial = serial();
    let f = factory();
    assert_eq!(DllCanUnloadNow(), S_FALSE);
    unsafe { f.LockServer(true) }.unwrap();
    unsafe { f.LockServer(false) }.unwrap();
    drop(f);
    assert_eq!(DllCanUnloadNow(), S_OK);
}

#[test]
fn every_export_survives_panic() {
    let _serial = serial();
    let f = factory();
    PANIC_IN_FACTORY.store(true, Ordering::SeqCst);
    let result = unsafe { f.CreateInstance::<_, IMFActivate>(None) };
    PANIC_IN_FACTORY.store(false, Ordering::SeqCst);
    assert_eq!(result.unwrap_err().code(), E_UNEXPECTED);
    drop(f);
    assert_eq!(OBJECTS.load(Ordering::SeqCst), 0);
    assert_eq!(DllCanUnloadNow(), S_OK);
}

#[test]
#[ignore = "exige Media Foundation (Windows client)"]
fn com_source_serves_thirty_placeholder_samples() {
    let _serial = serial();
    let _mf = Mf::start();
    let dims = default_dims();
    let mut expected = vec![0u8; dims.nv12_len()];
    mcv_nv12::render_placeholder(dims.width, dims.height, &mut expected).unwrap();
    {
        let (source, stream) = started_source();
        let started = std::time::Instant::now();
        let mut last_time = i64::MIN;
        for _ in 0..30 {
            unsafe { stream.RequestSample(None) }.unwrap();
            let sample = next_sample(&stream);
            let time = unsafe { sample.GetSampleTime() }.unwrap();
            assert!(time > last_time, "horodatages croissants");
            last_time = time;
            assert_eq!(unsafe { sample.GetSampleDuration() }.unwrap(), 333_333);
            assert_eq!(sample_bytes(&sample), expected);
        }
        // 30 images a 30 fps : environ une seconde, jamais une rafale.
        let elapsed = started.elapsed();
        assert!(elapsed.as_millis() >= 900, "{elapsed:?}");
        assert!(elapsed.as_millis() <= 3000, "{elapsed:?}");
        unsafe { source.Stop() }.unwrap();
        unsafe { source.Shutdown() }.unwrap();
    }
    assert_eq!(DllCanUnloadNow(), S_OK);
}

#[test]
#[ignore = "exige Media Foundation (Windows client)"]
fn shutdown_joins_pacing_thread() {
    let _serial = serial();
    let _mf = Mf::start();
    let (source, stream) = started_source();
    for _ in 0..4 {
        unsafe { stream.RequestSample(None) }.unwrap();
    }
    unsafe { source.Shutdown() }.unwrap();
    // Apres Shutdown : plus aucune demande acceptee, plus aucun thread.
    assert_eq!(
        unsafe { stream.RequestSample(None) }.unwrap_err().code(),
        MF_E_SHUTDOWN
    );
    assert_eq!(
        unsafe { source.GetCharacteristics() }.unwrap_err().code(),
        MF_E_SHUTDOWN
    );
    assert!(unsafe { stream.GetMediaSource() }.is_err());
}

#[test]
#[ignore = "exige Media Foundation (Windows client)"]
fn dll_can_unload_after_last_release() {
    let _serial = serial();
    let _mf = Mf::start();
    {
        let (source, stream) = started_source();
        assert_eq!(DllCanUnloadNow(), S_FALSE);
        unsafe { stream.RequestSample(None) }.unwrap();
        let _ = next_sample(&stream);
        unsafe { source.Shutdown() }.unwrap();
        assert_eq!(DllCanUnloadNow(), S_FALSE);
    }
    assert_eq!(OBJECTS.load(Ordering::SeqCst), 0);
    assert_eq!(DllCanUnloadNow(), S_OK);
}

#[test]
#[ignore = "exige Media Foundation (Windows client)"]
fn start_twice_and_shutdown_twice_do_not_crash() {
    let _serial = serial();
    let _mf = Mf::start();
    {
        let (source, stream) = started_source();
        let pd = unsafe { source.CreatePresentationDescriptor() }.unwrap();
        unsafe { source.Start(&pd, core::ptr::null(), core::ptr::null()) }.unwrap();
        unsafe { stream.RequestSample(None) }.unwrap();
        let _ = next_sample(&stream);
        unsafe { source.Stop() }.unwrap();
        // Arrete : les demandes sont refusees, pas mises en file.
        assert_eq!(
            unsafe { stream.RequestSample(None) }.unwrap_err().code(),
            MF_E_INVALIDREQUEST
        );
        unsafe { source.Stop() }.unwrap();
        // Redemarrage apres arret : un nouveau thread, de nouvelles images.
        unsafe { source.Start(&pd, core::ptr::null(), core::ptr::null()) }.unwrap();
        unsafe { stream.RequestSample(None) }.unwrap();
        let _ = next_sample(&stream);
        unsafe { source.Shutdown() }.unwrap();
        unsafe { source.Shutdown() }.unwrap();
        assert_eq!(
            unsafe { source.Start(&pd, core::ptr::null(), core::ptr::null()) }
                .unwrap_err()
                .code(),
            MF_E_SHUTDOWN
        );
    }
    assert_eq!(DllCanUnloadNow(), S_OK);
}

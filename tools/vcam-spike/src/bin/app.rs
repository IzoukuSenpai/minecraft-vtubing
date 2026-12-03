//! Spike client: NON-elevated process that creates and starts the virtual camera.
//! Prints every HRESULT in hexadecimal. Refuses to run elevated.
//!
//! Usage: app.exe [--hold-seconds N] [--kill-self] [--no-start] [--selftest]
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
#![allow(clippy::missing_safety_doc)]

use std::time::Duration;

use mcv_spike::SPIKE_CLSID_STR;
use windows::core::{HSTRING, Result};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

fn hr<T>(step: &str, r: &Result<T>) {
    match r {
        Ok(_) => println!("{step}: OK (0x00000000)"),
        Err(e) => println!("{step}: FAILED 0x{:08X} ({})", e.code().0 as u32, e.message().trim()),
    }
}

fn is_elevated() -> bool {
    // SAFETY: token handle is opened and closed here; buffer is a local TOKEN_ELEVATION.
    unsafe {
        let mut t = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut t).is_err() {
            return true; // fail closed: treat as unsafe to continue
        }
        let mut e = TOKEN_ELEVATION::default();
        let mut ret = 0u32;
        let ok = GetTokenInformation(
            t,
            TokenElevation,
            Some((&mut e as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret,
        );
        let _ = CloseHandle(t);
        ok.is_err() || e.TokenIsElevated != 0
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let kill_self = args.iter().any(|a| a == "--kill-self");
    let no_start = args.iter().any(|a| a == "--no-start");
    let selftest_only = args.iter().any(|a| a == "--selftest");
    let hold = args
        .iter()
        .position(|a| a == "--hold-seconds")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<u64>().ok());

    if is_elevated() {
        println!("REFUSED: this process is elevated (or elevation could not be checked). The spike must run NON-elevated.");
        std::process::exit(2);
    }
    println!("elevated: false");
    println!("clsid: {SPIKE_CLSID_STR}");

    // SAFETY: COM/MF calls on this thread; objects are dropped before CoUninitialize.
    unsafe {
        let r = CoInitializeEx(None, COINIT_MULTITHREADED).ok();
        hr("CoInitializeEx(MTA)", &r);
        let r = MFStartup(MF_VERSION, MFSTARTUP_FULL);
        hr("MFStartup", &r);
        if selftest_only {
            hr("selftest", &selftest());
            hr("MFShutdown", &MFShutdown());
            CoUninitialize();
            return;
        }
        let r = MFIsVirtualCameraTypeSupported(MFVirtualCameraType_SoftwareCameraSource);
        match &r {
            Ok(b) => println!("MFIsVirtualCameraTypeSupported(SoftwareCameraSource): OK supported={}", b.as_bool()),
            Err(_) => hr("MFIsVirtualCameraTypeSupported", &r),
        }

        let clsid = HSTRING::from(SPIKE_CLSID_STR);
        let r = MFCreateVirtualCamera(
            MFVirtualCameraType_SoftwareCameraSource,
            MFVirtualCameraLifetime_Session,
            MFVirtualCameraAccess_CurrentUser,
            &HSTRING::from("Minecraft VTubing (spike)"),
            &clsid,
            None,
        );
        hr("MFCreateVirtualCamera(Session, CurrentUser)", &r);
        if let Ok(cam) = r {
            if no_start {
                println!("--no-start: skipping Start");
            } else {
                let s = cam.Start(None::<&IMFAsyncCallback>);
                hr("IMFVirtualCamera::Start", &s);
                if s.is_ok() {
                    if kill_self {
                        println!("--kill-self: aborting without Remove/Shutdown (P11a)");
                        std::process::abort();
                    }
                    match hold {
                        Some(n) => {
                            println!("holding {n} s ...");
                            std::thread::sleep(Duration::from_secs(n));
                        }
                        None => {
                            println!("camera is live; press Enter to stop");
                            let mut l = String::new();
                            let _ = std::io::stdin().read_line(&mut l);
                        }
                    }
                }
            }
            hr("IMFVirtualCamera::Remove", &cam.Remove());
            hr("IMFVirtualCamera::Shutdown", &cam.Shutdown());
        }
        hr("MFShutdown", &MFShutdown());
        CoUninitialize();
    }
}


/// In-process exercise of the DLL logic (no Frame Server, no registry, no admin): class factory ->
/// IMFActivate -> IMFMediaSourceEx -> Start -> RequestSample x N -> checks sample size/pace -> Shutdown ->
/// DllCanUnloadNow. Evidence that the source itself works, independent of registration.
fn selftest() -> Result<()> {
    use mcv_spike::{DllCanUnloadNow, DllGetClassObject, SPIKE_CLSID};
    use std::time::Instant;
    use windows::core::{Interface, IUnknown, GUID};
    use windows::Win32::System::Com::{IClassFactory, StructuredStorage::PROPVARIANT};

    // SAFETY: in-process calls into the DLL entry points and plain MF/COM usage; all out pointers
    // are locals, every interface is released by drop before DllCanUnloadNow is queried.
    unsafe {
        let mut raw: *mut core::ffi::c_void = core::ptr::null_mut();
        DllGetClassObject(&SPIKE_CLSID, &IClassFactory::IID, &mut raw).ok()?;
        let factory = IClassFactory::from_raw(raw);
        let act: IMFActivate = factory.CreateInstance(None::<&IUnknown>)?;
        println!("selftest: factory + IMFActivate created");
        let src: IMFMediaSourceEx = act.ActivateObject()?;
        println!("selftest: ActivateObject -> IMFMediaSourceEx OK, characteristics=0x{:X}", src.GetCharacteristics()?);
        let pd = src.CreatePresentationDescriptor()?;
        let sd = {
            let mut sel = windows::core::BOOL(0);
            let mut sd = None;
            pd.GetStreamDescriptorByIndex(0, &mut sel, &mut sd)?;
            sd.ok_or(windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?
        };
        let handler = sd.GetMediaTypeHandler()?;
        println!("selftest: media types offered = {}", handler.GetMediaTypeCount()?);
        let cur = handler.GetCurrentMediaType()?;
        let fs = cur.GetUINT64(&MF_MT_FRAME_SIZE)?;
        println!("selftest: current type {}x{} NV12", fs >> 32, fs as u32);
        src.Start(&pd, &GUID::zeroed(), &PROPVARIANT::default())?;

        // Collect events until the stream announces itself.
        let mut stream: Option<IMFMediaStream> = None;
        for _ in 0..4 {
            let ev = src.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))?;
            let ty = ev.GetType()?;
            println!("selftest: source event type={ty}");
            if ty == MENewStream.0 as u32 {
                let pv = ev.GetValue()?;
                let unk: Option<IUnknown> = (*(*pv.Anonymous.Anonymous).Anonymous.punkVal).clone();
                stream = unk.and_then(|u| u.cast::<IMFMediaStream>().ok());
            }
            if stream.is_some() && ty == MESourceStarted.0 as u32 {
                break;
            }
        }
        let stream = stream.ok_or(windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        let t0 = Instant::now();
        let n = 30u32;
        let mut got = 0u32;
        let mut sizes = std::collections::BTreeSet::new();
        stream.RequestSample(None::<&IUnknown>)?;
        while got < n {
            let ev = stream.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))?;
            if ev.GetType()? == MEMediaSample.0 as u32 {
                let pv = ev.GetValue()?;
                if let Some(unk) = (*(*pv.Anonymous.Anonymous).Anonymous.punkVal).clone() {
                    let s: IMFSample = unk.cast()?;
                    let b = s.ConvertToContiguousBuffer()?;
                    sizes.insert(b.GetCurrentLength()?);
                    got += 1;
                    stream.RequestSample(None::<&IUnknown>)?;
                }
            }
        }
        let dt = t0.elapsed().as_secs_f64();
        println!("selftest: {got} samples in {dt:.2} s ({:.1} fps), buffer lengths = {sizes:?} (expected {})", got as f64 / dt, 1280 * 720 * 3 / 2);
        src.Stop()?;
        src.Shutdown()?;
        drop(stream);
        drop(sd);
        drop(handler);
        drop(cur);
        drop(pd);
        drop(src);
        drop(act);
        drop(factory);
        println!("selftest: DllCanUnloadNow after releasing everything = 0x{:08X} (0 = S_OK, 1 = S_FALSE)", DllCanUnloadNow().0 as u32);
    }
    Ok(())
}

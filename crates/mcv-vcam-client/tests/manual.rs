//! Essais sur le vrai systeme.
//!
//! - `real_api_probe_never_crashes` tourne partout (CI comprise) : sans DLL
//!   installee ou sans Frame Server, le statut est propre, jamais un echec brut.
//! - Les autres sont `#[ignore]` (PC reel, non eleve) :
//!   `cargo test -p mcv-vcam-client --features test-clsid --test manual -- --ignored --nocapture --test-threads=1`
//!   Avec la feature `test-clsid`, `MCV_VCAM_TEST_CLSID` (GUID entre
//!   accolades) choisit une autre classe deja enregistree (ex. celle du
//!   spike) ; sinon (et toujours sans la feature) le CLSID de production.
//!   Les essais ne registrent rien et retirent la camera a la fin.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
#![cfg(windows)]

use std::time::{Duration, Instant};

use mcv_vcam_client::{MfBackend, VcamController, VcamStatus, VirtualCameraBackend};

#[cfg(not(feature = "test-clsid"))]
fn backend() -> MfBackend {
    MfBackend::new()
}

#[cfg(feature = "test-clsid")]
fn backend() -> MfBackend {
    match std::env::var("MCV_VCAM_TEST_CLSID") {
        Ok(c) => MfBackend::with_clsid(&c).expect("MCV_VCAM_TEST_CLSID must be a braced GUID"),
        Err(_) => MfBackend::new(),
    }
}

fn wait_until(ctl: &VcamController, ok: impl Fn(&VcamStatus) -> bool, secs: u64) -> VcamStatus {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let s = ctl.status();
        if ok(&s) || Instant::now() > deadline {
            return s;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn real_api_probe_never_crashes() {
    // Lectures seules (registre, Media Foundation) : valable sur CI.
    let probe = MfBackend::new();
    eprintln!(
        "probe: is_supported={} is_installed={}",
        probe.is_supported(),
        probe.is_installed()
    );
    let ctl = VcamController::spawn(MfBackend::new(), Box::new(|| {}));
    ctl.start();
    let s = wait_until(
        &ctl,
        |s| *s != VcamStatus::Off && *s != VcamStatus::Starting,
        15,
    );
    eprintln!("probe: production start -> {s:?}");
    assert!(
        matches!(
            s,
            VcamStatus::NotSupported
                | VcamStatus::NotInstalled
                | VcamStatus::PrivacyBlocked
                | VcamStatus::Started
                | VcamStatus::Failed(_)
        ),
        "{s:?}"
    );
    drop(ctl); // Remove/Shutdown si la camera a demarre.
}

#[test]
#[ignore = "PC reel : la camera apparait puis disparait"]
fn mf_backend_starts_and_removes_camera() {
    let probe = backend();
    if !probe.is_installed() {
        eprintln!("SKIP: CLSID not registered under HKLM/Program Files");
        return;
    }
    let ctl = VcamController::spawn(backend(), Box::new(|| {}));
    ctl.cleanup_stale();
    ctl.start();
    let s = wait_until(
        &ctl,
        |s| *s != VcamStatus::Off && *s != VcamStatus::Starting,
        15,
    );
    eprintln!("start -> {s:?}");
    assert_eq!(s, VcamStatus::Started);
    std::thread::sleep(Duration::from_secs(3));
    ctl.stop();
    let s = wait_until(&ctl, |s| *s == VcamStatus::Off, 15);
    assert_eq!(s, VcamStatus::Off);
    // Un second cycle puis arret par Drop.
    ctl.start();
    let s = wait_until(&ctl, |s| *s == VcamStatus::Started, 15);
    assert_eq!(s, VcamStatus::Started);
    let t0 = Instant::now();
    drop(ctl);
    eprintln!("drop took {:?}", t0.elapsed());
    assert!(t0.elapsed() < Duration::from_secs(3));
}

#[test]
#[ignore = "PC reel"]
fn mf_backend_double_remove_is_harmless() {
    let ctl = VcamController::spawn(backend(), Box::new(|| {}));
    ctl.cleanup_stale();
    ctl.cleanup_stale();
    ctl.stop();
    ctl.stop();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(ctl.status(), VcamStatus::Off);
}

#[test]
#[ignore = "PC reel : exige que l'acces camera soit coupe dans Windows (reglage a changer par l'utilisateur)"]
fn mf_backend_reports_privacy_blocked_when_camera_access_off() {
    let ctl = VcamController::spawn(backend(), Box::new(|| {}));
    ctl.start();
    let s = wait_until(
        &ctl,
        |s| *s != VcamStatus::Off && *s != VcamStatus::Starting,
        15,
    );
    assert_eq!(s, VcamStatus::PrivacyBlocked);
}

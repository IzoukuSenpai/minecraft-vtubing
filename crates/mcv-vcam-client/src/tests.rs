//! Tests de la machine a etats avec un faux backend (aucun appel Windows).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use super::*;

#[derive(Default)]
struct Calls {
    start: usize,
    stop: usize,
    remove_stale: usize,
    thread_init: usize,
    thread_exit: usize,
}

#[derive(Clone)]
struct Fake {
    calls: Arc<Mutex<Calls>>,
    supported: bool,
    installed: bool,
    start_result: Arc<Mutex<Result<(), VcamError>>>,
    panic_in_start: Arc<Mutex<bool>>,
    block_stop: bool,
    remove_delay: Duration,
}

impl Fake {
    fn new() -> Self {
        Self {
            calls: Arc::default(),
            supported: true,
            installed: true,
            start_result: Arc::new(Mutex::new(Ok(()))),
            panic_in_start: Arc::default(),
            block_stop: false,
            remove_delay: Duration::ZERO,
        }
    }
    fn count<T>(&self, f: impl FnOnce(&Calls) -> T) -> T {
        f(&self.calls.lock().unwrap())
    }
}

impl VirtualCameraBackend for Fake {
    fn is_supported(&self) -> bool {
        self.supported
    }
    fn is_installed(&self) -> bool {
        self.installed
    }
    fn start(&mut self) -> Result<(), VcamError> {
        self.calls.lock().unwrap().start += 1;
        if *self.panic_in_start.lock().unwrap() {
            panic!("fake backend panic");
        }
        *self.start_result.lock().unwrap()
    }
    fn stop(&mut self) {
        self.calls.lock().unwrap().stop += 1;
        if self.block_stop {
            std::thread::sleep(Duration::from_secs(30));
        }
    }
    fn remove_stale(&mut self) {
        self.calls.lock().unwrap().remove_stale += 1;
        std::thread::sleep(self.remove_delay);
    }
    fn thread_init(&mut self) -> Result<(), VcamError> {
        self.calls.lock().unwrap().thread_init += 1;
        Ok(())
    }
    fn thread_exit(&mut self) {
        self.calls.lock().unwrap().thread_exit += 1;
    }
}

fn noop() -> Box<dyn Fn() + Send> {
    Box::new(|| {})
}

fn wait_for(ctl: &VcamController, want: VcamStatus) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while ctl.status() != want {
        assert!(
            Instant::now() < deadline,
            "timeout: status {:?}, wanted {want:?}",
            ctl.status()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Attend que toutes les commandes deja envoyees soient traitees : une camera
/// doit tourner, `stop` n'atteint le backend qu'une fois les commandes
/// precedentes executees.
fn flush(ctl: &VcamController, fake: &Fake) {
    ctl.stop();
    let deadline = Instant::now() + Duration::from_secs(5);
    while fake.count(|c| c.stop) == 0 {
        assert!(Instant::now() < deadline, "stop never reached the backend");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn start_reports_started_on_success() {
    let fake = Fake::new();
    let ctl = VcamController::spawn(fake.clone(), noop());
    assert_eq!(ctl.status(), VcamStatus::Off);
    ctl.start();
    wait_for(&ctl, VcamStatus::Started);
    assert_eq!(fake.count(|c| c.start), 1);
}

#[test]
fn privacy_denied_maps_to_privacy_blocked() {
    let fake = Fake::new();
    *fake.start_result.lock().unwrap() = Err(VcamError::Hresult(0x8007_0005_u32 as i32));
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.start();
    wait_for(&ctl, VcamStatus::PrivacyBlocked);
}

#[test]
fn unsupported_system_maps_to_not_supported_without_calling_start() {
    let mut fake = Fake::new();
    fake.supported = false;
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.start();
    wait_for(&ctl, VcamStatus::NotSupported);
    assert_eq!(fake.count(|c| c.start), 0);
}

#[test]
fn not_installed_maps_to_not_installed_without_calling_start() {
    let mut fake = Fake::new();
    fake.installed = false;
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.start();
    wait_for(&ctl, VcamStatus::NotInstalled);
    assert_eq!(fake.count(|c| c.start), 0);
}

#[test]
fn other_hresult_maps_to_failed_and_is_not_retried_in_a_loop() {
    let fake = Fake::new();
    let code = 0xC00D_36B2_u32 as i32;
    *fake.start_result.lock().unwrap() = Err(VcamError::Hresult(code));
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.start();
    wait_for(&ctl, VcamStatus::Failed(code));
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(fake.count(|c| c.start), 1, "no automatic retry");
    assert_eq!(ctl.status(), VcamStatus::Failed(code));
}

#[test]
fn start_failure_can_be_retried_explicitly() {
    let fake = Fake::new();
    *fake.start_result.lock().unwrap() = Err(VcamError::Hresult(0x8004_0154_u32 as i32));
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.start();
    wait_for(&ctl, VcamStatus::NotInstalled);
    *fake.start_result.lock().unwrap() = Ok(());
    ctl.start();
    wait_for(&ctl, VcamStatus::Started);
    assert_eq!(fake.count(|c| c.start), 2);
}

#[test]
fn start_is_idempotent() {
    let fake = Fake::new();
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.start();
    ctl.start();
    flush(&ctl, &fake);
    assert_eq!(fake.count(|c| c.start), 1, "two starts, one creation");
}

#[test]
fn stop_then_start_creates_a_new_camera() {
    let fake = Fake::new();
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.start();
    wait_for(&ctl, VcamStatus::Started);
    ctl.stop();
    wait_for(&ctl, VcamStatus::Off);
    assert_eq!(fake.count(|c| c.stop), 1);
    ctl.start();
    wait_for(&ctl, VcamStatus::Started);
    assert_eq!(fake.count(|c| c.start), 2);
}

#[test]
fn stop_without_camera_does_not_call_backend_stop() {
    let fake = Fake::new();
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.stop();
    ctl.stop();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(fake.count(|c| c.stop), 0);
    assert_eq!(ctl.status(), VcamStatus::Off);
}

#[test]
fn cleanup_stale_calls_remove_without_start() {
    let fake = Fake::new();
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.cleanup_stale();
    let deadline = Instant::now() + Duration::from_secs(5);
    while fake.count(|c| c.remove_stale) == 0 {
        assert!(Instant::now() < deadline, "remove_stale never called");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(fake.count(|c| c.start), 0);
    assert_eq!(ctl.status(), VcamStatus::Off);
}

#[test]
fn cleanup_stale_is_skipped_while_the_camera_runs() {
    let fake = Fake::new();
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.start();
    ctl.cleanup_stale();
    flush(&ctl, &fake);
    assert_eq!(fake.count(|c| c.remove_stale), 0);
}

#[test]
fn drop_stops_camera_and_joins_within_three_seconds() {
    let fake = Fake::new();
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.start();
    wait_for(&ctl, VcamStatus::Started);
    let t0 = Instant::now();
    drop(ctl);
    assert!(t0.elapsed() < Duration::from_secs(3));
    assert_eq!(fake.count(|c| c.stop), 1, "camera removed on drop");
    assert_eq!(
        fake.count(|c| c.thread_exit),
        1,
        "thread joined, exit hook ran"
    );
}

#[test]
fn drop_does_not_hang_when_the_backend_blocks() {
    let mut fake = Fake::new();
    fake.block_stop = true;
    let ctl = VcamController::spawn_with_timeout(fake.clone(), noop(), Duration::from_millis(200));
    ctl.start();
    wait_for(&ctl, VcamStatus::Started);
    let t0 = Instant::now();
    drop(ctl);
    let e = t0.elapsed();
    assert!(
        e >= Duration::from_millis(150) && e < Duration::from_secs(2),
        "{e:?}"
    );
}

#[test]
fn backend_panic_does_not_kill_the_controller() {
    let fake = Fake::new();
    *fake.panic_in_start.lock().unwrap() = true;
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.start();
    wait_for(&ctl, VcamStatus::Failed(hresult::E_UNEXPECTED));
    // Le thread vit toujours : une nouvelle tentative fonctionne.
    *fake.panic_in_start.lock().unwrap() = false;
    ctl.start();
    wait_for(&ctl, VcamStatus::Started);
}

#[test]
fn panicking_wake_does_not_kill_the_controller() {
    let fake = Fake::new();
    let ctl = VcamController::spawn(fake.clone(), Box::new(|| panic!("wake panic")));
    ctl.start();
    wait_for(&ctl, VcamStatus::Started);
}

#[test]
fn status_changes_wake_the_ui() {
    let fake = Fake::new();
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = Arc::clone(&wakes);
    let ctl = VcamController::spawn(
        fake.clone(),
        Box::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        }),
    );
    ctl.start();
    wait_for(&ctl, VcamStatus::Started);
    // Off -> Starting -> Started.
    assert_eq!(wakes.load(Ordering::SeqCst), 2);
    ctl.stop();
    wait_for(&ctl, VcamStatus::Off);
    assert_eq!(wakes.load(Ordering::SeqCst), 3);
    ctl.stop(); // Off -> Off : pas de transition, pas de reveil.
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(wakes.load(Ordering::SeqCst), 3);
}

struct InitFails;
impl VirtualCameraBackend for InitFails {
    fn is_supported(&self) -> bool {
        true
    }
    fn is_installed(&self) -> bool {
        true
    }
    fn start(&mut self) -> Result<(), VcamError> {
        panic!("start must not be called when thread_init failed");
    }
    fn stop(&mut self) {}
    fn remove_stale(&mut self) {
        panic!("remove_stale must not be called when thread_init failed");
    }
    fn thread_init(&mut self) -> Result<(), VcamError> {
        Err(VcamError::Hresult(0x8000_4005_u32 as i32))
    }
}

#[test]
fn thread_init_failure_is_reported_and_start_is_refused() {
    let ctl = VcamController::spawn(InitFails, noop());
    ctl.start();
    ctl.cleanup_stale();
    wait_for(&ctl, VcamStatus::Failed(hresult::E_FAIL));
}

#[test]
fn path_outside_program_files_is_not_installed() {
    let pf = Path::new("C:\\Program Files");
    let ok = |p: &str| is_registered_path_ok(Path::new(p), pf);
    assert!(ok("C:\\Program Files\\MCV\\mcv-vcam.dll"));
    assert!(ok("\\\\?\\C:\\Program Files\\MCV\\mcv-vcam.dll"));
    assert!(ok("c:\\program files\\mcv\\x.dll"));
    assert!(!ok("C:\\Program Files"), "the root itself is not a DLL");
    assert!(!ok("C:\\Program Files (x86)\\MCV\\x.dll"));
    assert!(!ok("C:\\Program Files.evil\\x.dll"));
    assert!(!ok("C:\\Users\\bob\\AppData\\Local\\MCV\\x.dll"));
    assert!(!ok("C:\\Program Files\\..\\Users\\bob\\x.dll"));
    assert!(!ok("D:\\Program Files\\MCV\\x.dll"));
    assert!(!ok("\\\\server\\share\\Program Files\\x.dll"));
    assert!(!ok("Program Files\\x.dll"));
    assert!(!ok(""));
}

#[test]
fn hresult_mapping_table() {
    use VcamStatus::*;
    let m = |hr: u32| status_from_hresult(hr as i32);
    assert_eq!(m(0x8007_0005), PrivacyBlocked);
    assert_eq!(m(0x8004_0154), NotInstalled);
    assert_eq!(m(0x8007_0003), NotInstalled);
    // Non mesures : restent des echecs bruts.
    assert_eq!(m(0x8007_0002), Failed(0x8007_0002_u32 as i32));
    assert_eq!(m(0x8007_007E), Failed(0x8007_007E_u32 as i32));
    assert_eq!(m(0x8000_4001), Failed(0x8000_4001_u32 as i32));
    assert_eq!(m(0x8007_0032), Failed(0x8007_0032_u32 as i32));
    assert_eq!(m(0xC00D_36B2), Failed(0xC00D_36B2_u32 as i32));
    assert_eq!(m(0xC00D_36D5), Failed(0xC00D_36D5_u32 as i32));
    assert_eq!(m(0x8000_FFFF), Failed(hresult::E_UNEXPECTED));
}

#[test]
fn error_text_carries_only_the_hresult() {
    let t = VcamError::Hresult(0x8007_0005_u32 as i32).to_string();
    assert_eq!(t, "virtual camera call failed: HRESULT 0x80070005");
}

#[test]
fn queued_start_during_drop_does_not_create_a_camera() {
    let mut fake = Fake::new();
    fake.remove_delay = Duration::from_millis(300);
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.cleanup_stale(); // occupe le thread dedie 300 ms
    ctl.start(); // en file derriere
    std::thread::sleep(Duration::from_millis(50));
    drop(ctl);
    assert_eq!(fake.count(|c| c.remove_stale), 1);
    assert_eq!(fake.count(|c| c.start), 0, "no create-then-remove on close");
    assert_eq!(fake.count(|c| c.stop), 0);
    assert_eq!(fake.count(|c| c.thread_exit), 1);
}

#[test]
fn cleanup_stale_is_skipped_when_unsupported() {
    let mut fake = Fake::new();
    fake.supported = false;
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.cleanup_stale();
    ctl.start(); // ordre garanti : quand NotSupported est publie, cleanup est passe
    wait_for(&ctl, VcamStatus::NotSupported);
    assert_eq!(fake.count(|c| c.remove_stale), 0);
}

#[test]
fn stop_during_failed_resets_to_off_without_backend_stop() {
    let fake = Fake::new();
    *fake.start_result.lock().unwrap() = Err(VcamError::Hresult(0xC00D_36B2_u32 as i32));
    let ctl = VcamController::spawn(fake.clone(), noop());
    ctl.start();
    wait_for(&ctl, VcamStatus::Failed(0xC00D_36B2_u32 as i32));
    ctl.stop();
    wait_for(&ctl, VcamStatus::Off);
    assert_eq!(fake.count(|c| c.stop), 0);
}

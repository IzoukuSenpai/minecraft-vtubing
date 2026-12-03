//! Cycle de vie de la camera virtuelle Media Foundation cote application.
//!
//! La camera est creee avec `MFCreateVirtualCamera` (duree de vie `Session`,
//! acces `CurrentUser`) : l'application ne s'eleve jamais. Tous les appels
//! Media Foundation ont lieu sur un thread dedie du crate, pilote par des
//! commandes sur un canal. L'API publique est sure : aucun objet COM ne
//! traverse un thread, l'arret est borne dans le temps (3 s) et ne peut pas
//! bloquer l'appelant, y compris depuis `Drop`. Seul `Drop` est borne dans le
//! temps : si le backend se bloque dans un appel Media Foundation,
//! `status()` peut rester `Starting` indefiniment et les commandes suivantes
//! restent en file (l'app peut afficher un delai cote interface).
//!
//! # Windows 11 uniquement (par conception)
//!
//! `windows` importe `MFCreateVirtualCamera` et `MFIsVirtualCameraTypeSupported`
//! de `mfsensorgroup.dll` par la table d'imports (lien statique). Avant
//! Windows 11 (build < 22000), ces exports manquent : le chargeur refuse de
//! lancer l'exe, avant tout code Rust. Il n'existe donc aucun chemin
//! gracieux pour Windows 10 : la spec exclut Windows 10 et l'installeur
//! impose `MinVersion=10.0.22000` (Tache 9). `VcamStatus::NotSupported`
//! reste possible sur Windows 11, par exemple quand
//! `MFIsVirtualCameraTypeSupported` renvoie faux ou une erreur.
//!
//! `unsafe` est confine au module `backend` (frontiere FFI COM, Windows).
//! Aucun texte d'erreur du systeme n'est expose : seulement un HRESULT brut.
//! Ni reseau, ni ecriture disque.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

#![deny(unsafe_code)]

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use mcv_ipc::path_policy::is_inside;

#[cfg(windows)]
#[allow(unsafe_code)]
mod backend;
#[cfg(windows)]
pub use backend::{open_privacy_settings, MfBackend};

/// Delai maximal d'attente du thread dans `Drop`.
pub const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

/// HRESULT bruts utilises par la correspondance (valeurs `i32` signees).
pub mod hresult {
    pub const E_ACCESSDENIED: i32 = 0x8007_0005_u32 as i32;
    pub const E_UNEXPECTED: i32 = 0x8000_FFFF_u32 as i32;
    pub const E_FAIL: i32 = 0x8000_4005_u32 as i32;
    pub const REGDB_E_CLASSNOTREG: i32 = 0x8004_0154_u32 as i32;
    pub const ERROR_PATH_NOT_FOUND: i32 = 0x8007_0003_u32 as i32;
    pub const RPC_E_WRONG_THREAD: i32 = 0x8001_010E_u32 as i32;
    pub const CO_E_NOTINITIALIZED: i32 = 0x8004_01F0_u32 as i32;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VcamStatus {
    Off,
    Starting,
    /// `MFCreateVirtualCamera` + `Start` reussis ; aucune garantie qu'un lecteur existe.
    Started,
    /// `MFIsVirtualCameraTypeSupported(SoftwareCameraSource)` renvoie faux ou
    /// une erreur (Windows 11 sans cette prise en charge). Ce n'est pas le cas
    /// d'un build < 22000 : l'exe ne demarre alors pas du tout (lien statique
    /// de `mfsensorgroup.dll`, voir la doc du crate ; l'installeur impose
    /// `MinVersion=10.0.22000`).
    NotSupported,
    /// CLSID absent de HKLM, ou chemin de la DLL hors Program Files.
    NotInstalled,
    /// `E_ACCESSDENIED` : reglage Confidentialite > Camera.
    PrivacyBlocked,
    /// HRESULT brut, jamais de texte systeme expose.
    Failed(i32),
}

/// Erreur d'un appel a la camera virtuelle : un HRESULT brut, rien d'autre.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VcamError {
    #[error("virtual camera call failed: HRESULT 0x{0:08X}")]
    Hresult(i32),
}

/// Correspondance HRESULT -> statut (voir le tableau du rapport de la Tache 6).
/// Seuls les codes mesures sur le spike (0x80040154 classe non enregistree,
/// 0x80070003 enregistree seulement par utilisateur) et celui nomme par le
/// brief (E_ACCESSDENIED) sont mappes ; tout autre code reste `Failed(hr)`.
pub fn status_from_hresult(hr: i32) -> VcamStatus {
    use hresult::*;
    match hr {
        E_ACCESSDENIED => VcamStatus::PrivacyBlocked,
        REGDB_E_CLASSNOTREG | ERROR_PATH_NOT_FOUND => VcamStatus::NotInstalled,
        other => VcamStatus::Failed(other),
    }
}

pub fn status_from_error(e: &VcamError) -> VcamStatus {
    match *e {
        VcamError::Hresult(hr) => status_from_hresult(hr),
    }
}

/// Vrai si le chemin enregistre (deja "final" : liens resolus par l'appelant)
/// est strictement sous `program_files`. Pure, sans acces disque.
pub fn is_registered_path_ok(registered: &Path, program_files: &Path) -> bool {
    // `is_inside` accepte la racine elle-meme : un dossier n'est pas une DLL.
    is_inside(program_files, registered) && !is_inside(registered, program_files)
}

pub trait VirtualCameraBackend: Send + 'static {
    fn is_supported(&self) -> bool;
    /// CLSID present sous HKLM avec un chemin final sous Program Files.
    fn is_installed(&self) -> bool;
    /// Cree puis demarre la camera. En cas d'echec, ne laisse rien de cree.
    fn start(&mut self) -> Result<(), VcamError>;
    /// Remove puis Shutdown, tolerant aux erreurs.
    fn stop(&mut self);
    /// Meme parametres que `start`, `Remove`, sans `Start`.
    fn remove_stale(&mut self);
    /// Appele une fois sur le thread dedie avant toute commande (COM, MF).
    fn thread_init(&mut self) -> Result<(), VcamError> {
        Ok(())
    }
    /// Appele une fois sur le thread dedie en sortie (MFShutdown, COM).
    fn thread_exit(&mut self) {}
}

enum Cmd {
    Start,
    Stop,
    CleanupStale,
    Shutdown,
}

type Shared = Arc<Mutex<VcamStatus>>;

fn lock(m: &Mutex<VcamStatus>) -> MutexGuard<'_, VcamStatus> {
    // Un verrou empoisonne ne doit jamais faire paniquer l'appelant (UI).
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub struct VcamController {
    tx: Sender<Cmd>,
    status: Shared,
    done_rx: Receiver<()>,
    closing: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    timeout: Duration,
}

impl VcamController {
    /// Lance le thread dedie. `wake` est appele a chaque changement de statut
    /// (cote app : `ctx.request_repaint`), depuis le thread dedie.
    pub fn spawn(backend: impl VirtualCameraBackend, wake: Box<dyn Fn() + Send>) -> Self {
        Self::spawn_with_timeout(backend, wake, SHUTDOWN_TIMEOUT)
    }

    pub(crate) fn spawn_with_timeout(
        backend: impl VirtualCameraBackend,
        wake: Box<dyn Fn() + Send>,
        timeout: Duration,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let status: Shared = Arc::new(Mutex::new(VcamStatus::Off));
        let thread_status = Arc::clone(&status);
        let closing = Arc::new(AtomicBool::new(false));
        let thread_closing = Arc::clone(&closing);
        let spawned = std::thread::Builder::new()
            .name("mcv-vcam".into())
            .spawn(move || {
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    run_loop(backend, rx, &thread_status, &thread_closing, &*wake);
                }));
                let _ = done_tx.send(());
            });
        let thread = match spawned {
            Ok(handle) => Some(handle),
            Err(_) => {
                *lock(&status) = VcamStatus::Failed(hresult::E_FAIL);
                None
            }
        };
        Self {
            tx,
            status,
            done_rx,
            closing,
            thread,
            timeout,
        }
    }

    /// Non bloquant ; statut `Starting` puis `Started` ou une erreur. Idempotent.
    pub fn start(&self) {
        let _ = self.tx.send(Cmd::Start);
    }

    /// Non bloquant.
    pub fn stop(&self) {
        let _ = self.tx.send(Cmd::Stop);
    }

    /// `Remove` preventif (reste d'une session precedente), asynchrone.
    pub fn cleanup_stale(&self) {
        let _ = self.tx.send(Cmd::CleanupStale);
    }

    pub fn status(&self) -> VcamStatus {
        lock(&self.status).clone()
    }
}

impl Drop for VcamController {
    fn drop(&mut self) {
        // Un `Start` deja en file ne doit pas creer une camera pour la retirer aussitot.
        self.closing.store(true, Ordering::SeqCst);
        let _ = self.tx.send(Cmd::Shutdown);
        // Attente bornee : si le backend bloque, le thread est abandonne
        // (detache) et l'appelant n'attend jamais plus que `timeout`.
        if self.done_rx.recv_timeout(self.timeout).is_ok() {
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }
}

struct Core<'a, B: VirtualCameraBackend> {
    backend: B,
    status: &'a Shared,
    wake: &'a (dyn Fn() + Send),
    closing: &'a AtomicBool,
    running: bool,
    init_error: Option<i32>,
}

impl<B: VirtualCameraBackend> Core<'_, B> {
    fn set(&self, s: VcamStatus) {
        let changed = {
            let mut g = lock(self.status);
            let changed = *g != s;
            *g = s;
            changed
        };
        if changed {
            // Un `wake` qui panique ne doit pas tuer le thread.
            let _ = catch_unwind(AssertUnwindSafe(|| (self.wake)()));
        }
    }

    fn start(&mut self) {
        if self.running || self.closing.load(Ordering::SeqCst) {
            return;
        }
        if let Some(hr) = self.init_error {
            self.set(status_from_hresult(hr));
            return;
        }
        self.set(VcamStatus::Starting);
        if !self.backend.is_supported() {
            self.set(VcamStatus::NotSupported);
        } else if !self.backend.is_installed() {
            self.set(VcamStatus::NotInstalled);
        } else {
            match self.backend.start() {
                Ok(()) => {
                    self.running = true;
                    self.set(VcamStatus::Started);
                }
                Err(e) => self.set(status_from_error(&e)),
            }
        }
    }

    fn stop(&mut self) {
        if self.running {
            self.backend.stop();
            self.running = false;
        }
        self.set(VcamStatus::Off);
    }

    fn cleanup_stale(&mut self) {
        // Une camera vivante porte le meme identifiant : ne pas la retirer.
        if !self.running && self.init_error.is_none() && self.backend.is_supported() {
            self.backend.remove_stale();
        }
    }

    /// Execute une commande en isolant les paniques du backend.
    fn run_guarded(&mut self, f: impl FnOnce(&mut Self)) {
        if catch_unwind(AssertUnwindSafe(|| f(self))).is_err() {
            // Etat du backend inconnu : nettoyage au mieux, puis statut d'echec.
            let _ = catch_unwind(AssertUnwindSafe(|| self.backend.stop()));
            self.running = false;
            self.set(VcamStatus::Failed(hresult::E_UNEXPECTED));
        }
    }
}

fn run_loop<B: VirtualCameraBackend>(
    backend: B,
    rx: Receiver<Cmd>,
    status: &Shared,
    closing: &AtomicBool,
    wake: &(dyn Fn() + Send),
) {
    let mut core = Core {
        backend,
        status,
        wake,
        closing,
        running: false,
        init_error: None,
    };
    match catch_unwind(AssertUnwindSafe(|| core.backend.thread_init())) {
        Ok(Ok(())) => {}
        Ok(Err(VcamError::Hresult(hr))) => core.init_error = Some(hr),
        Err(_) => core.init_error = Some(hresult::E_UNEXPECTED),
    }
    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::Start => core.run_guarded(|c| c.start()),
            Cmd::Stop => core.run_guarded(|c| c.stop()),
            Cmd::CleanupStale => core.run_guarded(|c| c.cleanup_stale()),
            Cmd::Shutdown => break,
        }
    }
    // Sortie propre ou controleur disparu : la camera est toujours retiree.
    core.run_guarded(|c| {
        if c.running {
            c.stop();
        }
    });
    let _ = catch_unwind(AssertUnwindSafe(|| core.backend.thread_exit()));
}

#[cfg(test)]
mod tests;

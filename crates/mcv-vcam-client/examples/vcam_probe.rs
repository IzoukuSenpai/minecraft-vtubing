//! Outil d'essai manuel (feature `test-clsid`) : cycle de vie sur une classe
//! deja enregistree, par exemple celle du spike. N'enregistre rien.
//!
//! `vcam_probe <CLSID> start <secondes>` : demarre la camera et la garde.
//! `vcam_probe <CLSID> cleanup`          : Remove preventif puis sortie.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
#[cfg(windows)]
fn main() {
    use mcv_vcam_client::{MfBackend, VcamController, VcamStatus};
    use std::time::Duration;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(clsid), Some(mode)) = (args.first(), args.get(1)) else {
        eprintln!("usage: vcam_probe <CLSID> start <secs> | cleanup");
        std::process::exit(2);
    };
    let Some(backend) = MfBackend::with_clsid(clsid) else {
        eprintln!("not a braced GUID");
        std::process::exit(2);
    };
    let ctl = VcamController::spawn(backend, Box::new(|| {}));
    match mode.as_str() {
        "start" => {
            let secs: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(5);
            ctl.start();
            std::thread::sleep(Duration::from_millis(1500));
            println!("status: {:?}", ctl.status());
            if ctl.status() == VcamStatus::Started {
                std::thread::sleep(Duration::from_secs(secs));
            }
        }
        "cleanup" => {
            ctl.cleanup_stale();
            std::thread::sleep(Duration::from_millis(1500));
            println!("cleanup done, status: {:?}", ctl.status());
        }
        _ => eprintln!("unknown mode"),
    }
}

#[cfg(not(windows))]
fn main() {}

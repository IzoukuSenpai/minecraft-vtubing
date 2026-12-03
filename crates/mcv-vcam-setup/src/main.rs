//! Point d'entree : verbes fixes, un message court, un code de sortie.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use std::process::ExitCode;

use mcv_vcam_setup::error::{exit, SetupError};

fn real_main() -> i32 {
    let mut args = Vec::new();
    for a in std::env::args_os().skip(1) {
        match a.into_string() {
            Ok(s) => args.push(s),
            Err(_) => return report(&SetupError::Usage),
        }
    }
    let command = match mcv_vcam_setup::args::parse(&args) {
        Ok(c) => c,
        Err(e) => return report(&e),
    };
    run(command)
}

#[cfg(windows)]
fn run(command: mcv_vcam_setup::args::Command) -> i32 {
    use mcv_vcam_setup::platform::{HklmRegistry, WinPlatform};
    match mcv_vcam_setup::app::run(command, &WinPlatform, &mut HklmRegistry) {
        Ok(outcome) => {
            println!("{outcome}");
            outcome.exit_code()
        }
        Err(e) => report(&e),
    }
}

#[cfg(not(windows))]
fn run(_command: mcv_vcam_setup::args::Command) -> i32 {
    eprintln!("mcv-vcam-setup : Windows uniquement");
    exit::PLATFORM
}

fn report(e: &SetupError) -> i32 {
    eprintln!("mcv-vcam-setup : {e}");
    e.exit_code()
}

fn main() -> ExitCode {
    // Une panique ne doit ni afficher de details ni sortir avec un code
    // generique : code dedie.
    std::panic::set_hook(Box::new(|_| {}));
    let code = std::panic::catch_unwind(real_main).unwrap_or(exit::INTERNAL);
    ExitCode::from(u8::try_from(code).unwrap_or(u8::MAX))
}

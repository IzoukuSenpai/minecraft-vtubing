//! Minecraft VTubing : remplace la webcam par le skin Minecraft de l'utilisateur.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// La feature `smoke` remplace la webcam par une source synthetique : jamais en release.
#[cfg(all(feature = "smoke", not(debug_assertions)))]
compile_error!("la feature `smoke` n'est autorisee qu'en build debug");

mod app;
mod i18n;
mod link;
mod render_worker;
mod settings;
mod skin_loader;
#[cfg(feature = "smoke")]
mod smoke;
mod tracker;
mod ui;
mod vcam_ui;

use app::McvApp;
use i18n::{t, Key};
use settings::Settings;
use std::path::PathBuf;
use std::process::ExitCode;

const WINDOW_TITLE: &str = "Minecraft VTubing";

/// Fichier des reglages (dans le dossier du test de fumee quand il est actif).
fn settings_path() -> Option<PathBuf> {
    #[cfg(feature = "smoke")]
    {
        if let Some(dir) = smoke::dir() {
            return Some(dir.join("settings.toml"));
        }
    }
    Settings::default_path()
}

/// DirectX 12 uniquement.
fn wgpu_options() -> eframe::WgpuConfiguration {
    let mut setup = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = eframe::wgpu::Backends::DX12;
    eframe::WgpuConfiguration {
        wgpu_setup: setup.into(),
        ..Default::default()
    }
}

fn native_options() -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(WINDOW_TITLE)
            .with_inner_size([1100.0, 620.0])
            .with_min_inner_size([800.0, 480.0]),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: wgpu_options(),
        ..Default::default()
    }
}

/// Vrai si le demarrage a echoue faute d'adaptateur ou de peripherique wgpu.
/// Les autres erreurs ne sont pas montrees telles quelles (details internes).
fn is_gpu_error(error: &eframe::Error) -> bool {
    use eframe::egui_wgpu::WgpuError;
    matches!(
        error,
        eframe::Error::Wgpu(
            WgpuError::RequestAdapterError(_)
                | WgpuError::CustomNativeAdapterSelectionError(_)
                | WgpuError::NoSurfaceFormatsAvailable
                | WgpuError::RequestDeviceError(_)
        )
    )
}

fn main() -> ExitCode {
    let settings_path = settings_path();
    let settings = settings_path
        .as_deref()
        .map(Settings::load)
        .unwrap_or_default();
    let language = settings.language;

    let result = eframe::run_native(
        WINDOW_TITLE,
        native_options(),
        Box::new(move |cc| Ok(Box::new(McvApp::new(cc, settings, settings_path)?))),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            #[cfg(feature = "smoke")]
            {
                // Pas de boite de dialogue sur la CI : le rapport suffit.
                if smoke::dir().is_some() {
                    smoke::report_failure(&error.to_string());
                    return ExitCode::from(1);
                }
            }
            let message = if is_gpu_error(&error) {
                Key::GpuError
            } else {
                Key::StartupError
            };
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title(WINDOW_TITLE)
                .set_description(t(language, message))
                .set_buttons(rfd::MessageButtons::Ok)
                .show();
            ExitCode::from(1)
        }
    }
}

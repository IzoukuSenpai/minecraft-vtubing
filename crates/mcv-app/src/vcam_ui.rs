//! Section "Camera virtuelle" du panneau : bouton Demarrer / Arreter, pause,
//! demarrage au lancement, ligne d'etat. Aucun appel systeme ici : l'interface
//! ne fait que demander des actions, executees par `app.rs` hors du thread
//! d'interface.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use mcv_vcam_client::VcamStatus;

use crate::i18n::{t, Key};
use crate::link::LinkStatus;
use crate::settings::Language;

/// Action demandee par la section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VcamAction {
    Start,
    Stop,
    SetPaused(bool),
    OpenPrivacySettings,
}

/// Etat affiche de la camera virtuelle.
#[derive(Debug, Clone, PartialEq)]
pub struct VcamPanel {
    pub status: VcamStatus,
    pub link: LinkStatus,
    pub paused: bool,
}

impl Default for VcamPanel {
    fn default() -> Self {
        Self {
            status: VcamStatus::Off,
            link: LinkStatus::Idle,
            paused: false,
        }
    }
}

/// Texte d'etat traduit. Jamais de texte systeme : un code brut au plus.
pub fn status_text(lang: Language, status: &VcamStatus, link: LinkStatus) -> String {
    let key = match status {
        VcamStatus::Off => Key::VcamOff,
        VcamStatus::Starting => Key::VcamStarting,
        VcamStatus::NotSupported => Key::VcamNotSupported,
        VcamStatus::NotInstalled => Key::VcamNotInstalled,
        VcamStatus::PrivacyBlocked => Key::VcamPrivacyBlocked,
        VcamStatus::Failed(code) => {
            return format!("{} 0x{:08X})", t(lang, Key::VcamFailed), *code as u32);
        }
        VcamStatus::Started => match link {
            LinkStatus::Idle | LinkStatus::WaitingForReader => Key::VcamWaiting,
            LinkStatus::Paused => Key::VcamPaused,
            LinkStatus::SectionRejected => Key::VcamRejected,
            LinkStatus::Lost => Key::VcamLost,
            LinkStatus::Streaming { fps } => {
                return format!(
                    "{} {:.0} {}",
                    t(lang, Key::VcamStreaming),
                    fps,
                    t(lang, Key::StatusFpsUnit)
                );
            }
        },
    };
    t(lang, key).to_string()
}

/// Texte de la barre du bas : "Camera virtuelle : ACTIVE  31 i/s".
pub fn bar_text(lang: Language, status: &VcamStatus, link: LinkStatus) -> String {
    let prefix = t(lang, Key::VcamBarPrefix);
    match (status, link) {
        (VcamStatus::Started, LinkStatus::Streaming { fps }) => format!(
            "{prefix} {}  {:.0} {}",
            t(lang, Key::VcamBarActive),
            fps,
            t(lang, Key::StatusFpsUnit)
        ),
        (VcamStatus::Started, _) => format!("{prefix} {}", t(lang, Key::VcamBarActive)),
        _ => format!("{prefix} {}", t(lang, Key::VcamBarOff)),
    }
}

/// Le bouton principal demarre (vrai) ou arrete (faux) la camera.
pub fn button_starts(status: &VcamStatus) -> bool {
    !matches!(status, VcamStatus::Starting | VcamStatus::Started)
}

/// Le bouton est grise pendant le demarrage et quand le systeme ne gere pas
/// la camera virtuelle.
pub fn button_enabled(status: &VcamStatus) -> bool {
    !matches!(status, VcamStatus::Starting | VcamStatus::NotSupported)
}

/// Le bouton vers les reglages de confidentialite n'existe que si Windows
/// bloque l'acces a la camera.
pub fn privacy_button_shown(status: &VcamStatus) -> bool {
    matches!(status, VcamStatus::PrivacyBlocked)
}

impl VcamPanel {
    /// Dessine la section. `autostart` est le reglage persistant ; renvoie
    /// vrai dans le second element s'il a change (a enregistrer).
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        lang: Language,
        autostart: &mut bool,
    ) -> (Vec<VcamAction>, bool) {
        let mut actions = Vec::new();
        let mut changed = false;
        ui.heading(t(lang, Key::VcamHeader));
        let starts = button_starts(&self.status);
        let label = if starts {
            t(lang, Key::VcamStart)
        } else {
            t(lang, Key::VcamStop)
        };
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(button_enabled(&self.status), egui::Button::new(label))
                .clicked()
            {
                actions.push(if starts {
                    VcamAction::Start
                } else {
                    VcamAction::Stop
                });
            }
            if ui
                .checkbox(&mut self.paused, t(lang, Key::VcamPause))
                .changed()
            {
                actions.push(VcamAction::SetPaused(self.paused));
            }
        });
        if ui
            .checkbox(autostart, t(lang, Key::VcamAutostart))
            .changed()
        {
            changed = true;
        }
        ui.label(status_text(lang, &self.status, self.link));
        if privacy_button_shown(&self.status) && ui.button(t(lang, Key::VcamOpenPrivacy)).clicked()
        {
            actions.push(VcamAction::OpenPrivacySettings);
        }
        ui.label(egui::RichText::new(t(lang, Key::VcamHint)).small());
        (actions, changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_statuses() -> Vec<VcamStatus> {
        vec![
            VcamStatus::Off,
            VcamStatus::Starting,
            VcamStatus::Started,
            VcamStatus::NotSupported,
            VcamStatus::NotInstalled,
            VcamStatus::PrivacyBlocked,
            VcamStatus::Failed(0x8000_4005_u32 as i32),
        ]
    }

    fn all_links() -> Vec<LinkStatus> {
        vec![
            LinkStatus::Idle,
            LinkStatus::WaitingForReader,
            LinkStatus::Streaming { fps: 29.6 },
            LinkStatus::Paused,
            LinkStatus::SectionRejected,
            LinkStatus::Lost,
        ]
    }

    #[test]
    fn panel_runs_headless_with_every_vcam_state() {
        for lang in [Language::Fr, Language::En] {
            for status in all_statuses() {
                for link in all_links() {
                    let mut panel = VcamPanel {
                        status: status.clone(),
                        link,
                        paused: false,
                    };
                    let mut autostart = false;
                    let ctx = egui::Context::default();
                    for _ in 0..2 {
                        let input = egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(300.0, 620.0),
                            )),
                            ..Default::default()
                        };
                        let output = ctx.run_ui(input, |ui| {
                            let (actions, changed) = panel.show(ui, lang, &mut autostart);
                            assert!(actions.is_empty());
                            assert!(!changed);
                        });
                        output.drop_without_applying_deltas();
                    }
                    let text = status_text(lang, &status, link);
                    assert!(!text.is_empty());
                    assert!(!text.contains('\u{2014}'));
                    assert!(!bar_text(lang, &status, link).is_empty());
                }
            }
        }
    }

    #[test]
    fn status_text_shows_fps_and_raw_code_only() {
        let fr = status_text(
            Language::Fr,
            &VcamStatus::Started,
            LinkStatus::Streaming { fps: 29.6 },
        );
        assert_eq!(fr, "Active, 30 i/s");
        let failed = status_text(
            Language::En,
            &VcamStatus::Failed(0x8000_4005_u32 as i32),
            LinkStatus::Idle,
        );
        assert_eq!(failed, "Failed (code 0x80004005)");
        assert_eq!(
            bar_text(
                Language::En,
                &VcamStatus::Started,
                LinkStatus::Streaming { fps: 31.0 }
            ),
            "Virtual camera: ACTIVE  31 fps"
        );
        assert_eq!(
            bar_text(Language::Fr, &VcamStatus::Off, LinkStatus::Idle),
            "Caméra virtuelle : ARRÊTÉE"
        );
    }

    #[test]
    fn start_button_is_disabled_while_starting_and_when_not_supported() {
        assert!(!button_enabled(&VcamStatus::Starting));
        assert!(!button_enabled(&VcamStatus::NotSupported));
        for status in [
            VcamStatus::Off,
            VcamStatus::Started,
            VcamStatus::NotInstalled,
            VcamStatus::PrivacyBlocked,
            VcamStatus::Failed(1),
        ] {
            assert!(button_enabled(&status), "{status:?}");
        }
        // Demarree : le bouton arrete. Sinon (erreurs comprises) : il demarre.
        assert!(!button_starts(&VcamStatus::Started));
        assert!(button_starts(&VcamStatus::Off));
        assert!(button_starts(&VcamStatus::PrivacyBlocked));
        assert!(button_starts(&VcamStatus::Failed(1)));
    }

    #[test]
    fn privacy_button_only_shown_when_blocked() {
        for status in all_statuses() {
            assert_eq!(
                privacy_button_shown(&status),
                status == VcamStatus::PrivacyBlocked,
                "{status:?}"
            );
        }
    }
}

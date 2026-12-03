//! Textes de l'interface en francais et en anglais.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::settings::Language;

/// Identifiant d'un texte de l'interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    SkinHeader,
    UsernameLabel,
    LoadButton,
    PickFileButton,
    BackToUsername,
    SkinLoading,
    SkinSourceNetwork,
    SkinSourceCache,
    SkinSourceFile,
    SkinSourceFallback,
    SkinPathRefused,
    SkinWorkerDied,
    BackgroundHeader,
    ChooseBackground,
    DefaultBackground,
    BgLoading,
    BgTooLarge,
    BgUnreadable,
    BgInvalid,
    BgPathRefused,
    OutputHeader,
    ResolutionLabel,
    FpsLabel,
    MirrorCheckbox,
    LanguageHeader,
    AboutHeader,
    AboutVersion,
    AboutCredit,
    AboutNiam,
    AboutMojang,
    AboutLicense,
    PreviewFpsPrefix,
    VcamHeader,
    VcamStart,
    VcamStop,
    VcamPause,
    VcamAutostart,
    VcamHint,
    VcamOff,
    VcamStarting,
    VcamWaiting,
    VcamStreaming,
    VcamPaused,
    VcamNotSupported,
    VcamNotInstalled,
    VcamPrivacyBlocked,
    VcamOpenPrivacy,
    VcamFailed,
    VcamRejected,
    VcamLost,
    VcamBarPrefix,
    VcamBarOff,
    VcamBarActive,
    PreviewUnavailable,
    FileDialogPng,
    FileDialogImages,
    GpuError,
    StartupError,
    TrackingHeader,
    TrackingEnable,
    CameraLabel,
    CameraName,
    RefreshCameras,
    TrackHead,
    TrackArms,
    Smoothing,
    Recenter,
    DebugView,
    StatusOff,
    StatusStarting,
    StatusNoCamera,
    StatusCameraUnavailable,
    StatusRuntimeUnavailable,
    StatusRunning,
    StatusTracking,
    StatusCapture,
    StatusInference,
    StatusConfidence,
    StatusFpsUnit,
    TrackingFpsPrefix,
    TrackingPrivacy,
    StatusStopping,
    StatusCameraNotFound,
    StatusInferenceError,
    CameraSearching,
}

impl Key {
    /// Toutes les cles (utilise par les tests de couverture des textes).
    #[cfg(test)]
    pub const ALL: [Key; 85] = [
        Key::SkinHeader,
        Key::UsernameLabel,
        Key::LoadButton,
        Key::PickFileButton,
        Key::BackToUsername,
        Key::SkinLoading,
        Key::SkinSourceNetwork,
        Key::SkinSourceCache,
        Key::SkinSourceFile,
        Key::SkinSourceFallback,
        Key::SkinPathRefused,
        Key::SkinWorkerDied,
        Key::BackgroundHeader,
        Key::ChooseBackground,
        Key::DefaultBackground,
        Key::BgLoading,
        Key::BgTooLarge,
        Key::BgUnreadable,
        Key::BgInvalid,
        Key::BgPathRefused,
        Key::OutputHeader,
        Key::ResolutionLabel,
        Key::FpsLabel,
        Key::MirrorCheckbox,
        Key::LanguageHeader,
        Key::AboutHeader,
        Key::AboutVersion,
        Key::AboutCredit,
        Key::AboutNiam,
        Key::AboutMojang,
        Key::AboutLicense,
        Key::PreviewFpsPrefix,
        Key::VcamHeader,
        Key::VcamStart,
        Key::VcamStop,
        Key::VcamPause,
        Key::VcamAutostart,
        Key::VcamHint,
        Key::VcamOff,
        Key::VcamStarting,
        Key::VcamWaiting,
        Key::VcamStreaming,
        Key::VcamPaused,
        Key::VcamNotSupported,
        Key::VcamNotInstalled,
        Key::VcamPrivacyBlocked,
        Key::VcamOpenPrivacy,
        Key::VcamFailed,
        Key::VcamRejected,
        Key::VcamLost,
        Key::VcamBarPrefix,
        Key::VcamBarOff,
        Key::VcamBarActive,
        Key::PreviewUnavailable,
        Key::FileDialogPng,
        Key::FileDialogImages,
        Key::GpuError,
        Key::StartupError,
        Key::TrackingHeader,
        Key::TrackingEnable,
        Key::CameraLabel,
        Key::CameraName,
        Key::RefreshCameras,
        Key::TrackHead,
        Key::TrackArms,
        Key::Smoothing,
        Key::Recenter,
        Key::DebugView,
        Key::StatusOff,
        Key::StatusStarting,
        Key::StatusNoCamera,
        Key::StatusCameraUnavailable,
        Key::StatusRuntimeUnavailable,
        Key::StatusRunning,
        Key::StatusTracking,
        Key::StatusCapture,
        Key::StatusInference,
        Key::StatusConfidence,
        Key::StatusFpsUnit,
        Key::TrackingFpsPrefix,
        Key::TrackingPrivacy,
        Key::StatusStopping,
        Key::StatusCameraNotFound,
        Key::StatusInferenceError,
        Key::CameraSearching,
    ];
}

/// Texte d'une cle dans la langue demandee.
pub fn t(lang: Language, key: Key) -> &'static str {
    match lang {
        Language::Fr => fr(key),
        Language::En => en(key),
    }
}

fn fr(key: Key) -> &'static str {
    match key {
        Key::SkinHeader => "Skin",
        Key::UsernameLabel => "Pseudo Minecraft",
        Key::LoadButton => "Charger",
        Key::PickFileButton => "Fichier .png...",
        Key::BackToUsername => "Revenir au pseudo",
        Key::SkinLoading => "Chargement du skin...",
        Key::SkinSourceNetwork => "Skin : Mojang (réseau)",
        Key::SkinSourceCache => "Skin : cache local",
        Key::SkinSourceFile => "Skin : fichier local",
        Key::SkinSourceFallback => "Skin : skin par défaut",
        Key::SkinPathRefused => "Chemin de fichier refusé",
        Key::SkinWorkerDied => "Le chargement du skin s'est arrêté de façon inattendue",
        Key::BackgroundHeader => "Décor",
        Key::ChooseBackground => "Choisir une image...",
        Key::DefaultBackground => "Décor par défaut",
        Key::BgLoading => "Chargement du décor...",
        Key::BgTooLarge => "Image de décor trop volumineuse",
        Key::BgUnreadable => "Image de décor illisible",
        Key::BgInvalid => "Image de décor invalide (PNG ou JPEG)",
        Key::BgPathRefused => "Chemin de fichier refusé",
        Key::OutputHeader => "Sortie",
        Key::ResolutionLabel => "Résolution",
        Key::FpsLabel => "Images par seconde",
        Key::MirrorCheckbox => "Miroir",
        Key::LanguageHeader => "Langue",
        Key::AboutHeader => "À propos",
        Key::AboutVersion => "Version",
        Key::AboutCredit => "Développé par AzurHOSTS (azurhosts.com), propulsé par AzurWare.fr",
        Key::AboutNiam => "Inspiré de Minecraft VTuber, une application web de Niam",
        Key::AboutMojang => {
            "Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft. Ceci n'est pas un produit Minecraft officiel. Non approuvé par Mojang ou Microsoft, et non affilié à ceux-ci."
        }
        Key::AboutLicense => "Licence MIT",
        Key::PreviewFpsPrefix => "Aperçu :",
        Key::VcamHeader => "Caméra virtuelle",
        Key::VcamStart => "Démarrer",
        Key::VcamStop => "Arrêter",
        Key::VcamPause => "Pause (image de remplacement)",
        Key::VcamAutostart => "Démarrer au lancement",
        Key::VcamHint => "Choisissez \"Minecraft VTubing\" comme caméra dans Discord ou votre visio. La sortie n'est jamais inversée.",
        Key::VcamOff => "Arrêtée",
        Key::VcamStarting => "Démarrage...",
        Key::VcamWaiting => "Active, en attente d'une application",
        Key::VcamStreaming => "Active,",
        Key::VcamPaused => "En pause : image de remplacement",
        Key::VcamNotSupported => "Windows 11 requis",
        Key::VcamNotInstalled => "Caméra non installée : réinstallez l'application",
        Key::VcamPrivacyBlocked => "Windows bloque l'accès à la caméra pour les applications de bureau.",
        Key::VcamOpenPrivacy => "Ouvrir les réglages de confidentialité",
        Key::VcamFailed => "Échec (code",
        Key::VcamRejected => "Liaison refusée par sécurité",
        Key::VcamLost => "Liaison perdue, nouvelle tentative...",
        Key::VcamBarPrefix => "Caméra virtuelle :",
        Key::VcamBarOff => "ARRÊTÉE",
        Key::VcamBarActive => "ACTIVE",
        Key::PreviewUnavailable => "Aperçu indisponible",
        Key::FileDialogPng => "Skin PNG",
        Key::FileDialogImages => "Images",
        Key::GpuError => "Aucune carte graphique compatible DirectX 12 n'a été trouvée.",
        Key::StartupError => "Minecraft VTubing n'a pas pu démarrer.",
        Key::TrackingHeader => "Suivi",
        Key::TrackingEnable => "Activer le suivi",
        Key::CameraLabel => "Webcam",
        Key::CameraName => "Webcam",
        Key::RefreshCameras => "Actualiser",
        Key::TrackHead => "Tête",
        Key::TrackArms => "Bras",
        Key::Smoothing => "Lissage",
        Key::Recenter => "Recentrer",
        Key::DebugView => "Vue debug",
        Key::StatusOff => "Suivi désactivé",
        Key::StatusStarting => "Démarrage du suivi...",
        Key::StatusNoCamera => "Aucune webcam détectée",
        Key::StatusCameraUnavailable => "Webcam indisponible",
        Key::StatusRuntimeUnavailable => "Moteur de suivi indisponible",
        Key::StatusRunning => "En marche",
        Key::StatusTracking => "suivi",
        Key::StatusCapture => "capture",
        Key::StatusInference => "inférence",
        Key::StatusConfidence => "confiance",
        Key::StatusFpsUnit => "i/s",
        Key::TrackingFpsPrefix => "Suivi :",
        Key::TrackingPrivacy => "L'image de la webcam est analysée sur ce PC : jamais enregistrée ni envoyée.",
        Key::StatusStopping => "Arrêt du suivi...",
        Key::StatusCameraNotFound => "Webcam introuvable : choisissez-en une",
        Key::StatusInferenceError => "Erreur du moteur de suivi",
        Key::CameraSearching => "Recherche...",
    }
}

fn en(key: Key) -> &'static str {
    match key {
        Key::SkinHeader => "Skin",
        Key::UsernameLabel => "Minecraft username",
        Key::LoadButton => "Load",
        Key::PickFileButton => ".png file...",
        Key::BackToUsername => "Back to username",
        Key::SkinLoading => "Loading skin...",
        Key::SkinSourceNetwork => "Skin: Mojang (network)",
        Key::SkinSourceCache => "Skin: local cache",
        Key::SkinSourceFile => "Skin: local file",
        Key::SkinSourceFallback => "Skin: default skin",
        Key::SkinPathRefused => "File path refused",
        Key::SkinWorkerDied => "Skin loading stopped unexpectedly",
        Key::BackgroundHeader => "Background",
        Key::ChooseBackground => "Choose an image...",
        Key::DefaultBackground => "Default background",
        Key::BgLoading => "Loading background...",
        Key::BgTooLarge => "Background image too large",
        Key::BgUnreadable => "Background image unreadable",
        Key::BgInvalid => "Invalid background image (PNG or JPEG)",
        Key::BgPathRefused => "File path refused",
        Key::OutputHeader => "Output",
        Key::ResolutionLabel => "Resolution",
        Key::FpsLabel => "Frames per second",
        Key::MirrorCheckbox => "Mirror",
        Key::LanguageHeader => "Language",
        Key::AboutHeader => "About",
        Key::AboutVersion => "Version",
        Key::AboutCredit => "Developed by AzurHOSTS (azurhosts.com), powered by AzurWare.fr",
        Key::AboutNiam => "Inspired by Minecraft VTuber, a web app by Niam",
        Key::AboutMojang => {
            "Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft."
        }
        Key::AboutLicense => "MIT license",
        Key::PreviewFpsPrefix => "Preview:",
        Key::VcamHeader => "Virtual camera",
        Key::VcamStart => "Start",
        Key::VcamStop => "Stop",
        Key::VcamPause => "Pause (placeholder picture)",
        Key::VcamAutostart => "Start with the app",
        Key::VcamHint => "Pick \"Minecraft VTubing\" as the camera in Discord or your call app. The output is never mirrored.",
        Key::VcamOff => "Stopped",
        Key::VcamStarting => "Starting...",
        Key::VcamWaiting => "Active, waiting for an application",
        Key::VcamStreaming => "Active,",
        Key::VcamPaused => "Paused: placeholder picture",
        Key::VcamNotSupported => "Windows 11 required",
        Key::VcamNotInstalled => "Camera not installed: reinstall the application",
        Key::VcamPrivacyBlocked => "Windows blocks camera access for desktop apps.",
        Key::VcamOpenPrivacy => "Open privacy settings",
        Key::VcamFailed => "Failed (code",
        Key::VcamRejected => "Link refused for security reasons",
        Key::VcamLost => "Link lost, retrying...",
        Key::VcamBarPrefix => "Virtual camera:",
        Key::VcamBarOff => "OFF",
        Key::VcamBarActive => "ACTIVE",
        Key::PreviewUnavailable => "Preview unavailable",
        Key::FileDialogPng => "PNG skin",
        Key::FileDialogImages => "Images",
        Key::GpuError => "No DirectX 12 compatible graphics card was found.",
        Key::StartupError => "Minecraft VTubing could not start.",
        Key::TrackingHeader => "Tracking",
        Key::TrackingEnable => "Enable tracking",
        Key::CameraLabel => "Webcam",
        Key::CameraName => "Webcam",
        Key::RefreshCameras => "Refresh",
        Key::TrackHead => "Head",
        Key::TrackArms => "Arms",
        Key::Smoothing => "Smoothing",
        Key::Recenter => "Recenter",
        Key::DebugView => "Debug view",
        Key::StatusOff => "Tracking off",
        Key::StatusStarting => "Starting tracking...",
        Key::StatusNoCamera => "No webcam detected",
        Key::StatusCameraUnavailable => "Webcam unavailable",
        Key::StatusRuntimeUnavailable => "Tracking engine unavailable",
        Key::StatusRunning => "Running",
        Key::StatusTracking => "tracking",
        Key::StatusCapture => "capture",
        Key::StatusInference => "inference",
        Key::StatusConfidence => "confidence",
        Key::StatusFpsUnit => "fps",
        Key::TrackingFpsPrefix => "Tracking:",
        Key::TrackingPrivacy => "The webcam image is analysed on this PC: never saved or sent.",
        Key::StatusStopping => "Stopping tracking...",
        Key::StatusCameraNotFound => "Webcam not found: pick one",
        Key::StatusInferenceError => "Tracking engine error",
        Key::CameraSearching => "Searching...",
    }
}

/// Avertissements du chargeur de skin (en francais) et leur traduction anglaise.
const WARNINGS: [(&str, &str); 7] = [
    ("Fichier de skin invalide", "Invalid skin file"),
    ("Fichier de skin trop volumineux", "Skin file too large"),
    ("Fichier de skin illisible", "Skin file unreadable"),
    ("Pseudo invalide", "Invalid username"),
    ("Joueur introuvable", "Player not found"),
    ("Skin introuvable hors ligne", "Skin not found offline"),
    (
        "Réponse inattendue de Mojang",
        "Unexpected response from Mojang",
    ),
];

/// Traduit un avertissement du chargeur de skin ("A - B" : chaque partie l'est).
/// Une partie inconnue est laissee telle quelle.
pub fn warning_text(lang: Language, raw: &str) -> String {
    if lang == Language::Fr {
        return raw.to_string();
    }
    raw.split(" - ")
        .map(|part| {
            WARNINGS
                .iter()
                .find(|(fr, _)| *fr == part)
                .map_or(part, |(_, en)| *en)
        })
        .collect::<Vec<_>>()
        .join(" - ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_key_has_both_languages() {
        for key in Key::ALL {
            for lang in [Language::Fr, Language::En] {
                assert!(!t(lang, key).trim().is_empty(), "{key:?} {lang:?}");
            }
        }
    }

    #[test]
    fn texts_never_contain_the_em_dash() {
        for key in Key::ALL {
            for lang in [Language::Fr, Language::En] {
                assert!(!t(lang, key).contains('\u{2014}'), "{key:?} {lang:?}");
            }
        }
    }

    const MOJANG_NOTICE: &str =
        "Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.";

    #[test]
    fn about_mojang_notice_is_the_exact_english_sentence_in_both_languages() {
        for lang in [Language::Fr, Language::En] {
            assert!(
                t(lang, Key::AboutMojang).contains(MOJANG_NOTICE),
                "{lang:?}"
            );
        }
    }

    #[test]
    fn every_skin_loader_warning_is_translated() {
        for warning in crate::skin_loader::ALL_WARNINGS {
            let english = warning_text(Language::En, warning);
            assert_ne!(english, *warning, "avertissement non traduit : {warning}");
            assert!(!english.trim().is_empty(), "{warning}");
        }
    }

    #[test]
    fn exact_gpu_message_in_french() {
        assert_eq!(
            t(Language::Fr, Key::GpuError),
            "Aucune carte graphique compatible DirectX 12 n'a été trouvée."
        );
    }

    #[test]
    fn warnings_are_translated_part_by_part() {
        assert_eq!(
            warning_text(
                Language::En,
                "Fichier de skin invalide - Joueur introuvable"
            ),
            "Invalid skin file - Player not found"
        );
        assert_eq!(
            warning_text(Language::Fr, "Joueur introuvable"),
            "Joueur introuvable"
        );
        assert_eq!(warning_text(Language::En, "autre"), "autre");
    }
}

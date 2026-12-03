//! Camera virtuelle "Minecraft VTubing" : source Media Foundation chargee par
//! le service Frame Server de Windows 11 (compte LocalService, session 0).
//!
//! Cette DLL est une frontiere de confiance : elle tourne dans un service
//! partage par toutes les applications qui utilisent une camera. Regles :
//!
//! - deux exports seulement : `DllGetClassObject` et `DllCanUnloadNow` ;
//! - aucun reseau, aucun fichier, aucun journal sur disque, aucun processus ;
//! - aucune panique ne traverse une frontiere COM (`catch_unwind`, puis
//!   `E_UNEXPECTED`) ; aucun thread ne survit a `Stop` / `Shutdown` ;
//! - tout octet lu dans la section partagee est hostile : il est valide par
//!   `mcv-ipc` avant usage, et le moindre doute donne l'image de remplacement ;
//! - l'image servie est soit le rendu synthetique publie par l'app, soit
//!   l'image de remplacement generee ici. Jamais autre chose.
//!
//! Identite (mecanisme S-A) : le SID de l'utilisateur est lu dans le jeton
//! d'usurpation du thread qui appelle `ActivateObject` ou `Start`. Sans SID
//! valide, aucune section n'est creee (echec ferme : image de remplacement).
//!
//! La structure des objets COM suit le contrat des sources personnalisees du
//! Frame Server et s'appuie sur VCamSample (MIT) :
//! Copyright (c) 2024-2026 Simon Mourier. Voir `THIRD-PARTY-LICENSES.html`.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

#![deny(unsafe_code)]

pub(crate) mod frames;
pub(crate) mod pacer;
pub(crate) mod types;

#[cfg(windows)]
#[allow(unsafe_code)]
mod com;

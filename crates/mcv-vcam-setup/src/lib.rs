//! `mcv-vcam-setup` : enregistre (ou retire) la DLL de camera virtuelle sous
//! HKLM. C'est la seule partie du projet qui s'execute un jour avec des droits
//! eleves, lancee une fois par l'installeur lui-meme eleve ; l'app ne s'eleve
//! jamais.
//!
//! Principes : verbes fixes sans argument libre (`args`), chemin derive de
//! l'emplacement de l'exe (`paths`), DACL verifiees (`security`), ecritures
//! limitees a une cle fixe avec annulation (`registry`), `unsafe` confine a
//! `sys`. Toute la decision (`app`) est testee sans elevation ni registre
//! reel, derriere des traits.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

#![deny(unsafe_code)]

pub mod app;
pub mod args;
pub mod error;
pub mod paths;
pub mod registry;
pub mod security;

#[cfg(windows)]
pub mod platform;
#[cfg(windows)]
#[allow(unsafe_code)]
mod sys;

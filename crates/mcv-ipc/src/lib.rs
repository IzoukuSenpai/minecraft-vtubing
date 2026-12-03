//! Protocole de region partagee entre l'app (ecrivain) et la DLL de camera
//! virtuelle (lecteur, chargee dans un service Windows).
//!
//! Ce crate est la frontiere de securite entre un processus utilisateur et un
//! service : chaque octet lu dans la region est hostile. Toute la logique
//! ici est pure (aucun appel Windows) et sans `unsafe`, sauf le module `win`
//! (feature `win`) : la section nommee, sa DACL et sa verification, seul
//! endroit du crate ou `unsafe` est autorise (un bloc par appel, `// SAFETY:`).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

#![deny(unsafe_code)]

pub mod ids;
pub mod layout;
pub mod path_policy;
pub mod policy;
pub mod ring;
#[cfg(all(windows, feature = "win"))]
#[allow(unsafe_code)]
pub mod win;

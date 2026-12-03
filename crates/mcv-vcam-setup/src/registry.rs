//! Enregistrement COM de la DLL sous HKLM (vue 64 bits).
//!
//! Ecritures possibles, et seulement celles-ci :
//! - `HKLM\Software\Classes\CLSID\{clsid}` (cle vide)
//! - `HKLM\Software\Classes\CLSID\{clsid}\InprocServer32` : valeur par defaut
//!   (chemin verifie de la DLL, `REG_SZ`) et `ThreadingModel` = `Both`.
//!
//! La logique (idempotence, refus d'ecraser une cle etrangere, annulation en
//! cas d'echec) est ecrite contre le trait `RegistryOps`, teste avec un faux.
//! Seule l'implementation de production (`platform::HklmRegistry`) touche au
//! vrai registre, et aucun test ne l'appelle.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use mcv_ipc::ids::VCAM_CLSID_STR;

use crate::error::SetupError;

/// Valeur de `ThreadingModel` (prouvee par le spike).
pub const THREADING_MODEL: &str = "Both";

/// Chemin de la cle du CLSID sous HKLM, construit uniquement depuis la
/// constante partagee.
pub fn clsid_key_path() -> String {
    format!("Software\\Classes\\CLSID\\{VCAM_CLSID_STR}")
}

pub fn inproc_key_path() -> String {
    format!("{}\\InprocServer32", clsid_key_path())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyId {
    Clsid,
    Inproc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueName {
    Default,
    ThreadingModel,
}

/// Code d'erreur Win32 brut (aucun texte du systeme n'est expose).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegError(pub u32);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegString {
    Absent,
    Text(String),
    /// Type different de `REG_SZ`, ou trop long : non reconnu.
    Other,
}

/// Etat de ce qui existe sous le CLSID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Existing {
    pub clsid_exists: bool,
    pub inproc_exists: bool,
    /// Nombre de sous-cles du CLSID (InprocServer32 compris).
    pub clsid_subkeys: u32,
    pub default: RegString,
    pub threading_model: RegString,
}

impl Existing {
    /// Sous-cles du CLSID autres que `InprocServer32` : pas a nous.
    fn foreign_subkeys(&self) -> bool {
        self.clsid_subkeys > u32::from(self.inproc_exists)
    }
}

/// Operations de registre elementaires. Chaque appel est un seul acces au
/// registre pour que l'annulation soit verifiable pas a pas.
pub trait RegistryOps {
    fn inspect(&mut self) -> Result<Existing, RegError>;
    /// Cree la cle si absente. Rend `true` si elle vient d'etre creee.
    fn create_key(&mut self, key: KeyId) -> Result<bool, RegError>;
    fn set_string(&mut self, key: KeyId, name: ValueName, value: &str) -> Result<(), RegError>;
    /// Supprime la cle, NON recursivement (echoue si elle a des sous-cles).
    /// Une cle deja absente n'est pas une erreur.
    fn delete_key(&mut self, key: KeyId) -> Result<(), RegError>;
}

/// Comparaison de chemins du registre : casse ASCII ignoree.
fn same_dll(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegisterOutcome {
    Registered,
    AlreadyRegistered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnregisterOutcome {
    Removed,
    NotPresent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Registered,
    NotRegistered,
    /// Cle presente mais differente de l'attendu (autre chemin, modele de threads...).
    Mismatch,
}

/// Enregistre `dll` (chemin deja verifie). Idempotent. Refuse de toucher une
/// cle qui designe autre chose. En cas d'echec, retire ce qui vient d'etre cree.
pub fn register(ops: &mut dyn RegistryOps, dll: &str) -> Result<RegisterOutcome, SetupError> {
    let ex = ops.inspect().map_err(|e| SetupError::Registry(e.0))?;
    if ex.foreign_subkeys() {
        return Err(SetupError::ForeignRegistration);
    }
    if ex.inproc_exists {
        match &ex.default {
            RegString::Text(cur) if same_dll(cur, dll) => {
                if ex.threading_model == RegString::Text(THREADING_MODEL.into()) {
                    return Ok(RegisterOutcome::AlreadyRegistered);
                }
            }
            // Cle creee par un echec precedent, sans chemin : reprise.
            RegString::Absent => {}
            _ => return Err(SetupError::ForeignRegistration),
        }
    }

    let mut created: Vec<KeyId> = Vec::new();
    let result = write_all(ops, &ex, dll, &mut created);
    match result {
        Ok(()) => Ok(RegisterOutcome::Registered),
        Err(e) => {
            // Annulation : seulement ce que nous venons de creer, dans l'ordre inverse.
            let mut rollback_failed = false;
            for key in created.iter().rev() {
                if ops.delete_key(*key).is_err() {
                    rollback_failed = true;
                }
            }
            if rollback_failed {
                Err(SetupError::RollbackFailed(e.0))
            } else {
                Err(SetupError::Registry(e.0))
            }
        }
    }
}

fn write_all(
    ops: &mut dyn RegistryOps,
    existing: &Existing,
    dll: &str,
    created: &mut Vec<KeyId>,
) -> Result<(), RegError> {
    for (key, exists) in [
        (KeyId::Clsid, existing.clsid_exists),
        (KeyId::Inproc, existing.inproc_exists),
    ] {
        if exists {
            continue;
        }
        // Note avant l'appel : si la creation reussit a moitie, on tente quand
        // meme de la retirer (suppression d'une cle absente = ok).
        created.push(key);
        ops.create_key(key)?;
    }
    ops.set_string(KeyId::Inproc, ValueName::Default, dll)?;
    ops.set_string(KeyId::Inproc, ValueName::ThreadingModel, THREADING_MODEL)?;
    Ok(())
}

/// Retire la cle du CLSID, seulement si elle designe `expected_dll`.
/// Jamais recursif : une sous-cle etrangere est laissee en place.
pub fn unregister(
    ops: &mut dyn RegistryOps,
    expected_dll: &str,
) -> Result<UnregisterOutcome, SetupError> {
    let fail = |e: RegError| SetupError::Registry(e.0);
    let ex = ops.inspect().map_err(fail)?;
    if !ex.clsid_exists {
        return Ok(UnregisterOutcome::NotPresent);
    }
    if ex.inproc_exists {
        match &ex.default {
            RegString::Text(cur) if same_dll(cur, expected_dll) => {}
            // Vide (reste d'un echec) : a nous.
            RegString::Absent => {}
            _ => return Err(SetupError::ForeignRegistration),
        }
        ops.delete_key(KeyId::Inproc).map_err(fail)?;
    } else if ex.clsid_subkeys > 0 {
        // Cle du CLSID a quelqu'un d'autre, sans InprocServer32 : pas a nous.
        return Ok(UnregisterOutcome::NotPresent);
    }
    if !ex.foreign_subkeys() {
        ops.delete_key(KeyId::Clsid).map_err(fail)?;
    }
    Ok(UnregisterOutcome::Removed)
}

/// Lecture seule : l'enregistrement est-il celui attendu ?
pub fn status(ops: &mut dyn RegistryOps, expected_dll: &str) -> Result<Status, SetupError> {
    let ex = ops.inspect().map_err(|e| SetupError::Registry(e.0))?;
    if !ex.clsid_exists || !ex.inproc_exists {
        return Ok(Status::NotRegistered);
    }
    let path_ok = matches!(&ex.default, RegString::Text(c) if same_dll(c, expected_dll));
    let model_ok = ex.threading_model == RegString::Text(THREADING_MODEL.into());
    Ok(if path_ok && model_ok && !ex.foreign_subkeys() {
        Status::Registered
    } else {
        Status::Mismatch
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Faux registre en memoire : cles -> valeurs, avec echec injectable.
    #[derive(Default)]
    struct Fake {
        keys: BTreeMap<&'static str, BTreeMap<&'static str, String>>,
        extra_subkeys: u32,
        /// Echoue au N-ieme appel mutant (1 = premier).
        fail_at: Option<u32>,
        /// Les suppressions echouent aussi.
        fail_deletes: bool,
        calls: u32,
        mutations: Vec<String>,
    }
    fn k(id: KeyId) -> &'static str {
        match id {
            KeyId::Clsid => "clsid",
            KeyId::Inproc => "inproc",
        }
    }
    fn v(n: ValueName) -> &'static str {
        match n {
            ValueName::Default => "",
            ValueName::ThreadingModel => "ThreadingModel",
        }
    }
    impl Fake {
        fn tick(&mut self, what: String) -> Result<(), RegError> {
            self.calls += 1;
            self.mutations.push(what);
            if self.fail_at == Some(self.calls) {
                return Err(RegError(5));
            }
            Ok(())
        }
        fn with_registration(dll: &str, model: Option<&str>) -> Fake {
            let mut f = Fake::default();
            f.keys.insert("clsid", BTreeMap::new());
            let mut m = BTreeMap::new();
            m.insert("", dll.to_string());
            if let Some(t) = model {
                m.insert("ThreadingModel", t.to_string());
            }
            f.keys.insert("inproc", m);
            f
        }
    }
    impl RegistryOps for Fake {
        fn inspect(&mut self) -> Result<Existing, RegError> {
            let get = |f: &Fake, n: &str| match f.keys.get("inproc").and_then(|m| m.get(n)) {
                Some(s) if s == "<binary>" => RegString::Other,
                Some(s) => RegString::Text(s.clone()),
                None => RegString::Absent,
            };
            Ok(Existing {
                clsid_exists: self.keys.contains_key("clsid"),
                inproc_exists: self.keys.contains_key("inproc"),
                clsid_subkeys: self.extra_subkeys + u32::from(self.keys.contains_key("inproc")),
                default: get(self, ""),
                threading_model: get(self, "ThreadingModel"),
            })
        }
        fn create_key(&mut self, key: KeyId) -> Result<bool, RegError> {
            self.tick(format!("create {}", k(key)))?;
            Ok(self.keys.insert(k(key), BTreeMap::new()).is_none())
        }
        fn set_string(&mut self, key: KeyId, name: ValueName, value: &str) -> Result<(), RegError> {
            self.tick(format!("set {} {}", k(key), v(name)))?;
            self.keys
                .entry(k(key))
                .or_default()
                .insert(v(name), value.to_string());
            Ok(())
        }
        fn delete_key(&mut self, key: KeyId) -> Result<(), RegError> {
            self.mutations.push(format!("delete {}", k(key)));
            if self.fail_deletes {
                return Err(RegError(5));
            }
            self.keys.remove(k(key));
            Ok(())
        }
    }

    const DLL: &str = "C:\\Program Files\\MinecraftVTubing\\mcv_vcam.dll";

    #[test]
    fn registry_paths_are_built_from_constants_only() {
        assert_eq!(
            clsid_key_path(),
            "Software\\Classes\\CLSID\\{D70BF222-594A-4E9D-B960-86E17ACF209F}"
        );
        assert_eq!(
            inproc_key_path(),
            format!("{}\\InprocServer32", clsid_key_path())
        );
        assert!(clsid_key_path().ends_with(VCAM_CLSID_STR));
        // Aucune des fonctions de chemin ne prend d'argument.
        let _: fn() -> String = clsid_key_path;
        let _: fn() -> String = inproc_key_path;
    }

    #[test]
    fn guid_is_the_shared_constant() {
        assert!(clsid_key_path().contains(mcv_ipc::ids::VCAM_CLSID_STR));
        assert!(inproc_key_path().contains(mcv_ipc::ids::VCAM_CLSID_STR));
    }

    #[test]
    fn registers_exactly_the_two_keys_and_two_values() {
        let mut f = Fake::default();
        assert_eq!(register(&mut f, DLL), Ok(RegisterOutcome::Registered));
        assert_eq!(
            f.mutations,
            [
                "create clsid",
                "create inproc",
                "set inproc ",
                "set inproc ThreadingModel"
            ]
        );
        assert_eq!(f.keys["inproc"][""], DLL);
        assert_eq!(f.keys["inproc"]["ThreadingModel"], "Both");
        assert!(f.keys["clsid"].is_empty());
    }

    #[test]
    fn register_is_idempotent() {
        let mut f = Fake::default();
        register(&mut f, DLL).unwrap();
        let before = f.mutations.len();
        assert_eq!(
            register(&mut f, DLL),
            Ok(RegisterOutcome::AlreadyRegistered)
        );
        assert_eq!(
            f.mutations.len(),
            before,
            "aucune ecriture au second passage"
        );
        // Casse differente du meme chemin : meme enregistrement.
        assert_eq!(
            register(&mut f, &DLL.to_ascii_uppercase()),
            Ok(RegisterOutcome::AlreadyRegistered)
        );
    }

    #[test]
    fn register_repairs_a_missing_threading_model_in_place() {
        let mut f = Fake::with_registration(DLL, None);
        assert_eq!(register(&mut f, DLL), Ok(RegisterOutcome::Registered));
        assert_eq!(f.keys["inproc"]["ThreadingModel"], "Both");
        assert!(!f.mutations.iter().any(|m| m.starts_with("delete")));
    }

    #[test]
    fn register_refuses_to_overwrite_a_foreign_registration() {
        for mut f in [
            Fake::with_registration("C:\\Users\\u\\evil.dll", Some("Both")),
            Fake::with_registration("<binary>", Some("Both")),
        ] {
            assert_eq!(register(&mut f, DLL), Err(SetupError::ForeignRegistration));
            assert!(f.mutations.is_empty(), "rien ne doit etre ecrit");
        }
        // Cle du CLSID avec une sous-cle qui n'est pas a nous.
        let mut f = Fake::default();
        f.keys.insert("clsid", BTreeMap::new());
        f.extra_subkeys = 1;
        assert_eq!(register(&mut f, DLL), Err(SetupError::ForeignRegistration));
        assert!(f.mutations.is_empty());
    }

    #[test]
    fn failure_at_every_step_rolls_back_to_nothing() {
        for step in 1..=4 {
            let mut f = Fake {
                fail_at: Some(step),
                ..Fake::default()
            };
            assert_eq!(
                register(&mut f, DLL),
                Err(SetupError::Registry(5)),
                "step {step}"
            );
            assert!(f.keys.is_empty(), "step {step}: etat residuel {:?}", f.keys);
        }
    }

    #[test]
    fn rollback_never_deletes_what_pre_existed() {
        // Le CLSID existait deja (vide) : un echec plus loin ne le supprime pas.
        let mut f = Fake {
            fail_at: Some(1),
            ..Fake::default()
        };
        f.keys.insert("clsid", BTreeMap::new());
        // Le CLSID existe : seul appel 1 = create inproc, qui echoue.
        assert_eq!(register(&mut f, DLL), Err(SetupError::Registry(5)));
        assert!(f.keys.contains_key("clsid"), "la cle pre-existante reste");
        assert!(!f.keys.contains_key("inproc"));
    }

    #[test]
    fn failed_rollback_is_reported_distinctly() {
        let mut f = Fake {
            fail_at: Some(3),
            fail_deletes: true,
            ..Fake::default()
        };
        assert_eq!(register(&mut f, DLL), Err(SetupError::RollbackFailed(5)));
    }

    #[test]
    fn unregister_removes_only_our_keys() {
        let mut f = Fake::with_registration(DLL, Some("Both"));
        assert_eq!(unregister(&mut f, DLL), Ok(UnregisterOutcome::Removed));
        assert!(f.keys.is_empty());
        assert_eq!(f.mutations, ["delete inproc", "delete clsid"]);
        // Deuxieme passage : rien a faire, aucune ecriture.
        let n = f.mutations.len();
        assert_eq!(unregister(&mut f, DLL), Ok(UnregisterOutcome::NotPresent));
        assert_eq!(f.mutations.len(), n);
    }

    #[test]
    fn unregister_refuses_a_key_pointing_elsewhere() {
        let mut f = Fake::with_registration("C:\\Users\\u\\evil.dll", Some("Both"));
        assert_eq!(
            unregister(&mut f, DLL),
            Err(SetupError::ForeignRegistration)
        );
        assert!(f.mutations.is_empty());
        assert_eq!(f.keys.len(), 2);
    }

    #[test]
    fn unregister_leaves_foreign_subkeys_and_foreign_keys() {
        // Sous-cle etrangere : on retire InprocServer32 mais pas le CLSID.
        let mut f = Fake::with_registration(DLL, Some("Both"));
        f.extra_subkeys = 1;
        assert_eq!(unregister(&mut f, DLL), Ok(UnregisterOutcome::Removed));
        assert_eq!(f.mutations, ["delete inproc"]);
        assert!(f.keys.contains_key("clsid"));
        // CLSID etranger sans InprocServer32 : intouche.
        let mut f = Fake::default();
        f.keys.insert("clsid", BTreeMap::new());
        f.extra_subkeys = 2;
        assert_eq!(unregister(&mut f, DLL), Ok(UnregisterOutcome::NotPresent));
        assert!(f.mutations.is_empty());
    }

    #[test]
    fn status_reports_registered_missing_and_mismatch() {
        assert_eq!(status(&mut Fake::default(), DLL), Ok(Status::NotRegistered));
        assert_eq!(
            status(&mut Fake::with_registration(DLL, Some("Both")), DLL),
            Ok(Status::Registered)
        );
        assert_eq!(
            status(&mut Fake::with_registration(DLL, Some("Apartment")), DLL),
            Ok(Status::Mismatch)
        );
        assert_eq!(
            status(&mut Fake::with_registration(DLL, None), DLL),
            Ok(Status::Mismatch)
        );
        assert_eq!(
            status(&mut Fake::with_registration("C:\\x.dll", Some("Both")), DLL),
            Ok(Status::Mismatch)
        );
    }
}

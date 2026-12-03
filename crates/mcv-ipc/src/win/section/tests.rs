//! Tests de la section Windows. Tous les objets sont crees en `Local\` (la CI
//! n'a ni Frame Server ni besoin de `Global\`) ; les controles de production
//! sont les memes, seul le prefixe de nom et le proprietaire attendu sont
//! injectes (un test ne peut pas creer un objet dont le proprietaire est
//! LocalService). Aucun test ne depend du compte de la machine : le SID du
//! test vient du jeton du processus et n'est jamais soumis a
//! `validate_sid_string` (le compte du runner CI a un RID < 1000).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Foundation::{GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT};
use windows::Win32::Security::GetLengthSid;
use windows::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_FREE};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

use super::*;
use crate::layout::{slot_stride, Dims};
use crate::ring::SharedFrames;

const LS: &str = "S-1-5-19";
const FAKE_USER: &str = "S-1-5-21-1-2-3-1001";

/// Les tests qui mappent ou comptent des poignees ne tournent pas en meme temps.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn unique_name() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    format!(
        "Local\\MCV-v1-{:016x}{:016x}",
        (u64::from(std::process::id()) << 32) | n,
        t
    )
}

fn me() -> String {
    current_user_sid().unwrap()
}

/// Descripteur de test : proprietaire donne, DACL protegee a ACE donnes.
fn sddl(owner: &str, aces: &[(&str, u32)]) -> String {
    let mut text = format!("O:{owner}D:P");
    for (sid, mask) in aces {
        text.push_str(&format!("(A;;{mask:#X};;;{sid})"));
    }
    text
}

/// Le descripteur de PRODUCTION (`section_sddl`) avec l'utilisateur du test a
/// la place du SID fictif, et l'utilisateur (au lieu de LocalService) comme
/// proprietaire : seule difference possible dans un test.
fn production_like_sddl(me: &str) -> String {
    section_sddl(&[FAKE_USER])
        .unwrap()
        .replacen("O:LS", &format!("O:{me}"), 1)
        .replace(FAKE_USER, me)
}

fn good_aces(me: &str) -> Vec<(String, u32)> {
    vec![(LS.to_string(), SERVICE_MASK), (me.to_string(), USER_MASK)]
}

/// Attendu "de test" : proprietaire = l'utilisateur du test, DACL de production.
fn expected_for_test(me: &str) -> Expected {
    Expected::new(me, &[(LS, SERVICE_MASK), (me, USER_MASK)]).unwrap()
}

/// Attendu de PRODUCTION (proprietaire LocalService) pour l'utilisateur du test.
fn expected_production_like(me: &str) -> Expected {
    Expected::new(LS, &[(LS, SERVICE_MASK), (me, USER_MASK)]).unwrap()
}

/// Cree un objet hostile (non verifie) et le garde ouvert.
fn hostile(name: &str, descriptor: &str, size: usize) -> OwnedHandle {
    create_raw(Namespace::Local, name, descriptor, size)
        .unwrap()
        .0
}

fn handle_count() -> u32 {
    let mut count = 0u32;
    // SAFETY: `GetCurrentProcess` n'a aucune precondition.
    let process = unsafe { GetCurrentProcess() };
    // SAFETY: pseudo-handle valide, pointeur de sortie valide.
    unsafe { GetProcessHandleCount(process, &mut count) }.unwrap();
    count
}

fn is_inheritable(handle: HANDLE) -> bool {
    let mut flags = 0u32;
    // SAFETY: `handle` est une poignee valide detenue par l'appelant ; pointeur
    // de sortie valide.
    unsafe { GetHandleInformation(handle, &mut flags) }.unwrap();
    flags & HANDLE_FLAG_INHERIT.0 != 0
}

fn region_info(addr: *const std::ffi::c_void) -> MEMORY_BASIC_INFORMATION {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: `VirtualQuery` accepte n'importe quelle adresse (libre ou non) et
    // n'accede pas au contenu ; `info` est une sortie valide de la bonne taille.
    let _ = unsafe {
        VirtualQuery(
            Some(addr),
            &mut info,
            std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    info
}

// ---------------------------------------------------------------- aller-retour

#[test]
fn create_then_open_roundtrip_local_namespace() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    let expected = expected_for_test(&me);
    // Le "DLL" cree et initialise ; "l'app" ouvre en ecrivain unique.
    let dll = create_in(
        Namespace::Local,
        &name,
        &production_like_sddl(&me),
        &expected,
    )
    .unwrap();
    assert!(dll.was_created());
    SharedFrames::new(dll.words())
        .unwrap()
        .initialize()
        .unwrap();

    let app = open_for_writing_in(Namespace::Local, &name, &me, &expected).unwrap();
    assert!(!app.section().was_created());
    let app_frames = SharedFrames::new(app.words()).unwrap();
    let mut writer = app_frames.writer().unwrap();
    let dims = Dims {
        width: 64,
        height: 48,
    };
    let image: Vec<u8> = (0..dims.nv12_len()).map(|i| (i % 251) as u8).collect();
    writer.publish(dims, &image).unwrap();
    writer.heartbeat();

    let dll_frames = SharedFrames::new(dll.words()).unwrap();
    let mut reader = dll_frames.reader().unwrap();
    let mut out = vec![0u8; dims.nv12_len()];
    let meta = reader.read_latest(&mut out).unwrap();
    assert_eq!(meta.dims, dims);
    assert_eq!(out, image);
}

#[test]
fn production_descriptor_is_what_the_test_uses() {
    // Garde-fou : le descripteur de test ne s'ecarte de celui de production que
    // par le proprietaire et le SID de l'utilisateur.
    let me = "S-1-5-21-9-8-7-1234";
    let text = production_like_sddl(me);
    assert_eq!(
        text,
        format!("O:{me}D:P(A;;0xF001F;;;LS)(A;;0x20007;;;{me})")
    );
}

/// Le createur de production (LocalService) a SERVICE_MASK : pour rouvrir un
/// objet existant (`CreateFileMappingW` demande tous les droits), le "DLL" de
/// test doit l'avoir aussi. Attendu et descripteur de test en tiennent compte.
fn creator_like_sddl(me: &str) -> String {
    sddl(me, &[(LS, SERVICE_MASK), (me, SERVICE_MASK)])
}

fn creator_like_expected(me: &str) -> Expected {
    Expected::new(me, &[(LS, SERVICE_MASK), (me, SERVICE_MASK)]).unwrap()
}

#[test]
fn reopening_an_own_section_reports_not_created_and_cannot_reinitialize() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    let expected = creator_like_expected(&me);
    let first = create_in(Namespace::Local, &name, &creator_like_sddl(&me), &expected).unwrap();
    assert!(first.was_created());
    SharedFrames::new(first.words())
        .unwrap()
        .initialize()
        .unwrap();
    let second = create_in(Namespace::Local, &name, &creator_like_sddl(&me), &expected).unwrap();
    assert!(!second.was_created());
    assert_eq!(
        SharedFrames::new(second.words()).unwrap().initialize(),
        Err(crate::layout::IpcError::AlreadyInitialized)
    );
}

#[test]
fn creator_refuses_to_reopen_a_foreign_section() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    // Un tiers a plante l'objet avec un ACE "Everyone" en plus.
    let planted = sddl(
        &me,
        &[
            (LS, SERVICE_MASK),
            (me.as_str(), SERVICE_MASK),
            ("WD", USER_MASK),
        ],
    );
    let _squatter = hostile(&name, &planted, section_len());
    let result = create_in(
        Namespace::Local,
        &name,
        &creator_like_sddl(&me),
        &creator_like_expected(&me),
    );
    assert!(
        matches!(result, Err(SectionError::UnexpectedAcl)),
        "{:?}",
        result.err()
    );
    // Proprietaire different de l'attendu : refus aussi.
    let name = unique_name();
    let _squatter = hostile(&name, &creator_like_sddl(&me), section_len());
    let expected = Expected::new(LS, &[(LS, SERVICE_MASK), (&me, SERVICE_MASK)]).unwrap();
    let result = create_in(Namespace::Local, &name, &creator_like_sddl(&me), &expected);
    assert!(
        matches!(result, Err(SectionError::WrongOwner)),
        "{:?}",
        result.err()
    );
}

// ------------------------------------------------------------ verification

#[test]
fn open_verified_rejects_foreign_owner() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    // Section creee par le processus de test : proprietaire = l'utilisateur,
    // DACL parfaite. Seul le proprietaire differe de l'attendu de production.
    let _planted = hostile(&name, &production_like_sddl(&me), section_len());
    let result = open_in(Namespace::Local, &name, &expected_production_like(&me));
    assert!(matches!(result, Err(SectionError::WrongOwner)));
    // Controle : avec le bon proprietaire attendu, la meme section passe.
    assert!(open_in(Namespace::Local, &name, &expected_for_test(&me)).is_ok());
}

#[test]
fn open_verified_rejects_extra_ace() {
    let _g = serial();
    let me = me();
    let ls_deny = sddl(&me, &[(&me, USER_MASK)]).replace("D:P", "D:P(D;;0xF001F;;;LS)");
    let cases: Vec<(&str, String)> = vec![
        ("Everyone", extra(&me, "WD", USER_MASK)),
        ("Authenticated Users", extra(&me, "AU", USER_MASK)),
        ("Interactive", extra(&me, "IU", USER_MASK)),
        ("Users", extra(&me, "BU", USER_MASK)),
        ("SYSTEM", extra(&me, "SY", USER_MASK)),
        ("Anonymous", extra(&me, "AN", 0x1)),
        (
            "user ace twice, LocalService missing",
            sddl(&me, &[(&me, USER_MASK), (&me, USER_MASK)]),
        ),
        (
            "wider user mask",
            sddl(&me, &[(LS, SERVICE_MASK), (&me, 0x001F_001F)]),
        ),
        (
            "narrower user mask",
            sddl(&me, &[(LS, SERVICE_MASK), (&me, 0x0002_0006)]),
        ),
        (
            "narrower service mask",
            sddl(&me, &[(LS, 0x0002_0007), (&me, USER_MASK)]),
        ),
        ("deny ace instead of the service ace", ls_deny),
        ("NULL DACL", format!("O:{me}D:NO_ACCESS_CONTROL")),
        (
            "user ace only, service ace missing",
            sddl(&me, &[(&me, USER_MASK)]),
        ),
    ];
    for (label, descriptor) in cases {
        let name = unique_name();
        let _planted = hostile(&name, &descriptor, section_len());
        let result = open_in(Namespace::Local, &name, &expected_for_test(&me));
        assert!(
            matches!(result, Err(SectionError::UnexpectedAcl)),
            "{label}: {:?}",
            result.err()
        );
    }
}

fn extra(me: &str, sid: &str, mask: u32) -> String {
    let mut aces = good_aces(me);
    aces.push((sid.to_string(), mask));
    let refs: Vec<(&str, u32)> = aces.iter().map(|(s, m)| (s.as_str(), *m)).collect();
    sddl(me, &refs)
}

#[test]
fn inherit_flags_on_an_ace_are_rejected() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    let descriptor = format!("O:{me}D:P(A;;0xF001F;;;LS)(A;OICI;0x20007;;;{me})");
    let _planted = hostile(&name, &descriptor, section_len());
    let result = open_in(Namespace::Local, &name, &expected_for_test(&me));
    // Si le systeme retire ces drapeaux d'un objet sans enfants, la DACL est
    // alors identique a l'attendue ; sinon elle est refusee. Jamais un autre
    // resultat.
    assert!(
        matches!(result, Ok(_) | Err(SectionError::UnexpectedAcl)),
        "{:?}",
        result.err()
    );
}

#[test]
fn open_verified_rejects_missing_user_ace() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    // Section legitime pour `me`, mais l'app attend un autre utilisateur :
    // l'ACE de cet utilisateur manque (et celui de `me` est en trop).
    let _planted = hostile(&name, &production_like_sddl(&me), section_len());
    let expected = Expected::new(&me, &[(LS, SERVICE_MASK), (FAKE_USER, USER_MASK)]).unwrap();
    let result = open_in(Namespace::Local, &name, &expected);
    assert!(matches!(result, Err(SectionError::UnexpectedAcl)));
}

#[test]
fn open_is_denied_when_the_user_has_no_ace() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    let descriptor = sddl(&me, &[(LS, SERVICE_MASK)]);
    let _planted = hostile(&name, &descriptor, section_len());
    let result = open_in(Namespace::Local, &name, &expected_for_test(&me));
    assert!(
        matches!(result, Err(SectionError::Denied)),
        "{:?}",
        result.err()
    );
    // DACL vide : personne n'a acces non plus.
    let name = unique_name();
    let _planted = hostile(&name, &format!("O:{me}D:P"), section_len());
    let result = open_in(Namespace::Local, &name, &expected_for_test(&me));
    assert!(
        matches!(result, Err(SectionError::Denied)),
        "{:?}",
        result.err()
    );
}

#[test]
fn open_verified_rejects_too_small_section() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    // Un seul emplacement au lieu de 3 : la vue reelle est trop courte.
    let _planted = hostile(&name, &production_like_sddl(&me), slot_stride());
    let result = open_in(Namespace::Local, &name, &expected_for_test(&me));
    assert!(
        matches!(result, Err(SectionError::TooSmall)),
        "{:?}",
        result.err()
    );
    // Meme refus du cote createur.
    let name = unique_name();
    let _planted = hostile(&name, &production_like_sddl(&me), 4096);
    let result = open_in(Namespace::Local, &name, &expected_for_test(&me));
    assert!(
        matches!(result, Err(SectionError::TooSmall)),
        "{:?}",
        result.err()
    );
}

#[test]
fn page_rounding_slack_is_never_exposed() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    // Un octet de moins que le protocole : le systeme arrondit a la page, la
    // vue reelle couvre la disposition ; on n'expose que `section_len() / 8` mots.
    let _planted = hostile(&name, &production_like_sddl(&me), section_len() - 1);
    let section = open_in(Namespace::Local, &name, &expected_for_test(&me)).unwrap();
    assert_eq!(section.words().len(), section_len() / 8);
}

#[test]
fn open_missing_section_is_not_found() {
    let _g = serial();
    let me = me();
    let result = open_in(Namespace::Local, &unique_name(), &expected_for_test(&me));
    assert!(matches!(result, Err(SectionError::NotFound)));
}

#[test]
fn a_different_object_type_under_the_name_fails_closed() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    let wide_name = wide(&name);
    // SAFETY: nom UTF-16 termine par NUL vivant pendant l'appel ; pas de
    // descripteur (defaut du processus) ; poignee reprise par `OwnedHandle`.
    let mutex = unsafe { CreateMutexW(None, false, PCWSTR(wide_name.as_ptr())) }.unwrap();
    // SAFETY: poignee que `CreateMutexW` vient de rendre.
    let _squatter = unsafe { OwnedHandle::new(mutex) };
    let result = open_in(Namespace::Local, &name, &expected_for_test(&me));
    // ERROR_INVALID_HANDLE (6) : le nom designe un objet d'un autre type.
    assert_eq!(result.err(), Some(SectionError::Os(6)));
}

// --------------------------------------------------------- identite et taille

#[test]
fn current_user_sid_is_well_formed() {
    let sid = current_user_sid().unwrap();
    assert!(sid.starts_with("S-1-"), "{sid}");
    assert!(sid.len() <= 128);
    assert!(sid
        .split('-')
        .skip(1)
        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())));
    // Le systeme le reconnait et le restitue a l'identique.
    let parsed = Sid::parse(&sid).unwrap();
    assert_eq!(
        super::super::sid::sid_to_string(parsed.psid()).unwrap(),
        sid
    );
    // La politique decide ensuite : ici, ni mot de passe ni compte reel dans
    // le test, seulement la forme.
}

#[test]
fn entra_id_and_builtin_admin_accounts_are_accepted_by_the_policy() {
    let entra = "S-1-12-1-1111111111-2222222222-3333333333-4000000000";
    for sid in [entra, "S-1-5-21-1-2-3-500"] {
        assert!(validate_sid_string(sid), "{sid}");
        assert!(Expected::production(&[sid]).is_ok(), "{sid}");
        assert!(section_sddl(&[sid]).is_ok(), "{sid}");
        // Un nom invalide est refuse avant tout appel systeme.
        assert_eq!(
            open_section_verified("Global\\MCV-v1-bad", sid).err(),
            Some(SectionError::InvalidName)
        );
    }
    // Le SID Entra peut etre l'utilisateur d'un descripteur reel.
    let _g = serial();
    let me = me();
    let name = unique_name();
    let aces = [
        (LS, SERVICE_MASK),
        (entra, USER_MASK),
        (me.as_str(), SERVICE_MASK),
    ];
    let _planted = hostile(&name, &sddl(&me, &aces), section_len());
    let expected = Expected::new(&me, &aces).unwrap();
    assert!(open_in(Namespace::Local, &name, &expected).is_ok());
}

#[test]
fn section_words_length_matches_layout() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    let section = create_in(
        Namespace::Local,
        &name,
        &production_like_sddl(&me),
        &expected_for_test(&me),
    )
    .unwrap();
    assert_eq!(section.words().len(), section_len() / 8);
    assert_eq!(section.words().as_ptr() as usize % 4096, 0);
    // Les deux extremites sont accessibles.
    let last = section.words().len() - 1;
    section.words()[last].store(7, Ordering::Relaxed);
    assert_eq!(section.words()[last].load(Ordering::Relaxed), 7);
}

// ------------------------------------------------------------------- hygiene

#[test]
fn drop_unmaps_and_closes() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    let expected = expected_for_test(&me);
    let keeper = create_in(
        Namespace::Local,
        &name,
        &production_like_sddl(&me),
        &expected,
    )
    .unwrap();
    let before = handle_count();
    for _ in 0..200 {
        let opened = open_in(Namespace::Local, &name, &expected).unwrap();
        drop(opened);
    }
    let after = handle_count();
    assert!(
        after <= before + 4,
        "fuite de poignees : {before} -> {after}"
    );
    // La vue est bien demappee.
    let opened = open_in(Namespace::Local, &name, &expected).unwrap();
    let base = opened.words().as_ptr().cast::<std::ffi::c_void>();
    assert_eq!(region_info(base).AllocationBase.cast_const(), base);
    drop(opened);
    let info = region_info(base);
    assert!(info.State == MEM_FREE || info.AllocationBase.cast_const() != base);
    // L'objet disparait avec la derniere poignee (celle du createur).
    drop(keeper);
    assert!(matches!(
        open_in(Namespace::Local, &name, &expected).err(),
        Some(SectionError::NotFound)
    ));
}

#[test]
fn handles_are_not_inheritable() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    let expected = expected_for_test(&me);
    let created = create_in(
        Namespace::Local,
        &name,
        &production_like_sddl(&me),
        &expected,
    )
    .unwrap();
    assert!(!is_inheritable(created.raw_handle()));
    let writer = open_for_writing_in(Namespace::Local, &name, &me, &expected).unwrap();
    assert!(!is_inheritable(writer.section().raw_handle()));
    assert!(!is_inheritable(writer._lock._handle.raw()));
}

// ------------------------------------------------------------ ecrivain unique

#[test]
fn only_one_writer_per_section() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    let expected = expected_for_test(&me);
    let _dll = create_in(
        Namespace::Local,
        &name,
        &production_like_sddl(&me),
        &expected,
    )
    .unwrap();

    let first = open_for_writing_in(Namespace::Local, &name, &me, &expected).unwrap();
    for _ in 0..3 {
        assert_eq!(
            open_for_writing_in(Namespace::Local, &name, &me, &expected).err(),
            Some(SectionError::WriterBusy)
        );
    }
    // Les lecteurs ne sont pas concernes par le verrou.
    assert!(open_in(Namespace::Local, &name, &expected).is_ok());
    // Une autre section a son propre verrou.
    let other = unique_name();
    let _dll2 = create_in(
        Namespace::Local,
        &other,
        &production_like_sddl(&me),
        &expected,
    )
    .unwrap();
    assert!(open_for_writing_in(Namespace::Local, &other, &me, &expected).is_ok());
    // Le verrou disparait avec l'ecrivain (processus plante compris : meme mecanisme).
    drop(first);
    assert!(open_for_writing_in(Namespace::Local, &name, &me, &expected).is_ok());
}

#[test]
fn failed_open_does_not_leave_the_writer_lock_held() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    let expected = expected_for_test(&me);
    // Section absente : l'ouverture echoue apres la prise du verrou.
    assert_eq!(
        open_for_writing_in(Namespace::Local, &name, &me, &expected).err(),
        Some(SectionError::NotFound)
    );
    let _dll = create_in(
        Namespace::Local,
        &name,
        &production_like_sddl(&me),
        &expected,
    )
    .unwrap();
    assert!(open_for_writing_in(Namespace::Local, &name, &me, &expected).is_ok());
}

#[test]
fn writer_lock_refuses_hostile_sid_text() {
    let name = unique_name();
    for bad in ["", "S-1-5-21-1)(A;;GA;;;WD", "S-1-5-21-1-2-3-1001 ", "WD"] {
        assert_eq!(
            WriterLock::acquire(Namespace::Local, &name, bad).err(),
            Some(SectionError::InvalidSid),
            "{bad:?}"
        );
    }
}

// ------------------------------------------------------------ noms et entrees

#[test]
fn names_are_validated_before_any_os_call() {
    let hex = "0123456789abcdef0123456789abcdef";
    let ok = format!("Global\\MCV-v1-{hex}");
    assert!(validate_name(Namespace::Global, &ok).is_ok());
    let local = format!("Local\\MCV-v1-{hex}");
    assert!(validate_name(Namespace::Local, &local).is_ok());
    let bad = [
        String::new(),
        "Global\\MCV-v1-".to_string(),
        format!("Global\\MCV-v1-{}", &hex[..31]),
        format!("Global\\MCV-v1-{hex}0"),
        format!("Global\\MCV-v1-{}", hex.to_uppercase()),
        format!("Global\\MCV-v1-{}g", &hex[..31]),
        format!("Global\\MCV-v1-{hex}\\x"),
        format!("Global\\MCV-v1-{hex}\0"),
        format!("Global\\MCV-v1-..\\{}", &hex[..29]),
        format!("global\\MCV-v1-{hex}"),
        format!("Global\\mcv-v1-{hex}"),
        format!("\\BaseNamedObjects\\MCV-v1-{hex}"),
        format!("Global\\MCV-v1-\u{e9}{}", &hex[..30]),
        local.clone(),
        "Global\\other".to_string(),
        "x".repeat(10_000),
    ];
    for name in &bad {
        assert_eq!(
            validate_name(Namespace::Global, name),
            Err(SectionError::InvalidName),
            "{name:?}"
        );
        assert_eq!(
            open_section_verified(name, FAKE_USER).err(),
            Some(SectionError::InvalidName),
            "{name:?}"
        );
        assert_eq!(
            create_section(name, &[FAKE_USER]).err(),
            Some(SectionError::InvalidName),
            "{name:?}"
        );
    }
    // La production n'accepte jamais `Local\`.
    assert_eq!(
        validate_name(Namespace::Global, &local),
        Err(SectionError::InvalidName)
    );
}

#[test]
fn production_entry_points_refuse_bad_sids() {
    let name = format!("Global\\MCV-v1-{}", "0".repeat(32));
    let long = format!("S-1-5-21-1-2-3-{}", "1".repeat(300));
    for bad in [
        "",
        "S-1-1-0",
        "S-1-5-18",
        "S-1-5-21-1-2-3-501",
        "S-1-5-21-1)(A;;GA;;;WD",
        long.as_str(),
    ] {
        assert_eq!(
            open_section_verified(&name, bad).err(),
            Some(SectionError::InvalidSid),
            "{bad:?}"
        );
        assert_eq!(
            create_section(&name, &[bad]).err(),
            Some(SectionError::InvalidSid),
            "{bad:?}"
        );
    }
    assert_eq!(
        create_section(&name, &[]).err(),
        Some(SectionError::InvalidSid)
    );
    let five = [FAKE_USER; 5];
    assert_eq!(
        create_section(&name, &five).err(),
        Some(SectionError::InvalidSid)
    );
    // Un ecrivain ne peut pas se faire passer pour un autre utilisateur.
    assert_eq!(
        open_section_for_writing(&name, FAKE_USER).err(),
        Some(SectionError::InvalidSid)
    );
}

#[test]
fn production_expectation_is_exact() {
    // L'attendu de production ne contient que LocalService et l'utilisateur.
    let e = Expected::production(&[FAKE_USER]).unwrap();
    assert_eq!(e.aces.len(), 2);
    assert_eq!(e.aces[0].1, SERVICE_MASK);
    assert_eq!(e.aces[1].1, USER_MASK);
    assert!(Expected::production(&[]).is_err());
}

#[test]
fn error_codes_map_to_variants() {
    assert_eq!(SectionError::from_win32(5), SectionError::Denied);
    assert_eq!(SectionError::from_win32(2), SectionError::NotFound);
    assert_eq!(SectionError::from_win32(3), SectionError::NotFound);
    assert_eq!(SectionError::from_win32(87), SectionError::Os(87));
    assert_eq!(SectionError::Os(0x57).to_string(), "os error 0x57");
}

// ------------------------------------------------- analyse d'ACE (octets bruts)

/// Un ACE ACCESS_ALLOWED en octets : type, drapeaux, taille, masque, SID.
fn raw_ace(kind: u8, flags: u8, size_override: Option<u16>, mask: u32, sid: &Sid) -> Vec<u32> {
    // SAFETY: `GetLengthSid` sur un SID valide possede par `sid`.
    let sid_len = unsafe { GetLengthSid(sid.psid()) } as usize;
    // SAFETY: le SID occupe `sid_len` octets lisibles depuis son pointeur.
    let sid_bytes = unsafe { std::slice::from_raw_parts(sid.psid().0.cast::<u8>(), sid_len) };
    let total = (ACE_SID_OFFSET + sid_len).div_ceil(4) * 4;
    let mut bytes = vec![0u8; total];
    bytes[0] = kind;
    bytes[1] = flags;
    let size = size_override.unwrap_or(total as u16);
    bytes[2..4].copy_from_slice(&size.to_le_bytes());
    bytes[4..8].copy_from_slice(&mask.to_le_bytes());
    bytes[ACE_SID_OFFSET..ACE_SID_OFFSET + sid_len].copy_from_slice(sid_bytes);
    bytes
        .chunks(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

#[test]
fn ace_parser_accepts_only_the_exact_ace() {
    let user = Sid::parse(FAKE_USER).unwrap();
    let expected = vec![(Sid::parse(FAKE_USER).unwrap(), USER_MASK)];
    let check = |mut ace: Vec<u32>| {
        // SAFETY: `ace` est un ACE bien forme dont la taille declaree est
        // lisible (tampon `Vec<u32>` vivant pendant l'appel).
        unsafe { match_ace(ace.as_mut_ptr().cast(), &expected, &[false]) }
    };
    assert_eq!(check(raw_ace(0, 0, None, USER_MASK, &user)), Ok(0));
    let rejected = [
        ("deny type", raw_ace(1, 0, None, USER_MASK, &user)),
        ("object ace type", raw_ace(5, 0, None, USER_MASK, &user)),
        ("object inherit", raw_ace(0, 0x01, None, USER_MASK, &user)),
        (
            "container inherit",
            raw_ace(0, 0x02, None, USER_MASK, &user),
        ),
        ("inherit only", raw_ace(0, 0x08, None, USER_MASK, &user)),
        ("inherited", raw_ace(0, 0x10, None, USER_MASK, &user)),
        ("other mask", raw_ace(0, 0, None, USER_MASK | 0x40, &user)),
        ("size too small", raw_ace(0, 0, Some(8), USER_MASK, &user)),
        (
            "size cuts the sid",
            raw_ace(0, 0, Some(20), USER_MASK, &user),
        ),
        (
            "trailing bytes after the sid",
            raw_ace(0, 0, Some(40), USER_MASK, &user),
        ),
        (
            "other sid",
            raw_ace(
                0,
                0,
                None,
                USER_MASK,
                &Sid::parse("S-1-5-21-1-2-3-1002").unwrap(),
            ),
        ),
        (
            "everyone",
            raw_ace(0, 0, None, USER_MASK, &Sid::parse("S-1-1-0").unwrap()),
        ),
    ];
    for (label, ace) in rejected {
        assert_eq!(check(ace), Err(SectionError::UnexpectedAcl), "{label}");
    }
    // Une entree attendue deja consommee ne peut pas servir deux fois.
    let mut ace = raw_ace(0, 0, None, USER_MASK, &user);
    assert_eq!(
        // SAFETY: ACE bien forme dans un tampon vivant.
        unsafe { match_ace(ace.as_mut_ptr().cast(), &expected, &[true]) },
        Err(SectionError::UnexpectedAcl)
    );
}

// ------------------------------------------- PC reel seulement (Tache 5, manuel)

/// A lancer a la main quand la vraie DLL (LocalService, Frame Server) a cree
/// sa section : `MCV_IPC_MANUAL_SECTION=<nom Global\MCV-v1-...>` puis
/// `cargo test -p mcv-ipc -- --ignored real_pc`. Le succes prouve, avec la
/// vraie chaine : proprietaire LocalService, DACL exacte, `READ_CONTROL`
/// present chez l'utilisateur (sinon l'ouverture echoue `Denied`), vue de
/// taille suffisante. Le refus d'un second compte Windows se verifie en
/// lancant le meme test depuis ce compte : `Denied` attendu.
#[test]
#[ignore = "exige la vraie DLL chargee par le Frame Server (Tache 5)"]
fn real_pc_global_section_created_by_local_service_is_accepted() {
    let name = std::env::var("MCV_IPC_MANUAL_SECTION").expect("MCV_IPC_MANUAL_SECTION");
    let me = current_user_sid().unwrap();
    let section = open_section_verified(&name, &me).unwrap();
    assert_eq!(section.words().len(), section_len() / 8);
}

// ------------------------------------- verrou d'ecrivain : objet etranger

fn lock_name(name: &str) -> String {
    writer_lock_name(Namespace::Local, name).unwrap()
}

/// Cree un mutex hostile sous le nom du verrou de `name`.
fn hostile_mutex(name: &str, descriptor: &str) -> OwnedHandle {
    let wide_name = wide(&lock_name(name));
    let handle = with_attributes(descriptor, |attributes| {
        // SAFETY: attributs valides, nom UTF-16 termine par NUL.
        unsafe { CreateMutexW(Some(attributes), false, PCWSTR(wide_name.as_ptr())) }
    })
    .unwrap()
    .unwrap();
    // SAFETY: poignee que `CreateMutexW` vient de rendre.
    unsafe { OwnedHandle::new(handle) }
}

#[test]
fn squatted_writer_lock_with_foreign_dacl_is_refused_not_busy() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    // Meme proprietaire, mais "Everyone" en plus : pas notre objet.
    let _squatter = hostile_mutex(
        &name,
        &format!("O:{me}D:P(A;;0x1F0001;;;{me})(A;;0x1F0001;;;WD)"),
    );
    let result = WriterLock::acquire(Namespace::Local, &name, &me);
    assert_eq!(result.err(), Some(SectionError::UnexpectedAcl));
    // DACL differente sans "Everyone" : masque reduit.
    let name = unique_name();
    let _squatter = hostile_mutex(&name, &format!("O:{me}D:P(A;;0x120001;;;{me})"));
    let result = WriterLock::acquire(Namespace::Local, &name, &me);
    assert!(
        matches!(
            result,
            Err(SectionError::UnexpectedAcl | SectionError::Denied)
        ),
        "{:?}",
        result.err()
    );
}

#[test]
fn squatted_writer_lock_with_foreign_owner_is_refused_not_busy() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    let _squatter = hostile_mutex(&name, &format!("O:{me}D:P(A;;0x1F0001;;;{me})"));
    // Le test ne peut pas fabriquer un autre proprietaire : on attend
    // LocalService, ce que l'objet du test n'est pas.
    let expected = Expected::new(LS, &[(&me, LOCK_MASK)]).unwrap();
    let sddl = format!("O:{me}D:P(A;;0x1F0001;;;{me})");
    let result = WriterLock::acquire_checked(Namespace::Local, &name, &sddl, &expected);
    assert_eq!(result.err(), Some(SectionError::WrongOwner));
}

#[test]
fn own_existing_writer_lock_is_still_reported_busy() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    let _first = WriterLock::acquire(Namespace::Local, &name, &me).unwrap();
    assert_eq!(
        WriterLock::acquire(Namespace::Local, &name, &me).err(),
        Some(SectionError::WriterBusy)
    );
}

// ------------------------------------------------------------- fix round 1

#[test]
fn writer_lock_is_session_local_even_for_a_global_section() {
    // Un compte non privilegie pourrait squatter un nom `Global\` : le verrou
    // n'y est donc jamais.
    let hex = "0123456789abcdef0123456789abcdef";
    let global = format!("Global\\MCV-v1-{hex}");
    assert_eq!(
        writer_lock_name(Namespace::Global, &global).unwrap(),
        format!("Local\\MCV-v1-{hex}-w")
    );
    assert!(!writer_lock_name(Namespace::Global, &global)
        .unwrap()
        .starts_with("Global"));
    assert_eq!(
        writer_lock_name(Namespace::Global, "Global\\x").err(),
        Some(SectionError::InvalidName)
    );
    // Un `Global\<nom>-w` pre-cree par un tiers n'a aucun effet sur le verrou.
    let me = me();
    let name = unique_name();
    let hex_part = name.strip_prefix("Local\\MCV-v1-").unwrap();
    let wide_name = wide(&format!("Global\\MCV-v1-{hex_part}-w"));
    let squat = with_attributes("D:P", |attributes| {
        // SAFETY: attributs valides, nom UTF-16 termine par NUL.
        unsafe { CreateMutexW(Some(attributes), false, PCWSTR(wide_name.as_ptr())) }
    })
    .unwrap();
    // La creation `Global\` peut etre refusee selon le jeton : seul compte
    // le resultat du verrou.
    // SAFETY: poignee rendue par `CreateMutexW` (si elle a reussi).
    let _squat = squat.ok().map(|h| unsafe { OwnedHandle::new(h) });
    assert!(WriterLock::acquire(Namespace::Local, &name, &me).is_ok());
}

#[test]
fn opened_handle_has_neither_write_dac_nor_write_owner() {
    use windows::Win32::Security::Authorization::SetSecurityInfo;
    use windows::Win32::Security::OWNER_SECURITY_INFORMATION;
    let _g = serial();
    let me = me();
    let name = unique_name();
    let expected = expected_for_test(&me);
    let _dll = create_in(
        Namespace::Local,
        &name,
        &production_like_sddl(&me),
        &expected,
    )
    .unwrap();
    let app = open_in(Namespace::Local, &name, &expected).unwrap();
    let owner = Sid::parse(&me).unwrap();
    // SAFETY: poignee valide detenue par `app` ; SID valide et vivant.
    let status = unsafe {
        SetSecurityInfo(
            app.raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(owner.psid()),
            None,
            None,
            None,
        )
    };
    assert_eq!(status.0, 5, "WRITE_OWNER ne doit pas etre accorde");
    let dacl_status = {
        use windows::Win32::Security::DACL_SECURITY_INFORMATION;
        // SAFETY: poignee valide ; DACL absente (None) : on ne teste que le droit.
        unsafe {
            SetSecurityInfo(
                app.raw_handle(),
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                None,
                None,
            )
        }
    };
    assert_eq!(dacl_status.0, 5, "WRITE_DAC ne doit pas etre accorde");
}

#[test]
fn a_real_object_with_another_owner_is_a_wrong_owner() {
    let _g = serial();
    let me = me();
    let name = unique_name();
    // Proprietaire "Administrators" : impossible sans jeton eleve (le noyau
    // refuse un proprietaire hors du jeton) ; le test ne s'applique alors pas.
    let descriptor = sddl("BA", &[(LS, SERVICE_MASK), (me.as_str(), USER_MASK)]);
    let Ok((planted, _)) = create_raw(Namespace::Local, &name, &descriptor, section_len()) else {
        return;
    };
    let result = open_in(Namespace::Local, &name, &expected_production_like(&me));
    assert_eq!(result.err(), Some(SectionError::WrongOwner));
    drop(planted);
}

//! Creation, ouverture verifiee et mapping de la section partagee.

use std::ffi::c_void;
use std::sync::atomic::AtomicU64;

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, SetLastError, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    AclSizeInformation, GetAce, GetAclInformation, GetLengthSid, IsValidSid, ACE_HEADER, ACL,
    ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualQuery,
    FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS,
    MEM_COMMIT, PAGE_READWRITE,
};
use windows::Win32::System::Threading::CreateMutexW;

use super::guard::{LocalPtr, OwnedHandle};
use super::sid::{current_user_sid, sid_equal, Sid};
use super::SectionError;
use crate::ids::SECTION_PREFIX;
use crate::layout::section_len;
use crate::policy::{section_sddl, validate_sid_string, SERVICE_MASK, USER_MASK};

/// LocalService : proprietaire attendu de toute section legitime.
const LOCAL_SERVICE_SID: &str = "S-1-5-19";
/// READ_CONTROL (lire proprietaire et DACL) | SECTION_MAP_READ | SECTION_MAP_WRITE :
/// inclus dans `USER_MASK`, jamais plus.
const OPEN_ACCESS: u32 = 0x0002_0000 | 0x4 | 0x2;
/// MUTEX_ALL_ACCESS, pour le verrou d'ecrivain (reserve a l'utilisateur).
const LOCK_MASK: u32 = 0x001F_0001;
/// ACCESS_ALLOWED_ACE_TYPE.
const ACE_TYPE_ALLOWED: u8 = 0;
/// Une DACL attendue contient au plus `MAX_ALLOWED_SIDS + 1` entrees ; au-dela
/// on ne parcourt meme pas.
const MAX_ACES: u32 = 16;
/// Taille de l'en-tete d'un ACE `ACCESS_ALLOWED` avant le SID (type, flags,
/// taille, masque).
const ACE_SID_OFFSET: usize = 8;
/// Plus petit SID possible (revision, nombre, autorite : 8 octets, sans
/// sous-autorite) : borne basse de la taille d'un ACE.
const MIN_SID_BYTES: usize = 8;

/// Espace de noms des objets. `Global\` seulement en production ; `Local\`
/// n'existe que dans les tests (la CI n'a ni Frame Server ni besoin de `Global\`).
#[derive(Clone, Copy)]
enum Namespace {
    Global,
    #[cfg(test)]
    Local,
}

impl Namespace {
    fn prefix(self) -> &'static str {
        match self {
            Self::Global => SECTION_PREFIX,
            #[cfg(test)]
            Self::Local => "Local\\MCV-v1-",
        }
    }
}

/// `prefixe + 32 hexa minuscules`, rien d'autre : aucun separateur de chemin,
/// aucun caractere non ASCII, aucun NUL.
fn validate_name(ns: Namespace, name: &str) -> Result<(), SectionError> {
    let rest = name
        .strip_prefix(ns.prefix())
        .ok_or(SectionError::InvalidName)?;
    let ok = rest.len() == 32 && rest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if ok {
        Ok(())
    } else {
        Err(SectionError::InvalidName)
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Proprietaire et DACL exacts d'une section legitime.
struct Expected {
    owner: Sid,
    aces: Vec<(Sid, u32)>,
}

impl Expected {
    /// Sans validation de politique : l'appelant a deja valide les SID.
    fn new(owner: &str, aces: &[(&str, u32)]) -> Result<Self, SectionError> {
        let mut parsed = Vec::with_capacity(aces.len());
        for (sid, mask) in aces {
            parsed.push((Sid::parse(sid)?, *mask));
        }
        Ok(Self {
            owner: Sid::parse(owner)?,
            aces: parsed,
        })
    }

    /// Proprietaire LocalService ; DACL = {LocalService : SERVICE_MASK} +
    /// {chaque SID utilisateur : USER_MASK}. Chaque SID passe
    /// `validate_sid_string`.
    fn production(user_sids: &[&str]) -> Result<Self, SectionError> {
        if user_sids.is_empty() || !user_sids.iter().all(|s| validate_sid_string(s)) {
            return Err(SectionError::InvalidSid);
        }
        let mut aces = vec![(LOCAL_SERVICE_SID, SERVICE_MASK)];
        aces.extend(user_sids.iter().map(|s| (*s, USER_MASK)));
        Self::new(LOCAL_SERVICE_SID, &aces)
    }
}

/// Vue mappee. Le slice rendu emprunte la vue : impossible de survivre au
/// demapping.
struct View {
    base: *mut c_void,
    words: usize,
}

// SAFETY: la vue est une plage d'adresses du process, valable depuis tous les
// threads tant que `View` existe ; son contenu n'est accede que par des
// `AtomicU64` (voir `words`), donc sans course de donnees.
unsafe impl Send for View {}
// SAFETY: idem ; `&View` ne donne qu'un `&[AtomicU64]`.
unsafe impl Sync for View {}

impl View {
    fn words(&self) -> &[AtomicU64] {
        // SAFETY: `base` est le debut d'une vue mappee, alignee sur 64 Kio
        // (alignement requis : 8), d'au moins `words * 8` octets lisibles et
        // inscriptibles (taille mesuree par `VirtualQuery` avant que `words`
        // ne soit renseigne), valide tant que `self` vit (demappee dans
        // `Drop`). `AtomicU64` a la meme representation que `u64` ; le slice
        // emprunte `self`.
        unsafe { std::slice::from_raw_parts(self.base.cast::<AtomicU64>(), self.words) }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: `base` est exactement l'adresse rendue par `MapViewOfFile`
        // pour cette vue, demappee ici une seule fois ; aucun slice emprunte
        // ne peut plus exister (ils empruntent `self`).
        let _ = unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.base }) };
    }
}

/// Section mappee (poignee + vue). Liberee et demappee au `Drop`.
pub struct Section {
    // Ordre des champs = ordre du `Drop` : la vue est demappee avant la
    // fermeture de la poignee.
    view: View,
    _handle: OwnedHandle,
    created: bool,
}

impl Section {
    /// Les `section_len() / 8` mots de la section, alignes sur une page.
    /// Jamais plus (le systeme arrondit la vue a la page, le surplus n'est pas
    /// expose).
    pub fn words(&self) -> &[AtomicU64] {
        self.view.words()
    }

    /// `true` si cet appel a cree l'objet ; `false` s'il existait deja (et a
    /// ete verifie a nous). Seul un createur appelle `SharedFrames::initialize`.
    pub fn was_created(&self) -> bool {
        self.created
    }

    #[cfg(test)]
    fn raw_handle(&self) -> HANDLE {
        self._handle.raw()
    }
}

/// Descripteur de securite depuis une chaine SDDL (`LocalFree` au `Drop`).
fn security_descriptor(sddl: &str) -> Result<LocalPtr, SectionError> {
    if sddl.contains('\0') {
        return Err(SectionError::InvalidSid);
    }
    let text = wide(sddl);
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `text` est une chaine UTF-16 terminee par NUL vivante pendant
    // l'appel ; `sd` est un pointeur de sortie valide ; revision SDDL 1.
    let result = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(text.as_ptr()),
            1,
            &mut sd,
            None,
        )
    };
    // SAFETY: descripteur alloue par la conversion (nul en cas d'echec), a
    // liberer par `LocalFree`, sans autre proprietaire.
    let guard = unsafe { LocalPtr::new(sd.0) };
    result.map_err(|e| SectionError::from_windows(&e))?;
    Ok(guard)
}

/// Construit les `SECURITY_ATTRIBUTES` (descripteur depuis `sddl`, poignee NON
/// heritable) et les passe a `f` ; le descripteur vit pendant l'appel.
fn with_attributes<T>(
    sddl: &str,
    f: impl FnOnce(&SECURITY_ATTRIBUTES) -> T,
) -> Result<T, SectionError> {
    let sd = security_descriptor(sddl)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.as_ptr(),
        bInheritHandle: BOOL(0),
    };
    Ok(f(&attributes))
}

/// Remet a zero le code d'erreur du thread : `ERROR_ALREADY_EXISTS` n'est lu
/// qu'apres un appel precede de ceci (la doc ne promet pas la remise a zero).
fn clear_last_error() {
    // SAFETY: ecriture du code d'erreur du thread courant, sans condition.
    unsafe { SetLastError(ERROR_SUCCESS) };
}

fn last_error() -> u32 {
    // SAFETY: lecture du code d'erreur du thread courant, sans condition.
    unsafe { GetLastError() }.0
}

/// Cree (ou ouvre, si elle existe) la section nommee avec ce descripteur.
/// Ne verifie rien et ne mappe rien : reserve aux appelants qui le font.
/// Rend la poignee et `true` si l'objet existait deja.
fn create_raw(
    ns: Namespace,
    name: &str,
    sddl: &str,
    size: usize,
) -> Result<(OwnedHandle, bool), SectionError> {
    validate_name(ns, name)?;
    let name = wide(name);
    let size = size as u64;
    let (result, already) = with_attributes(sddl, |attributes| {
        clear_last_error();
        // SAFETY: `INVALID_HANDLE_VALUE` demande une section adossee a la
        // pagefile ; `attributes` (descripteur valide, poignee non heritable)
        // et `name` (UTF-16 terminee par NUL, valide) vivent pendant l'appel.
        let result = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                Some(attributes),
                PAGE_READWRITE,
                (size >> 32) as u32,
                size as u32,
                PCWSTR(name.as_ptr()),
            )
        };
        // Lu immediatement : ERROR_ALREADY_EXISTS accompagne un succes.
        (result, last_error() == ERROR_ALREADY_EXISTS.0)
    })?;
    let handle = result.map_err(|e| SectionError::from_windows(&e))?;
    // SAFETY: poignee que `CreateFileMappingW` vient de rendre.
    Ok((unsafe { OwnedHandle::new(handle) }, already))
}

/// Verifie, sur la poignee, que le proprietaire et la DACL sont exactement
/// ceux attendus. Aucune lecture de la vue.
fn verify_handle(handle: HANDLE, expected: &Expected) -> Result<(), SectionError> {
    let mut owner = PSID::default();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `handle` est une poignee de section valide ouverte avec
    // READ_CONTROL ; les pointeurs de sortie sont valides. `owner` et `dacl`
    // pointent dans le descripteur `sd`, a liberer par `LocalFree` (garde
    // juste apres) et qui vit jusqu'a la fin de la fonction.
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut sd),
        )
    };
    // SAFETY: descripteur alloue par `GetSecurityInfo` (nul en cas d'echec),
    // a liberer par `LocalFree`, sans autre proprietaire.
    let _sd = unsafe { LocalPtr::new(sd.0) };
    if status != ERROR_SUCCESS {
        return Err(SectionError::from_win32(status.0));
    }
    // SAFETY: `owner` pointe dans `sd` (vivant) ; le SID attendu vient de
    // `Sid::parse`, vivant.
    if owner.0.is_null() || !unsafe { sid_equal(owner, expected.owner.psid()) } {
        return Err(SectionError::WrongOwner);
    }
    // DACL nulle = acces total pour tous : refus.
    if dacl.is_null() {
        return Err(SectionError::UnexpectedAcl);
    }
    // SAFETY: `dacl` est non nulle, rendue par `GetSecurityInfo`, et vit
    // autant que `sd` (garde `_sd`, jusqu'a la fin de cette fonction).
    unsafe { verify_dacl(dacl, &expected.aces) }
}

/// # Safety
/// `dacl` doit pointer sur une ACL valide et vivante (rendue par le noyau).
unsafe fn verify_dacl(dacl: *mut ACL, expected: &[(Sid, u32)]) -> Result<(), SectionError> {
    let mut info = ACL_SIZE_INFORMATION::default();
    // SAFETY: `dacl` est une ACL valide rendue par `GetSecurityInfo` (vivante
    // tant que son descripteur l'est) ; `info` est une structure de sortie de
    // la taille annoncee, pour la classe `AclSizeInformation`.
    unsafe {
        GetAclInformation(
            dacl,
            std::ptr::addr_of_mut!(info).cast::<c_void>(),
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    }
    .map_err(|_| SectionError::UnexpectedAcl)?;
    if info.AceCount as usize != expected.len() || info.AceCount > MAX_ACES {
        return Err(SectionError::UnexpectedAcl);
    }
    let mut matched = vec![false; expected.len()];
    for index in 0..info.AceCount {
        let mut ace: *mut c_void = std::ptr::null_mut();
        // SAFETY: `dacl` est valide et `index < AceCount` ; `ace` est un
        // pointeur de sortie valide ; l'ACE pointe dans `dacl`.
        unsafe { GetAce(dacl, index, &mut ace) }.map_err(|_| SectionError::UnexpectedAcl)?;
        if ace.is_null() {
            return Err(SectionError::UnexpectedAcl);
        }
        // SAFETY: `ace` vient de `GetAce` sur une ACL valide (precondition) :
        // il pointe sur un ACE entierement contenu dans cette ACL.
        let slot = unsafe { match_ace(ace, expected, &matched) }?;
        if let Some(flag) = matched.get_mut(slot) {
            *flag = true;
        }
    }
    // Chaque entree attendue doit avoir ete rencontree exactement une fois.
    if matched.iter().all(|seen| *seen) {
        Ok(())
    } else {
        Err(SectionError::UnexpectedAcl)
    }
}

/// Un ACE doit etre un ACCESS_ALLOWED sans drapeau (ni heritage, ni
/// "herite"), de taille coherente, avec un SID valide egal a une entree
/// attendue non encore consommee, et le masque EXACT attendu. Taille d'ACE
/// exactement `8 + longueur du SID` (aucun octet en trop).
///
/// # Safety
/// `ace` doit pointer sur un ACE d'une ACL valide, vivante, dont la taille
/// declaree est entierement lisible.
unsafe fn match_ace(
    ace: *mut c_void,
    expected: &[(Sid, u32)],
    matched: &[bool],
) -> Result<usize, SectionError> {
    // SAFETY: `ace` pointe sur un ACE d'une ACL valide, donc au moins un
    // `ACE_HEADER` (4 octets) lisible ; lecture non alignee par prudence.
    let header = unsafe { ace.cast::<ACE_HEADER>().read_unaligned() };
    if header.AceType != ACE_TYPE_ALLOWED || header.AceFlags != 0 {
        return Err(SectionError::UnexpectedAcl);
    }
    let ace_size = usize::from(header.AceSize);
    if ace_size < ACE_SID_OFFSET + MIN_SID_BYTES {
        return Err(SectionError::UnexpectedAcl);
    }
    // Un ACE_ALLOWED d'au moins 16 octets : masque a +4, SID a +8.
    let mask_ptr = ace.cast::<u8>().wrapping_add(4).cast::<u32>();
    // SAFETY: l'ACE fait au moins 16 octets (verifie) ; le masque occupe les
    // octets 4 a 7 ; lecture non alignee.
    let mask = unsafe { mask_ptr.read_unaligned() };
    let sid = PSID(
        ace.cast::<u8>()
            .wrapping_add(ACE_SID_OFFSET)
            .cast::<c_void>(),
    );
    // SAFETY: au moins 8 octets de SID sont lisibles (verifie) ; `GetLengthSid`
    // ne lit que la revision et le nombre de sous-autorites (octets 0 et 1).
    let sid_len = unsafe { GetLengthSid(sid) } as usize;
    if sid_len < MIN_SID_BYTES || ACE_SID_OFFSET + sid_len != ace_size {
        return Err(SectionError::UnexpectedAcl);
    }
    // SAFETY: le SID tient entierement dans l'ACE (verifie ci-dessus).
    if !unsafe { IsValidSid(sid) }.as_bool() {
        return Err(SectionError::UnexpectedAcl);
    }
    for (slot, (want_sid, want_mask)) in expected.iter().enumerate() {
        let taken = matched.get(slot).copied().unwrap_or(true);
        // SAFETY: `sid` est valide (`IsValidSid`) et contenu dans l'ACE ; le
        // SID attendu vient de `Sid::parse`.
        if !taken && unsafe { sid_equal(sid, want_sid.psid()) } {
            return if mask == *want_mask {
                Ok(slot)
            } else {
                Err(SectionError::UnexpectedAcl)
            };
        }
    }
    Err(SectionError::UnexpectedAcl)
}

/// Mappe la poignee (deja verifiee) puis verifie que la taille reelle couvre
/// `section_len()`.
fn map_checked(handle: OwnedHandle, created: bool) -> Result<Section, SectionError> {
    // SAFETY: `handle` est une poignee de section valide ; plage entiere
    // (decalage 0, longueur 0) ; acces lecture + ecriture, couverts par les
    // droits obtenus a l'ouverture.
    let view = unsafe { MapViewOfFile(handle.raw(), FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, 0) };
    if view.Value.is_null() {
        return Err(SectionError::from_win32(last_error()));
    }
    // Cree maintenant : `Drop` demappe la vue sur toute sortie anticipee.
    // `words == 0` tant que la taille n'est pas verifiee : aucun slice utile.
    let mut mapped = View {
        base: view.Value,
        words: 0,
    };
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: `mapped.base` est l'adresse d'une vue qu'on vient de mapper ;
    // `info` est une structure de sortie de la taille annoncee. N'accede pas
    // au contenu de la vue.
    let written = unsafe {
        VirtualQuery(
            Some(mapped.base.cast_const()),
            &mut info,
            std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    if written == 0 {
        return Err(SectionError::from_win32(last_error()));
    }
    if info.RegionSize < section_len() {
        return Err(SectionError::TooSmall);
    }
    // Defense en profondeur : pages validees et en lecture-ecriture (une
    // section partiellement reservee ferait planter l'app au lieu d'echouer).
    if info.State != MEM_COMMIT || info.Protect != PAGE_READWRITE {
        return Err(SectionError::BadData);
    }
    // Longueur exposee = celle du protocole, jamais l'arrondi a la page.
    mapped.words = section_len() / 8;
    Ok(Section {
        view: mapped,
        _handle: handle,
        created,
    })
}

/// Cree ou ouvre (dans `ns`), verifie puis mappe.
fn create_in(
    ns: Namespace,
    name: &str,
    sddl: &str,
    expected: &Expected,
) -> Result<Section, SectionError> {
    let (handle, already) = create_raw(ns, name, sddl, section_len())?;
    // Meme si on vient de la creer : verification de bout en bout, et seule
    // garantie quand l'objet existait deja (le descripteur passe est alors
    // ignore par le systeme).
    verify_handle(handle.raw(), expected)?;
    map_checked(handle, !already)
}

/// Ouvre l'objet existant, verifie proprietaire et DACL, puis mappe.
fn open_in(ns: Namespace, name: &str, expected: &Expected) -> Result<Section, SectionError> {
    validate_name(ns, name)?;
    let name = wide(name);
    // SAFETY: `name` est une chaine UTF-16 terminee par NUL, valide, vivante
    // pendant l'appel ; poignee non heritable ; la poignee rendue est reprise
    // par `OwnedHandle`.
    let handle = unsafe { OpenFileMappingW(OPEN_ACCESS, false, PCWSTR(name.as_ptr())) }
        .map_err(|e| SectionError::from_windows(&e))?;
    // SAFETY: poignee que `OpenFileMappingW` vient de rendre.
    let handle = unsafe { OwnedHandle::new(handle) };
    verify_handle(handle.raw(), expected)?;
    map_checked(handle, false)
}

/// Cote DLL (LocalService) : cree la section `Global\` avec la DACL
/// `O:LSD:P` + LocalService + `allowed_sids`, ou rouvre une section existante
/// si (et seulement si) son proprietaire et sa DACL sont exactement ceux-la.
/// `Section::was_created()` dit si l'appelant doit initialiser. Un createur
/// dont l'initialisation a echoue cree une NOUVELLE section (nouveau nonce)
/// plutot que de reessayer sur celle-ci.
pub fn create_section(name: &str, allowed_sids: &[&str]) -> Result<Section, SectionError> {
    let sddl = section_sddl(allowed_sids).map_err(|_| SectionError::InvalidSid)?;
    let expected = Expected::production(allowed_sids)?;
    create_in(Namespace::Global, name, &sddl, &expected)
}

/// Cote app : ouvre, puis verifie AVANT tout acces a la vue : proprietaire ==
/// LocalService, DACL == exactement {LocalService : SERVICE_MASK, `user_sid` :
/// USER_MASK}, taille >= `section_len()`. Echec ferme pour tout ecart.
pub fn open_section_verified(name: &str, user_sid: &str) -> Result<Section, SectionError> {
    let expected = Expected::production(&[user_sid])?;
    open_in(Namespace::Global, name, &expected)
}

/// Nom du verrou d'ecrivain pour une section : TOUJOURS dans l'espace de
/// noms de la session (`Local\\`), jamais `Global\\`. Un compte non privilegie
/// peut creer un mutex `Global\\` portant le nom (deterministe) du verrou d'un
/// autre utilisateur et le tenir ouvert : deni de service inter-utilisateurs.
/// En `Local\\`, un autre compte d'une AUTRE session n'atteint pas l'objet ;
/// limites connues : (1) une instance d'ecrivain par session et non par
/// machine (deux sessions du meme utilisateur peuvent ecrire en meme temps) ;
/// (2) un autre compte lance dans la MEME session (`runas`) peut encore
/// squatter le nom : deni de service seulement, jamais d'acces a la section.
fn writer_lock_name(ns: Namespace, name: &str) -> Result<String, SectionError> {
    validate_name(ns, name)?;
    let hex = name
        .strip_prefix(ns.prefix())
        .ok_or(SectionError::InvalidName)?;
    Ok(format!("Local\\MCV-v1-{hex}-w"))
}

/// Verrou d'ecrivain unique : un mutex nomme (`Local\\MCV-v1-<hash>-w`), cree
/// par l'ecrivain avec une DACL reservee a son utilisateur. On ne l'acquiert
/// pas : c'est son EXISTENCE qui marque l'ecrivain, il disparait avec le
/// dernier handle, donc avec le processus (crash compris), sans abandon ni
/// thread proprietaire. Un second createur voit `ERROR_ALREADY_EXISTS`, ce
/// qui n'est cru qu'apres verification du proprietaire et de la DACL de
/// l'objet existant.
struct WriterLock {
    _handle: OwnedHandle,
}

impl WriterLock {
    fn acquire(ns: Namespace, name: &str, user_sid: &str) -> Result<Self, SectionError> {
        validate_name(ns, name)?;
        // Le SID vient du jeton du processus (chiffres et tirets) ; on le
        // revalide quand meme avant de l'inserer dans du SDDL.
        if user_sid.is_empty()
            || !user_sid
                .bytes()
                .all(|b| b == b'S' || b == b'-' || b.is_ascii_digit())
        {
            return Err(SectionError::InvalidSid);
        }
        let sddl = format!("O:{user_sid}D:P(A;;{LOCK_MASK:#X};;;{user_sid})");
        let expected = Expected::new(user_sid, &[(user_sid, LOCK_MASK)])?;
        Self::acquire_checked(ns, name, &sddl, &expected)
    }

    /// Cree ou ouvre le mutex, puis verifie TOUJOURS proprietaire et DACL
    /// exacts (comme pour la section) AVANT de conclure : `ERROR_ALREADY_EXISTS`
    /// seul ne prouve rien (un tiers a pu creer le nom en premier). Un objet
    /// etranger donne `WrongOwner`/`UnexpectedAcl`/`Denied`, jamais `WriterBusy`.
    fn acquire_checked(
        ns: Namespace,
        name: &str,
        sddl: &str,
        expected: &Expected,
    ) -> Result<Self, SectionError> {
        let lock_name = wide(&writer_lock_name(ns, name)?);
        let (result, already) = with_attributes(sddl, |attributes| {
            clear_last_error();
            // SAFETY: `attributes` (descripteur valide, poignee non heritable)
            // et `lock_name` (UTF-16 terminee par NUL) vivent pendant l'appel ;
            // pas de propriete initiale.
            let result =
                unsafe { CreateMutexW(Some(attributes), false, PCWSTR(lock_name.as_ptr())) };
            (result, last_error() == ERROR_ALREADY_EXISTS.0)
        })?;
        let handle = result.map_err(|e| SectionError::from_windows(&e))?;
        // SAFETY: poignee que `CreateMutexW` vient de rendre.
        let handle = unsafe { OwnedHandle::new(handle) };
        verify_handle(handle.raw(), expected)?;
        if already {
            // `handle` est ferme ici : on n'a rien acquis, l'autre ecrivain garde le sien.
            return Err(SectionError::WriterBusy);
        }
        Ok(Self { _handle: handle })
    }
}

/// Section ouverte par l'unique ecrivain : tient le verrou aussi longtemps
/// que la section.
pub struct WriterSection {
    // Ordre = ordre du `Drop` : la vue d'abord, le verrou ensuite.
    section: Section,
    _lock: WriterLock,
}

impl WriterSection {
    pub fn section(&self) -> &Section {
        &self.section
    }

    pub fn words(&self) -> &[AtomicU64] {
        self.section.words()
    }
}

/// Cote app : comme `open_section_verified`, apres avoir pris le verrou
/// d'ecrivain unique (`WriterBusy` si une autre instance ecrit deja ;
/// transitoire apres un plantage : reessayer).
/// `user_sid` doit etre celui du processus courant (`InvalidSid` sinon).
pub fn open_section_for_writing(name: &str, user_sid: &str) -> Result<WriterSection, SectionError> {
    let expected = Expected::production(&[user_sid])?;
    if current_user_sid()? != user_sid {
        return Err(SectionError::InvalidSid);
    }
    open_for_writing_in(Namespace::Global, name, user_sid, &expected)
}

fn open_for_writing_in(
    ns: Namespace,
    name: &str,
    user_sid: &str,
    expected: &Expected,
) -> Result<WriterSection, SectionError> {
    let lock = WriterLock::acquire(ns, name, user_sid)?;
    let section = open_in(ns, name, expected)?;
    Ok(WriterSection {
        section,
        _lock: lock,
    })
}

#[cfg(test)]
mod tests;

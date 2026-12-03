//! Resolution du skin a afficher : fichier local, cache, reseau, puis skin par defaut.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::settings::{is_safe_local_path, Settings};
use mcv_skin::{
    decode_skin_png, fallback_skin, fetch_by_username, validate_username, HttpGet, Skin, SkinCache,
    SkinError, UreqClient, MAX_SKIN_BYTES,
};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinSource {
    File,
    Network,
    Cache,
    Fallback,
}

/// Message du thread de chargement vers l'interface.
#[derive(Debug)]
pub enum SkinMessage {
    /// Un skin est pret a etre affiche.
    Resolved(ResolvedSkin),
    /// Le fichier choisi par l'utilisateur est inutilisable : rien ne change.
    FileRejected(&'static str),
}

#[derive(Debug)]
pub struct ResolvedSkin {
    pub skin: Skin,
    pub source: SkinSource,
    /// Message court et lisible, sans chemin ni detail technique.
    pub warning: Option<String>,
}

/// Lit un fichier choisi par l'utilisateur en bornant sa taille avant de le
/// lire : seuls les fichiers ordinaires de `max_bytes` octets au plus sont acceptes.
pub(crate) fn read_file_limited(path: &Path, max_bytes: usize) -> Result<Vec<u8>, SkinError> {
    let io_err = |e: std::io::Error| SkinError::Io(e.to_string());
    // Ouverture d'abord, puis controle sur le handle : pas d'ecart entre test et usage.
    let file = File::open(path).map_err(io_err)?;
    let meta = file.metadata().map_err(io_err)?;
    if !meta.is_file() {
        return Err(SkinError::Io("not a regular file".to_string()));
    }
    if meta.len() > max_bytes as u64 {
        return Err(SkinError::TooLarge);
    }
    // Le fichier a pu grossir depuis le test ci-dessus : la lecture est bornee aussi.
    let mut buf = Vec::new();
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(io_err)?;
    if buf.len() > max_bytes {
        return Err(SkinError::TooLarge);
    }
    Ok(buf)
}

// Avertissements du chargeur (francais) ; leur traduction est dans `i18n`.
const W_FILE_INVALID: &str = "Fichier de skin invalide";
const W_FILE_TOO_LARGE: &str = "Fichier de skin trop volumineux";
const W_FILE_UNREADABLE: &str = "Fichier de skin illisible";
const W_USERNAME_INVALID: &str = "Pseudo invalide";
const W_PLAYER_NOT_FOUND: &str = "Joueur introuvable";
const W_OFFLINE: &str = "Skin introuvable hors ligne";
const W_MOJANG_UNEXPECTED: &str = "Réponse inattendue de Mojang";

/// Tous les avertissements que ce module peut produire (teste contre `i18n`).
#[cfg(test)]
pub(crate) const ALL_WARNINGS: &[&str] = &[
    W_FILE_INVALID,
    W_FILE_TOO_LARGE,
    W_FILE_UNREADABLE,
    W_USERNAME_INVALID,
    W_PLAYER_NOT_FOUND,
    W_OFFLINE,
    W_MOJANG_UNEXPECTED,
];

/// Valide et charge un fichier de skin, sans jamais toucher au cache ni au
/// reseau. L'erreur est un avertissement court, sans chemin.
pub fn load_skin_file_only(path: &Path) -> Result<Skin, &'static str> {
    // Avant tout acces disque : refuse UNC (fuite NTLM), peripheriques et tubes.
    if !is_safe_local_path(path) {
        return Err(W_FILE_INVALID);
    }
    let bytes = read_file_limited(path, MAX_SKIN_BYTES).map_err(|e| match e {
        SkinError::TooLarge => W_FILE_TOO_LARGE,
        _ => W_FILE_UNREADABLE,
    })?;
    decode_skin_png(&bytes, None).map_err(|_| W_FILE_INVALID)
}

fn network_warning(error: &SkinError) -> &'static str {
    match error {
        SkinError::InvalidUsername => W_USERNAME_INVALID,
        SkinError::NotFound => W_PLAYER_NOT_FOUND,
        SkinError::Network(_) => W_OFFLINE,
        _ => W_MOJANG_UNEXPECTED,
    }
}

fn join_warnings(first: Option<String>, second: &str) -> String {
    match first {
        Some(first) => format!("{first} - {second}"),
        None => second.to_string(),
    }
}

/// Fichier choisi par l'utilisateur dans le dialogue : ce fichier seul, sans
/// repli sur le cache ni le reseau. En cas d'erreur, l'appelant garde le skin
/// affiche et les reglages inchanges. (Le repli sur le cache et le reseau
/// n'existe qu'au demarrage, dans `resolve_skin`.)
pub fn resolve_picked_file(path: &Path) -> Result<ResolvedSkin, &'static str> {
    load_skin_file_only(path).map(|skin| ResolvedSkin {
        skin,
        source: SkinSource::File,
        warning: None,
    })
}

/// Fichier local, puis cache, puis reseau (mis en cache), puis skin par defaut.
/// Ne panique pas et ne renvoie pas d'erreur : un probleme devient un `warning`.
/// Sans cache (`None`), rien n'est lu ni ecrit sur disque en dehors du fichier choisi.
pub fn resolve_skin(
    settings: &Settings,
    http: &dyn HttpGet,
    cache: Option<&SkinCache>,
) -> ResolvedSkin {
    let mut warning = None;
    if let Some(path) = &settings.skin_file {
        match load_skin_file_only(path) {
            Ok(skin) => {
                return ResolvedSkin {
                    skin,
                    source: SkinSource::File,
                    warning: None,
                }
            }
            Err(message) => warning = Some(message.to_string()),
        }
    }

    let name = settings.skin_username.as_str();
    let fail = |warning: Option<String>, message: &str| ResolvedSkin {
        skin: fallback_skin(),
        source: SkinSource::Fallback,
        warning: Some(join_warnings(warning, message)),
    };
    if validate_username(name).is_err() {
        return fail(warning, W_USERNAME_INVALID);
    }

    if let Some(skin) = cache.and_then(|c| c.load(name)) {
        return ResolvedSkin {
            skin,
            source: SkinSource::Cache,
            warning,
        };
    }

    match fetch_by_username(http, name) {
        Ok((skin, png)) => {
            // Un echec d'ecriture du cache n'empeche pas d'afficher le skin.
            if let Some(cache) = cache {
                let _ = cache.store(name, &png, skin.model);
            }
            ResolvedSkin {
                skin,
                source: SkinSource::Network,
                warning,
            }
        }
        Err(error) => fail(warning, network_warning(&error)),
    }
}

/// Interroge le reseau pour un joueur deja affiche depuis le cache. Renvoie le
/// nouveau skin (et le met en cache) s'il differe de `current`, sinon `None`.
pub(crate) fn refresh_from_network(
    http: &dyn HttpGet,
    cache: Option<&SkinCache>,
    name: &str,
    current: &Skin,
) -> Option<Skin> {
    let (skin, png) = fetch_by_username(http, name).ok()?;
    if skin == *current {
        return None;
    }
    if let Some(cache) = cache {
        let _ = cache.store(name, &png, skin.model);
    }
    Some(skin)
}

/// Resout le skin dans un thread. Le premier message est le resultat de
/// `resolve_skin`. Si celui-ci vient du cache, un second message suit quand le
/// reseau fournit un skin different. Le thread s'arrete si le recepteur est ferme.
pub fn spawn_resolve(settings: Settings, ctx: egui::Context) -> Receiver<SkinMessage> {
    let (tx, rx) = mpsc::channel();
    // Si le thread ne peut pas demarrer, le recepteur est deconnecte : l'appelant
    // garde le skin affiche.
    let _ = std::thread::Builder::new()
        .name("skin-resolve".to_string())
        .spawn(move || {
            let http = UreqClient::default();
            // Sans dossier de donnees utilisateur : pas de cache (aucune ecriture
            // en dehors des dossiers documentes).
            let cache = SkinCache::default_dir().map(SkinCache::new);
            run_resolve(&settings, &http, cache.as_ref(), &mut |resolved| {
                let sent = tx.send(SkinMessage::Resolved(resolved)).is_ok();
                if sent {
                    ctx.request_repaint();
                }
                sent
            });
        });
    rx
}

/// Message pour un fichier choisi dans le dialogue (aucun acces au reseau ni au cache).
pub(crate) fn picked_file_message(path: &Path) -> SkinMessage {
    match resolve_picked_file(path) {
        Ok(resolved) => SkinMessage::Resolved(resolved),
        Err(warning) => SkinMessage::FileRejected(warning),
    }
}

/// Charge un fichier choisi par l'utilisateur dans un thread : ce fichier seul,
/// sans repli. Si le thread ne demarre pas, le canal est deconnecte.
pub fn spawn_load_file(path: PathBuf, ctx: egui::Context) -> Receiver<SkinMessage> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("skin-file-load".to_string())
        .spawn(move || {
            let _ = tx.send(picked_file_message(&path));
            ctx.request_repaint();
        });
    rx
}

/// Corps du thread, sans reseau ni canal en dur. `send` renvoie `false` quand le
/// recepteur a disparu : plus aucun appel reseau n'est alors fait.
fn run_resolve(
    settings: &Settings,
    http: &dyn HttpGet,
    cache: Option<&SkinCache>,
    send: &mut dyn FnMut(ResolvedSkin) -> bool,
) {
    let first = resolve_skin(settings, http, cache);
    let cached =
        (first.source == SkinSource::Cache).then(|| (first.skin.clone(), first.warning.clone()));
    if !send(first) {
        return;
    }
    let Some((current, warning)) = cached else {
        return;
    };
    let name = settings.skin_username.as_str();
    if let Some(skin) = refresh_from_network(http, cache, name, &current) {
        send(ResolvedSkin {
            skin,
            source: SkinSource::Network,
            warning,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use mcv_skin::SkinModel;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::io::Cursor;

    const UUID: &str = "0123456789abcdef0123456789abcdef";
    const HASH: &str = "abcdef0123456789";
    const PROFILE_URL: &str = "https://api.mojang.com/users/profiles/minecraft/Izouku";
    const SESSION_URL: &str =
        "https://sessionserver.mojang.com/session/minecraft/profile/0123456789abcdef0123456789abcdef";
    const TEXTURE_URL: &str = "https://textures.minecraft.net/texture/abcdef0123456789";

    enum Reply {
        Body(Vec<u8>),
        Net(&'static str),
    }

    /// Faux client HTTP : repond selon l'URL, memorise les appels.
    #[derive(Default)]
    struct FakeHttp {
        replies: HashMap<String, Reply>,
        calls: RefCell<Vec<String>>,
    }

    impl FakeHttp {
        fn with(mut self, url: &str, reply: Reply) -> Self {
            self.replies.insert(url.to_string(), reply);
            self
        }
        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    impl HttpGet for FakeHttp {
        fn get(&self, url: &str) -> Result<Option<Vec<u8>>, SkinError> {
            self.calls.borrow_mut().push(url.to_string());
            match self.replies.get(url) {
                Some(Reply::Body(b)) => Ok(Some(b.clone())),
                Some(Reply::Net(m)) => Err(SkinError::Network((*m).to_string())),
                None => Ok(None),
            }
        }
    }

    fn png_sized(w: u32, h: u32, pixel: [u8; 4]) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba(pixel));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn skin_png(pixel: [u8; 4]) -> Vec<u8> {
        png_sized(64, 64, pixel)
    }

    /// Serveur Mojang factice complet qui sert `png` pour "Izouku".
    fn mojang_serving(png: Vec<u8>) -> FakeHttp {
        let profile = format!(r#"{{"id":"{UUID}","name":"Izouku"}}"#).into_bytes();
        let textures = format!(
            r#"{{"textures":{{"SKIN":{{"url":"http://textures.minecraft.net/texture/{HASH}"}}}}}}"#
        );
        let value = STANDARD.encode(textures);
        let session =
            format!(r#"{{"id":"{UUID}","properties":[{{"name":"textures","value":"{value}"}}]}}"#)
                .into_bytes();
        FakeHttp::default()
            .with(PROFILE_URL, Reply::Body(profile))
            .with(SESSION_URL, Reply::Body(session))
            .with(TEXTURE_URL, Reply::Body(png))
    }

    fn decoded(png: &[u8]) -> Skin {
        decode_skin_png(png, Some(SkinModel::Classic)).unwrap()
    }

    fn temp_cache() -> (tempfile::TempDir, SkinCache) {
        let dir = tempfile::tempdir().unwrap();
        let cache = SkinCache::new(dir.path().join("skins"));
        (dir, cache)
    }

    #[test]
    fn file_wins_over_username() {
        let (dir, cache) = temp_cache();
        let file_png = skin_png([200, 10, 10, 255]);
        let path = dir.path().join("mon_skin.png");
        std::fs::write(&path, &file_png).unwrap();
        let http = mojang_serving(skin_png([1, 2, 3, 255]));
        let settings = Settings {
            skin_file: Some(path),
            ..Settings::default()
        };
        let r = resolve_skin(&settings, &http, Some(&cache));
        assert_eq!(r.source, SkinSource::File);
        assert_eq!(r.warning, None);
        assert_eq!(r.skin, decode_skin_png(&file_png, None).unwrap());
        assert!(http.calls().is_empty());
        assert!(cache.load("Izouku").is_none());
    }

    #[test]
    fn invalid_file_falls_through_with_warning() {
        let (dir, cache) = temp_cache();
        let path = dir.path().join("trop_grand.png");
        std::fs::write(&path, png_sized(128, 128, [9, 9, 9, 255])).unwrap();
        let net_png = skin_png([1, 2, 3, 255]);
        let http = mojang_serving(net_png.clone());
        let settings = Settings {
            skin_file: Some(path),
            ..Settings::default()
        };
        let r = resolve_skin(&settings, &http, Some(&cache));
        assert_eq!(r.source, SkinSource::Network);
        assert_eq!(r.skin, decoded(&net_png));
        let w = r.warning.expect("un avertissement est attendu");
        assert!(!w.is_empty());
        // Aucun chemin de fichier dans le message.
        assert!(!w.contains("trop_grand"));
    }

    #[test]
    fn invalid_file_falls_through_to_cache() {
        let (dir, cache) = temp_cache();
        let cached = skin_png([5, 6, 7, 255]);
        cache.store("Izouku", &cached, SkinModel::Classic).unwrap();
        let path = dir.path().join("pas_un_png.png");
        std::fs::write(&path, b"ceci n'est pas un png").unwrap();
        let http = FakeHttp::default();
        let settings = Settings {
            skin_file: Some(path),
            ..Settings::default()
        };
        let r = resolve_skin(&settings, &http, Some(&cache));
        assert_eq!(r.source, SkinSource::Cache);
        assert!(r.warning.is_some());
        assert!(http.calls().is_empty());
    }

    #[test]
    fn missing_or_directory_file_falls_through_with_warning() {
        let (dir, cache) = temp_cache();
        for path in [dir.path().join("absent.png"), dir.path().to_path_buf()] {
            let http = mojang_serving(skin_png([1, 2, 3, 255]));
            let settings = Settings {
                skin_file: Some(path),
                ..Settings::default()
            };
            let r = resolve_skin(&settings, &http, Some(&cache));
            assert_ne!(r.source, SkinSource::File);
            assert!(r.warning.is_some());
        }
    }

    #[test]
    fn oversized_file_is_refused() {
        let (dir, cache) = temp_cache();
        let path = dir.path().join("enorme.png");
        std::fs::write(&path, vec![0u8; MAX_SKIN_BYTES + 1]).unwrap();
        assert!(matches!(
            read_file_limited(&path, MAX_SKIN_BYTES),
            Err(SkinError::TooLarge)
        ));
        let settings = Settings {
            skin_file: Some(path),
            ..Settings::default()
        };
        let r = resolve_skin(&settings, &FakeHttp::default(), Some(&cache));
        assert_eq!(r.source, SkinSource::Fallback);
        assert!(r.warning.is_some());
    }

    #[test]
    fn read_file_limited_accepts_file_at_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pile.bin");
        std::fs::write(&path, vec![1u8; 100]).unwrap();
        assert_eq!(read_file_limited(&path, 100).unwrap().len(), 100);
        assert!(matches!(
            read_file_limited(&path, 99),
            Err(SkinError::TooLarge)
        ));
        assert!(matches!(
            read_file_limited(dir.path(), 100),
            Err(SkinError::Io(_))
        ));
    }

    #[test]
    fn cache_hit_makes_no_request() {
        let (_dir, cache) = temp_cache();
        let cached = skin_png([5, 6, 7, 255]);
        cache.store("Izouku", &cached, SkinModel::Classic).unwrap();
        let http = FakeHttp::default();
        let r = resolve_skin(&Settings::default(), &http, Some(&cache));
        assert_eq!(r.source, SkinSource::Cache);
        assert_eq!(r.warning, None);
        assert_eq!(r.skin, decoded(&cached));
        assert!(http.calls().is_empty());
    }

    #[test]
    fn network_result_is_cached() {
        let (_dir, cache) = temp_cache();
        let net_png = skin_png([11, 22, 33, 255]);
        let http = mojang_serving(net_png.clone());
        let r = resolve_skin(&Settings::default(), &http, Some(&cache));
        assert_eq!(r.source, SkinSource::Network);
        assert_eq!(r.warning, None);
        assert_eq!(r.skin, decoded(&net_png));
        assert_eq!(cache.load("Izouku"), Some(decoded(&net_png)));
    }

    #[test]
    fn resolve_skin_falls_back_when_offline_and_cache_empty() {
        let (_dir, cache) = temp_cache();
        let http = FakeHttp::default().with(PROFILE_URL, Reply::Net("offline"));
        let r = resolve_skin(&Settings::default(), &http, Some(&cache));
        assert_eq!(r.source, SkinSource::Fallback);
        assert_eq!(r.skin, fallback_skin());
        let w = r.warning.expect("un avertissement est attendu");
        // Pas de detail technique brut dans le message.
        assert!(!w.contains("offline"));
    }

    #[test]
    fn unknown_user_falls_back_with_warning() {
        let (_dir, cache) = temp_cache();
        let http = FakeHttp::default();
        let r = resolve_skin(&Settings::default(), &http, Some(&cache));
        assert_eq!(r.source, SkinSource::Fallback);
        assert_eq!(r.skin, fallback_skin());
        assert!(r.warning.is_some());
    }

    #[test]
    fn invalid_username_falls_back_without_request() {
        let (_dir, cache) = temp_cache();
        let http = FakeHttp::default();
        let settings = Settings {
            skin_username: "../x".to_string(),
            ..Settings::default()
        };
        let r = resolve_skin(&settings, &http, Some(&cache));
        assert_eq!(r.source, SkinSource::Fallback);
        assert!(r.warning.is_some());
        assert!(http.calls().is_empty());
    }

    #[test]
    fn refresh_sends_nothing_when_skin_unchanged() {
        let (_dir, cache) = temp_cache();
        let png = skin_png([5, 6, 7, 255]);
        cache.store("Izouku", &png, SkinModel::Classic).unwrap();
        let http = mojang_serving(png.clone());
        let cached = cache.load("Izouku").unwrap();
        assert_eq!(
            refresh_from_network(&http, Some(&cache), "Izouku", &cached),
            None
        );
        assert_eq!(cache.load("Izouku"), Some(cached));
    }

    #[test]
    fn unsafe_skin_file_is_refused_without_io_and_falls_through() {
        let (_dir, cache) = temp_cache();
        let cached = skin_png([5, 6, 7, 255]);
        cache.store("Izouku", &cached, SkinModel::Classic).unwrap();
        let http = FakeHttp::default();
        for path in [r"\\server\share\a.png", r"\\.\pipe\x", r"\\.\COM1", "a.png"] {
            let settings = Settings {
                skin_file: Some(std::path::PathBuf::from(path)),
                ..Settings::default()
            };
            let r = resolve_skin(&settings, &http, Some(&cache));
            assert_eq!(r.source, SkinSource::Cache, "{path}");
            assert_eq!(r.warning.as_deref(), Some("Fichier de skin invalide"));
        }
        assert!(http.calls().is_empty());
        // Sans cache ni reseau : skin par defaut, avec l'avertissement du fichier.
        let (_dir2, empty) = temp_cache();
        let settings = Settings {
            skin_file: Some(std::path::PathBuf::from(r"\\server\share\a.png")),
            ..Settings::default()
        };
        let r = resolve_skin(&settings, &FakeHttp::default(), Some(&empty));
        assert_eq!(r.source, SkinSource::Fallback);
        assert!(r.warning.unwrap().starts_with("Fichier de skin invalide"));
    }

    fn collect_run(
        settings: &Settings,
        http: &FakeHttp,
        cache: Option<&SkinCache>,
    ) -> Vec<(SkinSource, Skin)> {
        let mut out = Vec::new();
        run_resolve(settings, http, cache, &mut |r| {
            out.push((r.source, r.skin));
            true
        });
        out
    }

    #[test]
    fn run_resolve_sends_one_message_when_source_is_network() {
        let (_dir, cache) = temp_cache();
        let http = mojang_serving(skin_png([11, 22, 33, 255]));
        let out = collect_run(&Settings::default(), &http, Some(&cache));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, SkinSource::Network);
    }

    #[test]
    fn run_resolve_sends_refresh_only_after_cache_hit() {
        let (_dir, cache) = temp_cache();
        let old = skin_png([5, 6, 7, 255]);
        let new = skin_png([100, 110, 120, 255]);
        cache.store("Izouku", &old, SkinModel::Classic).unwrap();
        // Skin different : deux messages (cache puis reseau).
        let out = collect_run(
            &Settings::default(),
            &mojang_serving(new.clone()),
            Some(&cache),
        );
        let sources: Vec<_> = out.iter().map(|(s, _)| *s).collect();
        assert_eq!(sources, vec![SkinSource::Cache, SkinSource::Network]);
        assert_eq!(out[0].1, decoded(&old));
        assert_eq!(out[1].1, decoded(&new));
        // Skin identique : un seul message.
        let out = collect_run(&Settings::default(), &mojang_serving(new), Some(&cache));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, SkinSource::Cache);
    }

    #[test]
    fn run_resolve_stops_when_receiver_is_gone() {
        let (_dir, cache) = temp_cache();
        cache
            .store("Izouku", &skin_png([5, 6, 7, 255]), SkinModel::Classic)
            .unwrap();
        let http = mojang_serving(skin_png([100, 110, 120, 255]));
        let mut calls = 0;
        run_resolve(&Settings::default(), &http, Some(&cache), &mut |_| {
            calls += 1;
            false
        });
        assert_eq!(calls, 1);
        assert!(http.calls().is_empty());
    }

    #[test]
    fn refresh_returns_new_skin_when_changed() {
        let (_dir, cache) = temp_cache();
        let old = skin_png([5, 6, 7, 255]);
        let new = skin_png([100, 110, 120, 255]);
        cache.store("Izouku", &old, SkinModel::Classic).unwrap();
        let http = mojang_serving(new.clone());
        let cached = cache.load("Izouku").unwrap();
        let got = refresh_from_network(&http, Some(&cache), "Izouku", &cached);
        assert_eq!(got, Some(decoded(&new)));
        // Le cache est mis a jour pour le prochain demarrage.
        assert_eq!(cache.load("Izouku"), Some(decoded(&new)));
    }

    #[test]
    fn refresh_ignores_network_errors() {
        let (_dir, cache) = temp_cache();
        let png = skin_png([5, 6, 7, 255]);
        cache.store("Izouku", &png, SkinModel::Classic).unwrap();
        let http = FakeHttp::default().with(PROFILE_URL, Reply::Net("offline"));
        let cached = cache.load("Izouku").unwrap();
        assert_eq!(
            refresh_from_network(&http, Some(&cache), "Izouku", &cached),
            None
        );
        assert_eq!(cache.load("Izouku"), Some(cached));
    }

    #[test]
    fn picked_file_is_loaded_alone() {
        let (dir, _cache) = temp_cache();
        let png = skin_png([200, 10, 10, 255]);
        let path = dir.path().join("mon_skin.png");
        std::fs::write(&path, &png).unwrap();
        let resolved = resolve_picked_file(&path).unwrap();
        assert_eq!(resolved.source, SkinSource::File);
        assert_eq!(resolved.warning, None);
        assert_eq!(resolved.skin, decode_skin_png(&png, None).unwrap());
        assert_eq!(load_skin_file_only(&path), Ok(resolved.skin));
    }

    #[test]
    fn invalid_picked_file_is_rejected_with_a_warning() {
        let (dir, _cache) = temp_cache();
        let bad = dir.path().join("pas_un_png.png");
        std::fs::write(&bad, b"ceci n'est pas un png").unwrap();
        let big = dir.path().join("trop_grand.png");
        std::fs::write(&big, png_sized(128, 128, [9, 9, 9, 255])).unwrap();
        let huge = dir.path().join("enorme.png");
        std::fs::write(&huge, vec![0u8; MAX_SKIN_BYTES + 1]).unwrap();
        let cases = [
            (bad, W_FILE_INVALID),
            (big, W_FILE_INVALID),
            (huge, W_FILE_TOO_LARGE),
            (dir.path().join("absent.png"), W_FILE_UNREADABLE),
            (dir.path().to_path_buf(), W_FILE_UNREADABLE),
            (PathBuf::from(r"\\server\share\a.png"), W_FILE_INVALID),
        ];
        for (path, expected) in cases {
            assert_eq!(load_skin_file_only(&path), Err(expected), "{path:?}");
            match picked_file_message(&path) {
                SkinMessage::FileRejected(w) => assert_eq!(w, expected),
                SkinMessage::Resolved(_) => panic!("{path:?} ne doit pas etre accepte"),
            }
        }
    }

    #[test]
    fn invalid_picked_file_makes_no_network_call() {
        // Le chargement d'un fichier choisi n'a acces ni au reseau ni au cache
        // (`picked_file_message` ne prend que le chemin) : un cache rempli et un
        // serveur Mojang complet restent intacts apres un fichier invalide.
        let (dir, cache) = temp_cache();
        let cached = skin_png([5, 6, 7, 255]);
        cache.store("Izouku", &cached, SkinModel::Classic).unwrap();
        let http = mojang_serving(skin_png([1, 2, 3, 255]));
        let path = dir.path().join("pas_un_png.png");
        std::fs::write(&path, b"ceci n'est pas un png").unwrap();
        assert!(matches!(
            picked_file_message(&path),
            SkinMessage::FileRejected(_)
        ));
        assert!(http.calls().is_empty());
        assert_eq!(cache.load("Izouku"), Some(decoded(&cached)));
    }

    #[test]
    fn startup_still_falls_through_from_an_invalid_file() {
        // Le repli reste reserve au demarrage (`resolve_skin`).
        let (dir, cache) = temp_cache();
        let path = dir.path().join("pas_un_png.png");
        std::fs::write(&path, b"ceci n'est pas un png").unwrap();
        let http = mojang_serving(skin_png([1, 2, 3, 255]));
        let settings = Settings {
            skin_file: Some(path),
            ..Settings::default()
        };
        let r = resolve_skin(&settings, &http, Some(&cache));
        assert_eq!(r.source, SkinSource::Network);
        assert!(r.warning.is_some());
    }

    #[test]
    fn without_a_cache_nothing_is_cached_and_the_network_still_works() {
        let net_png = skin_png([11, 22, 33, 255]);
        let http = mojang_serving(net_png.clone());
        let r = resolve_skin(&Settings::default(), &http, None);
        assert_eq!(r.source, SkinSource::Network);
        assert_eq!(r.skin, decoded(&net_png));
        // Un seul message, pas de rafraichissement : il n'y a pas de cache affiche.
        let out = collect_run(&Settings::default(), &mojang_serving(net_png.clone()), None);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, SkinSource::Network);
        // Hors ligne : skin par defaut, sans erreur.
        let r = resolve_skin(&Settings::default(), &FakeHttp::default(), None);
        assert_eq!(r.source, SkinSource::Fallback);
        // Le rafraichissement n'ecrit nulle part.
        let newer = skin_png([100, 110, 120, 255]);
        let current = decoded(&net_png);
        assert_eq!(
            refresh_from_network(&mojang_serving(newer.clone()), None, "Izouku", &current),
            Some(decoded(&newer))
        );
    }
}

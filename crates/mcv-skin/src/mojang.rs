//! Recuperation d'un skin via l'API Mojang (seul code reseau de l'application).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::{decode_skin_png, validate_username, Skin, SkinError, SkinModel, MAX_SKIN_BYTES};
use base64::engine::general_purpose::STANDARD_PAD_INDIFFERENT;
use base64::Engine;
use serde::Deserialize;
use std::time::Duration;
use url::Url;

/// Hotes autorises, exacts. Toute autre destination est refusee.
const ALLOWED_HOSTS: [&str; 3] = [
    "api.mojang.com",
    "sessionserver.mojang.com",
    "textures.minecraft.net",
];
const TEXTURE_HOST: &str = "textures.minecraft.net";
const TEXTURE_PATH_PREFIX: &str = "/texture/";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Client HTTP minimal, remplacable pour tester sans reseau.
pub trait HttpGet {
    /// GET HTTPS. `Ok(None)` pour un statut 204 ou 404. Corps limite a `MAX_SKIN_BYTES`.
    fn get(&self, url: &str) -> Result<Option<Vec<u8>>, SkinError>;
}

/// Client reel : HTTPS uniquement, hotes Mojang en liste blanche, sans redirection,
/// delai global de 10 s, corps limite a `MAX_SKIN_BYTES`.
pub struct UreqClient {
    agent: ureq::Agent,
}

impl Default for UreqClient {
    fn default() -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(true)
            // Pas de proxy : HTTPS_PROXY & co ne doivent pas pouvoir derouter le trafic.
            .proxy(None)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build();
        UreqClient {
            agent: config.into(),
        }
    }
}

/// Verifie qu'une URL est en HTTPS, sans identifiants, sur le port par defaut
/// et sur un hote de la liste blanche.
fn check_allowed(url: &str) -> Result<(), SkinError> {
    let blocked = || SkinError::Network("blocked url".to_string());
    let parsed = Url::parse(url).map_err(|_| blocked())?;
    let host_ok = parsed
        .host_str()
        .is_some_and(|h| ALLOWED_HOSTS.contains(&h));
    let ok = parsed.scheme() == "https"
        && host_ok
        && parsed.port().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none();
    if ok {
        Ok(())
    } else {
        Err(blocked())
    }
}

impl HttpGet for UreqClient {
    fn get(&self, url: &str) -> Result<Option<Vec<u8>>, SkinError> {
        check_allowed(url)?;
        let mut response = self
            .agent
            .get(url)
            .call()
            .map_err(|e| SkinError::Network(e.to_string()))?;
        match response.status().as_u16() {
            200 => {}
            204 | 404 => return Ok(None),
            code => return Err(SkinError::Network(code.to_string())),
        }
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_SKIN_BYTES as u64)
            .read_to_vec()
            .map_err(|e| match e {
                ureq::Error::BodyExceedsLimit(_) => SkinError::TooLarge,
                other => SkinError::Network(other.to_string()),
            })?;
        Ok(Some(body))
    }
}

#[derive(Deserialize)]
struct Profile {
    id: String,
}

#[derive(Deserialize)]
struct Session {
    properties: Vec<Property>,
}

#[derive(Deserialize)]
struct Property {
    name: String,
    value: String,
}

#[derive(Deserialize)]
struct TexturesPayload {
    textures: TexturesMap,
}

#[derive(Deserialize)]
struct TexturesMap {
    #[serde(rename = "SKIN")]
    skin: Option<SkinTexture>,
}

#[derive(Deserialize)]
struct SkinTexture {
    url: String,
    metadata: Option<SkinMetadata>,
}

#[derive(Deserialize)]
struct SkinMetadata {
    model: Option<String>,
}

fn is_hex(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Valide l'URL de texture annoncee par Mojang et renvoie l'URL HTTPS a
/// utiliser, reconstruite a partir du seul hash (jamais reprise telle quelle).
fn texture_url(raw: &str) -> Result<String, SkinError> {
    let url = Url::parse(raw).map_err(|_| SkinError::BadResponse)?;
    let hash = url
        .path()
        .strip_prefix(TEXTURE_PATH_PREFIX)
        .filter(|h| !h.is_empty() && is_hex(h));
    let ok = matches!(url.scheme(), "http" | "https")
        && url.host_str() == Some(TEXTURE_HOST)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    match (ok, hash) {
        (true, Some(h)) => Ok(format!("https://{TEXTURE_HOST}{TEXTURE_PATH_PREFIX}{h}")),
        _ => Err(SkinError::BadResponse),
    }
}

/// Recupere le skin d'un joueur (skin decode, octets PNG d'origine).
pub fn fetch_by_username(http: &dyn HttpGet, name: &str) -> Result<(Skin, Vec<u8>), SkinError> {
    validate_username(name)?;

    // Etape 1 : pseudo -> UUID.
    let body = http
        .get(&format!(
            "https://api.mojang.com/users/profiles/minecraft/{name}"
        ))?
        .ok_or(SkinError::NotFound)?;
    let profile: Profile = serde_json::from_slice(&body).map_err(|_| SkinError::BadResponse)?;
    if profile.id.len() != 32 || !is_hex(&profile.id) {
        return Err(SkinError::BadResponse);
    }

    // Etape 2 : UUID -> propriete "textures".
    let body = http
        .get(&format!(
            "https://sessionserver.mojang.com/session/minecraft/profile/{}",
            profile.id
        ))?
        .ok_or(SkinError::NotFound)?;
    let session: Session = serde_json::from_slice(&body).map_err(|_| SkinError::BadResponse)?;
    let value = session
        .properties
        .iter()
        .find(|p| p.name == "textures")
        .ok_or(SkinError::BadResponse)?;
    let decoded = STANDARD_PAD_INDIFFERENT
        .decode(value.value.as_bytes())
        .map_err(|_| SkinError::BadResponse)?;
    let payload: TexturesPayload =
        serde_json::from_slice(&decoded).map_err(|_| SkinError::BadResponse)?;
    let texture = payload.textures.skin.ok_or(SkinError::BadResponse)?;
    let url = texture_url(&texture.url)?;
    let model = match texture.metadata.and_then(|m| m.model).as_deref() {
        Some("slim") => SkinModel::Slim,
        _ => SkinModel::Classic,
    };

    // Etape 3 : telechargement du PNG.
    let png = http.get(&url)?.ok_or(SkinError::BadResponse)?;
    let skin = decode_skin_png(&png, Some(model))?;
    Ok((skin, png))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SkinModel;
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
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
        Missing,
        Net(&'static str),
    }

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
                Some(Reply::Missing) | None => Ok(None),
                Some(Reply::Net(m)) => Err(SkinError::Network((*m).to_string())),
            }
        }
    }

    fn skin_png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([10, 20, 30, 255]));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn profile_json(id: &str) -> Vec<u8> {
        format!(r#"{{"id":"{id}","name":"Izouku"}}"#).into_bytes()
    }

    fn session_json(textures: &str) -> Vec<u8> {
        let value = STANDARD.encode(textures);
        format!(r#"{{"id":"{UUID}","properties":[{{"name":"textures","value":"{value}"}}]}}"#)
            .into_bytes()
    }

    fn textures_json(url: &str, metadata: &str) -> String {
        format!(r#"{{"textures":{{"SKIN":{{"url":"{url}"{metadata}}}}}}}"#)
    }

    fn happy(metadata: &str) -> FakeHttp {
        FakeHttp::default()
            .with(PROFILE_URL, Reply::Body(profile_json(UUID)))
            .with(
                SESSION_URL,
                Reply::Body(session_json(&textures_json(
                    &format!("http://textures.minecraft.net/texture/{HASH}"),
                    metadata,
                ))),
            )
            .with(TEXTURE_URL, Reply::Body(skin_png()))
    }

    #[test]
    fn fetches_skin_through_three_calls() {
        let http = happy("");
        let (skin, png) = fetch_by_username(&http, "Izouku").unwrap();
        assert_eq!(http.calls(), vec![PROFILE_URL, SESSION_URL, TEXTURE_URL]);
        assert_eq!(skin.model, SkinModel::Classic);
        assert_eq!(png, skin_png());
    }

    #[test]
    fn slim_metadata_sets_model() {
        let http = happy(r#","metadata":{"model":"slim"}"#);
        let (skin, _) = fetch_by_username(&http, "Izouku").unwrap();
        assert_eq!(skin.model, SkinModel::Slim);
    }

    #[test]
    fn invalid_username_makes_no_request() {
        let http = FakeHttp::default();
        let r = fetch_by_username(&http, "../x");
        assert!(matches!(r, Err(SkinError::InvalidUsername)));
        assert!(http.calls().is_empty());
    }

    #[test]
    fn unknown_user_maps_to_not_found() {
        let http = FakeHttp::default().with(PROFILE_URL, Reply::Missing);
        let r = fetch_by_username(&http, "Izouku");
        assert!(matches!(r, Err(SkinError::NotFound)));
        assert_eq!(http.calls().len(), 1);
    }

    #[test]
    fn rate_limited_maps_to_network_error() {
        let http = FakeHttp::default().with(PROFILE_URL, Reply::Net("429"));
        let r = fetch_by_username(&http, "Izouku");
        assert!(matches!(r, Err(SkinError::Network(m)) if m == "429"));
    }

    #[test]
    fn fetch_offline_returns_network_error() {
        let http = FakeHttp::default().with(PROFILE_URL, Reply::Net("offline"));
        let r = fetch_by_username(&http, "Izouku");
        assert!(matches!(r, Err(SkinError::Network(_))));
    }

    #[test]
    fn malformed_profile_is_rejected() {
        let bad_sessions: Vec<Vec<u8>> = vec![
            b"not json".to_vec(),
            br#"{"properties":[{"name":"textures","value":"!!!not base64!!!"}]}"#.to_vec(),
            session_json("not json either"),
            session_json(r#"{"textures":{}}"#),
            session_json(
                r#"{"textures":{"CAPE":{"url":"https://textures.minecraft.net/texture/ab"}}}"#,
            ),
            br#"{"properties":[]}"#.to_vec(),
            b"{}".to_vec(),
        ];
        for body in bad_sessions {
            let http = FakeHttp::default()
                .with(PROFILE_URL, Reply::Body(profile_json(UUID)))
                .with(SESSION_URL, Reply::Body(body.clone()));
            let r = fetch_by_username(&http, "Izouku");
            assert!(
                matches!(r, Err(SkinError::BadResponse)),
                "{}",
                String::from_utf8_lossy(&body)
            );
        }
        let http = FakeHttp::default().with(PROFILE_URL, Reply::Body(b"garbage".to_vec()));
        assert!(matches!(
            fetch_by_username(&http, "Izouku"),
            Err(SkinError::BadResponse)
        ));
    }

    #[test]
    fn texture_url_on_other_host_is_rejected() {
        for url in [
            "https://evil.example/texture/abcdef",
            "https://textures.minecraft.net.evil.example/texture/abcdef",
            "https://textures.minecraft.net@evil.example/texture/abcdef",
            "https://user:pw@textures.minecraft.net/texture/abcdef",
            "https://textures.minecraft.net:8443/texture/abcdef",
            "https://textures.minecraft.net/other/abcdef",
            "https://textures.minecraft.net/texture/../abcdef",
            "https://textures.minecraft.net/texture/abc/def",
            "https://textures.minecraft.net/texture/xyz",
            "https://textures.minecraft.net/texture/",
            "https://textures.minecraft.net/texture/abcdef?x=1",
            "ftp://textures.minecraft.net/texture/abcdef",
            "not a url",
        ] {
            let http = FakeHttp::default()
                .with(PROFILE_URL, Reply::Body(profile_json(UUID)))
                .with(
                    SESSION_URL,
                    Reply::Body(session_json(&textures_json(url, ""))),
                );
            let r = fetch_by_username(&http, "Izouku");
            assert!(matches!(r, Err(SkinError::BadResponse)), "{url}");
            assert_eq!(http.calls().len(), 2, "{url}");
        }
    }

    #[test]
    fn uuid_with_unexpected_chars_is_rejected() {
        for id in [
            "../../x",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "0123456789abcdef0123456789abcdeg",
            "",
        ] {
            let http = FakeHttp::default().with(PROFILE_URL, Reply::Body(profile_json(id)));
            let r = fetch_by_username(&http, "Izouku");
            assert!(matches!(r, Err(SkinError::BadResponse)), "{id}");
            assert_eq!(http.calls().len(), 1, "{id}");
        }
    }

    fn is_blocked(r: Result<impl std::fmt::Debug, SkinError>) -> bool {
        matches!(r, Err(SkinError::Network(m)) if m == "blocked url")
    }

    #[test]
    fn allow_list_accepts_mojang_hosts() {
        for url in [
            "https://api.mojang.com/x",
            "https://API.MOJANG.COM/x",
            "https://sessionserver.mojang.com/x",
            "https://textures.minecraft.net/texture/ab",
            // Le port par defaut est normalise par la crate `url` : accepte.
            "https://api.mojang.com:443/x",
        ] {
            assert!(check_allowed(url).is_ok(), "{url}");
        }
    }

    #[test]
    fn allow_list_refuses_everything_else() {
        for url in [
            "http://api.mojang.com/x",
            "https://example.com/",
            "https://api.mojang.com.evil.example/x",
            "https://api.mojang.com@evil.example/x",
            "https://user:pw@api.mojang.com/x",
            "https://api.mojang.com./x",
            "https://api.mojang.com:8443/x",
            "ftp://api.mojang.com/x",
            "not a url",
        ] {
            assert!(is_blocked(check_allowed(url)), "{url}");
        }
    }

    #[test]
    fn client_refuses_http_scheme() {
        let r = UreqClient::default().get("http://api.mojang.com/x");
        assert!(is_blocked(r), "must be refused by the allow-list");
    }

    #[test]
    fn client_refuses_unlisted_host() {
        let c = UreqClient::default();
        for url in [
            "https://example.com/",
            "https://api.mojang.com.evil.example/",
            "https://user@api.mojang.com/",
            "https://api.mojang.com:8443/",
            "garbage",
        ] {
            assert!(is_blocked(c.get(url)), "{url}");
        }
    }

    /// Test manuel : appelle reellement Mojang (jamais lance en CI).
    #[test]
    #[ignore]
    fn live_fetch_izouku() {
        let r = fetch_by_username(&UreqClient::default(), "Izouku");
        assert!(r.is_ok(), "{r:?}");
    }
}

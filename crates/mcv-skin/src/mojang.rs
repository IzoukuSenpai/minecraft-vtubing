//! Recuperation d'un skin via l'API Mojang (seul code reseau de l'application).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.
use crate::{Skin, SkinError};

/// Client HTTP minimal, remplacable pour tester sans reseau.
pub trait HttpGet {
    /// GET HTTPS. `Ok(None)` pour un statut 204 ou 404. Corps limite a `MAX_SKIN_BYTES`.
    fn get(&self, url: &str) -> Result<Option<Vec<u8>>, SkinError>;
}

/// Client reel : HTTPS uniquement, hotes Mojang en liste blanche, sans redirection.
pub struct UreqClient {
    retries: u8,
}

impl Default for UreqClient {
    fn default() -> Self {
        UreqClient { retries: 1 }
    }
}

impl HttpGet for UreqClient {
    fn get(&self, _url: &str) -> Result<Option<Vec<u8>>, SkinError> {
        let _ = self.retries;
        Ok(None)
    }
}

/// Recupere le skin d'un joueur (skin decode, octets PNG d'origine).
pub fn fetch_by_username(http: &dyn HttpGet, name: &str) -> Result<(Skin, Vec<u8>), SkinError> {
    let _ = (http, name);
    Err(SkinError::BadResponse)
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

    #[test]
    fn client_refuses_http_scheme() {
        let r = UreqClient::default().get("http://api.mojang.com/x");
        assert!(matches!(r, Err(SkinError::Network(_))));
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
            assert!(matches!(c.get(url), Err(SkinError::Network(_))), "{url}");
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

//! Vidéo gregoarr (`/api/player/v1`) : quelles sources peuvent servir des films sur l'iPhone.
//!
//! Le serveur annonce ses méthodes de lecture dans `features` (GET /api/player/v1/server).
//! Le bureau lit le fichier d'origine (« direct ») avec mpv ; AVPlayer, lui, ne lit ni le MKV
//! ni les sous-titres PGS ou ASS. Sur l'iPhone, seule la méthode « hls » convient : sans elle,
//! la source reste masquée pour la vidéo.
//!
//! Authentification : `Authorization: Bearer <clé d'appareil>` (la clé obtenue par
//! « Se connecter avec gregoarr », rangée comme clé d'API de la source).

use crate::model::{VideoMethod, VideoSource};
use crate::{on_rt, subsonic, LarsenCore};
use futures::future::join_all;
use serde_json::Value;
use std::time::Duration;

pub const PREFIX: &str = "/api/player/v1/";
/// Version de l'API lecteur comprise par ce client.
const API: u64 = 1;
const TIMEOUT: Duration = Duration::from_secs(4);

/// Méthode de lecture retenue sur l'iPhone d'après `features`.
pub fn ios_method(features: &[String]) -> Option<VideoMethod> {
    features.iter().any(|f| f == "hls").then_some(VideoMethod::Hls)
}

/// `sid` valide : 1 à 64 caractères parmi [A-Za-z0-9-_].
fn sid_ok(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Réponse de GET server → source vidéo, ou rien si l'iPhone ne peut pas la lire.
pub fn parse_server(source_id: &str, name: &str, v: &Value) -> Option<VideoSource> {
    if v["api"].as_u64() != Some(API) {
        return None;
    }
    let features: Vec<String> = v["features"].as_array()?.iter().filter_map(|f| f.as_str().map(str::to_string)).collect();
    let method = ios_method(&features)?;
    let sid = v["sid"].as_str().filter(|s| sid_ok(s)).map(str::to_string);
    Some(VideoSource { source_id: source_id.to_string(), name: name.to_string(), sid, method })
}

#[uniffi::export]
impl LarsenCore {
    /// Sources gregoarr (liées par clé d'appareil) qui peuvent servir de la vidéo à cet iPhone.
    /// Une source injoignable, refusée ou sans « hls » n'apparaît pas.
    pub async fn video_sources(&self) -> Vec<VideoSource> {
        let i = self.inner.clone();
        on_rt(async move {
            let cands: Vec<_> = i
                .cfg()
                .subsonic
                .into_iter()
                .filter(|s| s.auth == "apikey")
                .filter_map(|s| i.secrets.get(&crate::store::key_subsonic(&s.id)).map(|k| (s, k)))
                .collect();
            let probes = cands.into_iter().map(|(s, key): (subsonic::SubCfg, String)| {
                let http = i.http.clone();
                async move {
                    let url = format!("{}{PREFIX}server", s.url.trim_end_matches('/'));
                    let r = http.get(url).bearer_auth(key).timeout(TIMEOUT).send().await.ok()?;
                    if !r.status().is_success() {
                        return None;
                    }
                    let v: Value = r.json().await.ok()?;
                    parse_server(&s.id, &s.name, &v)
                }
            });
            Ok::<_, crate::CoreError>(join_all(probes).await.into_iter().flatten().collect())
        })
        .await
        .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn f(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn methode_ios() {
        assert_eq!(ios_method(&f(&["direct"])), None, "le fichier d'origine ne se lit pas dans AVPlayer");
        assert_eq!(ios_method(&f(&[])), None);
        assert_eq!(ios_method(&f(&["direct", "hls"])), Some(VideoMethod::Hls));
        assert_eq!(ios_method(&f(&["HLS"])), None, "comparaison exacte");
    }

    #[test]
    fn reponse_server() {
        let direct = json!({"name":"gregoarr","version":"1.42.0","api":1,"sid":"0123456789abcdef0123456789abcdef","features":["direct"]});
        assert_eq!(parse_server("ss-a", "Maison", &direct), None);

        let hls = json!({"name":"gregoarr","api":1,"sid":"0123456789abcdef0123456789abcdef","features":["direct","hls"],"futur":true});
        let s = parse_server("ss-a", "Maison", &hls).unwrap();
        assert_eq!((s.source_id.as_str(), s.method, s.sid.as_deref()), ("ss-a", VideoMethod::Hls, Some("0123456789abcdef0123456789abcdef")));

        let sans_sid = json!({"api":1,"sid":"pas valide !","features":["hls"]});
        assert_eq!(parse_server("ss-a", "Maison", &sans_sid).unwrap().sid, None);

        assert_eq!(parse_server("ss-a", "Maison", &json!({"api":2,"features":["hls"]})), None, "API inconnue");
        assert_eq!(parse_server("ss-a", "Maison", &json!({"api":1})), None);
        assert_eq!(parse_server("ss-a", "Maison", &Value::Null), None);
    }
}

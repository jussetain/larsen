//! Last.fm (repris de l'app de bureau, src/system.rs) : API « desktop » avec la clé d'API et le
//! secret de l'utilisateur. auth.getToken → l'utilisateur autorise sur last.fm → auth.getSession.
//! Les appels sont signés : api_sig = md5(paramètres triés « clévaleur » + secret).
//! Clé, secret et session vont dans le trousseau, jamais dans config.json.

use crate::model::{LastfmAuth, Track};
use crate::pending::What;
use crate::{on_rt, CoreError, Inner, LarsenCore, Res};
use reqwest::Client;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

pub const API: &str = "https://ws.audioscrobbler.com/2.0/";
pub const KEY_API_KEY: &str = "lastfm.api_key";
pub const KEY_SECRET: &str = "lastfm.secret";
pub const KEY_SESSION: &str = "lastfm.session";

pub type Params = BTreeMap<String, String>;

/// Signature d'un appel (sans « format » ni « callback », exclus par Last.fm).
pub fn sign(params: &Params, secret: &str) -> String {
    let mut s = String::new();
    for (k, v) in params.iter().filter(|(k, _)| *k != "format" && *k != "callback") {
        s.push_str(k);
        s.push_str(v);
    }
    s.push_str(secret);
    format!("{:x}", md5::compute(s.as_bytes()))
}

pub fn base(method: &str, api_key: &str) -> Params {
    let mut p = Params::new();
    p.insert("method".into(), method.into());
    p.insert("api_key".into(), api_key.into());
    p
}

/// Clé d'API et secret saisis : 32 caractères hexadécimaux chacun.
pub fn check_keys(api_key: &str, secret: &str) -> Result<(), String> {
    let ok = |x: &str| x.len() == 32 && x.chars().all(|c| c.is_ascii_hexdigit());
    if ok(api_key) && ok(secret) {
        Ok(())
    } else {
        Err("La clé d'API et le secret Last.fm font 32 caractères chacun.".into())
    }
}

pub fn auth_url(api_key: &str, token: &str) -> String {
    format!("https://www.last.fm/api/auth/?api_key={}&token={}", crate::util::enc(api_key), crate::util::enc(token))
}

/// Paramètres de track.updateNowPlaying / track.scrobble ; None sans artiste ni titre.
pub fn track_params(method: &str, api_key: &str, session: &str, t: &Track, timestamp: Option<i64>) -> Option<Params> {
    if t.artist.trim().is_empty() || t.title.trim().is_empty() {
        return None;
    }
    let mut p = base(method, api_key);
    p.insert("sk".into(), session.into());
    p.insert("artist".into(), t.artist.clone());
    p.insert("track".into(), t.title.clone());
    if !t.album.is_empty() {
        p.insert("album".into(), t.album.clone());
    }
    if t.track_number > 0 {
        p.insert("trackNumber".into(), t.track_number.to_string());
    }
    if t.duration_ms >= 1000 {
        p.insert("duration".into(), (t.duration_ms / 1000).to_string());
    }
    if let Some(ts) = timestamp {
        p.insert("timestamp".into(), ts.to_string());
    }
    Some(p)
}

/// Appel signé ; POST (formulaire) pour les écritures.
pub async fn call(http: &Client, mut params: Params, secret: &str, post: bool) -> Result<Value, String> {
    let sig = sign(&params, secret);
    params.insert("api_sig".into(), sig);
    params.insert("format".into(), "json".into());
    let mut u = reqwest::Url::parse(API).map_err(|e| e.to_string())?;
    u.query_pairs_mut().extend_pairs(params.iter());
    let r = if post {
        let body = u.query().unwrap_or_default().to_string();
        http.post(API).header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded").body(body)
    } else {
        http.get(u)
    }
    .timeout(Duration::from_secs(15))
    .send()
    .await
    .map_err(|e| format!("Last.fm injoignable : {}", e.without_url()))?;
    let v: Value = r.json().await.map_err(|e| format!("Réponse Last.fm illisible : {e}"))?;
    if v.get("error").is_some() {
        return Err(format!("Last.fm : {}", v["message"].as_str().unwrap_or("erreur")));
    }
    Ok(v)
}

#[uniffi::export]
impl LarsenCore {
    /// Étape 1 : clé d'API et secret de l'utilisateur (last.fm/api/account/create) → jeton et
    /// page d'autorisation à ouvrir. Clé et secret vont dans le trousseau.
    pub async fn lastfm_start(&self, api_key: String, api_secret: String) -> Res<LastfmAuth> {
        let i = self.inner.clone();
        on_rt(async move {
            let (key, secret) = (api_key.trim().to_string(), api_secret.trim().to_string());
            check_keys(&key, &secret)?;
            let v = call(&i.http, base("auth.getToken", &key), &secret, false).await?;
            let token = v["token"].as_str().filter(|t| !t.is_empty()).ok_or("Jeton Last.fm manquant.")?.to_string();
            i.secrets.set(KEY_API_KEY, &key)?;
            i.secrets.set(KEY_SECRET, &secret)?;
            Ok(LastfmAuth { url: auth_url(&key, &token), token })
        })
        .await
    }

    /// Étape 2, après autorisation sur last.fm : session enregistrée ; renvoie le nom d'utilisateur.
    pub async fn lastfm_finish(&self, token: String) -> Res<String> {
        let i = self.inner.clone();
        on_rt(async move {
            let (key, secret) = i.lastfm_keys().ok_or("Recommencez la connexion à Last.fm.")?;
            let mut p = base("auth.getSession", &key);
            p.insert("token".into(), token.trim().to_string());
            let v = call(&i.http, p, &secret, false).await.map_err(|e| CoreError::msg(format!("Autorisation non confirmée : {e}")))?;
            let sk = v["session"]["key"].as_str().filter(|k| !k.is_empty()).ok_or("Session Last.fm manquante.")?;
            let user = v["session"]["name"].as_str().unwrap_or_default().to_string();
            i.secrets.set(KEY_SESSION, sk)?;
            let saved = user.clone();
            i.update(move |c| c.lastfm_user = saved);
            Ok(user)
        })
        .await
    }

    /// Nom d'utilisateur Last.fm connecté, sinon None.
    pub fn lastfm_status(&self) -> Option<String> {
        self.inner.lastfm_session()?;
        Some(self.inner.cfg().lastfm_user)
    }

    pub fn lastfm_disconnect(&self) {
        for k in [KEY_API_KEY, KEY_SECRET, KEY_SESSION] {
            self.inner.secrets.delete(k);
        }
        self.inner.update(|c| c.lastfm_user.clear());
    }

    /// « En cours d'écoute » sur Last.fm. Sans effet si non connecté ; les erreurs sont ignorées.
    pub async fn lastfm_now_playing(&self, track: Track) {
        let i = self.inner.clone();
        let _ = on_rt(async move {
            let _ = i.lastfm_send("track.updateNowPlaying", &track, None).await;
            Ok(())
        })
        .await;
    }

    /// Écoute comptée (`started_at_unix` : début de l'écoute, secondes Unix). Gardée pour plus tard en cas d'échec.
    pub async fn lastfm_scrobble(&self, track: Track, started_at_unix: i64) {
        let i = self.inner.clone();
        let _ = on_rt(async move {
            if i.lastfm_send("track.scrobble", &track, Some(started_at_unix)).await.is_err() {
                i.keep_track_for_later(What::Lastfm, &track, started_at_unix.max(0) as u64);
            }
            Ok(())
        })
        .await;
    }
}

impl Inner {
    fn lastfm_keys(&self) -> Option<(String, String)> {
        Some((self.secrets.get(KEY_API_KEY)?, self.secrets.get(KEY_SECRET)?))
    }

    /// (clé, secret, session) si un compte est connecté.
    fn lastfm_session(&self) -> Option<(String, String, String)> {
        let (k, s) = self.lastfm_keys()?;
        Some((k, s, self.secrets.get(KEY_SESSION)?))
    }

    /// Sans effet (Ok) si aucun compte n'est connecté.
    pub(crate) async fn lastfm_send(&self, method: &str, t: &Track, timestamp: Option<i64>) -> Result<(), String> {
        let Some((key, secret, sk)) = self.lastfm_session() else { return Ok(()) };
        if let Some(p) = track_params(method, &key, &sk, t, timestamp) {
            call(&self.http, p, &secret, true).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature() {
        let mut p = base("auth.getSession", "k");
        p.insert("token".into(), "t".into());
        p.insert("format".into(), "json".into());
        // Ordre alphabétique des clés, « format » exclu, secret à la fin.
        assert_eq!(sign(&p, "s"), format!("{:x}", md5::compute("api_keykmethodauth.getSessiontokents")));
        assert!(check_keys(&"a".repeat(32), &"0".repeat(32)).is_ok());
        assert!(check_keys("court", &"0".repeat(32)).is_err());
        assert_eq!(auth_url("k", "t t"), "https://www.last.fm/api/auth/?api_key=k&token=t%20t");
    }

    #[test]
    fn scrobble_params() {
        let t = Track {
            uid: "ss-1|1".into(), source_id: "ss-1".into(), id: "1".into(), title: "Venus".into(), artist: "Air".into(), album: "".into(),
            album_id: None, artist_id: None, duration_ms: 240_500, track_number: 3, disc_number: 1, artwork: None, rating: 0, liked: false,
            part_key: None, codec: String::new(), bitrate: 0, guid: None, mbid: None, gain_db: None, album_gain_db: None, peak: None, album_peak: None, playlist_item_id: None,
        };
        let p = track_params("track.scrobble", "k", "sk", &t, Some(1_700_000_000)).unwrap();
        assert_eq!(p.get("duration").map(String::as_str), Some("240"));
        assert_eq!(p.get("timestamp").map(String::as_str), Some("1700000000"));
        assert!(!p.contains_key("album"), "album vide : absent");
        let anon = Track { artist: " ".into(), ..t.clone() };
        assert!(track_params("track.scrobble", "k", "sk", &anon, None).is_none());
    }

    #[test]
    fn secrets_only_in_keychain() {
        let dir = std::env::temp_dir().join(format!("larsen-core-test-lastfm-{}", uuid::Uuid::new_v4().simple()));
        let mem = std::sync::Arc::new(crate::store::tests::MemStore::default());
        let core = LarsenCore::new(dir.to_string_lossy().into(), mem.clone());
        assert_eq!(core.lastfm_status(), None);
        core.inner.secrets.set(KEY_API_KEY, "cle-api").unwrap();
        core.inner.secrets.set(KEY_SECRET, "secret-api").unwrap();
        core.inner.secrets.set(KEY_SESSION, "session-api").unwrap();
        core.inner.update(|c| c.lastfm_user = "alice".into());
        assert_eq!(core.lastfm_status().as_deref(), Some("alice"));
        let disk = std::fs::read_to_string(dir.join("config.json")).unwrap();
        assert!(!disk.contains("cle-api") && !disk.contains("secret-api") && !disk.contains("session-api"));
        core.lastfm_disconnect();
        assert_eq!(core.lastfm_status(), None);
        assert!(mem.0.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}

//! iOS : flux audio pour le lecteur natif (plugin `plugins/native-audio`, AVQueuePlayer).
//!
//! Dans la WKWebView, l'élément <audio> ne passe pas par les protocoles personnalisés : le
//! relais `plexstream://` (stream.rs) est inutilisable pour le son. La page (ui/native-audio.js)
//! garde pourtant la même adresse qu'elle mettrait dans `<audio src>` :
//!
//!   plexstream://localhost/part?key=/library/parts/…         Plex, serveur maison
//!   plexstream://localhost/{machineId}/transcode?rk=…&br=…   Plex, autre serveur (bibliothèque commune)
//!   plexstream://localhost/ss/{sourceId}/part?key=…          source Subsonic
//!
//! et la confie à `native_audio_open` / `native_audio_enqueue`. Ici, comme dans le relais,
//! le Rust retrouve le serveur et ses identifiants (jeton Plex, authentification Subsonic) et
//! construit l'URL complète, passée directement au plugin Swift : elle ne repasse jamais par
//! la page.
//!
//! Les fonctions de construction d'URL sont pures (testées sur toutes les plateformes) ; les
//! commandes et l'appel au plugin n'existent que sur mobile.
#![cfg_attr(desktop, allow(dead_code))]

use crate::plex::{ServerInfo, PRODUCT};
use std::collections::BTreeMap;

/// Ce que demande la page.
#[derive(Debug, PartialEq)]
pub enum Kind {
    /// Fichier original (lecture directe). Plex : clé `/library/parts/…` ; Subsonic : id du titre.
    Part(String),
    /// Transcodage au débit plafonné (kbit/s). Plex : ratingKey ; Subsonic : id du titre.
    Transcode(String, u32),
}

#[derive(Debug, PartialEq)]
pub enum Route {
    /// `srv` : None = serveur maison, Some(machineId) = autre serveur (multi.rs).
    Plex { srv: Option<String>, kind: Kind },
    Subsonic { source: String, kind: Kind },
}

/// URL complète + en-têtes HTTP pour AVURLAsset.
#[derive(Debug)]
pub struct Stream {
    pub url: String,
    pub headers: BTreeMap<String, String>,
}

/// Lit une adresse du relais (`plexstream://localhost/…` ou `http://plexstream.localhost/…`).
pub fn parse(src: &str) -> Result<Route, String> {
    let u = reqwest::Url::parse(src).map_err(|_| "Adresse de flux invalide.".to_string())?;
    let local = u.scheme() == "plexstream" || u.host_str().is_some_and(|h| h.starts_with("plexstream"));
    if !local {
        return Err("Adresse de flux non reconnue.".into());
    }
    let param = |k: &str| u.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    let br = || param("br").and_then(|b| b.parse::<u32>().ok()).unwrap_or(320).clamp(64, 320);
    let segs: Vec<&str> = u.path().trim_start_matches('/').split('/').filter(|s| !s.is_empty()).collect();
    let (prefix, route) = match segs.as_slice() {
        [r] => (None, *r),
        [p, r] => (Some(*p), *r),
        ["ss", id, r] => (Some(*id), *r),
        _ => return Err("Route de flux inconnue.".into()),
    };
    if segs.len() == 3 {
        let source = prefix.unwrap_or_default().to_string();
        let ok = |s: &String| crate::subsonic::valid_id(s);
        let kind = match route {
            "part" => Kind::Part(param("key").filter(ok).ok_or("Identifiant de titre invalide.")?),
            "transcode" => Kind::Transcode(param("rk").filter(ok).ok_or("Identifiant de titre invalide.")?, br()),
            _ => return Err("Route de flux inconnue.".into()),
        };
        return Ok(Route::Subsonic { source, kind });
    }
    let kind = match route {
        "part" => Kind::Part(
            param("key").filter(|k| k.starts_with("/library/parts/") && !k.contains("..")).ok_or("Clé de fichier invalide.")?,
        ),
        "transcode" => Kind::Transcode(
            param("rk").filter(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit())).ok_or("ratingKey invalide.")?,
            br(),
        ),
        _ => return Err("Route de flux inconnue.".into()),
    };
    let srv = prefix.map(str::to_string).filter(|p| p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    if prefix.is_some() && srv.is_none() {
        return Err("Serveur invalide.".into());
    }
    Ok(Route::Plex { srv, kind })
}

/// Flux Plex. Lecture directe : le fichier lui-même. Transcodage : HLS (start.m3u8), le format
/// que lit le mieux AVPlayer (le MP3 progressif du bureau n'a ni taille connue ni plages).
/// Le jeton est mis dans l'URL ET dans les en-têtes : AVFoundation ne transmet pas toujours
/// les en-têtes personnalisés aux segments HLS.
pub fn plex_stream(s: &ServerInfo, cid: &str, kind: &Kind, session: &str) -> Result<Stream, String> {
    let mut url = match kind {
        Kind::Part(key) => reqwest::Url::parse(&format!("{}{}", s.uri, key)).map_err(|e| e.to_string())?,
        Kind::Transcode(rk, br) => {
            let mut u = reqwest::Url::parse(&format!("{}/music/:/transcode/universal/start.m3u8", s.uri)).map_err(|e| e.to_string())?;
            u.query_pairs_mut()
                .append_pair("path", &format!("/library/metadata/{rk}"))
                .append_pair("mediaIndex", "0")
                .append_pair("partIndex", "0")
                .append_pair("protocol", "hls")
                .append_pair("directPlay", "0")
                .append_pair("directStream", "0")
                .append_pair("musicBitrate", &br.to_string())
                .append_pair("hasMDE", "1")
                .append_pair("session", session)
                .append_pair("X-Plex-Session-Identifier", session);
            u
        }
    };
    url.query_pairs_mut()
        .append_pair("X-Plex-Client-Identifier", cid)
        .append_pair("X-Plex-Product", PRODUCT)
        .append_pair("X-Plex-Platform", "iOS")
        .append_pair("X-Plex-Token", &s.token);
    let headers = [
        ("X-Plex-Token", s.token.as_str()),
        ("X-Plex-Client-Identifier", cid),
        ("X-Plex-Product", PRODUCT),
        ("X-Plex-Platform", "iOS"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    Ok(Stream { url: url.to_string(), headers })
}

/// Flux Subsonic (`stream`, authentification dans l'URL comme pour toute l'API).
pub fn subsonic_stream(c: &crate::subsonic::Conn, kind: &Kind) -> Result<Stream, String> {
    let mut url = match kind {
        Kind::Part(id) => crate::subsonic::stream_url(c, id, None)?,
        Kind::Transcode(id, br) => crate::subsonic::stream_url(c, id, Some(*br))?,
    };
    if matches!(kind, Kind::Transcode(..)) {
        // Taille annoncée : AVPlayer peut alors afficher une durée et se déplacer dans le titre.
        url.query_pairs_mut().append_pair("estimateContentLength", "true");
    }
    Ok(Stream { url: url.to_string(), headers: BTreeMap::new() })
}

/// Base64 standard (pochette transmise au plugin Swift, sans dépendance de plus).
pub fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(mobile)]
pub use mobile::*;

#[cfg(mobile)]
mod mobile {
    use super::*;
    use crate::App;
    use serde_json::{json, Value};
    use tauri::{AppHandle, Manager, State};
    use tauri_plugin_native_audio::NativeAudioExt;

    /// Adresse du relais → URL complète (identifiants compris), comme le fait le relais.
    pub async fn resolve(app: &App, src: &str) -> Result<Stream, String> {
        match parse(src)? {
            Route::Plex { srv, kind } => {
                let c = app.snapshot();
                let s = match srv {
                    Some(id) => crate::multi::resolve(app, &id).await?,
                    None => c.server.ok_or("Aucun serveur sélectionné.")?,
                };
                plex_stream(&s, &c.client_id, &kind, &uuid::Uuid::new_v4().to_string())
            }
            Route::Subsonic { source, kind } => {
                let c = crate::subsonic::conn(app, &source).await?;
                subsonic_stream(&c, &kind)
            }
        }
    }

    /// Appel bloquant au plugin Swift, hors du fil principal (celui-ci exécute le lecteur).
    async fn run(app: AppHandle, cmd: &'static str, payload: Value) -> Result<(), String> {
        tauri::async_runtime::spawn_blocking(move || app.native_audio().run(cmd, payload))
            .await
            .map_err(|e| e.to_string())?
            .map(|_| ())
    }

    /// Charge et (par défaut) lance un titre. `id` : identifiant choisi par la page, rappelé
    /// dans les événements du lecteur.
    #[tauri::command]
    pub async fn native_audio_open(
        src: String,
        id: String,
        play: Option<bool>,
        position: Option<f64>,
        app: AppHandle,
        state: State<'_, App>,
    ) -> Result<(), String> {
        let st = resolve(&state, &src).await?;
        let payload = json!({
            "id": id, "url": st.url, "headers": st.headers,
            "play": play.unwrap_or(true), "position": position.filter(|p| p.is_finite()).unwrap_or(0.0),
        });
        run(app, "open", payload).await
    }

    /// Précharge le titre suivant (enchaînement sans blanc) ; `src` absent : retire le préchargé.
    #[tauri::command]
    pub async fn native_audio_enqueue(src: Option<String>, id: Option<String>, app: AppHandle, state: State<'_, App>) -> Result<(), String> {
        let payload = match (src, id) {
            (Some(src), Some(id)) => {
                let st = resolve(&state, &src).await?;
                json!({ "id": id, "url": st.url, "headers": st.headers })
            }
            _ => json!({}),
        };
        run(app, "enqueue", payload).await
    }

    /// Pochette pour l'écran verrouillé : URL d'image (http/https) ou pochette Subsonic du relais.
    async fn artwork(app: &App, url: &str) -> Option<Vec<u8>> {
        let u = reqwest::Url::parse(url).ok()?;
        let local = u.scheme() == "plexstream" || u.host_str().is_some_and(|h| h.starts_with("plexstream"));
        if local {
            let parts: Vec<&str> = u.path().trim_start_matches('/').split('/').collect();
            let ["ss", id, "cover"] = parts.as_slice() else { return None };
            let cover = u.query_pairs().find(|(k, _)| k == "id").map(|(_, v)| v.into_owned())?;
            let c = crate::subsonic::conn(app, id).await.ok()?;
            return crate::subsonic::cover_bytes(&app.http, &c, &cover, Some(600)).await.ok().map(|(b, _)| b);
        }
        if !matches!(u.scheme(), "http" | "https") {
            return None;
        }
        let r = app.http.get(u).timeout(std::time::Duration::from_secs(15)).send().await.ok()?;
        if !r.status().is_success() {
            return None;
        }
        let b = r.bytes().await.ok()?;
        (b.len() < 8 * 1024 * 1024).then(|| b.to_vec())
    }

    /// Métadonnées de l'écran verrouillé / du centre de contrôle (MPNowPlayingInfoCenter).
    pub async fn now_playing(app: AppHandle, title: String, artist: String, album: String, cover: Option<String>, duration_ms: Option<u64>) -> Result<(), String> {
        let art = match cover.filter(|c| !c.is_empty()) {
            Some(c) => artwork(&app.state::<App>(), &c).await.map(|b| base64(&b)),
            None => None,
        };
        let payload = json!({
            "title": title, "artist": artist, "album": album,
            "duration": duration_ms.map(|d| d as f64 / 1000.0).unwrap_or(0.0),
            "artwork": art.unwrap_or_default(),
        });
        run(app, "nowPlaying", payload).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn srv() -> ServerInfo {
        ServerInfo { name: "Maison".into(), machine_id: "abc123".into(), uri: "https://10-0-0-2.x.plex.direct:32400".into(), token: "TOKEN".into(), kind: "local".into() }
    }

    #[test]
    fn routes() {
        assert_eq!(
            parse("plexstream://localhost/part?key=%2Flibrary%2Fparts%2F42%2F1%2Ffile.flac").unwrap(),
            Route::Plex { srv: None, kind: Kind::Part("/library/parts/42/1/file.flac".into()) }
        );
        assert_eq!(
            parse("http://plexstream.localhost/f00d/transcode?rk=77&br=128").unwrap(),
            Route::Plex { srv: Some("f00d".into()), kind: Kind::Transcode("77".into(), 128) }
        );
        assert_eq!(
            parse("plexstream://localhost/ss/ss-1a2b/part?key=tr-9").unwrap(),
            Route::Subsonic { source: "ss-1a2b".into(), kind: Kind::Part("tr-9".into()) }
        );
        assert_eq!(
            parse("plexstream://localhost/ss/ss-1a2b/transcode?rk=tr-9&br=999").unwrap(),
            Route::Subsonic { source: "ss-1a2b".into(), kind: Kind::Transcode("tr-9".into(), 320) }
        );
        assert!(parse("plexstream://localhost/part?key=/library/parts/../../etc").is_err());
        assert!(parse("plexstream://localhost/transcode?rk=12a").is_err());
        assert!(parse("https://evil.example/part?key=/library/parts/1").is_err());
        assert!(parse("plexstream://localhost/cover?id=1").is_err());
    }

    #[test]
    fn urls() {
        let s = plex_stream(&srv(), "cid", &Kind::Part("/library/parts/42/1/file.flac".into()), "sess").unwrap();
        assert!(s.url.starts_with("https://10-0-0-2.x.plex.direct:32400/library/parts/42/1/file.flac?"));
        assert!(s.url.contains("X-Plex-Token=TOKEN"));
        assert_eq!(s.headers.get("X-Plex-Token").map(String::as_str), Some("TOKEN"));
        let t = plex_stream(&srv(), "cid", &Kind::Transcode("77".into(), 192), "sess").unwrap();
        assert!(t.url.contains("/music/:/transcode/universal/start.m3u8?"));
        assert!(t.url.contains("path=%2Flibrary%2Fmetadata%2F77") && t.url.contains("musicBitrate=192") && t.url.contains("protocol=hls"));
        let c = crate::subsonic::Conn::new("ss-1", "https://music.example/", "moi", "KEY", true);
        let u = subsonic_stream(&c, &Kind::Transcode("tr-9".into(), 128)).unwrap().url;
        assert!(u.starts_with("https://music.example/rest/stream.view?") && u.contains("apiKey=KEY") && u.contains("maxBitRate=128") && u.contains("estimateContentLength=true"));
        assert!(subsonic_stream(&c, &Kind::Part("tr-9".into())).unwrap().url.contains("format=raw"));
    }

    #[test]
    fn b64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0x00]), "//4A");
    }
}

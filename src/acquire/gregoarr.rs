//! Fournisseur gregoarr (catalogue YouTube Music, téléchargement puis import dans la bibliothèque).
//!
//! API (en-tête `X-Api-Key`) ; erreurs en JSON `{"error": "message en français"}`, remonté tel quel :
//! - `GET  /api/music/search?q=…`               → `{artists, albums, songs}` (≈ 20 par type, sans pagination)
//! - `GET  /api/music/preview/{browseId}`        → album et ses titres (`states` : état des titres déjà connus)
//! - `POST /api/music/albums` `{browseId, videoIds?}` → 201, AlbumDetail (idempotent)
//! - `GET  /api/music/albums`                    → demandes résumées (`origin` : "library" ou "reco")
//! - `GET  /api/music/albums/{id}`               → AlbumDetail (`trackList`)
//! - `GET  /api/music/queue`                     → pistes wanted, downloading, failed (200 au plus)
//! - `POST /api/music/albums/{id}/retry`         → 204
//! - `PUT  /api/music/albums/{id}/tracks` `{trackIds, wanted: false}` → 200 (409 si une piste se télécharge)
//! - `DELETE /api/music/albums/{id}`             → 204 (les fichiers déjà importés restent)
//!
//! Le parsing est tolérant : champs absents, `null`, nombres en texte, artistes en objets ou en
//! textes. Les demandes nées des Découvertes du jour (`origin: "reco"`) ne sont pas listées.

use super::model::*;
use reqwest::{Method, Url};
use serde_json::{json, Value};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(20);

pub struct Gregoarr {
    pub(super) base: String,
    pub(super) key: String,
    /// Clé d'appareil (« Bearer ») ; sinon clé d'API globale (« X-Api-Key »).
    pub(super) bearer: bool,
    pub(super) http: reqwest::Client,
}

/* ───────────── Lecture tolérante ───────────── */

fn s(v: &Value, k: &str) -> String {
    match &v[k] {
        Value::String(x) => x.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}
fn opt_id(v: &Value, k: &str) -> Option<String> {
    Some(s(v, k)).filter(|x| !x.is_empty())
}
fn num(v: &Value) -> u64 {
    match v {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f.round() as u64)).unwrap_or(0),
        Value::String(x) => x.trim().parse::<f64>().ok().filter(|f| *f >= 0.0).map(|f| f.round() as u64).unwrap_or(0),
        _ => 0,
    }
}
fn u(v: &Value, k: &str) -> u32 {
    num(&v[k]).min(u32::MAX as u64) as u32
}
/// Durée en secondes : nombre, ou texte « 3:45 » / « 1:02:03 ».
fn duration(v: &Value) -> u64 {
    if let Value::String(x) = v {
        if x.contains(':') {
            return x.trim().split(':').fold(0u64, |acc, p| acc * 60 + p.trim().parse::<u64>().unwrap_or(0));
        }
    }
    num(v)
}
/// Année : nombre, ou les 4 premiers chiffres d'un texte (« 2019 », « 2019-05-01 »).
fn year(v: &Value) -> u32 {
    match v {
        Value::String(x) => x.trim().get(..4).and_then(|y| y.parse().ok()).unwrap_or(0),
        other => num(other).min(9999) as u32,
    }
}
/// Artistes : `[{id, name}]`, `["nom"]` ou un texte seul.
fn artists(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a
            .iter()
            .map(|x| match x {
                Value::String(t) => t.trim().to_string(),
                o => s(o, "name"),
            })
            .filter(|t| !t.is_empty())
            .collect(),
        Value::String(t) if !t.trim().is_empty() => vec![t.trim().to_string()],
        Value::Object(_) => Some(s(v, "name")).filter(|t| !t.is_empty()).into_iter().collect(),
        _ => Vec::new(),
    }
}
fn list<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> {
    v[k].as_array().map(|a| a.iter()).into_iter().flatten().filter(|x| x.is_object())
}
fn kind(v: &Value) -> String {
    let k = s(v, "kind").to_lowercase();
    if k.is_empty() { "album".into() } else { k }
}
fn location(v: &Value) -> Option<Location> {
    let src = &v["source"];
    let l = Location { server: s(src, "server"), server_name: s(src, "serverName"), rating_key: s(src, "ratingKey") };
    (!l.server.is_empty() && !l.rating_key.is_empty()).then_some(l)
}

/* ───────────── Conversion vers les modèles neutres ───────────── */

pub(super) fn parse_search(v: &Value) -> SearchResults {
    let albums = list(v, "albums")
        .filter_map(|a| {
            let id = s(a, "browseId");
            (!id.is_empty()).then(|| Album { id, title: s(a, "title"), artist: s(a, "artist"), kind: kind(a), year: year(&a["year"]), cover: s(a, "cover"), request_id: opt_id(a, "albumId") })
        })
        .collect();
    let tracks = list(v, "songs")
        .filter_map(|t| {
            let id = s(t, "videoId");
            (!id.is_empty()).then(|| Track {
                id,
                title: s(t, "title"),
                artists: artists(&t["artists"]),
                album: s(t, "album"),
                album_id: s(t, "albumBrowseId"),
                duration: duration(&t["duration"]),
                cover: s(t, "cover"),
                requested: t["inLibrary"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    SearchResults { albums, tracks }
}

pub(super) fn parse_preview(v: &Value) -> AlbumPreview {
    let states = &v["states"];
    let mut tracks: Vec<PreviewTrack> = list(v, "tracks")
        .filter_map(|t| {
            let id = s(t, "videoId");
            (!id.is_empty()).then(|| PreviewTrack { state: s(states, &id), title: s(t, "title"), artists: artists(&t["artists"]), position: u(t, "position"), duration: duration(&t["duration"]), id })
        })
        .collect();
    // Positions absentes : ordre de la réponse.
    for (i, t) in tracks.iter_mut().enumerate() {
        if t.position == 0 {
            t.position = i as u32 + 1;
        }
    }
    AlbumPreview { id: s(v, "browseId"), title: s(v, "title"), artist: s(v, "artist"), kind: kind(v), year: year(&v["year"]), cover: s(v, "cover"), request_id: opt_id(v, "albumId"), tracks }
}

pub(super) fn parse_request(v: &Value) -> Request {
    let tracks: Vec<RequestTrack> = list(v, "trackList")
        .map(|t| RequestTrack {
            id: s(t, "id"),
            track_id: s(t, "videoId"),
            position: u(t, "position"),
            title: s(t, "title"),
            artists: artists(&t["artists"]),
            duration: duration(&t["duration"]),
            state: s(t, "state").to_lowercase(),
            error: s(t, "error"),
            attempts: u(t, "attempts"),
            location: location(t),
        })
        .collect();
    let count = |st: &str| tracks.iter().filter(|t| t.state == st).count() as u32;
    // Compteurs de la réponse ; à défaut (champ absent), calculés sur la liste des titres.
    let pick = |k: &str, f: &dyn Fn() -> u32| if v[k].is_null() { f() } else { u(v, k) };
    let total = pick("tracks", &|| tracks.len() as u32);
    let wanted = pick("wanted", &|| tracks.iter().filter(|t| t.state != "skipped").count() as u32);
    let done = pick("done", &|| count("done"));
    let failed = pick("failed", &|| count("failed"));
    let pending = pick("pending", &|| count("wanted") + count("downloading"));
    Request {
        id: s(v, "id"),
        album_id: s(v, "browseId"),
        title: s(v, "title"),
        artist: s(v, "artist"),
        kind: kind(v),
        year: year(&v["year"]),
        cover: s(v, "cover"),
        total,
        wanted,
        done,
        failed,
        pending,
        status: status_of(wanted, done, failed, pending).into(),
        last_change: s(v, "lastChange"),
        tracks,
    }
}

/// Demandes de la bibliothèque (pas celles des Découvertes du jour). Réponse en tableau, ou `{albums: […]}`.
pub(super) fn parse_list(v: &Value) -> Vec<Request> {
    let arr = if v.is_array() { v.as_array() } else { v["albums"].as_array() };
    arr.map(|a| a.iter().filter(|x| x.is_object() && s(x, "origin") != "reco").map(parse_request).filter(|r| !r.id.is_empty()).collect())
        .unwrap_or_default()
}

/// File : tableau, ou `{tracks: […]}` / `{queue: […]}`.
pub(super) fn parse_queue(v: &Value) -> Vec<QueueItem> {
    let arr = v.as_array().or_else(|| v["tracks"].as_array()).or_else(|| v["queue"].as_array());
    arr.map(|a| {
        a.iter()
            .filter(|x| x.is_object())
            .map(|t| QueueItem {
                request_id: s(t, "albumId"),
                id: s(t, "id"),
                track_id: s(t, "videoId"),
                title: s(t, "title"),
                artists: artists(&t["artists"]),
                state: s(t, "state").to_lowercase(),
                error: s(t, "error"),
                album_title: s(t, "albumTitle"),
                artist: s(t, "artist"),
                cover: s(t, "cover"),
            })
            .collect()
    })
    .unwrap_or_default()
}

/// Message d'erreur d'une réponse : le champ `error` de gregoarr tel quel, sinon un message générique.
pub(super) fn error_message(status: u16, body: &[u8]) -> String {
    if let Some(m) = serde_json::from_slice::<Value>(body).ok().map(|v| s(&v, "error")).filter(|m| !m.is_empty()) {
        return m;
    }
    match status {
        401 | 403 => "Clé d'API refusée par gregoarr".into(),
        404 => "Introuvable chez gregoarr (404) : version trop ancienne ?".into(),
        s => format!("gregoarr a répondu {s}"),
    }
}

/// Identifiant sûr à placer dans un chemin d'URL (ids YouTube Music, ids de demande).
pub(super) fn safe_id(id: &str) -> Result<&str, String> {
    let id = id.trim();
    if id.is_empty() || id.len() > 100 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return Err("Identifiant invalide".into());
    }
    Ok(id)
}

/* ───────────── Requêtes ───────────── */

impl Gregoarr {
    fn url(&self, segs: &[&str]) -> Result<Url, String> {
        let mut u = Url::parse(&self.base).map_err(|_| "Adresse de gregoarr invalide".to_string())?;
        u.path_segments_mut().map_err(|_| "Adresse de gregoarr invalide".to_string())?.pop_if_empty().extend(["api", "music"]).extend(segs);
        Ok(u)
    }

    async fn call(&self, method: Method, u: Url, body: Option<Value>) -> Result<Value, String> {
        let rb = self.http.request(method, u);
        let mut rb = if self.bearer { rb.bearer_auth(&self.key) } else { rb.header("X-Api-Key", &self.key) }.header("Accept", "application/json").timeout(TIMEOUT);
        if let Some(b) = body {
            rb = rb.json(&b);
        }
        let r = rb.send().await.map_err(|e| if e.is_timeout() { "gregoarr ne répond pas (délai dépassé)".to_string() } else { "gregoarr est injoignable".to_string() })?;
        let status = r.status().as_u16();
        let bytes = r.bytes().await.map_err(|_| "Réponse de gregoarr interrompue".to_string())?;
        if !(200..300).contains(&status) {
            return Err(error_message(status, &bytes));
        }
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|_| "Réponse de gregoarr illisible".to_string())
    }

    pub async fn search(&self, q: &str) -> Result<SearchResults, String> {
        let mut u = self.url(&["search"])?;
        u.query_pairs_mut().append_pair("q", q);
        Ok(parse_search(&self.call(Method::GET, u, None).await?))
    }
    pub async fn preview(&self, album_id: &str) -> Result<AlbumPreview, String> {
        let v = self.call(Method::GET, self.url(&["preview", safe_id(album_id)?])?, None).await?;
        let mut p = parse_preview(&v);
        if p.id.is_empty() {
            p.id = album_id.to_string();
        }
        Ok(p)
    }
    pub async fn request(&self, album_id: &str, track_ids: Option<Vec<String>>) -> Result<Request, String> {
        let mut body = json!({ "browseId": safe_id(album_id)? });
        if let Some(ids) = track_ids {
            let ids = ids.iter().map(|i| safe_id(i).map(str::to_string)).collect::<Result<Vec<_>, _>>()?;
            if ids.is_empty() {
                return Err("Choisis au moins un titre".into());
            }
            body["videoIds"] = json!(ids);
        }
        Ok(parse_request(&self.call(Method::POST, self.url(&["albums"])?, Some(body)).await?))
    }
    pub async fn album(&self, id: &str) -> Result<Request, String> {
        Ok(parse_request(&self.call(Method::GET, self.url(&["albums", safe_id(id)?])?, None).await?))
    }
    pub async fn list(&self) -> Result<Vec<Request>, String> {
        Ok(parse_list(&self.call(Method::GET, self.url(&["albums"])?, None).await?))
    }
    pub async fn queue(&self) -> Result<Vec<QueueItem>, String> {
        Ok(parse_queue(&self.call(Method::GET, self.url(&["queue"])?, None).await?))
    }
    pub async fn retry(&self, id: &str) -> Result<(), String> {
        self.call(Method::POST, self.url(&["albums", safe_id(id)?, "retry"])?, None).await.map(|_| ())
    }
    pub async fn cancel_tracks(&self, id: &str, track_ids: &[String]) -> Result<(), String> {
        if track_ids.is_empty() {
            return Ok(());
        }
        // Ids de pistes numériques chez gregoarr : envoyés comme nombres quand c'en sont.
        let ids: Vec<Value> = track_ids
            .iter()
            .map(|t| safe_id(t).map(|t| t.parse::<u64>().map(Value::from).unwrap_or_else(|_| Value::from(t))))
            .collect::<Result<_, _>>()?;
        self.call(Method::PUT, self.url(&["albums", safe_id(id)?, "tracks"])?, Some(json!({ "trackIds": ids, "wanted": false }))).await.map(|_| ())
    }
    pub async fn delete(&self, id: &str) -> Result<(), String> {
        self.call(Method::DELETE, self.url(&["albums", safe_id(id)?])?, None).await.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    const SEARCH: &str = r#"{
      "artists":[{"id":"UCabcdefghijklmnopqrstuv","name":"Artiste Démo","photo":"https://example.invalid/p.jpg"}],
      "albums":[
        {"browseId":"MPREb_AAAAAAAAAAA","title":"Album Un","artist":"Artiste Démo","kind":"Album","year":"2019","cover":"https://example.invalid/a.jpg"},
        {"browseId":"MPREb_BBBBBBBBBBB","title":"Single Deux","artist":"Artiste Démo","kind":"Single","year":2021,"cover":null,"albumId":42},
        {"title":"Sans identifiant"}
      ],
      "songs":[
        {"videoId":"abcdefghijk","title":"Titre Un","artists":[{"id":"UCx","name":"Artiste Démo"},{"id":null,"name":"Invité"}],"album":"Album Un","albumBrowseId":"MPREb_AAAAAAAAAAA","duration":215,"cover":"https://example.invalid/t.jpg","inLibrary":true},
        {"videoId":"lmnopqrstuv","title":"Titre Deux","artists":["Autre"],"duration":"3:05"},
        {"videoId":null,"title":"Ignoré"}
      ]}"#;

    #[test]
    fn recherche() {
        let r = parse_search(&serde_json::from_str(SEARCH).unwrap());
        assert_eq!(r.albums.len(), 2);
        assert_eq!(r.albums[0], Album { id: "MPREb_AAAAAAAAAAA".into(), title: "Album Un".into(), artist: "Artiste Démo".into(), kind: "album".into(), year: 2019, cover: "https://example.invalid/a.jpg".into(), request_id: None });
        assert_eq!((r.albums[1].kind.as_str(), r.albums[1].year, r.albums[1].cover.as_str(), r.albums[1].request_id.as_deref()), ("single", 2021, "", Some("42")));
        assert_eq!(r.tracks.len(), 2);
        assert_eq!(r.tracks[0].artists, vec!["Artiste Démo", "Invité"]);
        assert_eq!((r.tracks[0].duration, r.tracks[0].requested, r.tracks[0].album_id.as_str()), (215, true, "MPREb_AAAAAAAAAAA"));
        // Champs absents : valeurs vides, pas d'erreur.
        assert_eq!((r.tracks[1].duration, r.tracks[1].requested, r.tracks[1].album_id.as_str(), r.tracks[1].artists.clone()), (185, false, "", vec!["Autre".to_string()]));
        // Réponse vide ou inattendue.
        assert_eq!(parse_search(&serde_json::json!({})), SearchResults::default());
        assert_eq!(parse_search(&serde_json::json!({"albums": null, "songs": "x"})), SearchResults::default());
    }

    #[test]
    fn apercu() {
        let v = serde_json::json!({
            "browseId":"MPREb_AAAAAAAAAAA","title":"Album Un","artist":"Artiste Démo","kind":"EP","year":2019,"cover":"c",
            "tracks":[{"videoId":"abcdefghijk","title":"Un","artists":[{"name":"A"}],"position":1,"duration":200},
                      {"videoId":"lmnopqrstuv","title":"Deux","artists":[],"duration":100}],
            "albumId":7,"states":{"abcdefghijk":"done"}});
        let p = parse_preview(&v);
        assert_eq!((p.kind.as_str(), p.request_id.as_deref(), p.tracks.len()), ("ep", Some("7"), 2));
        assert_eq!((p.tracks[0].state.as_str(), p.tracks[1].state.as_str(), p.tracks[1].position), ("done", "", 2));
        let bare = parse_preview(&serde_json::json!({"browseId":"MPREb_X","tracks":[]}));
        assert_eq!((bare.request_id, bare.tracks.len(), bare.kind.as_str()), (None, 0, "album"));
    }

    #[test]
    fn demande() {
        let v = serde_json::json!({
            "id":12,"browseId":"MPREb_AAAAAAAAAAA","title":"Album Un","artist":"Artiste Démo","year":2019,"cover":"c","kind":"Album",
            "tracks":4,"wanted":3,"done":1,"failed":1,"pending":1,"size":1234,"lastChange":"2026-12-18T10:00:00Z","origin":"library",
            "trackList":[
              {"id":100,"videoId":"abcdefghijk","position":1,"title":"Un","artists":[{"name":"A"}],"duration":200,"state":"done","attempts":1,"path":"/m/a.flac","size":10,"downloadedAt":"x",
               "source":{"server":"machine-demo","serverName":"Serveur démo","ratingKey":"555"}},
              {"id":101,"videoId":"lmnopqrstuv","position":2,"title":"Deux","artists":[],"duration":100,"state":"failed","error":"Vidéo indisponible","attempts":3},
              {"id":102,"videoId":"wxyzabcdefg","position":3,"title":"Trois","state":"downloading","attempts":0},
              {"id":103,"videoId":"hijklmnopqr","position":4,"title":"Quatre","state":"skipped"}]});
        let r = parse_request(&v);
        assert_eq!((r.id.as_str(), r.status.as_str(), r.total, r.wanted, r.done, r.failed, r.pending), ("12", "active", 4, 3, 1, 1, 1));
        assert_eq!(r.tracks[0].location, Some(Location { server: "machine-demo".into(), server_name: "Serveur démo".into(), rating_key: "555".into() }));
        assert_eq!((r.tracks[1].error.as_str(), r.tracks[1].attempts, r.tracks[1].location.clone()), ("Vidéo indisponible", 3, None));
        // Compteurs absents : recalculés sur la liste.
        let mut v2 = v.clone();
        for k in ["tracks", "wanted", "done", "failed", "pending"] {
            v2.as_object_mut().unwrap().remove(k);
        }
        let r2 = parse_request(&v2);
        assert_eq!((r2.total, r2.wanted, r2.done, r2.failed, r2.pending), (4, 3, 1, 1, 1));
        // Échec, importé.
        let st = |w, d, f, p| parse_request(&serde_json::json!({"id":1,"wanted":w,"done":d,"failed":f,"pending":p})).status;
        assert_eq!(st(3, 2, 1, 0), "failed");
        assert_eq!(st(3, 3, 0, 0), "ready");
    }

    #[test]
    fn liste_et_file() {
        let l = parse_list(&serde_json::json!([
            {"id":1,"browseId":"MPREb_A","title":"A","wanted":2,"done":0,"failed":0,"pending":2,"origin":"library"},
            {"id":2,"browseId":"MPREb_B","title":"B","wanted":1,"done":1,"failed":0,"pending":0,"origin":"reco"},
            {"id":3,"browseId":"MPREb_C","title":"C","wanted":1,"done":0,"failed":1,"pending":0},
            {"title":"sans id"}]));
        assert_eq!(l.iter().map(|r| (r.id.as_str(), r.status.as_str())).collect::<Vec<_>>(), vec![("1", "active"), ("3", "failed")]);
        assert_eq!(parse_list(&serde_json::json!({"albums":[{"id":"9","origin":"library"}]})).len(), 1);
        assert!(parse_list(&serde_json::json!({})).is_empty());
        let q = parse_queue(&serde_json::json!([
            {"id":100,"videoId":"abcdefghijk","title":"Un","artists":[{"name":"A"}],"state":"downloading","albumId":12,"albumTitle":"Album Un","artist":"A","cover":"c"},
            {"id":101,"videoId":"lmnopqrstuv","title":"Deux","state":"failed","error":"Vidéo indisponible","albumId":12}]));
        assert_eq!(q.len(), 2);
        assert_eq!((q[0].request_id.as_str(), q[0].state.as_str(), q[0].album_title.as_str()), ("12", "downloading", "Album Un"));
        assert_eq!((q[1].error.as_str(), q[1].artist.as_str(), q[1].cover.as_str()), ("Vidéo indisponible", "", ""));
        assert!(parse_queue(&Value::Null).is_empty());
    }

    #[test]
    fn erreurs_et_ids() {
        assert_eq!(error_message(409, r#"{"error":"Un titre est en cours de téléchargement"}"#.as_bytes()), "Un titre est en cours de téléchargement");
        assert_eq!(error_message(502, b"<html>"), "gregoarr a répondu 502");
        assert_eq!(error_message(401, b""), "Clé d'API refusée par gregoarr");
        assert!(safe_id("MPREb_abc-DEF123").is_ok());
        assert!(safe_id("../x").is_err());
        assert!(safe_id("").is_err());
        assert!(safe_id("a b").is_err());
    }

    /* ── Mini serveur HTTP : handler(méthode, chemin, en-têtes en minuscules, corps) → (statut, corps) ── */
    type Handler = dyn Fn(&str, &str, &str, &str) -> (u16, String) + Send + Sync;
    fn serve(h: Arc<Handler>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for st in l.incoming() {
                let Ok(mut st) = st else { continue };
                let mut buf = Vec::new();
                let mut b = [0u8; 4096];
                let head_end = loop {
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                    match st.read(&mut b) {
                        Ok(0) | Err(_) => break buf.len(),
                        Ok(n) => buf.extend_from_slice(&b[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let len = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                while buf.len() < head_end + len {
                    match st.read(&mut b) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&b[..n]),
                    }
                }
                let body = String::from_utf8_lossy(&buf[head_end..]).to_string();
                let mut first = head.lines().next().unwrap_or("").split_whitespace();
                let (m, p) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
                let (code, out) = h(&m, &p, &head.to_lowercase(), &body);
                let _ = write!(st, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
            }
        });
        format!("http://{addr}")
    }
    fn run<F: std::future::Future>(f: F) -> F::Output {
        tauri::async_runtime::block_on(f)
    }

    #[test]
    fn appels_http() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let s2 = seen.clone();
        let base = serve(Arc::new(move |m, p, h, body| {
            s2.lock().unwrap().push(format!("{m} {p} {body}"));
            if !h.contains("x-api-key: cle-factice") {
                return (401, String::new());
            }
            match (m, p) {
                ("GET", p) if p.starts_with("/api/music/search?q=") => (200, SEARCH.into()),
                ("GET", "/api/music/preview/MPREb_AAAAAAAAAAA") => (200, r#"{"browseId":"MPREb_AAAAAAAAAAA","title":"Album Un","tracks":[{"videoId":"abcdefghijk","title":"Un"}],"states":{}}"#.into()),
                ("GET", "/api/music/preview/MPREb_INCONNU") => (404, r#"{"error":"Album inconnu"}"#.into()),
                ("POST", "/api/music/albums") if body.contains("MPREb_PLEIN") => (409, r#"{"error":"Aucun dossier musique configuré"}"#.into()),
                ("POST", "/api/music/albums") => (201, r#"{"id":5,"browseId":"MPREb_AAAAAAAAAAA","wanted":1,"done":0,"failed":0,"pending":1,"trackList":[]}"#.into()),
                ("GET", "/api/music/albums") => (200, r#"[{"id":5,"origin":"library","pending":1,"wanted":1},{"id":6,"origin":"reco"}]"#.into()),
                ("GET", "/api/music/albums/5") => (200, r#"{"id":5,"wanted":1,"done":1,"failed":0,"pending":0}"#.into()),
                ("GET", "/api/music/queue") => (502, r#"{"error":"YouTube Music est injoignable"}"#.into()),
                ("POST", "/api/music/albums/5/retry") => (204, String::new()),
                ("PUT", "/api/music/albums/5/tracks") => (200, "{}".into()),
                ("DELETE", "/api/music/albums/5") => (204, String::new()),
                _ => (404, String::new()),
            }
        }));
        let g = Gregoarr { base: format!("{base}/"), key: "cle-factice".into(), bearer: false, http: reqwest::Client::new() };
        let r = run(g.search("Démo & co")).unwrap();
        assert_eq!((r.albums.len(), r.tracks.len()), (2, 2));
        assert!(seen.lock().unwrap()[0].contains("q=D%C3%A9mo+%26+co"));
        assert_eq!(run(g.preview("MPREb_AAAAAAAAAAA")).unwrap().tracks.len(), 1);
        assert_eq!(run(g.preview("MPREb_INCONNU")).unwrap_err(), "Album inconnu");
        assert!(run(g.preview("../../etc")).is_err());
        let req = run(g.request("MPREb_AAAAAAAAAAA", Some(vec!["abcdefghijk".into()]))).unwrap();
        assert_eq!((req.id.as_str(), req.status.as_str()), ("5", "active"));
        assert!(seen.lock().unwrap().last().unwrap().contains(r#""videoIds":["abcdefghijk"]"#));
        assert_eq!(run(g.request("MPREb_PLEIN", None)).unwrap_err(), "Aucun dossier musique configuré");
        assert!(run(g.request("MPREb_AAAAAAAAAAA", Some(vec![]))).is_err());
        assert_eq!(run(g.list()).unwrap().len(), 1);
        assert_eq!(run(g.album("5")).unwrap().status, "ready");
        assert_eq!(run(g.queue()).unwrap_err(), "YouTube Music est injoignable");
        run(g.retry("5")).unwrap();
        run(g.cancel_tracks("5", &["100".into(), "101".into()])).unwrap();
        assert!(seen.lock().unwrap().last().unwrap().contains(r#""trackIds":[100,101],"wanted":false"#));
        run(g.delete("5")).unwrap();
        let bad = Gregoarr { base, key: "mauvaise".into(), bearer: false, http: reqwest::Client::new() };
        assert_eq!(run(bad.list()).unwrap_err(), "Clé d'API refusée par gregoarr");
    }
}

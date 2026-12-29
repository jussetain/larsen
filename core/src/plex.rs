//! Client Plex : connexion par PIN plex.tv, découverte des serveurs (le sien et ceux partagés
//! par des amis), requêtes JSON, et conversion des réponses en modèles typés.
//!
//! Repris de l'app de bureau (src/plex.rs, src/multi.rs, src/native_audio.rs), sans Tauri.
//! Chaque serveur est interrogé avec SON jeton d'accès (`accessToken` de plex.tv) : le jeton du
//! compte plex.tv ne part jamais vers un serveur, et le jeton d'un serveur ne part que vers lui.

use larsen_index::matching::{pick, Query};
use crate::model::*;
use crate::util::{arr, enc, f, fopt, n, norm, opt, pos, s, truthy, u32_of};
use futures::future::join_all;
use reqwest::{Client, Method, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

pub const PRODUCT: &str = "Larsen";
pub const LIBRARY_ID: &str = "com.plexapp.plugins.library";
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
/// Second essai, plus patient, des adresses locales avant de se rabattre sur un relais Plex
/// (un Wi-Fi qui vient de se réveiller peut rater le premier essai).
const LOCAL_RETRY_TIMEOUT: Duration = Duration::from_secs(8);
/// Adresse publique ou relais : on retente une meilleure adresse au plus à ce rythme.
pub const UPGRADE_EVERY: Duration = Duration::from_secs(120);
const TIMEOUT: Duration = Duration::from_secs(20);

/// Serveur Plex mémorisé (config.json). Le jeton est dans le trousseau, pas ici.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub machine_id: String,
    pub name: String,
    pub uri: String,
    pub owned: bool,
    /// « local », « remote » ou « relay ».
    pub kind: String,
}

/// Connexion prête à l'emploi (jeton compris) : ne quitte jamais le côté Rust.
#[derive(Debug, Clone)]
#[allow(dead_code)] // identifiant gardé pour le débogage
pub struct Conn {
    pub machine_id: String,
    pub uri: String,
    pub token: String,
}


pub fn source_id(machine_id: &str) -> String {
    format!("plex:{machine_id}")
}

/// « plex:<machineId> » → machineId.
pub fn machine_of(source_id: &str) -> Option<&str> {
    source_id.strip_prefix("plex:").filter(|m| !m.is_empty() && !m.contains('/'))
}

/// Erreur d'appel : `net` = serveur injoignable (l'adresse a peut-être changé).
#[derive(Debug)]
pub struct Fail {
    pub net: bool,
    pub msg: String,
}

impl From<Fail> for crate::error::CoreError {
    fn from(f: Fail) -> Self {
        crate::error::CoreError::msg(f.msg)
    }
}

pub fn req(http: &Client, method: Method, url: &str, cid: &str, token: Option<&str>) -> RequestBuilder {
    let mut r = http
        .request(method, url)
        .header("Accept", "application/json")
        .header("X-Plex-Product", PRODUCT)
        .header("X-Plex-Version", env!("CARGO_PKG_VERSION"))
        .header("X-Plex-Client-Identifier", cid)
        .header("X-Plex-Platform", "iOS")
        .header("X-Plex-Device", "iPhone")
        .header("X-Plex-Device-Name", "Larsen (iPhone)")
        .header("X-Plex-Model", "iPhone")
        .header("X-Plex-Language", "fr");
    if let Some(t) = token {
        r = r.header("X-Plex-Token", t);
    }
    r
}

/* ───────────────────────── Compte plex.tv ───────────────────────── */

#[derive(Deserialize)]
struct PinResp {
    id: u64,
    code: String,
}

/// Nouveau PIN. `strong` : code long pour la page d'autorisation ; sinon code à 4 caractères
/// à saisir sur plex.tv/link.
pub async fn create_pin(http: &Client, cid: &str, strong: bool) -> Result<(u64, String), String> {
    let url = format!("https://plex.tv/api/v2/pins?strong={strong}");
    let r = req(http, Method::POST, &url, cid, None)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("Impossible de joindre plex.tv : {e}"))?;
    if !r.status().is_success() {
        return Err(format!("plex.tv a répondu {}", r.status()));
    }
    let p: PinResp = r.json().await.map_err(|e| e.to_string())?;
    Ok((p.id, p.code))
}

/// Page d'autorisation plex.tv ; au retour, plex.tv ouvre `larsen://plex-auth`
/// (ce qui ferme la feuille ASWebAuthenticationSession).
pub fn auth_url(cid: &str, code: &str) -> String {
    format!(
        "https://app.plex.tv/auth#?clientID={cid}&code={code}&forwardUrl={}&context%5Bdevice%5D%5Bproduct%5D={PRODUCT}",
        enc("larsen://plex-auth")
    )
}

/// Jeton du compte si le PIN a été autorisé, None sinon.
pub fn pin_token(v: &Value) -> Option<String> {
    v["authToken"].as_str().map(str::to_string).filter(|t| !t.is_empty())
}

pub async fn check_pin(http: &Client, cid: &str, id: u64) -> Result<Option<String>, String> {
    let url = format!("https://plex.tv/api/v2/pins/{id}");
    let r = req(http, Method::GET, &url, cid, None).timeout(TIMEOUT).send().await.map_err(|e| e.to_string())?;
    if r.status().as_u16() == 404 {
        return Err("Code expiré : recommencez la connexion.".into());
    }
    if !r.status().is_success() {
        return Err(format!("plex.tv a répondu {}", r.status()));
    }
    let v: Value = r.json().await.map_err(|e| e.to_string())?;
    Ok(pin_token(&v))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    pub name: String,
    pub client_identifier: String,
    #[serde(default)]
    pub provides: String,
    pub access_token: Option<String>,
    #[serde(default)]
    pub owned: bool,
    #[serde(default)]
    pub presence: bool,
    #[serde(default)]
    pub connections: Vec<ResConn>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ResConn {
    pub uri: String,
    #[serde(default)]
    pub local: bool,
    #[serde(default)]
    pub relay: bool,
}

/// Serveurs Plex Media Server du compte (plex.tv/api/v2/resources), les siens d'abord.
pub fn parse_resources(bytes: &[u8]) -> Result<Vec<Resource>, String> {
    let all: Vec<Resource> = serde_json::from_slice(bytes).map_err(|e| format!("Réponse plex.tv illisible : {e}"))?;
    let mut out: Vec<Resource> = all
        .into_iter()
        .filter(|r| r.provides.split(',').any(|p| p.trim() == "server"))
        .collect();
    out.sort_by_key(|r| (!r.owned, !r.presence));
    Ok(out)
}

pub async fn resources(http: &Client, cid: &str, account_token: &str) -> Result<Vec<Resource>, String> {
    let r = req(
        http,
        Method::GET,
        "https://plex.tv/api/v2/resources?includeHttps=1&includeRelay=1&includeIPv6=1",
        cid,
        Some(account_token),
    )
    .timeout(TIMEOUT)
    .send()
    .await
    .map_err(|e| format!("Impossible de joindre plex.tv : {e}"))?;
    if r.status().as_u16() == 401 {
        return Err("Session Plex expirée, reconnectez-vous.".into());
    }
    if !r.status().is_success() {
        return Err(format!("plex.tv a répondu {}", r.status()));
    }
    let b = r.bytes().await.map_err(|e| e.to_string())?;
    parse_resources(&b)
}

pub async fn probe(http: &Client, cid: &str, uri: &str, token: &str) -> bool {
    probe_within(http, cid, uri, token, PROBE_TIMEOUT).await
}

async fn probe_within(http: &Client, cid: &str, uri: &str, token: &str, timeout: Duration) -> bool {
    match req(http, Method::GET, &format!("{uri}/identity"), cid, Some(token)).timeout(timeout).send().await {
        Ok(r) => r.status().is_success(),
        Err(_) => false,
    }
}

/// Ordre de préférence des connexions : locale directe > distante directe > relais, https d'abord.
pub fn sort_connections(conns: &mut [ResConn]) {
    conns.sort_by_key(|c| (c.relay, !c.local, !c.uri.starts_with("https")));
}

/// Meilleure connexion qui a répondu (`ok` suit l'ordre de `conns`, déjà triées).
pub fn best(ok: &[bool]) -> Option<usize> {
    ok.iter().position(|&b| b)
}

/// Adresses locales à réessayer plus longtemps : seulement si rien n'a répondu ou si la
/// meilleure réponse vient d'un relais (lent, et qui ne sert pas les conversions HLS).
pub fn local_retries(conns: &[ResConn], winner: Option<usize>) -> Vec<usize> {
    if winner.is_some_and(|w| !conns[w].relay) {
        return Vec::new();
    }
    conns.iter().enumerate().filter(|(i, c)| c.local && !c.relay && Some(*i) != winner).map(|(i, _)| i).collect()
}

/// Adresse enregistrée à remplacer si possible : publique (« remote ») ou relais, et dernier
/// essai de remplacement absent ou plus vieux que `UPGRADE_EVERY`.
pub fn upgrade_due(kind: &str, since_last_try: Option<Duration>) -> bool {
    matches!(kind, "remote" | "relay") && since_last_try.map_or(true, |d| d >= UPGRADE_EVERY)
}

/// Teste toutes les connexions d'un serveur en parallèle et garde la meilleure qui répond.
/// Jamais le jeton du compte : sans jeton propre au serveur, on n'y va pas.
pub async fn connect(http: &Client, cid: &str, res: &Resource) -> Option<(Server, String)> {
    let token = res.access_token.clone().filter(|t| !t.is_empty())?;
    let mut conns = res.connections.clone();
    sort_connections(&mut conns);
    let ok = join_all(conns.iter().map(|c| probe(http, cid, &c.uri, &token))).await;
    let mut winner = best(&ok);
    let retry = local_retries(&conns, winner);
    if !retry.is_empty() {
        let again = join_all(retry.iter().map(|&i| probe_within(http, cid, &conns[i].uri, &token, LOCAL_RETRY_TIMEOUT))).await;
        if let Some(k) = best(&again) {
            winner = Some(retry[k]);
        }
    }
    let c = conns[winner?].clone();
    let kind = if c.relay { "relay" } else if c.local { "local" } else { "remote" };
    Some((
        Server { machine_id: res.client_identifier.clone(), name: res.name.clone(), uri: c.uri, owned: res.owned, kind: kind.into() },
        token,
    ))
}

/* ───────────────────────── Requêtes au serveur ───────────────────────── */

pub async fn send(http: &Client, cid: &str, c: &Conn, method: Method, path: &str) -> Result<Value, Fail> {
    let url = format!("{}{}", c.uri, path);
    let r = req(http, method, &url, cid, Some(&c.token))
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| Fail { net: true, msg: format!("Serveur Plex injoignable : {}", e.without_url()) })?;
    let st = r.status();
    if st.as_u16() == 401 {
        return Err(Fail { net: false, msg: "Accès refusé par le serveur Plex (reconnectez-vous).".into() });
    }
    if !st.is_success() {
        return Err(Fail { net: false, msg: format!("Plex a répondu {st}") });
    }
    let bytes = r.bytes().await.map_err(|e| Fail { net: true, msg: e.to_string() })?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// Contenu brut (paroles : LRC, texte, XML ou JSON selon le serveur).
pub async fn get_text(http: &Client, cid: &str, c: &Conn, path: &str) -> Result<String, Fail> {
    let url = format!("{}{}", c.uri, path);
    let r = req(http, Method::GET, &url, cid, Some(&c.token))
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| Fail { net: true, msg: format!("Serveur Plex injoignable : {}", e.without_url()) })?;
    if !r.status().is_success() {
        return Err(Fail { net: false, msg: format!("Plex a répondu {}", r.status()) });
    }
    r.text().await.map_err(|e| Fail { net: true, msg: e.to_string() })
}

/// Sections musicales (type « artist ») : (clé, titre).
pub fn parse_sections(v: &Value) -> Vec<(String, String)> {
    arr(&v["MediaContainer"], "Directory")
        .iter()
        .filter(|d| d["type"].as_str() == Some("artist"))
        .map(|d| (s(d, "key"), s(d, "title")))
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

/// Sections de films (« movie ») et de séries (« show ») : (clé, titre, nature).
pub fn parse_video_sections(v: &Value) -> Vec<(String, String, VideoKind)> {
    arr(&v["MediaContainer"], "Directory")
        .iter()
        .filter_map(|d| {
            let kind = match d["type"].as_str() {
                Some("movie") => VideoKind::Movie,
                Some("show") => VideoKind::Show,
                _ => return None,
            };
            Some((s(d, "key"), s(d, "title"), kind))
        })
        .filter(|(k, _, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric()))
        .collect()
}

/// Éléments d'une réponse (MediaContainer.Metadata).
pub fn items(v: &Value) -> &[Value] {
    arr(&v["MediaContainer"], "Metadata")
}

/// Pagination Plex dans l'URL.
pub fn page(offset: u32, limit: u32) -> String {
    format!("X-Plex-Container-Start={offset}&X-Plex-Container-Size={limit}")
}

/* ───────────────────────── Conversion en modèles ───────────────────────── */

fn art(src: &str, path: Option<String>) -> Option<String> {
    path.map(|p| format!("{src}|{p}"))
}

/// Note Plex (0–10) bornée.
fn rating_of(v: &Value) -> u8 {
    crate::util::f(v, "userRating").round().clamp(0.0, 10.0) as u8
}

/// Flux audio (streamType 2) du premier fichier d'un titre.
fn audio_stream(v: &Value) -> Option<&Value> {
    arr(v, "Media")
        .iter()
        .flat_map(|m| arr(m, "Part"))
        .flat_map(|p| arr(p, "Stream"))
        .find(|st| n(st, "streamType") == 2)
}

/// Identifiant MusicBrainz parmi les Guid (réponses demandées avec includeGuids=1).
fn mbid_of(v: &Value) -> Option<String> {
    arr(v, "Guid").iter().find_map(|g| s(g, "id").strip_prefix("mbid://").map(str::to_string)).filter(|x| !x.is_empty())
}

pub fn track(v: &Value, src: &str) -> Track {
    let id = s(v, "ratingKey");
    let media = v["Media"].get(0).cloned().unwrap_or(Value::Null);
    let part = media["Part"].get(0).cloned().unwrap_or(Value::Null);
    let audio = audio_stream(v);
    let rating = rating_of(v);
    // « originalTitle » : artiste du titre (featurings, compilations) ; sinon artiste de l'album.
    let artist = opt(v, "originalTitle").unwrap_or_else(|| s(v, "grandparentTitle"));
    let thumb = opt(v, "parentThumb").or_else(|| opt(v, "thumb")).or_else(|| opt(v, "grandparentThumb"));
    Track {
        uid: uid(src, &id),
        source_id: src.to_string(),
        title: s(v, "title"),
        artist,
        album: s(v, "parentTitle"),
        album_id: opt(v, "parentRatingKey"),
        artist_id: opt(v, "grandparentRatingKey"),
        duration_ms: n(v, "duration").max(0) as u64,
        track_number: u32_of(v, "index"),
        disc_number: u32_of(v, "parentIndex").max(1),
        artwork: art(src, thumb),
        rating,
        liked: rating >= 10,
        part_key: opt(&part, "key").filter(|k| k.starts_with("/library/parts/")),
        codec: s(&media, "audioCodec").to_ascii_lowercase(),
        bitrate: u32_of(&media, "bitrate"),
        guid: opt(v, "guid").filter(|g| g.starts_with("plex://")),
        mbid: mbid_of(v),
        gain_db: audio.and_then(|a| fopt(a, "gain")).map(|x| x as f32),
        album_gain_db: audio.and_then(|a| fopt(a, "albumGain")).map(|x| x as f32),
        peak: audio.and_then(|a| fopt(a, "peak")).map(|x| x as f32),
        album_peak: audio.and_then(|a| fopt(a, "albumPeak")).map(|x| x as f32),
        playlist_item_id: opt(v, "playlistItemID"),
        id,
    }
}

/// Genre d'album comme library.js `albumKind` : Format / Subformat de PMS, sinon le titre.
pub fn album_kind(v: &Value) -> String {
    let mut tags: Vec<String> = ["Format", "Subformat"].iter().flat_map(|k| arr(v, k)).map(|t| norm(&s(t, "tag"))).collect();
    if let Some(st) = opt(v, "subtype") {
        tags.push(norm(&st));
    }
    let has = |f: &dyn Fn(&str) -> bool| tags.iter().any(|t| f(t));
    let kind = if has(&|t| t.contains("live") || t.contains("concert")) {
        "live"
    } else if has(&|t| ["compil", "soundtrack", "bande originale", "best of"].iter().any(|k| t.contains(k))) {
        "compilation"
    } else if has(&|t| t.starts_with("single")) {
        "single"
    } else if has(&|t| t.starts_with("ep") || t.starts_with("remix")) {
        "ep"
    } else if has(&|t| ["album", "demo", "mixtape"].iter().any(|k| t.contains(k))) {
        "album"
    } else {
        let words: Vec<String> = norm(&s(v, "title")).split(|c: char| !c.is_alphanumeric() && c != '\'').map(str::to_string).collect();
        let w = |x: &str| words.iter().any(|y| y == x);
        let title = words.join(" ");
        let leaves = n(v, "leafCount");
        if w("live") || w("unplugged") || title.contains("en concert") || title.contains("in concert") || title.contains("en public") {
            "live"
        } else if ["best of", "greatest hits", "the very best", "anthology", "anthologie", "integrale", "compilation", "collection", "essentials"]
            .iter()
            .any(|k| title.contains(k))
        {
            "compilation"
        } else if w("single") || (leaves > 0 && leaves <= 3) {
            "single"
        } else if w("ep") || w("remixes") || (leaves > 0 && leaves <= 5) {
            "ep"
        } else {
            "album"
        }
    };
    kind.to_string()
}

pub fn album(v: &Value, src: &str) -> Album {
    let id = s(v, "ratingKey");
    let rating = rating_of(v);
    Album {
        uid: uid(src, &id),
        source_id: src.to_string(),
        title: s(v, "title"),
        artist: s(v, "parentTitle"),
        artist_id: opt(v, "parentRatingKey"),
        year: u32_of(v, "year"),
        track_count: u32_of(v, "leafCount"),
        artwork: art(src, opt(v, "thumb")),
        rating,
        liked: rating >= 10,
        kind: album_kind(v),
        guid: opt(v, "guid").filter(|g| g.starts_with("plex://")),
        mbid: mbid_of(v),
        id,
    }
}

pub fn artist(v: &Value, src: &str) -> Artist {
    let id = s(v, "ratingKey");
    Artist {
        uid: uid(src, &id),
        source_id: src.to_string(),
        name: s(v, "title"),
        artwork: art(src, opt(v, "thumb")),
        album_count: u32_of(v, "childCount"),
        liked: rating_of(v) >= 10,
        guid: opt(v, "guid").filter(|g| g.starts_with("plex://")),
        mbid: mbid_of(v),
        id,
    }
}

pub fn playlist(v: &Value, src: &str) -> Playlist {
    let id = s(v, "ratingKey");
    Playlist {
        uid: uid(src, &id),
        source_id: src.to_string(),
        title: s(v, "title"),
        summary: s(v, "summary"),
        track_count: u32_of(v, "leafCount"),
        duration_ms: n(v, "duration").max(0) as u64,
        // Image choisie par l'utilisateur (« thumb »), sinon la mosaïque (« composite »).
        artwork: art(src, opt(v, "thumb").or_else(|| opt(v, "composite"))),
        smart: truthy(v, "smart"),
        id,
    }
}

/// Liste d'éléments d'un type donné (« track », « album », « artist », « playlist »).
pub fn tracks_of(v: &Value, src: &str) -> Vec<Track> {
    items(v).iter().filter(|m| m["type"].as_str() == Some("track")).map(|m| track(m, src)).collect()
}
pub fn albums_of(v: &Value, src: &str) -> Vec<Album> {
    items(v).iter().filter(|m| m["type"].as_str() == Some("album")).map(|m| album(m, src)).collect()
}
pub fn artists_of(v: &Value, src: &str) -> Vec<Artist> {
    items(v).iter().filter(|m| m["type"].as_str() == Some("artist")).map(|m| artist(m, src)).collect()
}
pub fn playlists_of(v: &Value, src: &str) -> Vec<Playlist> {
    items(v)
        .iter()
        .filter(|m| m["type"].as_str() == Some("playlist") && m["playlistType"].as_str().unwrap_or("audio") == "audio")
        // Playlist intelligente vide : rien à montrer.
        .filter(|m| !truthy(m, "smart") || n(m, "leafCount") > 0)
        .map(|m| playlist(m, src))
        .collect()
}

/// Résultats de /hubs/search, regroupés par type. Plex y met des mots voisins (« Pen » pour
/// « Ben ») : `q` ne garde que ce qui répond à la recherche.
pub fn search_results(v: &Value, src: &str, q: Option<&Query>) -> SearchResults {
    let of = |kind: &str| -> Vec<&Value> {
        arr(&v["MediaContainer"], "Hub").iter().flat_map(|h| arr(h, "Metadata")).filter(|m| m["type"].as_str() == Some(kind)).collect()
    };
    SearchResults {
        artists: pick(q, &of("artist"), &["title", "titleSort"], |m| artist(m, src)),
        albums: pick(q, &of("album"), &["title", "parentTitle", "titleSort"], |m| album(m, src)),
        tracks: pick(q, &of("track"), &["title", "originalTitle", "grandparentTitle", "parentTitle", "titleSort"], |m| track(m, src)),
    }
}

/// Albums d'un artiste : ceux d'un autre artiste principal sont des « apparitions ».
pub fn artist_albums(v: &Value, src: &str, artist_id: &str) -> Vec<Album> {
    let mut out = albums_of(v, src);
    for a in &mut out {
        if a.artist_id.as_deref().is_some_and(|x| x != artist_id) {
            a.kind = "appearance".into();
        }
    }
    out
}

/// Valeurs d'un filtre (/library/sections/{id}/genre, /decade) : MediaContainer.Directory.
pub fn tags_of(v: &Value) -> Vec<Tag> {
    arr(&v["MediaContainer"], "Directory")
        .iter()
        .map(|d| Tag { id: s(d, "key"), title: s(d, "title") })
        .filter(|t| !t.id.is_empty() && !t.title.is_empty())
        .collect()
}

/// Nombre total d'éléments d'une requête paginée (X-Plex-Container-Size=0).
pub fn total_size(v: &Value) -> u64 {
    let mc = &v["MediaContainer"];
    n(mc, "totalSize").max(n(mc, "size")).max(0) as u64
}

/// Albums de /library/metadata/{id}/related.
pub fn related_albums(v: &Value, src: &str) -> Vec<Album> {
    arr(&v["MediaContainer"], "Hub").iter().flat_map(|h| arr(h, "Metadata")).filter(|m| m["type"].as_str() == Some("album")).map(|m| album(m, src)).collect()
}

/// Artistes de /library/metadata/{id}/related (hubs non soniques, ceux-là viennent de /nearest).
pub fn related_artists(v: &Value, src: &str) -> Vec<Artist> {
    arr(&v["MediaContainer"], "Hub")
        .iter()
        .filter(|h| !format!("{} {}", s(h, "hubIdentifier"), s(h, "context")).to_ascii_lowercase().contains("sonic"))
        .flat_map(|h| arr(h, "Metadata"))
        .filter(|m| m["type"].as_str() == Some("artist"))
        .map(|m| artist(m, src))
        .collect()
}

/// Infos techniques (/library/metadata/{id}) comme nowplaying.js `techRows`.
pub fn details(v: &Value) -> TrackDetails {
    let Some(m) = items(v).first() else { return TrackDetails::default() };
    let media = m["Media"].get(0).unwrap_or(&Value::Null);
    let part = media["Part"].get(0).unwrap_or(&Value::Null);
    let a = audio_stream(m).unwrap_or(&Value::Null);
    let lyr = arr(part, "Stream").iter().find(|x| n(x, "streamType") == 4);
    let up = |x: Option<String>| x.map(|c| c.to_ascii_uppercase());
    let f32o = |x: Option<f64>| x.map(|g| g as f32);
    TrackDetails {
        codec: up(opt(a, "codec").or_else(|| opt(media, "audioCodec"))),
        container: up(opt(media, "container").or_else(|| opt(part, "container"))),
        bitrate: pos(a, "bitrate").or_else(|| pos(media, "bitrate")),
        sample_rate: pos(a, "samplingRate"),
        bit_depth: pos(a, "bitDepth"),
        channels: pos(a, "channels").or_else(|| pos(media, "audioChannels")),
        channel_layout: opt(a, "audioChannelLayout"),
        size_bytes: Some(n(part, "size")).filter(|x| *x > 0).map(|x| x as u64),
        gain_db: f32o(fopt(a, "gain")),
        album_gain_db: f32o(fopt(a, "albumGain")),
        peak: f32o(fopt(a, "peak")),
        loudness_lufs: f32o(fopt(a, "loudness")),
        play_count: Some(u32_of(m, "viewCount")),
        lyrics: lyr.map(|l| opt(l, "codec").or_else(|| opt(l, "format")).unwrap_or_else(|| "txt".into()).to_ascii_uppercase()),
    }
}

/// URI d'éléments du serveur pour les playlists (server://{machine}/…/library/metadata/{ids}).
pub fn items_uri(machine: &str, ids: &[String]) -> String {
    format!("server://{machine}/{LIBRARY_ID}/library/metadata/{}", ids.join(","))
}

/// Connexion manuelle (adresse + jeton) : identité du serveur (machineIdentifier, nom).
pub async fn identify(http: &Client, cid: &str, uri: &str, token: &str) -> Result<Server, String> {
    let r = req(http, Method::GET, &format!("{uri}/"), cid, Some(token))
        .timeout(PROBE_TIMEOUT * 2)
        .send()
        .await
        .map_err(|e| format!("Serveur Plex injoignable : {}", e.without_url()))?;
    if r.status().as_u16() == 401 {
        return Err("Jeton refusé par le serveur Plex.".into());
    }
    if !r.status().is_success() {
        return Err(format!("Le serveur a répondu {}", r.status()));
    }
    let v: Value = r.json().await.map_err(|_| "Réponse inattendue : ce n'est pas un serveur Plex.".to_string())?;
    parse_identity(&v, uri)
}

pub fn parse_identity(v: &Value, uri: &str) -> Result<Server, String> {
    let mc = &v["MediaContainer"];
    let machine_id = s(mc, "machineIdentifier");
    if machine_id.is_empty() || machine_id.contains('/') {
        return Err("Réponse inattendue : ce n'est pas un serveur Plex.".into());
    }
    Ok(Server { name: opt(mc, "friendlyName").unwrap_or_else(|| "Plex".into()), machine_id, uri: uri.to_string(), owned: true, kind: "manual".into() })
}

/// Adresse saisie → base (http:// par défaut pour une adresse locale sans schéma, sans « / » final).
pub fn normalize_url(u: &str) -> Result<String, String> {
    let mut x = u.trim().trim_end_matches('/').to_string();
    if x.is_empty() {
        return Err("Indiquez l'adresse du serveur Plex.".into());
    }
    if !x.contains("://") {
        x = format!("http://{x}");
    }
    let p = reqwest::Url::parse(&x).map_err(|e| format!("Adresse invalide : {e}"))?;
    if !matches!(p.scheme(), "http" | "https") || p.host_str().is_none() {
        return Err("L'adresse doit commencer par http:// ou https://".into());
    }
    Ok(x)
}

/// Clé du flux de paroles (streamType 4) d'un titre (/library/metadata/{id}) : synchronisées d'abord.
pub fn lyric_stream_key(v: &Value) -> Option<String> {
    let m = items(v).first()?;
    let mut streams: Vec<&Value> = Vec::new();
    for media in arr(m, "Media") {
        for part in arr(media, "Part") {
            streams.extend(arr(part, "Stream").iter().filter(|s| n(s, "streamType") == 4));
        }
    }
    let timed = |x: &Value| truthy(x, "timed") || s(x, "codec").eq_ignore_ascii_case("lrc") || s(x, "format").eq_ignore_ascii_case("lrc");
    let pick = streams.iter().copied().find(|x| timed(x)).or(streams.first().copied())?;
    opt(pick, "key").or_else(|| opt(pick, "id").map(|id| format!("/library/streams/{id}")))
}

/// Identifiant du flux audio (streamType 2) d'un titre (/library/metadata/{id}).
pub fn audio_stream_id(v: &Value) -> Option<String> {
    let m = items(v).first()?;
    arr(m, "Media")
        .iter()
        .flat_map(|media| arr(media, "Part"))
        .flat_map(|part| arr(part, "Stream"))
        .find(|st| n(st, "streamType") == 2)
        .and_then(|st| opt(st, "id"))
        .filter(|id| id.chars().all(|c| c.is_ascii_digit()))
}

/// Forme sonore d'un titre pour la barre de progression, comme ui/wave.js : niveaux (dB) que le
/// serveur calcule pendant son analyse sonore (/library/streams/{id}/levels), réduits à `bars`
/// hauteurs de 0,1 à 1. Vide sans analyse : on n'invente pas de forme.
pub fn wave_shape(v: &Value, bars: usize) -> Vec<f32> {
    let levels: Vec<f64> = arr(&v["MediaContainer"], "Level").iter().map(|l| f(l, "v")).collect();
    if levels.is_empty() || bars == 0 {
        return Vec::new();
    }
    (0..bars)
        .map(|i| {
            let a = i * levels.len() / bars;
            let b = ((i + 1) * levels.len() / bars).max(a + 1).min(levels.len());
            let m = levels[a.min(levels.len() - 1)..b].iter().copied().fold(f64::NEG_INFINITY, f64::max);
            // dB (~ -60…0) → hauteur 0,1…1, avec une courbe douce
            (((m + 60.0) / 60.0).max(0.0).powf(1.6)).clamp(0.1, 1.0) as f32
        })
        .collect()
}

/* ───────────────────────── URLs ───────────────────────── */

/// Pochette redimensionnée par le serveur (photo transcoder), jeton compris.
pub fn photo_url(c: &Conn, thumb: &str, size: u32) -> String {
    let size = size.clamp(32, 2000);
    format!(
        "{}/photo/:/transcode?width={size}&height={size}&minSize=1&upscale=1&url={}&X-Plex-Token={}",
        c.uri,
        enc(thumb),
        enc(&c.token)
    )
}

/// Cible de transcodage déclarée au serveur pour le flux HLS (voir `stream`).
pub const HLS_PROFILE_EXTRA: &str =
    "add-transcode-target(type=musicProfile&context=streaming&protocol=hls&container=mpegts&audioCodec=aac)";

/// Codecs lus nativement par AVPlayer ; les autres (Vorbis, Opus, WMA…) sont transcodés.
pub fn native_codec(codec: &str) -> bool {
    matches!(codec.to_ascii_lowercase().as_str(), "" | "mp3" | "aac" | "alac" | "flac" | "wav" | "pcm" | "aiff" | "aif" | "m4a" | "mp4")
}

/// Codecs que le préchargement prend tels quels même si AVPlayer ne les lit pas : l'Opus, recopié
/// sans perte dans un fichier CAF sur l'appareil (opus.rs).
pub fn remux_codec(codec: &str) -> bool {
    codec.eq_ignore_ascii_case("opus")
}

/// Cible de transcodage pour le préchargement : un fichier MP3 entier, en HTTP simple.
pub const FILE_PROFILE_EXTRA: &str =
    "add-transcode-target(type=musicProfile&context=streaming&protocol=http&container=mp3&audioCodec=mp3)";

/// Flux Plex. Lecture directe : le fichier. Transcodage : HLS (start.m3u8), le format que lit le
/// mieux AVPlayer. Le jeton est dans l'URL ET dans les en-têtes : AVFoundation ne transmet pas
/// toujours les en-têtes personnalisés aux segments HLS.
pub fn stream(c: &Conn, cid: &str, t: &Track, max_bitrate: u32, session: &str) -> Result<StreamInfo, String> {
    media(c, cid, t, max_bitrate, session, false)
}

/// Fichier à précharger : le fichier d'origine s'il est lisible tel quel ou s'il est en Opus
/// (recopié ensuite dans un CAF, sans perte), sinon un MP3 entier converti par le serveur (le HLS, découpé en segments, ne s'enregistre pas en un fichier).
pub fn download(c: &Conn, cid: &str, t: &Track, max_bitrate: u32, session: &str) -> Result<StreamInfo, String> {
    media(c, cid, t, max_bitrate, session, true)
}

/// Chemin de la décision de conversion qui doit précéder un MP3 entier (`download`) : sans elle,
/// Arrêt d'une conversion abandonnée : sans lui, Plex la garde ouverte, et une nouvelle
/// conversion du même titre pour le même client échoue (« ressource indisponible »).
pub fn stop_path(session: &str) -> Option<String> {
    let ok = !session.is_empty() && session.len() <= 64 && session.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    ok.then(|| format!("/music/:/transcode/universal/stop?session={session}"))
}

/// Plex refuse le start.mp3 (« session lacking decision for transcode ») sauf au tout premier appel.
pub fn decision_path(start_url: &str) -> Option<String> {
    let u = reqwest::Url::parse(start_url).ok()?;
    u.path().ends_with("/start.mp3").then(|| format!("/music/:/transcode/universal/decision?{}", u.query().unwrap_or_default()))
}

/// Fichier d'origine servi tel quel (sans conversion) ? `file` : préchargement (l'Opus est
/// alors recopié sur l'iPhone), sinon flux.
fn direct_part(t: &Track, max_bitrate: u32, file: bool) -> Option<&str> {
    t.part_key.as_deref().filter(|_| max_bitrate == 0 && (native_codec(&t.codec) || (file && remux_codec(&t.codec))))
}

/// Le préchargement de ce titre demanderait-il une conversion au serveur ?
pub fn download_converts(t: &Track, max_bitrate: u32) -> bool {
    direct_part(t, max_bitrate, true).is_none()
}

fn media(c: &Conn, cid: &str, t: &Track, max_bitrate: u32, session: &str, file: bool) -> Result<StreamInfo, String> {
    let direct = direct_part(t, max_bitrate, file);
    let mut url = match direct {
        Some(key) => reqwest::Url::parse(&format!("{}{}", c.uri, key)).map_err(|e| e.to_string())?,
        None => {
            if t.id.is_empty() || !t.id.chars().all(|x| x.is_ascii_digit()) {
                return Err("Titre Plex invalide.".into());
            }
            let br = if max_bitrate == 0 { 320 } else { max_bitrate.clamp(64, 320) };
            let (ext, protocol, extra) = if file { ("mp3", "http", FILE_PROFILE_EXTRA) } else { ("m3u8", "hls", HLS_PROFILE_EXTRA) };
            let mut u = reqwest::Url::parse(&format!("{}/music/:/transcode/universal/start.{ext}", c.uri)).map_err(|e| e.to_string())?;
            u.query_pairs_mut()
                .append_pair("path", &format!("/library/metadata/{}", t.id))
                .append_pair("mediaIndex", "0")
                .append_pair("partIndex", "0")
                .append_pair("protocol", protocol)
                .append_pair("directPlay", "0")
                .append_pair("directStream", "0")
                .append_pair("musicBitrate", &br.to_string())
                .append_pair("hasMDE", "1")
                // Sans profil client connu (« Larsen » n'en a pas chez Plex), le serveur refuse toute
                // conversion (start.m3u8 → HTTP 400) : on déclare la cible HLS / MPEG-TS / AAC.
                .append_pair("X-Plex-Client-Profile-Extra", extra)
                .append_pair("session", session)
                .append_pair("X-Plex-Session-Identifier", session);
            u
        }
    };
    url.query_pairs_mut()
        .append_pair("X-Plex-Client-Identifier", cid)
        .append_pair("X-Plex-Product", PRODUCT)
        .append_pair("X-Plex-Platform", "iOS")
        .append_pair("X-Plex-Token", &c.token);
    let headers: HashMap<String, String> = [
        ("X-Plex-Token", c.token.as_str()),
        ("X-Plex-Client-Identifier", cid),
        ("X-Plex-Product", PRODUCT),
        ("X-Plex-Platform", "iOS"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    Ok(StreamInfo { url: url.to_string(), headers, transcoded: direct.is_none(), session: direct.is_none().then(|| session.to_string()), h264_instead: false })
}

/// /:/timeline : « en cours de lecture » dans Plex.
pub fn timeline_path(t: &Track, state: PlaybackState, position_ms: u64) -> String {
    timeline_for(&t.id, t.duration_ms, state, position_ms)
}

/// /:/timeline d'un élément quelconque (titre, film, épisode).
pub fn timeline_for(id: &str, duration_ms: u64, state: PlaybackState, position_ms: u64) -> String {
    let st = match state {
        PlaybackState::Playing => "playing",
        PlaybackState::Paused => "paused",
        PlaybackState::Stopped => "stopped",
    };
    format!(
        "/:/timeline?ratingKey={id}&key={key}&state={st}&time={position_ms}&duration={d}&identifier={LIBRARY_ID}",
        id = enc(id),
        key = enc(&format!("/library/metadata/{id}")),
        d = duration_ms
    )
}

/// /:/progress : position de reprise d'un élément, sans le lire (autres copies d'une œuvre).
pub fn progress_path(id: &str, position_ms: u64) -> String {
    format!("/:/progress?key={}&identifier={LIBRARY_ID}&time={position_ms}&state=stopped", enc(id))
}

/// /:/unscrobble : « pas vu ».
pub fn unscrobble_path(id: &str) -> String {
    format!("/:/unscrobble?identifier={LIBRARY_ID}&key={}", enc(id))
}

pub fn scrobble_path(id: &str) -> String {
    format!("/:/scrobble?identifier={LIBRARY_ID}&key={}", enc(id))
}

/// /:/rate : note 0–10 (demi-étoiles) ; -1 efface la note.
pub fn rate_path(id: &str, halves: u8) -> String {
    let r: i32 = if halves == 0 { -1 } else { halves.min(10) as i32 };
    format!("/:/rate?key={}&identifier={LIBRARY_ID}&rating={r}", enc(id))
}

/* ───────────────────────── Vidéo ───────────────────────── */

/// Ce qu'on demande au serveur pour AVPlayer, en HLS ; l'image est copiée quand c'est possible, le
/// son en AAC, AC-3 ou E-AC-3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoTarget {
    /// Source H.264 : MPEG-TS.
    Ts,
    /// Source HEVC : Apple ne lit le HEVC en HLS qu'en MP4 fragmenté.
    Fmp4,
    /// Repli lisible partout : H.264 en MPEG-TS, quitte à réencoder.
    H264,
}

impl VideoTarget {
    fn profile(self) -> String {
        let (container, video) = match self {
            VideoTarget::Ts | VideoTarget::H264 => ("mpegts", "h264"),
            VideoTarget::Fmp4 => ("mp4", "hevc,h264"),
        };
        format!("add-transcode-target(type=videoProfile&context=streaming&protocol=hls&container={container}&videoCodec={video}&audioCodec=aac,ac3,eac3&replace=true)")
    }
}

/// Arrêt d'une conversion vidéo.
pub fn video_stop_path(session: &str) -> Option<String> {
    let ok = !session.is_empty() && session.len() <= 64 && session.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    ok.then(|| format!("/video/:/transcode/universal/stop?session={session}"))
}

/// Audio et sous-titres d'un fichier (PUT) ; `subtitle` 0 : sans sous-titres.
pub fn part_select_path(part_id: i64, audio: Option<i64>, subtitle: Option<i64>) -> String {
    let mut p = format!("/library/parts/{part_id}?allParts=1");
    if let Some(a) = audio {
        p.push_str(&format!("&audioStreamID={a}"));
    }
    if let Some(s) = subtitle {
        p.push_str(&format!("&subtitleStreamID={s}"));
    }
    p
}

/// Flux HLS d'un film ou d'un épisode (fichier `media_index`), à partir de `offset_ms`.
pub fn video_stream(c: &Conn, cid: &str, id: &str, media_index: u32, offset_ms: u64, cap: Option<(u32, &str)>, session: &str, target: VideoTarget, subtitle_size: u32) -> Result<StreamInfo, String> {
    if id.is_empty() || !id.chars().all(|x| x.is_ascii_digit()) {
        return Err("Vidéo Plex invalide.".into());
    }
    let mut u = reqwest::Url::parse(&format!("{}/video/:/transcode/universal/start.m3u8", c.uri)).map_err(|e| e.to_string())?;
    u.query_pairs_mut()
        .append_pair("path", &format!("/library/metadata/{id}"))
        .append_pair("mediaIndex", &media_index.to_string())
        .append_pair("partIndex", "0")
        .append_pair("protocol", "hls")
        .append_pair("fastSeek", "1")
        .append_pair("directPlay", "0")
        .append_pair("directStream", "1")
        .append_pair("directStreamAudio", "1")
        .append_pair("videoQuality", "100")
        .append_pair("subtitles", "burn")
        .append_pair("offset", &(offset_ms / 1000).to_string())
        .append_pair("X-Plex-Client-Profile-Extra", &target.profile());
    if subtitle_size > 0 {
        u.query_pairs_mut().append_pair("subtitleSize", &subtitle_size.to_string());
    }
    // Plafond choisi : Plex ne réencode que si le fichier le dépasse. Sans plafond : l'original.
    if let Some((kbps, size)) = cap {
        u.query_pairs_mut().append_pair("maxVideoBitrate", &kbps.to_string()).append_pair("videoResolution", size);
    }
    u.query_pairs_mut()
        .append_pair("session", session)
        .append_pair("X-Plex-Session-Identifier", session)
        .append_pair("X-Plex-Client-Identifier", cid)
        .append_pair("X-Plex-Product", PRODUCT)
        .append_pair("X-Plex-Platform", "iOS")
        .append_pair("X-Plex-Token", &c.token);
    let headers: HashMap<String, String> = [("X-Plex-Token", c.token.as_str()), ("X-Plex-Client-Identifier", cid), ("X-Plex-Product", PRODUCT), ("X-Plex-Platform", "iOS")]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    Ok(StreamInfo { url: u.to_string(), headers, transcoded: true, session: Some(session.to_string()), h264_instead: false })
}

/// Fichier qu'AVPlayer lit sans conversion : MP4 ou MOV, H.264 ou HEVC (étiqueté « hvc1 » : il
/// refuse « hev1 »), et chaque piste audio dans un codec d'Apple.
fn native_video(media: &Value, part: &Value, streams: &[Value]) -> bool {
    let container = Some(s(part, "container")).filter(|c| !c.is_empty()).unwrap_or_else(|| s(media, "container"));
    matches!(container.as_str(), "mp4" | "mov" | "m4v")
        && matches!(s(media, "videoCodec").as_str(), "h264" | "hevc")
        && streams.iter().all(|st| match n(st, "streamType") {
            1 => s(st, "codecID") != "hev1",
            2 => matches!(s(st, "codec").as_str(), "aac" | "ac3" | "eac3" | "mp3" | "alac"),
            _ => true,
        })
}

/// Cible de conversion pour un téléchargement : un seul fichier MP4, image copiée quand c'est possible.
const DOWNLOAD_PROFILE_EXTRA: &str = "add-transcode-target(type=videoProfile&context=streaming&protocol=http&container=mp4&videoCodec=h264,hevc&audioCodec=aac,ac3,eac3&replace=true)";

/// File de téléchargement du serveur (PMS 1.41.9 et plus ; https://developer.plex.tv/pms/) : il
/// convertit de son côté, sans que l'app soit ouverte, puis sert le résultat comme un fichier.
pub fn queue_add_path(queue: i64, id: &str, media_index: u32, burn: bool, cap: Option<(u32, &str)>) -> String {
    let mut p = format!(
        "/downloadQueue/{queue}/add?keys={}&mediaIndex={media_index}&partIndex=0&protocol=http&directPlay=0&directStream=1&directStreamAudio=1&subtitles={}",
        enc(&format!("/library/metadata/{id}")),
        if burn { "burn" } else { "none" }
    );
    if let Some((kbps, size)) = cap {
        p.push_str(&format!("&videoBitrate={kbps}&videoResolution={size}"));
    }
    p + "&X-Plex-Client-Profile-Extra=" + &enc(DOWNLOAD_PROFILE_EXTRA)
}

/// Fichier converti d'un élément de la file ; 503 et `Retry-After` tant qu'il n'est pas prêt.
pub fn queue_media(c: &Conn, cid: &str, queue: i64, item: i64) -> StreamInfo {
    let headers = [("X-Plex-Token", c.token.as_str()), ("X-Plex-Client-Identifier", cid), ("X-Plex-Product", PRODUCT)];
    StreamInfo {
        url: format!("{}/downloadQueue/{queue}/item/{item}/media", c.uri),
        headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        transcoded: true,
        session: None,
        h264_instead: false,
    }
}

/// Fichier d'origine d'une vidéo, à télécharger ; le jeton n'est que dans les en-têtes.
pub fn original_file(c: &Conn, cid: &str, part_key: &str) -> Result<StreamInfo, String> {
    if !part_key.starts_with("/library/parts/") {
        return Err("Fichier Plex invalide.".into());
    }
    let url = reqwest::Url::parse(&format!("{}{part_key}", c.uri)).map_err(|e| e.to_string())?;
    let headers = [("X-Plex-Token", c.token.as_str()), ("X-Plex-Client-Identifier", cid), ("X-Plex-Product", PRODUCT)];
    Ok(StreamInfo { url: url.to_string(), headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), transcoded: false, session: None, h264_instead: false })
}

/// Versions d'une copie (GET /library/metadata/{id}) : un fichier par Media, avec ses pistes.
pub fn parse_versions(v: &Value, copy: &VideoItem, server_name: &str) -> Vec<VideoVersion> {
    let Some(m) = items(v).first() else { return Vec::new() };
    arr(m, "Media")
        .iter()
        .enumerate()
        .filter_map(|(i, media)| {
            let part = arr(media, "Part").first()?;
            let streams = arr(part, "Stream");
            let opt_of = |st: &Value| VideoTrackOption {
                id: n(st, "id"),
                label: opt(st, "extendedDisplayTitle").or_else(|| opt(st, "displayTitle")).unwrap_or_else(|| s(st, "language")),
                language: s(st, "languageCode"),
                selected: truthy(st, "selected"),
                forced: truthy(st, "forced"),
            };
            let of = |ty: i64| streams.iter().filter(|st| n(st, "streamType") == ty).map(opt_of).collect::<Vec<_>>();
            let res = s(media, "videoResolution");
            let res = match res.as_str() {
                "4k" => "4K".to_string(),
                "" => String::new(),
                r if r.chars().all(|c| c.is_ascii_digit()) => format!("{r}p"),
                r => r.to_uppercase(),
            };
            let channels = match n(media, "audioChannels") {
                0 => String::new(),
                1 => "mono".into(),
                2 => "stéréo".into(),
                6 => "5.1".into(),
                8 => "7.1".into(),
                c => format!("{c} canaux"),
            };
            let label = [res, s(media, "videoCodec").to_uppercase(), channels].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
            Some(VideoVersion {
                copy: copy.clone(),
                server_name: server_name.to_string(),
                media_index: i as u32,
                part_id: n(part, "id"),
                label,
                width: u32_of(media, "width"),
                height: u32_of(media, "height"),
                audio: of(2),
                subtitles: of(3),
                markers: markers(m),
                chapters: chapters(m, "Chapter", "startTimeOffset", "tag"),
                native: native_video(media, part, streams),
                part_key: s(part, "key"),
                size: n(part, "size").max(0) as u64,
                bitrate: u32_of(media, "bitrate"),
                hevc: s(media, "videoCodec") == "hevc",
            })
        })
        .collect()
}

/// Identifiant externe parmi les Guid (includeGuids=1) : « tmdb://603 », « imdb://tt0133093 »…
fn external_id(v: &Value, scheme: &str) -> Option<String> {
    let prefix = format!("{scheme}://");
    arr(v, "Guid").iter().find_map(|g| s(g, "id").strip_prefix(&prefix).map(str::to_string)).filter(|x| !x.is_empty())
}

/// Épisode réduit à ce que garde l'index de la recherche.
pub fn light_episode(v: &Value, src: &str, lib: &str) -> larsen_index::Episode {
    larsen_index::Episode {
        lib: lib.into(),
        rk: s(v, "ratingKey"),
        machine_id: src.into(),
        title: s(v, "title"),
        show: s(v, "grandparentTitle"),
        show_rk: s(v, "grandparentRatingKey"),
        season: n(v, "parentIndex"),
        idx: n(v, "index"),
        year: n(v, "year"),
        duration: n(v, "duration"),
        thumb: opt(v, "grandparentThumb").or_else(|| opt(v, "thumb")).unwrap_or_default(),
        tmdb: external_id(v, "tmdb"),
        imdb: external_id(v, "imdb"),
        tvdb: external_id(v, "tvdb"),
    }
}

/// L'inverse : de quoi ouvrir la fiche, qui relit le reste (vu, position, résumé) sur le serveur.
pub fn episode_item(e: &larsen_index::Episode, owned: bool) -> VideoItem {
    VideoItem {
        uid: uid(&e.machine_id, &e.rk),
        source_id: e.machine_id.clone(),
        id: e.rk.clone(),
        kind: VideoKind::Episode,
        title: e.title.clone(),
        year: e.year.max(0) as u32,
        poster: art(&e.machine_id, (!e.thumb.is_empty()).then(|| e.thumb.clone())),
        duration_ms: e.duration.max(0) as u64,
        tmdb: e.tmdb.clone(),
        imdb: e.imdb.clone(),
        tvdb: e.tvdb.clone(),
        show_id: (!e.show_rk.is_empty()).then(|| e.show_rk.clone()),
        show_title: e.show.clone(),
        season: e.season.max(0) as u32,
        episode: e.idx.max(0) as u32,
        owned,
        ..Default::default()
    }
}

/// Film, série, saison ou épisode Plex (une copie). `owned` : serveur à soi.
pub fn video_item(v: &Value, src: &str, owned: bool) -> Option<VideoItem> {
    let kind = match v["type"].as_str()? {
        "movie" => VideoKind::Movie,
        "show" => VideoKind::Show,
        "season" => VideoKind::Season,
        "episode" => VideoKind::Episode,
        _ => return None,
    };
    let id = s(v, "ratingKey");
    if id.is_empty() {
        return None;
    }
    let (show_id, show_title, season, episode) = match kind {
        VideoKind::Episode => (opt(v, "grandparentRatingKey"), s(v, "grandparentTitle"), u32_of(v, "parentIndex"), u32_of(v, "index")),
        VideoKind::Season => (opt(v, "parentRatingKey"), s(v, "parentTitle"), u32_of(v, "index"), 0),
        _ => (None, String::new(), 0, 0),
    };
    let view_count = u32_of(v, "viewCount");
    let leaf_count = u32_of(v, "leafCount");
    let viewed_leaf_count = u32_of(v, "viewedLeafCount");
    let watched = match kind {
        VideoKind::Show | VideoKind::Season => leaf_count > 0 && viewed_leaf_count >= leaf_count,
        _ => view_count > 0,
    };
    let poster = match kind {
        VideoKind::Episode => opt(v, "grandparentThumb").or_else(|| opt(v, "thumb")),
        _ => opt(v, "thumb"),
    };
    Some(VideoItem {
        uid: uid(src, &id),
        source_id: src.to_string(),
        kind,
        title: s(v, "title"),
        original_title: opt(v, "originalTitle").filter(|o| *o != s(v, "title")).unwrap_or_default(),
        year: u32_of(v, "year"),
        summary: s(v, "summary"),
        poster: art(src, poster),
        backdrop: art(src, opt(v, "art").or_else(|| opt(v, "grandparentArt"))),
        duration_ms: n(v, "duration").max(0) as u64,
        view_offset_ms: n(v, "viewOffset").max(0) as u64,
        watched,
        last_viewed_at: n(v, "lastViewedAt"),
        added_at: n(v, "addedAt"),
        tmdb: external_id(v, "tmdb"),
        imdb: external_id(v, "imdb"),
        tvdb: external_id(v, "tvdb"),
        show_id,
        show_title,
        season,
        episode,
        leaf_count,
        viewed_leaf_count,
        genres: tag_names(v, "Genre"),
        owned,
        id,
    })
}

/// Noms d'une liste d'étiquettes (Genre, Mood…), sans doublon.
pub fn tag_names(v: &Value, key: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in arr(v, key).iter().filter_map(|g| opt(g, "tag")) {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// Chapitres du fichier, dans l'ordre ; un seul ne sert à rien.
pub fn chapters(v: &Value, list: &str, start: &str, title: &str) -> Vec<VideoChapter> {
    let mut l: Vec<(u64, String)> = arr(v, list).iter().map(|c| (n(c, start).max(0) as u64, s(c, title).trim().to_string())).collect();
    l.sort_by_key(|c| c.0);
    l.dedup_by_key(|c| c.0);
    if l.len() < 2 {
        return Vec::new();
    }
    l.into_iter().enumerate().map(|(i, (start_ms, t))| VideoChapter { title: if t.is_empty() { format!("Chapitre {}", i + 1) } else { t }, start_ms }).collect()
}

/// Intro et générique (includeMarkers=1).
fn markers(v: &Value) -> Vec<VideoMarker> {
    arr(v, "Marker")
        .iter()
        .filter_map(|m| {
            let kind = match m["type"].as_str()? {
                "intro" => MarkerKind::Intro,
                "credits" => MarkerKind::Credits,
                _ => return None,
            };
            let (a, b) = (n(m, "startTimeOffset").max(0) as u64, n(m, "endTimeOffset").max(0) as u64);
            (b > a).then_some(VideoMarker { kind, start_ms: a, end_ms: b })
        })
        .collect()
}

fn people(v: &Value, key: &str, src: &str) -> Vec<VideoPerson> {
    arr(v, key).iter().filter_map(|p| Some(VideoPerson { name: opt(p, "tag")?, role: s(p, "role"), photo: art(src, opt(p, "thumb")) })).collect()
}

/// Notes affichables : Plex dit d'où vient chacune dans le nom de son image.
fn ratings(v: &Value) -> Vec<VideoRating> {
    let one = |value: &str, image: &str, fallback: &str| {
        let x = crate::util::f(v, value);
        if x <= 0.0 {
            return None;
        }
        let img = s(v, image);
        let (source, percent) = match img.split("://").next().unwrap_or("") {
            "rottentomatoes" => (format!("Rotten Tomatoes, {}", fallback.to_lowercase()), true),
            "imdb" => ("IMDb".into(), false),
            "themoviedb" => ("TMDB".into(), false),
            _ => (fallback.to_string(), false),
        };
        let value = if percent { format!("{} %", (x * 10.0).round()) } else { format!("{x:.1}").replace('.', ",") };
        Some(VideoRating { source, value })
    };
    [one("rating", "ratingImage", "Critiques"), one("audienceRating", "audienceRatingImage", "Public")].into_iter().flatten().collect()
}

/// Fiche d'une copie ; l'œuvre relue et les titres associés sont ajoutés par video_info.rs.
pub fn details_of(v: &Value, src: &str, entry: VideoEntry) -> VideoDetails {
    VideoDetails {
        entry,
        tagline: s(v, "tagline"),
        content_rating: s(v, "contentRating"),
        studio: s(v, "studio"),
        genres: tag_names(v, "Genre"),
        directors: people(v, "Director", src),
        cast: people(v, "Role", src),
        ratings: ratings(v),
        related: Vec::new(),
    }
}

/// Liste d'éléments vidéo d'une réponse.
pub fn video_items(v: &Value, src: &str, owned: bool) -> Vec<VideoItem> {
    items(v).iter().filter_map(|m| video_item(m, src, owned)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SRC: &str = "plex:abc123";

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn resources_and_connections() {
        let bytes = std::fs::read(format!("{}/tests/fixtures/plex_resources.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let res = parse_resources(&bytes).unwrap();
        // Le lecteur (« player ») est écarté ; le serveur à soi passe avant celui de l'ami.
        assert_eq!(res.len(), 2);
        assert!(res[0].owned);
        assert_eq!(res[0].name, "Maison");
        assert_eq!(res[1].name, "Serveur de Marie");
        assert_eq!(res[1].access_token.as_deref(), Some("friend-server-token"));
        let mut conns = res[0].connections.clone();
        sort_connections(&mut conns);
        assert!(conns[0].local && conns[0].uri.starts_with("https"));
        assert!(conns.last().unwrap().relay);
    }

    #[test]
    fn connection_choice() {
        let c = |local: bool, relay: bool| ResConn { uri: String::new(), local, relay };
        // Triées : locale, publique, relais.
        let conns = [c(true, false), c(false, false), c(false, true)];
        assert_eq!(best(&[true, true, true]), Some(0));
        assert_eq!(best(&[false, true, true]), Some(1));
        assert_eq!(best(&[false, false, false]), None);
        // Adresse publique qui répond : on la prend sans attendre plus l'adresse locale.
        assert!(local_retries(&conns, Some(1)).is_empty());
        assert!(local_retries(&conns, Some(0)).is_empty());
        // Seul le relais répond, ou rien : l'adresse locale a droit à un second essai plus long.
        assert_eq!(local_retries(&conns, Some(2)), vec![0]);
        assert_eq!(local_retries(&conns, None), vec![0]);
        // Pas d'adresse locale : rien à réessayer.
        assert!(local_retries(&[c(false, false), c(false, true)], Some(1)).is_empty());
    }

    #[test]
    fn upgrade_schedule() {
        let s = Duration::from_secs;
        assert!(!upgrade_due("local", None), "adresse locale : rien à améliorer");
        assert!(!upgrade_due("manual", None), "adresse saisie à la main : gardée");
        assert!(upgrade_due("remote", None));
        assert!(upgrade_due("relay", None));
        assert!(!upgrade_due("relay", Some(s(30))), "au plus toutes les 2 minutes");
        assert!(upgrade_due("remote", Some(s(120))));
    }

    #[test]
    fn sections_albums_tracks() {
        let secs = parse_sections(&fixture("plex_sections.json"));
        assert_eq!(secs, vec![("3".to_string(), "Musique".to_string())]);

        let albums = albums_of(&fixture("plex_albums.json"), SRC);
        assert_eq!(albums.len(), 2);
        let a = &albums[0];
        assert_eq!(a.id, "1001");
        assert_eq!(a.uid, "plex:abc123|1001");
        assert_eq!(a.title, "Discovery");
        assert_eq!(a.artist, "Daft Punk");
        assert_eq!(a.artist_id.as_deref(), Some("1000"));
        assert_eq!(a.year, 2001);
        assert_eq!(a.track_count, 14);
        assert_eq!(a.artwork.as_deref(), Some("plex:abc123|/library/metadata/1001/thumb/1700000000"));
        assert_eq!(a.rating, 7, "3,5 étoiles");
        assert!(!a.liked);
        assert!(albums[1].liked, "5 étoiles = J'aime");

        let tracks = tracks_of(&fixture("plex_tracks.json"), SRC);
        assert_eq!(tracks.len(), 2);
        let t = &tracks[0];
        assert_eq!(t.title, "One More Time");
        assert_eq!(t.artist, "Daft Punk");
        assert_eq!(t.album, "Discovery");
        assert_eq!(t.album_id.as_deref(), Some("1001"));
        assert_eq!(t.duration_ms, 320_357);
        assert_eq!(t.track_number, 1);
        assert_eq!(t.disc_number, 1);
        assert_eq!(t.part_key.as_deref(), Some("/library/parts/5001/1700000000/file.flac"));
        assert_eq!(t.codec, "flac");
        assert_eq!(t.rating, 10);
        assert!(t.liked);
        // Featuring : l'artiste du titre (originalTitle) l'emporte.
        assert_eq!(tracks[1].artist, "Daft Punk feat. Romanthony");
        assert_eq!(tracks[1].rating, 0);
    }

    #[test]
    fn playlists_and_search() {
        let pls = playlists_of(&fixture("plex_playlists.json"), SRC);
        // La playlist vidéo et la playlist intelligente vide sont écartées.
        assert_eq!(pls.len(), 2);
        assert_eq!(pls[0].title, "Été");
        assert_eq!(pls[0].summary, "Pour la plage");
        assert_eq!(pls[0].artwork.as_deref(), Some("plex:abc123|/library/metadata/77/thumb/1700000001"), "image perso");
        assert_eq!(pls[1].artwork.as_deref(), Some("plex:abc123|/playlists/78/composite/1700000002"), "mosaïque");
        assert!(pls[1].smart);
        assert_eq!(pls[0].duration_ms, 3_600_000);

        let r = search_results(&fixture("plex_search.json"), SRC, None);
        assert_eq!(r.artists.len(), 1);
        assert_eq!(r.albums.len(), 1);
        assert_eq!(r.tracks.len(), 1);
        assert_eq!(r.artists[0].name, "Daft Punk");
        // Trouvés par leur artiste.
        let r = search_results(&fixture("plex_search.json"), SRC, Some(&Query::new("daft punk")));
        assert_eq!((r.artists.len(), r.albums.len(), r.tracks.len()), (1, 1, 1));
    }

    /// « Ben plg », artiste absent de la bibliothèque : Plex renvoie quand même des voisins.
    #[test]
    fn search_without_match() {
        let t = |title: &str, artist: &str| json!({ "type": "track", "title": title, "grandparentTitle": artist });
        let v = json!({ "MediaContainer": { "Hub": [{ "type": "track", "Metadata": [
            t("beinG dry blows my hiGh.", "Phony Ppl"),
            t("Épisode 28 : Les Globzoule…", "Pen of Chaos"),
            t("Song That Might Play When…", "Toby Fox"),
            t("Épisode 24 : Le Plan de Zan…", "Pen of Chaos"),
        ] }] } });
        let r = search_results(&v, SRC, Some(&Query::new("Ben plg")));
        assert_eq!(r.tracks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), Vec::<&str>::new());
        assert_eq!(search_results(&v, SRC, None).tracks.len(), 4);
    }

    #[test]
    fn lyrics_stream() {
        assert_eq!(lyric_stream_key(&fixture("plex_track_meta.json")).as_deref(), Some("/library/streams/9002"));
    }

    #[test]
    fn urls() {
        let c = Conn { machine_id: "abc123".into(), uri: "https://10-0-0-2.x.plex.direct:32400".into(), token: "tok en".into() };
        let u = photo_url(&c, "/library/metadata/1/thumb/2", 600);
        assert!(u.starts_with("https://10-0-0-2.x.plex.direct:32400/photo/:/transcode?width=600&height=600"));
        assert!(u.contains("url=%2Flibrary%2Fmetadata%2F1%2Fthumb%2F2"));
        assert!(u.ends_with("X-Plex-Token=tok%20en"));
        assert_eq!(rate_path("12", 7), "/:/rate?key=12&identifier=com.plexapp.plugins.library&rating=7");
        assert_eq!(rate_path("12", 0), "/:/rate?key=12&identifier=com.plexapp.plugins.library&rating=-1");
        assert_eq!(machine_of("plex:abc"), Some("abc"));
        assert_eq!(machine_of("ss-1"), None);
        assert!(auth_url("cid", "CODE").contains("forwardUrl=larsen%3A%2F%2Fplex-auth"));
        assert_eq!(pin_token(&serde_json::json!({ "authToken": "x" })).as_deref(), Some("x"));
        assert_eq!(pin_token(&serde_json::json!({ "authToken": null })), None);
        let srv = parse_identity(&serde_json::json!({ "MediaContainer": { "machineIdentifier": "m1", "friendlyName": "Salon" } }), "http://nas:32400").unwrap();
        assert_eq!((srv.machine_id.as_str(), srv.name.as_str(), srv.kind.as_str()), ("m1", "Salon", "manual"));
        assert!(parse_identity(&serde_json::json!({}), "x").is_err());
        assert_eq!(normalize_url("192.168.1.2:32400/").unwrap(), "http://192.168.1.2:32400");
        assert!(normalize_url("ftp://x").is_err());
    }

    #[test]
    fn wave() {
        assert_eq!(audio_stream_id(&fixture("plex_track_meta.json")).as_deref(), Some("8001"));
        let lv = serde_json::json!({ "MediaContainer": { "Level": [{ "v": -60.0 }, { "v": "-30" }, { "v": 0 }, { "v": -12.5 }] } });
        let w = wave_shape(&lv, 2);
        assert_eq!(w.len(), 2);
        assert!((w[0] - ((30.0f64 / 60.0).powf(1.6)) as f32).abs() < 1e-6, "max de la 1re moitié : -30 dB");
        assert_eq!(w[1], 1.0, "0 dB : pleine hauteur");
        assert_eq!(wave_shape(&lv, 8).len(), 8, "plus de barres que de niveaux");
        assert!(wave_shape(&serde_json::json!({}), 10).is_empty(), "sans analyse : rien");
    }

    #[test]
    fn streams() {
        let c = Conn { machine_id: "m".into(), uri: "http://192.168.1.2:32400".into(), token: "T".into() };
        let mut t = tracks_of(&fixture("plex_tracks.json"), SRC).remove(0);
        let d = stream(&c, "cid", &t, 0, "s1").unwrap();
        assert!(!d.transcoded);
        assert!(d.url.starts_with("http://192.168.1.2:32400/library/parts/5001/"));
        assert!(d.url.contains("X-Plex-Token=T"));
        assert_eq!(d.headers.get("X-Plex-Token").map(String::as_str), Some("T"));
        let h = stream(&c, "cid", &t, 192, "s1").unwrap();
        assert!(h.transcoded && h.url.contains("start.m3u8") && h.url.contains("musicBitrate=192"));
        assert_eq!(d.session, None, "flux direct : rien à fermer");
        assert!(!download_converts(&t, 0), "fichier d'origine");
        assert!(download_converts(&t, 192), "débit plafonné : conversion");
        assert_eq!(h.session.as_deref(), Some("s1"), "conversion : session à fermer");
        assert_eq!(stop_path("s1").as_deref(), Some("/music/:/transcode/universal/stop?session=s1"));
        assert_eq!(stop_path("a&b=c"), None);
        assert_eq!(stop_path(""), None);
        t.codec = "vorbis".into();
        assert!(stream(&c, "cid", &t, 0, "s1").unwrap().transcoded, "Vorbis : transcodé pour AVPlayer");
        t.codec = "opus".into();
        let o = stream(&c, "cid", &t, 0, "s1").unwrap();
        assert!(o.transcoded, "Opus : transcodé pour AVPlayer");
        // Sans cette cible, un serveur Plex sans profil « Larsen » répond 400 au start.m3u8.
        let q: HashMap<String, String> = reqwest::Url::parse(&o.url).unwrap().query_pairs().into_owned().collect();
        assert_eq!(q.get("X-Plex-Client-Profile-Extra").map(String::as_str), Some(HLS_PROFILE_EXTRA));
        // Préchargement de l'Opus : le fichier d'origine, recopié sans perte côté app.
        let od = download(&c, "cid", &t, 0, "s2").unwrap();
        assert!(!od.transcoded && od.url.contains("/library/parts/5001/"));
        // Débit plafonné, ou codec illisible (Vorbis) : un MP3 entier en HTTP, pas du HLS.
        assert!(download(&c, "cid", &t, 192, "s2").unwrap().transcoded);
        t.codec = "vorbis".into();
        let f = download(&c, "cid", &t, 0, "s2").unwrap();
        let q: HashMap<String, String> = reqwest::Url::parse(&f.url).unwrap().query_pairs().into_owned().collect();
        assert!(f.transcoded && f.url.contains("/start.mp3?"));
        assert_eq!(q.get("protocol").map(String::as_str), Some("http"));
        assert_eq!(q.get("X-Plex-Client-Profile-Extra").map(String::as_str), Some(FILE_PROFILE_EXTRA));
        let dp = decision_path(&f.url).unwrap();
        assert!(dp.starts_with("/music/:/transcode/universal/decision?") && dp.contains("session=s2"));
        assert_eq!(decision_path(&o.url), None, "HLS : pas de décision à demander ici");
        t.codec = "flac".into();
        assert!(!download(&c, "cid", &t, 0, "s2").unwrap().transcoded, "FLAC : fichier d'origine");
        let p = timeline_path(&t, PlaybackState::Paused, 1500);
        assert!(p.contains("state=paused") && p.contains("time=1500") && p.contains("key=%2Flibrary%2Fmetadata%2F5000"));
    }
}

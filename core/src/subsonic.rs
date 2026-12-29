//! Sources Subsonic / OpenSubsonic (Navidrome, Gonic, Airsonic…).
//!
//! Repris de l'app de bureau (src/subsonic.rs), sans Tauri ni trousseau : le mot de passe
//! arrive du stockage sécurisé (Keychain iOS) par `LarsenCore`, et ne quitte jamais le Rust
//! autrement que dans les URL de flux et de pochettes.
//!
//! Authentification : jeton salé (t = md5(mot de passe + sel), s = sel), ou clé d'API
//! OpenSubsonic (`apiKey`, extension apiKeyAuthentication). Repli `p=enc:…` (hexadécimal)
//! seulement si le serveur refuse le jeton (erreur 41, comptes LDAP).

use larsen_index::matching::{pick, Query};
use crate::model::*;
use crate::util::{arr, fopt, n, opt, pos, s, truthy, u32_of};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

pub const API_VERSION: &str = "1.16.1";
pub const CLIENT: &str = "Larsen";
/// `SubCfg::auth` d'une source dont la clé d'API a été révoquée par le serveur.
pub const REVOKED: &str = "revoked";
const TIMEOUT: Duration = Duration::from_secs(20);

/// Source mémorisée (config.json), sans secret.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubCfg {
    /// « ss-xxxxxxxxxx »
    pub id: String,
    pub name: String,
    pub url: String,
    pub username: String,
    /// « apikey » : clé d'API OpenSubsonic (dans le trousseau) ; vide : mot de passe.
    pub auth: String,
    /// Fonctions coupées une à une sur une source gregoarr (clés de `greg::SWITCHES`).
    pub off: Vec<String>,
    /// Choix de l'ancien réglage « Service musical » repris (une seule fois : greg.rs).
    pub adopted: bool,
}

/// Connexion prête à l'emploi (identifiants compris).
#[derive(Debug, Clone)]
#[allow(dead_code)] // identifiant gardé pour le débogage
pub struct Conn {
    pub id: String,
    pub base: String,
    pub user: String,
    pub secret: String,
    /// Mot de passe hexadécimal (serveurs qui refusent le jeton salé).
    pub legacy: bool,
    /// Sel stable de la session : les URL de pochettes restent identiques (cache d'images).
    pub salt: String,
    /// `secret` est une clé d'API OpenSubsonic (apiKey=…, sans u/t/s).
    pub apikey: bool,
}

/// t = md5(mot de passe + sel), en hexadécimal minuscule (API Subsonic ≥ 1.13).
pub fn token(password: &str, salt: &str) -> String {
    format!("{:x}", md5::compute(format!("{password}{salt}")))
}

pub fn new_salt() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

impl Conn {
    pub fn auth_params(&self, salt: &str) -> Vec<(String, String)> {
        let mut p: Vec<(String, String)> = vec![("v".into(), API_VERSION.into()), ("c".into(), CLIENT.into()), ("f".into(), "json".into())];
        if self.apikey {
            // OpenSubsonic : la clé seule (envoyer aussi « u » est une erreur 43).
            p.push(("apiKey".into(), self.secret.clone()));
            return p;
        }
        p.push(("u".into(), self.user.clone()));
        if self.legacy {
            let hex: String = self.secret.bytes().map(|b| format!("{b:02x}")).collect();
            p.push(("p".into(), format!("enc:{hex}")));
        } else {
            p.push(("t".into(), token(&self.secret, salt)));
            p.push(("s".into(), salt.into()));
        }
        p
    }
    fn url_with(&self, endpoint: &str, extra: &[(&str, String)], salt: &str) -> Result<reqwest::Url, String> {
        let mut u = reqwest::Url::parse(&format!("{}/rest/{endpoint}.view", self.base)).map_err(|e| format!("Adresse invalide : {e}"))?;
        u.query_pairs_mut()
            .extend_pairs(self.auth_params(salt))
            .extend_pairs(extra.iter().map(|(k, v)| (*k, v.as_str())));
        Ok(u)
    }
    /// URL d'appel (sel neuf à chaque appel).
    pub fn url(&self, endpoint: &str, extra: &[(&str, String)]) -> Result<reqwest::Url, String> {
        self.url_with(endpoint, extra, &new_salt())
    }
}

/// Erreur d'appel : `code` Subsonic (-1 réseau, -2 réponse illisible).
#[derive(Debug)]
pub struct Fail {
    pub code: i64,
    pub msg: String,
}

impl From<Fail> for crate::error::CoreError {
    fn from(f: Fail) -> Self {
        crate::error::CoreError::msg(f.msg)
    }
}

fn fr_error(code: i64, msg: &str) -> String {
    let m = match code {
        10 => "paramètre manquant",
        20 | 30 => "version de l'API incompatible avec ce serveur",
        40 => "nom d'utilisateur ou mot de passe incorrect",
        41 => "authentification par jeton non prise en charge pour ce compte",
        42 => "mode d'authentification non pris en charge par ce serveur",
        44 => "clé d'API invalide ou révoquée",
        50 => "action non autorisée pour ce compte",
        60 => "période d'essai du serveur terminée",
        70 => "élément introuvable",
        _ => "",
    };
    match (m.is_empty(), msg.is_empty()) {
        (true, _) => format!("Le serveur Subsonic a répondu : {msg} (code {code})"),
        (false, true) => format!("Serveur Subsonic : {m}."),
        (false, false) => format!("Serveur Subsonic : {m} ({msg})."),
    }
}

const NOT_SUBSONIC: &str = "Réponse inattendue : ce n'est pas un serveur Subsonic (vérifiez l'adresse).";

/// Lit une réponse JSON Subsonic : renvoie l'objet « subsonic-response » si status = ok.
pub fn parse_response(bytes: &[u8]) -> Result<Value, Fail> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| Fail { code: -2, msg: NOT_SUBSONIC.into() })?;
    let r = v.get("subsonic-response").cloned().ok_or(Fail { code: -2, msg: NOT_SUBSONIC.into() })?;
    if r["status"].as_str() == Some("ok") {
        return Ok(r);
    }
    let code = r["error"]["code"].as_i64().unwrap_or(0);
    let msg = r["error"]["message"].as_str().unwrap_or("").to_string();
    Err(Fail { code, msg: fr_error(code, &msg) })
}

/// Un appel (sans repli). Voir `LarsenCore::ss_call` pour le repli « mot de passe hexadécimal ».
pub async fn call(http: &Client, c: &Conn, endpoint: &str, extra: &[(&str, String)]) -> Result<Value, Fail> {
    let url = c.url(endpoint, extra).map_err(|m| Fail { code: -1, msg: m })?;
    let r = http
        .get(url)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| Fail { code: -1, msg: format!("Serveur Subsonic injoignable : {}", e.without_url()) })?;
    let st = r.status();
    let bytes = r.bytes().await.map_err(|e| Fail { code: -1, msg: e.to_string() })?;
    match parse_response(&bytes) {
        Err(f) if f.code == -2 && !st.is_success() => Err(Fail { code: -2, msg: format!("Le serveur a répondu {st}") }),
        other => other,
    }
}

/// Adresse saisie → base normalisée (https par défaut, sans « /rest » ni « / » final).
pub fn normalize_url(u: &str) -> Result<String, String> {
    let mut s = u.trim().trim_end_matches('/').to_string();
    if s.is_empty() {
        return Err("Indiquez l'adresse du serveur.".into());
    }
    if !s.contains("://") {
        s = format!("https://{s}");
    }
    for suffix in ["/rest", "/app"] {
        if s.to_ascii_lowercase().ends_with(suffix) {
            s.truncate(s.len() - suffix.len());
        }
    }
    let p = reqwest::Url::parse(&s).map_err(|e| format!("Adresse invalide : {e}"))?;
    if !matches!(p.scheme(), "http" | "https") || p.host_str().is_none() {
        return Err("L'adresse doit commencer par http:// ou https://".into());
    }
    Ok(s.trim_end_matches('/').to_string())
}

/// Nom affiché par défaut : « Navidrome · musique.exemple.fr ».
pub fn display_name(name: &str, base: &str, server_type: &str) -> String {
    let n = name.trim();
    if !n.is_empty() {
        return n.chars().take(80).collect();
    }
    let host = reqwest::Url::parse(base).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
    if server_type.is_empty() {
        return host;
    }
    let mut c = server_type.chars();
    let t = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
    format!("{t} · {host}")
}

/* ───────────────────────── URLs ───────────────────────── */

/// Flux : fichier original (`format=raw`), ou MP3 au débit plafonné.
pub fn stream(c: &Conn, t: &Track, max_bitrate: u32) -> Result<StreamInfo, String> {
    media(c, t, max_bitrate, false)
}

/// Fichier à précharger : comme `stream`, mais l'Opus reste d'origine (recopié dans un CAF).
pub fn download(c: &Conn, t: &Track, max_bitrate: u32) -> Result<StreamInfo, String> {
    media(c, t, max_bitrate, true)
}

fn media(c: &Conn, t: &Track, max_bitrate: u32, file: bool) -> Result<StreamInfo, String> {
    let keep = crate::plex::native_codec(&t.codec) || (file && crate::plex::remux_codec(&t.codec));
    let transcode = max_bitrate > 0 || !keep;
    let mut p = vec![("id", t.id.clone())];
    if transcode {
        let br = if max_bitrate == 0 { 320 } else { max_bitrate.clamp(64, 320) };
        p.push(("maxBitRate", br.to_string()));
        p.push(("format", "mp3".into()));
        // Taille annoncée : AVPlayer peut afficher une durée et se déplacer dans le titre.
        p.push(("estimateContentLength", "true".into()));
    } else {
        p.push(("format", "raw".into()));
    }
    let url = c.url("stream", &p)?;
    Ok(StreamInfo { url: url.to_string(), headers: HashMap::new(), transcoded: transcode, session: None, h264_instead: false })
}

/// Pochette (sel stable : même URL d'un appel à l'autre).
pub fn cover_url(c: &Conn, id: &str, size: u32) -> Result<String, String> {
    let p = [("id", id.to_string()), ("size", size.clamp(32, 2000).to_string())];
    Ok(c.url_with("getCoverArt", &p, &c.salt)?.to_string())
}

/* ───────────────────────── Conversion en modèles ───────────────────────── */

fn art(src: &str, v: &Value) -> Option<String> {
    opt(v, "coverArt").map(|c| format!("{src}|{c}"))
}

/// Note Subsonic (1–5 étoiles entières) → demi-étoiles (0–10).
fn rating_of(v: &Value) -> u8 {
    (n(v, "userRating").clamp(0, 5) * 2) as u8
}

fn starred(v: &Value) -> bool {
    !v["starred"].is_null() && v["starred"] != Value::Bool(false)
}

pub fn track(v: &Value, src: &str) -> Track {
    let id = s(v, "id");
    let suffix = s(v, "suffix").to_ascii_lowercase();
    let ct = s(v, "contentType").to_ascii_lowercase();
    Track {
        uid: uid(src, &id),
        source_id: src.to_string(),
        title: s(v, "title"),
        // OpenSubsonic : « displayArtist » (featurings) sinon « artist ».
        artist: opt(v, "displayArtist").or_else(|| opt(v, "artist")).unwrap_or_default(),
        album: s(v, "album"),
        album_id: opt(v, "albumId"),
        artist_id: opt(v, "artistId"),
        duration_ms: (n(v, "duration").max(0) as u64) * 1000,
        track_number: u32_of(v, "track"),
        disc_number: u32_of(v, "discNumber").max(1),
        artwork: art(src, v),
        rating: rating_of(v),
        liked: starred(v),
        part_key: None,
        codec: codec(&suffix, &ct),
        bitrate: u32_of(v, "bitRate"),
        guid: None,
        mbid: opt(v, "musicBrainzId"),
        gain_db: fopt(&v["replayGain"], "trackGain").or_else(|| fopt(&v["replayGain"], "fallbackGain")).map(|g| g as f32),
        album_gain_db: fopt(&v["replayGain"], "albumGain").map(|g| g as f32),
        peak: fopt(&v["replayGain"], "trackPeak").map(|g| g as f32),
        album_peak: fopt(&v["replayGain"], "albumPeak").map(|g| g as f32),
        playlist_item_id: None,
        id,
    }
}

/// Genre d'album OpenSubsonic (releaseTypes, isCompilation) ; vide si le serveur n'en dit rien.
pub fn album_kind(v: &Value) -> String {
    let types: Vec<String> = arr(v, "releaseTypes").iter().filter_map(|t| t.as_str()).map(str::to_ascii_lowercase).collect();
    let has = |k: &str| types.iter().any(|t| t.contains(k));
    let k = if has("live") {
        "live"
    } else if has("compilation") || truthy(v, "isCompilation") {
        "compilation"
    } else if has("single") {
        "single"
    } else if has("ep") {
        "ep"
    } else if has("album") {
        "album"
    } else {
        ""
    };
    k.to_string()
}

/// Infos techniques d'un titre (getSong).
pub fn details(v: &Value) -> TrackDetails {
    let rg = &v["replayGain"];
    let f32o = |x: Option<f64>| x.map(|g| g as f32);
    let c = codec(&s(v, "suffix"), &s(v, "contentType"));
    TrackDetails {
        codec: Some(c.to_ascii_uppercase()).filter(|x| !x.is_empty()),
        container: opt(v, "suffix").map(|x| x.to_ascii_uppercase()),
        bitrate: pos(v, "bitRate"),
        sample_rate: pos(v, "samplingRate"),
        bit_depth: pos(v, "bitDepth"),
        channels: pos(v, "channelCount"),
        channel_layout: None,
        size_bytes: Some(n(v, "size")).filter(|x| *x > 0).map(|x| x as u64),
        gain_db: f32o(fopt(rg, "trackGain").or_else(|| fopt(rg, "fallbackGain"))),
        album_gain_db: f32o(fopt(rg, "albumGain")),
        peak: f32o(fopt(rg, "trackPeak")),
        loudness_lufs: None,
        play_count: v.get("playCount").map(|_| u32_of(v, "playCount")),
        lyrics: None,
    }
}

/// getGenres → genres non vides (id = nom : c'est le paramètre de byGenre).
pub fn genres(r: &Value) -> Vec<Tag> {
    let mut out: Vec<Tag> = arr(&r["genres"], "genre")
        .iter()
        .filter(|g| n(g, "albumCount") > 0 || n(g, "songCount") > 0)
        .filter_map(|g| opt(g, "value"))
        .map(|v| Tag { id: v.clone(), title: v })
        .collect();
    out.sort_by_key(|t| t.title.to_lowercase());
    out
}

/// getArtistInfo2 → artistes similaires présents dans la bibliothèque (ceux qui ont un id).
pub fn similar_artists(r: &Value, src: &str) -> Vec<Artist> {
    arr(&r["artistInfo2"], "similarArtist").iter().filter(|a| !s(a, "id").is_empty()).map(|a| artist(a, src)).collect()
}

/// Titres d'une playlist avec leur position (songIndexToRemove).
pub fn playlist_entries(r: &Value, src: &str) -> Vec<Track> {
    let mut out = songs(arr(&r["playlist"], "entry"), src);
    for (i, t) in out.iter_mut().enumerate() {
        t.playlist_item_id = Some(i.to_string());
    }
    out
}

/// Nouvel ordre d'une playlist : l'élément `from` déplacé juste après `after` (None : en tête).
pub fn reorder(ids: &[String], from: usize, after: Option<usize>) -> Option<Vec<String>> {
    if from >= ids.len() || after.is_some_and(|a| a >= ids.len() || a == from) {
        return None;
    }
    let mut v = ids.to_vec();
    let x = v.remove(from);
    let at = match after {
        None => 0,
        Some(a) if a < from => a + 1,
        Some(a) => a,
    };
    v.insert(at, x);
    Some(v)
}

pub fn album(v: &Value, src: &str) -> Album {
    let id = s(v, "id");
    Album {
        uid: uid(src, &id),
        source_id: src.to_string(),
        title: opt(v, "name").or_else(|| opt(v, "title")).unwrap_or_default(),
        artist: opt(v, "displayArtist").or_else(|| opt(v, "artist")).unwrap_or_default(),
        artist_id: opt(v, "artistId"),
        year: u32_of(v, "year"),
        track_count: u32_of(v, "songCount"),
        artwork: art(src, v),
        rating: rating_of(v),
        liked: starred(v),
        kind: album_kind(v),
        guid: None,
        mbid: opt(v, "musicBrainzId"),
        id,
    }
}

pub fn artist(v: &Value, src: &str) -> Artist {
    let id = s(v, "id");
    Artist {
        uid: uid(src, &id),
        source_id: src.to_string(),
        name: s(v, "name"),
        artwork: art(src, v),
        album_count: u32_of(v, "albumCount"),
        liked: starred(v),
        guid: None,
        mbid: opt(v, "musicBrainzId"),
        id,
    }
}

pub fn playlist(v: &Value, src: &str) -> Playlist {
    let id = s(v, "id");
    Playlist {
        uid: uid(src, &id),
        source_id: src.to_string(),
        title: s(v, "name"),
        summary: s(v, "comment"),
        track_count: u32_of(v, "songCount"),
        duration_ms: (n(v, "duration").max(0) as u64) * 1000,
        artwork: art(src, v),
        smart: false,
        id,
    }
}

pub fn songs(list: &[Value], src: &str) -> Vec<Track> {
    list.iter().map(|t| track(t, src)).collect()
}

/// getAlbumList2 → albums.
/// Albums cités par une liste de titres, dans l'ordre, sans doublon.
pub fn albums_of_songs(list: &[Value], src: &str) -> Vec<Album> {
    let mut seen = std::collections::HashSet::new();
    list.iter()
        .filter(|v| !s(v, "albumId").is_empty() && seen.insert(s(v, "albumId")))
        .map(|v| album(&serde_json::json!({ "id": s(v, "albumId"), "name": s(v, "album"), "artist": s(v, "artist"), "artistId": s(v, "artistId"), "coverArt": s(v, "coverArt"), "year": v["year"] }), src))
        .collect()
}

pub fn album_list(r: &Value, src: &str) -> Vec<Album> {
    arr(&r["albumList2"], "album").iter().map(|a| album(a, src)).collect()
}

/// getArtists → artistes (index alphabétique aplati).
pub fn artist_index(r: &Value) -> Vec<&Value> {
    arr(&r["artists"], "index").iter().flat_map(|i| arr(i, "artist").iter()).collect()
}

pub fn search_results(r: &Value, src: &str, q: Option<&Query>) -> SearchResults {
    let s3 = &r["searchResult3"];
    let of = |k: &str| -> Vec<&Value> { arr(s3, k).iter().collect() };
    SearchResults {
        artists: pick(q, &of("artist"), &["name", "sortName"], |a| artist(a, src)),
        albums: pick(q, &of("album"), &["name", "title", "artist", "displayArtist", "sortName"], |a| album(a, src)),
        tracks: pick(q, &of("song"), &["title", "artist", "displayArtist", "albumArtist", "displayAlbumArtist", "album", "sortName"], |t| track(t, src)),
    }
}

/// Codec à partir de l'extension / du type MIME.
pub fn codec(suffix: &str, content_type: &str) -> String {
    let sfx = suffix.to_ascii_lowercase();
    let ct = content_type.to_ascii_lowercase();
    match sfx.as_str() {
        "mp3" => "mp3",
        "flac" => "flac",
        "ogg" | "oga" => "vorbis",
        "opus" => "opus",
        "m4a" | "mp4" | "aac" | "m4b" => {
            if ct.contains("alac") {
                "alac"
            } else {
                "aac"
            }
        }
        "wav" => "wav",
        "" if ct.contains("mpeg") => "mp3",
        "" if ct.contains("flac") => "flac",
        other => return other.to_string(),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "ss-1";

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        parse_response(&std::fs::read(path).unwrap()).unwrap()
    }

    fn conn(legacy: bool) -> Conn {
        Conn { id: SRC.into(), base: "https://music.example.org".into(), user: "alice".into(), secret: "sesame".into(), legacy, salt: "c19b2d".into(), apikey: false }
    }

    #[test]
    fn salted_token() {
        // Exemple de la documentation de l'API Subsonic.
        assert_eq!(token("sesame", "c19b2d"), "26719a1196d2a940705a59634eb18eab");
        let p = conn(false).auth_params("c19b2d");
        let get = |k: &str| p.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("u").as_deref(), Some("alice"));
        assert_eq!(get("t").as_deref(), Some("26719a1196d2a940705a59634eb18eab"));
        assert_eq!(get("s").as_deref(), Some("c19b2d"));
        assert!(get("p").is_none(), "le mot de passe ne part jamais en clair");
        let l = conn(true).auth_params("x");
        assert!(l.iter().any(|(k, v)| k == "p" && v == "enc:736573616d65"));
        let u = conn(false).url("ping", &[]).unwrap();
        assert!(u.as_str().starts_with("https://music.example.org/rest/ping.view?"));
        assert!(!u.as_str().contains("sesame"));
        // Clé d'API OpenSubsonic : apiKey seule, ni u, ni t/s.
        let k = Conn { apikey: true, secret: "cle".into(), ..conn(false) }.auth_params("x");
        assert!(k.iter().any(|(n, v)| n == "apiKey" && v == "cle"));
        assert!(!k.iter().any(|(n, _)| n == "u" || n == "t" || n == "s"));
        // Pochettes : sel stable de la session.
        assert_eq!(cover_url(&conn(false), "al-3", 600).unwrap(), cover_url(&conn(false), "al-3", 600).unwrap());
    }

    #[test]
    fn responses() {
        let bad = br#"{"subsonic-response":{"status":"failed","version":"1.16.1","error":{"code":40,"message":"Wrong username or password"}}}"#;
        let e = parse_response(bad).unwrap_err();
        assert_eq!(e.code, 40);
        assert!(e.msg.contains("mot de passe incorrect"));
        assert!(parse_response(b"<html></html>").is_err());
        assert_eq!(normalize_url("music.example.org/rest/").unwrap(), "https://music.example.org");
        assert_eq!(normalize_url("http://192.168.1.5:4533/").unwrap(), "http://192.168.1.5:4533");
        assert!(normalize_url("ftp://x").is_err());
        assert_eq!(display_name("", "https://music.example.org", "navidrome"), "Navidrome · music.example.org");
        assert_eq!(display_name(" Salon ", "https://x", ""), "Salon");
    }

    #[test]
    fn album_with_songs() {
        let r = fixture("subsonic_album.json");
        let a = album(&r["album"], SRC);
        assert_eq!(a.uid, "ss-1|al-3");
        assert_eq!(a.title, "Discovery");
        assert_eq!(a.artist, "Daft Punk");
        assert_eq!(a.year, 2001);
        assert_eq!(a.track_count, 2);
        assert_eq!(a.artwork.as_deref(), Some("ss-1|al-3"));
        assert!(a.liked);
        assert_eq!(a.rating, 8, "4 étoiles entières = 8 demi-étoiles");
        let t = songs(arr(&r["album"], "song"), SRC);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].title, "One More Time");
        assert_eq!(t[0].duration_ms, 320_000);
        assert_eq!(t[0].codec, "flac");
        assert_eq!(t[0].rating, 10);
        assert!(!t[0].liked);
        assert!(t[1].liked);
        assert_eq!(t[1].artist, "Daft Punk feat. Romanthony");
        assert_eq!(t[1].codec, "vorbis");
        // Ogg Vorbis : transcodé en MP3 pour AVPlayer.
        let s = stream(&conn(false), &t[1], 0).unwrap();
        assert!(s.transcoded && s.url.contains("format=mp3") && s.url.contains("estimateContentLength=true"));
        let raw = stream(&conn(false), &t[0], 0).unwrap();
        assert!(!raw.transcoded && raw.url.contains("format=raw") && raw.url.contains("id=tr-1"));
    }

    #[test]
    fn lists_search_artists_playlists() {
        let l = album_list(&fixture("subsonic_album_list.json"), SRC);
        assert_eq!(l.len(), 2);
        assert_eq!(l[1].title, "Moon Safari");
        let artists = fixture("subsonic_artists.json");
        let ar = artist_index(&artists);
        assert_eq!(ar.len(), 3);
        assert_eq!(artist(ar[0], SRC).name, "Air");
        assert_eq!(artist(ar[0], SRC).album_count, 4);
        let sr = search_results(&fixture("subsonic_search.json"), SRC, None);
        assert_eq!((sr.artists.len(), sr.albums.len(), sr.tracks.len()), (1, 1, 1));
        let pl = fixture("subsonic_playlists.json");
        let p = playlist(&arr(&pl["playlists"], "playlist")[0], SRC);
        assert_eq!(p.title, "Été");
        assert_eq!(p.summary, "Pour la plage");
        assert_eq!(p.track_count, 18);
        assert_eq!(p.duration_ms, 3_600_000);
        assert_eq!(p.artwork.as_deref(), Some("ss-1|pl-1"));
    }
}

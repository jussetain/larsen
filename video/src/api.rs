//! Client de l'API lecteur de gregoarr (`/api/player/v1/…`).
//!
//! - Authentification : `Authorization: Bearer <mot de passe d'application>`. Le secret ne
//!   part qu'en en-tête, jamais dans une URL.
//! - Toutes les URL que le serveur renvoie (flux, sous-titres, images) sont relatives à son
//!   ORIGINE et contiennent déjà son préfixe de base (« /gregoarr/api/player/v1/… ») : elles
//!   se joignent à l'origine de l'adresse de la source, pas à l'adresse complète.
//! - Ces URL portent un jeton signé dans leur chemin : [`mask_tokens`] le retire de tout
//!   texte destiné à un journal ou à la page.
//! - Les types tolèrent les champs absents (`serde(default)`) : un serveur plus ancien ou
//!   plus récent ne casse pas la lecture d'une réponse.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fmt;
use std::time::Duration;

/// Chemin de l'API, sous l'adresse de base du serveur.
pub const PREFIX: &str = "/api/player/v1/";
const TIMEOUT: Duration = Duration::from_secs(20);

/* ───────────────────────── Types ───────────────────────── */

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
    pub api: i64,
    pub user: User,
    pub features: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct User {
    pub id: i64,
    pub username: String,
}

/// Film, série ou épisode. Les champs sans objet pour son type restent vides.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Item {
    /// "movie" | "show" | "episode"
    #[serde(rename = "type")]
    pub kind: String,
    pub id: i64,
    pub tmdb_id: i64,
    pub title: String,
    pub original_title: String,
    pub year: i64,
    pub overview: String,
    pub runtime_min: i64,
    /// Série : "series" | "anime"
    #[serde(rename = "kind")]
    pub show_kind: String,
    pub poster: String,
    pub backdrop: String,
    pub still: String,
    pub show: Option<ShowRef>,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub air_date: String,
    /// Un fichier est là, lisible.
    pub available: bool,
    pub added_at: Option<String>,
    pub media: Option<MediaSummary>,
    /// Où en est l'utilisateur (pas encore rempli par le serveur).
    pub state: Option<WatchState>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShowRef {
    pub id: i64,
    pub title: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WatchState {
    pub position_ms: i64,
    pub duration_ms: i64,
    pub watched: bool,
}

/// Ce que les listes disent d'un fichier.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MediaSummary {
    pub container: String,
    pub duration_ms: i64,
    pub height: i64,
    pub video_codec: String,
    pub hdr: String,
    pub audio: Vec<String>,
    pub subtitles: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct List {
    pub total: i64,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Season {
    pub number: i64,
    pub episode_count: i64,
    pub available_count: i64,
    pub episodes: Vec<Item>,
}

/// Série avec ses saisons (épisodes sans fichier compris, `available: false`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Show {
    #[serde(flatten)]
    pub item: Item,
    pub seasons: Vec<Season>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchResults {
    pub movies: Vec<Item>,
    pub shows: Vec<Item>,
    pub episodes: Vec<Item>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Playback {
    pub session_id: String,
    /// "direct" | "none"
    pub method: String,
    pub reasons: Vec<String>,
    /// Absent quand la méthode est "none".
    pub stream: Option<Stream>,
    pub media: Media,
    pub external_subtitles: Vec<Subtitle>,
    pub resume: Resume,
    /// Épisode qui suit, quand il y en a un à lire.
    pub next: Option<Item>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Stream {
    pub url: String,
    pub mime: String,
    pub size: i64,
    pub expires_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Resume {
    pub position_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Media {
    pub container: String,
    pub duration_ms: i64,
    pub bitrate: i64,
    pub tracks: Vec<Track>,
    pub chapters: Vec<Chapter>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Track {
    pub index: i64,
    pub number: i64,
    /// "video" | "audio" | "subtitle"
    #[serde(rename = "type")]
    pub kind: String,
    pub codec: String,
    pub codec_id: String,
    pub profile: String,
    pub level: String,
    pub width: i64,
    pub height: i64,
    pub bit_depth: i64,
    pub fps: f64,
    pub hdr: String,
    pub channels: i64,
    pub language: String,
    pub title: String,
    pub default: bool,
    pub forced: bool,
    pub sdh: bool,
    pub commentary: bool,
    pub codecs: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Chapter {
    pub start_ms: i64,
    pub title: String,
}

/// Fichier de sous-titres à côté de la vidéo.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Subtitle {
    pub url: String,
    pub codec: String,
    pub language: String,
    pub forced: bool,
    pub sdh: bool,
}

/* ───────────────────────── Erreurs ───────────────────────── */

/// Erreur d'un appel, déjà en français pour l'interface (`Display`).
#[derive(Debug, Clone, PartialEq)]
pub enum ApiError {
    /// 401 : mot de passe d'application refusé.
    Unauthorized,
    /// 403 : compte sans permission vidéo.
    Forbidden,
    /// 404 : le message du serveur (« Film introuvable »…), s'il en donne un.
    NotFound(String),
    /// 410 : fichier remplacé ou retiré → redemander /playback.
    Gone,
    /// 400 : requête refusée (message du serveur).
    BadRequest(String),
    /// Autre statut HTTP.
    Status(u16, String),
    /// Serveur injoignable (sans URL dans le message).
    Network(String),
    /// Réponse illisible : ce n'est pas l'API attendue.
    Decode,
    /// Adresse de la source invalide.
    Address,
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized => f.write_str("Mot de passe d'application refusé par le serveur vidéo"),
            Self::Forbidden => f.write_str("Compte sans permission vidéo"),
            Self::NotFound(m) if m.is_empty() => f.write_str("Élément introuvable sur le serveur vidéo"),
            Self::NotFound(m) => f.write_str(m),
            Self::Gone => f.write_str("Fichier remplacé ou retiré sur le serveur"),
            Self::BadRequest(m) if m.is_empty() => f.write_str("Requête refusée par le serveur vidéo"),
            Self::BadRequest(m) => write!(f, "Requête refusée par le serveur vidéo : {m}"),
            Self::Status(s, m) if m.is_empty() => write!(f, "Le serveur vidéo a répondu {s}"),
            Self::Status(s, m) => write!(f, "Le serveur vidéo a répondu {s} : {m}"),
            Self::Network(m) => write!(f, "Serveur vidéo injoignable : {m}"),
            Self::Decode => f.write_str("Réponse inattendue du serveur vidéo"),
            Self::Address => f.write_str("Adresse du serveur vidéo invalide"),
        }
    }
}

impl From<ApiError> for String {
    fn from(e: ApiError) -> String {
        e.to_string()
    }
}

impl ApiError {
    /// Traduit une réponse en erreur : statut HTTP et corps `{"error", "code"}`.
    pub fn from_response(status: u16, body: &[u8]) -> Self {
        let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        let msg = mask_tokens(v["error"].as_str().unwrap_or("").trim());
        match status {
            401 => Self::Unauthorized,
            403 => Self::Forbidden,
            404 => Self::NotFound(msg),
            410 => Self::Gone,
            400 => Self::BadRequest(msg),
            s => Self::Status(s, msg),
        }
    }
}

/* ───────────────────────── URL ───────────────────────── */

/// Origine (`schéma://hôte[:port]`) d'une adresse de source, sans son préfixe de base.
pub fn origin(base: &str) -> Result<String, ApiError> {
    let u = reqwest::Url::parse(base.trim()).map_err(|_| ApiError::Address)?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() {
        return Err(ApiError::Address);
    }
    Ok(u.origin().ascii_serialization())
}

/// Joint une URL donnée par le serveur à l'ORIGINE de la source. `https://hote/gregoarr` et
/// `/gregoarr/api/player/v1/stream/…` donnent `https://hote/gregoarr/api/player/v1/stream/…`
/// (le préfixe de base n'est pas répété). Une URL déjà absolue, ou vide, est rendue telle quelle.
pub fn join_origin(origin: &str, rel: &str) -> String {
    if rel.is_empty() || rel.starts_with("http://") || rel.starts_with("https://") {
        return rel.to_string();
    }
    format!("{}/{}", origin.trim_end_matches('/'), rel.trim_start_matches('/'))
}

/// Retire les jetons des URL de flux, de sous-titres et d'images présentes dans un texte
/// (`…/stream/<jeton>/Nom.mkv` → `…/stream/…/Nom.mkv`) : pour les journaux et les erreurs.
pub fn mask_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'scan: loop {
        // Prochaine occurrence d'un des trois chemins à jeton.
        let mut hit: Option<(usize, usize)> = None;
        for kind in ["stream/", "subtitles/", "images/"] {
            let mut from = 0;
            while let Some(i) = rest[from..].find(kind) {
                let at = from + i;
                if rest[..at].ends_with(PREFIX) {
                    if hit.is_none_or(|(h, _)| at < h) {
                        hit = Some((at, at + kind.len()));
                    }
                    break;
                }
                from = at + kind.len();
            }
        }
        let Some((_, start)) = hit else { break 'scan };
        out.push_str(&rest[..start]);
        out.push('…');
        let tail = &rest[start..];
        let end = tail.find(|c: char| c == '/' || c == '?' || c == '#' || c == '"' || c == '\'' || c.is_whitespace()).unwrap_or(tail.len());
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Points d'entrée ouverts à la page (lecture seule) : `server`, `movies`, `movies/{id}`,
/// `shows`, `shows/{id}`, `episodes/{id}`, `search`. Tout le reste est refusé.
pub fn allowed_get(endpoint: &str) -> bool {
    let id = |s: &str| !s.is_empty() && s.len() <= 18 && s.bytes().all(|b| b.is_ascii_digit());
    match endpoint.split_once('/') {
        None => matches!(endpoint, "server" | "movies" | "shows" | "search"),
        Some((list, rest)) => matches!(list, "movies" | "shows" | "episodes") && id(rest),
    }
}

/// Paramètres de requête que la page peut donner.
pub fn allowed_param(key: &str) -> bool {
    matches!(key, "sort" | "limit" | "offset" | "kind" | "q")
}

/// Rend absolues les URL d'images (`poster`, `backdrop`, `still`) d'une réponse, à tout niveau.
pub fn absolutize_images(v: &mut Value, origin: &str) {
    match v {
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                match x {
                    Value::String(s) if matches!(k.as_str(), "poster" | "backdrop" | "still") => *s = join_origin(origin, s),
                    _ => absolutize_images(x, origin),
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| absolutize_images(x, origin)),
        _ => {}
    }
}

impl Item {
    /// Titre affiché par le lecteur (fenêtre, barre de lecture) : « Dune (2021) »,
    /// « Dark · S01E01 · Secrets ».
    pub fn display_title(&self) -> String {
        if self.kind == "episode" {
            let code = match (self.season, self.episode) {
                (Some(s), Some(e)) => format!("S{s:02}E{e:02}"),
                _ => String::new(),
            };
            let show = self.show.as_ref().map(|s| s.title.as_str()).unwrap_or("");
            let parts: Vec<&str> = [show, code.as_str(), self.title.as_str()].into_iter().filter(|p| !p.is_empty()).collect();
            return parts.join(" · ");
        }
        if self.year > 0 && !self.title.is_empty() {
            return format!("{} ({})", self.title, self.year);
        }
        self.title.clone()
    }

    fn absolutize(&mut self, origin: &str) {
        for u in [&mut self.poster, &mut self.backdrop, &mut self.still] {
            *u = join_origin(origin, u);
        }
    }
}

impl Subtitle {
    /// Libellé d'un fichier de sous-titres dans le menu du lecteur : « FR · forcés · SRT ».
    pub fn label(&self) -> String {
        let lang = self.language.to_uppercase();
        let codec = self.codec.to_uppercase();
        let parts: Vec<&str> = [lang.as_str(), if self.forced { "forcés" } else { "" }, if self.sdh { "SDH" } else { "" }, codec.as_str()].into_iter().filter(|p| !p.is_empty()).collect();
        if parts.is_empty() { "Sous-titres".into() } else { parts.join(" · ") }
    }
}

impl Playback {
    /// Rend absolues les URL du flux, des sous-titres externes et des images de `next`.
    pub fn absolutize(&mut self, origin: &str) {
        if let Some(s) = self.stream.as_mut() {
            s.url = join_origin(origin, &s.url);
        }
        for s in &mut self.external_subtitles {
            s.url = join_origin(origin, &s.url);
        }
        if let Some(n) = self.next.as_mut() {
            n.absolutize(origin);
        }
    }
}

/* ───────────────────────── Client ───────────────────────── */

/// Client d'un serveur vidéo. Le secret ne sort pas : `Debug` ne l'affiche pas.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
    origin: String,
    secret: String,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client").field("base", &self.base).finish_non_exhaustive()
    }
}

impl Client {
    /// `base` : adresse de la source, préfixe de base compris (`https://hote/gregoarr`).
    pub fn new(http: reqwest::Client, base: &str, secret: &str) -> Result<Self, ApiError> {
        let base = base.trim().trim_end_matches('/').to_string();
        Ok(Self { http, origin: origin(&base)?, base, secret: secret.to_string() })
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// URL absolue d'une URL donnée par le serveur.
    pub fn absolute(&self, rel: &str) -> String {
        join_origin(&self.origin, rel)
    }

    fn url(&self, endpoint: &str) -> String {
        format!("{}{PREFIX}{}", self.base, endpoint.trim_start_matches('/'))
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value, ApiError> {
        // `without_url` : jamais d'adresse dans le message (même si celle-ci n'a pas de jeton).
        let net = |e: reqwest::Error| ApiError::Network(mask_tokens(&e.without_url().to_string()));
        let r = req.bearer_auth(&self.secret).header("Accept", "application/json").timeout(TIMEOUT).send().await.map_err(net)?;
        let status = r.status();
        let body = r.bytes().await.map_err(net)?;
        if !status.is_success() {
            return Err(ApiError::from_response(status.as_u16(), &body));
        }
        serde_json::from_slice(&body).map_err(|_| ApiError::Decode)
    }

    /// GET brut : la réponse JSON du serveur, URL d'images rendues absolues. Les champs que ce
    /// client ne connaît pas encore sont gardés (la page les reçoit tels quels).
    pub async fn get_value(&self, endpoint: &str, params: &[(String, String)]) -> Result<Value, ApiError> {
        let mut v = self.send(self.http.get(self.url(endpoint)).query(params)).await?;
        absolutize_images(&mut v, &self.origin);
        Ok(v)
    }

    /// GET typé (URL d'images absolues).
    pub async fn get<T: DeserializeOwned>(&self, endpoint: &str, params: &[(String, String)]) -> Result<T, ApiError> {
        serde_json::from_value(self.get_value(endpoint, params).await?).map_err(|_| ApiError::Decode)
    }

    pub async fn server(&self) -> Result<ServerInfo, ApiError> {
        self.get("server", &[]).await
    }

    /// POST /playback avec le profil « lit tout » (mpv) : `kind` = "movie" | "episode".
    /// Les URL de la réponse (flux, sous-titres, images) sont absolues.
    pub async fn playback(&self, kind: &str, id: i64) -> Result<Playback, ApiError> {
        let body = json!({ "type": kind, "id": id, "profile": { "direct": "any" } });
        let v = self.send(self.http.post(self.url("playback")).json(&body)).await?;
        let mut p: Playback = serde_json::from_value(v).map_err(|_| ApiError::Decode)?;
        p.absolutize(&self.origin);
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{}/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn fixtures_deserialize() {
        let s: ServerInfo = serde_json::from_str(&fixture("server.json")).unwrap();
        assert_eq!((s.name.as_str(), s.api, s.user.username.as_str()), ("gregoarr", 1, "justin"));
        assert_eq!(s.features, ["direct"]);

        let l: List = serde_json::from_str(&fixture("movies.json")).unwrap();
        assert_eq!((l.total, l.items.len()), (2, 2));
        let m = l.items[0].media.as_ref().unwrap();
        assert_eq!((m.height, m.video_codec.as_str(), m.hdr.as_str()), (2160, "hevc", "dv+hdr10"));
        assert_eq!(m.audio, ["fr", "en"]);
        // Champs absents : valeurs vides, pas d'erreur.
        assert_eq!(l.items[1].title, "Le Samouraï");
        assert!(l.items[1].media.is_none() && l.items[1].poster.is_empty() && l.items[1].state.is_none());

        let m: Item = serde_json::from_str(&fixture("movie.json")).unwrap();
        assert_eq!((m.kind.as_str(), m.id, m.year, m.runtime_min), ("movie", 12, 2021, 155));
        assert_eq!(m.original_title, "Dune: Part One");

        let l: List = serde_json::from_str(&fixture("shows.json")).unwrap();
        assert_eq!((l.items[0].kind.as_str(), l.items[0].show_kind.as_str()), ("show", "series"));

        let s: Show = serde_json::from_str(&fixture("show.json")).unwrap();
        assert_eq!((s.item.title.as_str(), s.seasons.len()), ("Dark", 1));
        let sn = &s.seasons[0];
        assert_eq!((sn.number, sn.episode_count, sn.available_count), (1, 2, 1));
        assert_eq!((sn.episodes[0].season, sn.episodes[0].episode), (Some(1), Some(1)));
        assert!(sn.episodes[0].available && !sn.episodes[1].available);
        assert_eq!(sn.episodes[0].show.as_ref().unwrap().title, "Dark");

        let e: Item = serde_json::from_str(&fixture("episode.json")).unwrap();
        assert_eq!((e.kind.as_str(), e.id), ("episode", 41));
        assert!(e.still.contains("/images/"));

        let r: SearchResults = serde_json::from_str(&fixture("search.json")).unwrap();
        assert_eq!((r.movies.len(), r.shows.len(), r.episodes.len()), (1, 0, 1));
    }

    #[test]
    fn playback_fixtures() {
        let p: Playback = serde_json::from_str(&fixture("playback_episode.json")).unwrap();
        assert_eq!(p.method, "direct");
        assert!(p.reasons.is_empty());
        let st = p.stream.as_ref().unwrap();
        assert_eq!((st.mime.as_str(), st.size), ("video/x-matroska", 2147483648));
        assert_eq!(p.media.tracks.len(), 4);
        assert_eq!((p.media.tracks[1].kind.as_str(), p.media.tracks[1].channels, p.media.tracks[1].language.as_str()), ("audio", 6, "de"));
        assert!(p.media.tracks[3].sdh);
        assert_eq!(p.media.chapters[1], Chapter { start_ms: 92000, title: String::new() });
        assert_eq!(p.external_subtitles.len(), 2);
        assert!(p.external_subtitles[1].forced);
        assert_eq!(p.next.as_ref().unwrap().episode, Some(3));

        let p: Playback = serde_json::from_str(&fixture("playback_none.json")).unwrap();
        assert_eq!(p.method, "none");
        assert!(p.stream.is_none() && p.next.is_none());
        assert_eq!(p.reasons, ["video:hevc", "hdr:dv", "audio:truehd"]);

        // Réponse d'un serveur plus récent : champs inconnus ignorés, champs absents tolérés.
        let p: Playback = serde_json::from_str(r#"{"method":"direct","stream":{"url":"/x"},"future":{"a":1}}"#).unwrap();
        assert_eq!(p.stream.unwrap().url, "/x");
        assert_eq!(p.resume.position_ms, 0);
    }

    #[test]
    fn titles_and_labels() {
        let m: Item = serde_json::from_str(&fixture("movie.json")).unwrap();
        assert_eq!(m.display_title(), "Dune (2021)");
        let e: Item = serde_json::from_str(&fixture("episode.json")).unwrap();
        assert_eq!(e.display_title(), "Dark · S01E01 · Secrets");
        assert_eq!(Item { kind: "episode".into(), title: "Pilote".into(), ..Default::default() }.display_title(), "Pilote");
        assert_eq!(Item::default().display_title(), "");
        let p: Playback = serde_json::from_str(&fixture("playback_episode.json")).unwrap();
        assert_eq!(p.external_subtitles[0].label(), "FR · SRT");
        assert_eq!(p.external_subtitles[1].label(), "EN · forcés · ASS");
        assert_eq!(Subtitle::default().label(), "Sous-titres");
    }

    #[test]
    fn joins_to_origin_not_to_base() {
        let o = origin("https://hote/gregoarr").unwrap();
        assert_eq!(o, "https://hote");
        assert_eq!(join_origin(&o, "/gregoarr/api/player/v1/stream/JETON/Film.mkv"), "https://hote/gregoarr/api/player/v1/stream/JETON/Film.mkv");
        assert_eq!(origin("http://192.168.1.10:9797/").unwrap(), "http://192.168.1.10:9797");
        assert_eq!(join_origin("http://192.168.1.10:9797", "/api/player/v1/images/T/w500/a.jpg"), "http://192.168.1.10:9797/api/player/v1/images/T/w500/a.jpg");
        assert_eq!(join_origin(&o, ""), "");
        assert_eq!(join_origin(&o, "https://ailleurs/x"), "https://ailleurs/x");
        assert_eq!(origin("gregoarr"), Err(ApiError::Address));
        assert_eq!(origin("ftp://hote/x"), Err(ApiError::Address));

        let c = Client::new(reqwest::Client::new(), "https://hote/gregoarr/", "secret").unwrap();
        assert_eq!(c.url("movies/12"), "https://hote/gregoarr/api/player/v1/movies/12");
        assert_eq!(c.absolute("/gregoarr/api/player/v1/subtitles/J/sub.fr.srt"), "https://hote/gregoarr/api/player/v1/subtitles/J/sub.fr.srt");
        assert!(!format!("{c:?}").contains("secret"));

        let mut p: Playback = serde_json::from_str(&fixture("playback_episode.json")).unwrap();
        p.absolutize(&o);
        assert!(p.stream.unwrap().url.starts_with("https://hote/gregoarr/api/player/v1/stream/"));
        assert!(p.external_subtitles.iter().all(|s| s.url.starts_with("https://hote/gregoarr/api/player/v1/subtitles/")));
        assert!(p.next.unwrap().still.starts_with("https://hote/gregoarr/api/player/v1/images/"));

        let mut v: Value = serde_json::from_str(&fixture("show.json")).unwrap();
        absolutize_images(&mut v, &o);
        assert!(v["poster"].as_str().unwrap().starts_with("https://hote/gregoarr/"));
        assert!(v["seasons"][0]["episodes"][0]["still"].as_str().unwrap().starts_with("https://hote/gregoarr/"));
        assert_eq!(v["seasons"][0]["episodes"][0]["title"], "Secrets");
    }

    #[test]
    fn errors_in_french() {
        let e = ApiError::from_response(403, fixture("error_forbidden.json").as_bytes());
        assert_eq!(e, ApiError::Forbidden);
        assert_eq!(e.to_string(), "Compte sans permission vidéo");
        assert_eq!(ApiError::from_response(401, br#"{"error":"Mot de passe d'application invalide","code":"unauthorized"}"#).to_string(), "Mot de passe d'application refusé par le serveur vidéo");
        assert_eq!(ApiError::from_response(404, br#"{"error":"Film introuvable","code":"not_found"}"#).to_string(), "Film introuvable");
        assert_eq!(ApiError::from_response(404, b"<html>").to_string(), "Élément introuvable sur le serveur vidéo");
        let g = ApiError::from_response(410, fixture("error_gone.json").as_bytes());
        assert_eq!(g, ApiError::Gone);
        assert_eq!(g.to_string(), "Fichier remplacé ou retiré sur le serveur");
        assert_eq!(ApiError::from_response(400, br#"{"error":"sort : added, title ou year"}"#).to_string(), "Requête refusée par le serveur vidéo : sort : added, title ou year");
        assert_eq!(ApiError::from_response(502, b"").to_string(), "Le serveur vidéo a répondu 502");
        assert_eq!(String::from(ApiError::Decode), "Réponse inattendue du serveur vidéo");
    }

    #[test]
    fn tokens_masked() {
        let u = "https://hote/gregoarr/api/player/v1/stream/AQEBZXBpc29kZQMp-_x/Dark%20-%20S01E01.mkv";
        assert_eq!(mask_tokens(u), "https://hote/gregoarr/api/player/v1/stream/…/Dark%20-%20S01E01.mkv");
        let m = mask_tokens(&format!("Failed to open {u}. puis /api/player/v1/subtitles/JETON2/sub.fr.srt et /api/player/v1/images/JETON3/w500/a.jpg"));
        assert!(!m.contains("AQEB") && !m.contains("JETON2") && !m.contains("JETON3"), "{m}");
        assert!(m.contains("/stream/…/Dark") && m.contains("/subtitles/…/sub.fr.srt") && m.contains("/images/…/w500/a.jpg"));
        // Jeton en fin de texte, et texte sans jeton.
        assert_eq!(mask_tokens("/api/player/v1/stream/ABC"), "/api/player/v1/stream/…");
        assert_eq!(mask_tokens("rien à masquer : /stream/abc"), "rien à masquer : /stream/abc");
        assert_eq!(mask_tokens(""), "");
        // Message d'erreur du serveur qui citerait une URL.
        let e = ApiError::from_response(500, br#"{"error":"open /api/player/v1/stream/SECRET/x.mkv: refused"}"#);
        assert!(!e.to_string().contains("SECRET"));
    }

    #[test]
    fn whitelist() {
        for ok in ["server", "movies", "movies/12", "shows", "shows/4", "episodes/41", "search"] {
            assert!(allowed_get(ok), "{ok}");
        }
        for ko in ["playback", "stream/x/y", "episodes", "movies/", "movies/12/x", "movies/../server", "movies/1a", "home", "progress", "", "/server", "server/1"] {
            assert!(!allowed_get(ko), "{ko}");
        }
        assert!(allowed_param("sort") && allowed_param("q") && !allowed_param("token"));
    }

    /// Faux serveur HTTP d'une seule réponse : rend la requête reçue.
    async fn one_shot(status: &'static str, body: String) -> (String, tokio::task::JoinHandle<String>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let h = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = s.read(&mut buf).await.unwrap();
                req.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&req).into_owned();
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                    if rest.len() >= len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let resp = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            s.write_all(resp.as_bytes()).await.unwrap();
            let _ = s.shutdown().await;
            String::from_utf8_lossy(&req).into_owned()
        });
        (format!("http://{addr}/gregoarr"), h)
    }

    #[tokio::test]
    async fn client_sends_bearer_and_makes_urls_absolute() {
        let (base, h) = one_shot("200 OK", fixture("movies.json")).await;
        let c = Client::new(reqwest::Client::new(), &base, "mot-de-passe-appli").unwrap();
        let v = c.get_value("movies", &[("sort".into(), "title".into()), ("limit".into(), "60".into())]).await.unwrap();
        let req = h.await.unwrap();
        assert!(req.starts_with("GET /gregoarr/api/player/v1/movies?sort=title&limit=60 HTTP/1.1"), "{req}");
        assert!(req.to_ascii_lowercase().contains("authorization: bearer mot-de-passe-appli"));
        // Le secret n'est jamais dans l'URL.
        assert!(!req.lines().next().unwrap().contains("mot-de-passe"));
        let poster = v["items"][0]["poster"].as_str().unwrap();
        assert!(poster.starts_with(&format!("{}/gregoarr/api/player/v1/images/", c.origin())), "{poster}");
    }

    #[tokio::test]
    async fn client_playback_and_errors() {
        let (base, h) = one_shot("200 OK", fixture("playback_episode.json")).await;
        let c = Client::new(reqwest::Client::new(), &base, "s").unwrap();
        let p = c.playback("episode", 41).await.unwrap();
        let req = h.await.unwrap();
        assert!(req.starts_with("POST /gregoarr/api/player/v1/playback HTTP/1.1"));
        let body: Value = serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body, json!({ "type": "episode", "id": 41, "profile": { "direct": "any" } }));
        assert!(p.stream.unwrap().url.starts_with(&format!("{}/gregoarr/api/player/v1/stream/", c.origin())));

        let (base, _h) = one_shot("403 Forbidden", fixture("error_forbidden.json")).await;
        let c = Client::new(reqwest::Client::new(), &base, "s").unwrap();
        assert_eq!(c.server().await, Err(ApiError::Forbidden));

        let (base, _h) = one_shot("200 OK", "<html>pas l'API</html>".into()).await;
        let c = Client::new(reqwest::Client::new(), &base, "s").unwrap();
        assert_eq!(c.server().await, Err(ApiError::Decode));

        // Serveur injoignable : message sans adresse.
        let c = Client::new(reqwest::Client::new(), "http://127.0.0.1:9/gregoarr", "s").unwrap();
        let e = c.server().await.unwrap_err();
        assert!(matches!(e, ApiError::Network(_)));
        assert!(!e.to_string().contains("127.0.0.1"), "{e}");
    }
}

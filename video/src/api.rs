//! Client de l'API lecteur de gregoarr (`/api/player/v1/…`).
//!
//! - Authentification : `Authorization: Bearer <mot de passe d'application>`. Le secret ne
//!   part qu'en en-tête, jamais dans une URL.
//! - Toutes les URL que le serveur renvoie (flux, sous-titres, images) sont relatives à son
//!   ORIGINE et contiennent déjà son préfixe de base (« /gregoarr/api/player/v1/… ») : elles
//!   se joignent à l'origine de l'adresse de la source, pas à l'adresse complète.
//! - Ces URL portent un jeton signé dans leur chemin : [`mask_tokens`] le retire de tout
//!   texte destiné à un journal ou à la page.
//! - Les redirections ne sont pas suivies ([`http`]) : le secret ne part pas vers une adresse
//!   que l'utilisateur n'a pas saisie, et un POST ne devient pas un GET en route. Une réponse
//!   3xx donne une erreur qui nomme l'adresse à utiliser.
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
    /// Identifiant stable de l'instance (32 caractères hexadécimaux) ; vide sur un serveur plus ancien.
    pub sid: String,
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
    /// 3xx : le serveur redirige vers cette adresse (sans jeton ni paramètres) ; vide si inconnue.
    Redirect(String),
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
            Self::Redirect(to) if to.is_empty() => f.write_str("Adresse redirigée par le serveur vidéo"),
            Self::Redirect(to) => write!(f, "Adresse redirigée : utiliser {to}"),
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

/// L'adresse est-elle en `http://` vers un hôte qui n'est pas du réseau privé ? Le secret
/// (« Bearer ») y circulerait en clair. Sont tenus pour privés : 10/8, 172.16/12, 192.168/16,
/// 127/8, 169.254/16, 100.64/10 (Tailscale), `localhost`, `.local`, `.lan`, `.home.arpa`, et en
/// IPv6 la boucle locale, fc00::/7 et fe80::/10.
pub fn unencrypted(base: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(base.trim()) else { return false };
    if u.scheme() != "http" {
        return false;
    }
    let h = u.host_str().unwrap_or("").trim_matches(['[', ']']).to_ascii_lowercase();
    if h == "localhost" || h.ends_with(".local") || h.ends_with(".lan") || h.ends_with(".home.arpa") {
        return false;
    }
    if let Ok(ip) = h.parse::<std::net::Ipv4Addr>() {
        let o = ip.octets();
        let cgnat = o[0] == 100 && (o[1] & 0xc0) == 64;
        return !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || cgnat);
    }
    if let Ok(ip) = h.parse::<std::net::Ipv6Addr>() {
        let s0 = ip.segments()[0];
        return !(ip.is_loopback() || (s0 & 0xfe00) == 0xfc00 || (s0 & 0xffc0) == 0xfe80);
    }
    true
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
    let parts: Vec<&str> = endpoint.split('/').collect();
    match parts.as_slice() {
        [one] => matches!(*one, "server" | "movies" | "shows" | "search"),
        [list, rest] => matches!(*list, "movies" | "shows" | "episodes" | "people") && id(rest),
        // Titres associés d'un film ou d'une série.
        [list, rest, "related"] => matches!(*list, "movies" | "shows") && id(rest),
        _ => false,
    }
}

/// Paramètres de requête que la page peut donner.
pub fn allowed_param(key: &str) -> bool {
    matches!(key, "sort" | "limit" | "offset" | "kind" | "q" | "genre" | "unwatched")
}

/// Rend absolues les URL d'images (`poster`, `backdrop`, `still`) d'une réponse, à tout niveau.
pub fn absolutize_images(v: &mut Value, origin: &str) {
    match v {
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                match x {
                    // Images, et chemins de l'interface web (« Ouvrir dans gregoarr », demande d'un titre absent).
                    Value::String(s) if matches!(k.as_str(), "poster" | "backdrop" | "still" | "photo" | "webUrl" | "requestUrl") => *s = join_origin(origin, s),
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

/// Adresse de source à saisir quand le serveur redirige vers `location` (en-tête `Location`,
/// absolu ou relatif à `from`) : origine et préfixe de base, sans le chemin de l'API, sans
/// paramètres, sans identifiants. Vide si l'en-tête est illisible.
pub fn redirect_target(from: &reqwest::Url, location: &str) -> String {
    let Ok(mut u) = from.join(location.trim()) else { return String::new() };
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() {
        return String::new();
    }
    let _ = u.set_username("");
    let _ = u.set_password(None);
    u.set_query(None);
    u.set_fragment(None);
    let path = u.path().to_string();
    let base = match path.find(PREFIX) {
        Some(i) => &path[..i],
        None => "",
    };
    format!("{}{}", u.origin().ascii_serialization(), base.trim_end_matches('/'))
}

/* ───────────────────────── Client ───────────────────────── */

/// Client HTTP de la vidéo : il ne suit AUCUNE redirection (voir l'en-tête du module). À
/// passer à [`Client::new`] ; le client HTTP partagé du reste de l'application n'est pas touché.
pub fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(60))
        .build()
        .unwrap_or_default()
}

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
    /// `http` : le client rendu par [`http`] (sans redirections).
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
        let r = req.bearer_auth(&self.secret).header("Accept", "application/json").header("Accept-Language", "fr").timeout(TIMEOUT).send().await.map_err(net)?;
        let status = r.status();
        if status.is_redirection() {
            // Jamais suivie (même avec un client HTTP qui les suivrait, il n'en reste pas ici).
            let to = r.headers().get(reqwest::header::LOCATION).and_then(|h| h.to_str().ok()).map(|l| redirect_target(r.url(), l)).unwrap_or_default();
            return Err(ApiError::Redirect(to));
        }
        let body = r.bytes().await.map_err(net)?;
        if !status.is_success() {
            return Err(ApiError::from_response(status.as_u16(), &body));
        }
        // 204 (progress, state) : pas de corps.
        if body.is_empty() {
            return Ok(Value::Null);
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
    /// Écrit l'état de lecture : `list` vaut "movies", "episodes" ou "shows" ; `body` porte
    /// `watched` et / ou `positionMs`. Rend le nouvel état.
    pub async fn put_state(&self, list: &str, id: i64, body: &Value) -> Result<Value, ApiError> {
        self.send(self.http.put(self.url(&format!("{list}/{id}/state"))).json(body)).await
    }

    /// État recopié d'un autre lecteur (Plex, hors ligne), avec sa date (`at`, RFC 3339) : réservé
    /// aux serveurs qui annoncent « state-dates ». Le serveur n'écrit rien si son état est plus
    /// récent (409 « stale ») : rend alors `false`, et il ne faut pas renvoyer.
    pub async fn put_state_dated(&self, list: &str, id: i64, body: &Value, at: &str) -> Result<bool, ApiError> {
        let mut body = body.clone();
        body["updatedAt"] = json!(at);
        body["lastPlayedAt"] = json!(at);
        match self.put_state(list, id, &body).await {
            Ok(_) => Ok(true),
            Err(ApiError::Status(409, _)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// POST /progress : avancement d'une lecture faite sur ce serveur. `session` : le `sessionId`
    /// rendu par /playback (une session = une lecture). Le serveur ignore une position sous
    /// 60 s, et compte lui-même le titre vu (une lecture, une ligne d'historique) à 90 %.
    pub async fn progress(&self, kind: &str, id: i64, session: &str, position_ms: u64, duration_ms: u64, state: &str) -> Result<(), ApiError> {
        let body = json!({ "type": kind, "id": id, "sessionId": session, "positionMs": position_ms, "durationMs": duration_ms, "state": state, "client": "Larsen" });
        self.send(self.http.post(self.url("progress")).json(&body)).await.map(|_| ())
    }

    /// PUT /state : vu ou non vu à la main, pour un film, un épisode, une série ou une saison
    /// entière (`season` requis pour "season"). Aucune lecture n'est comptée.
    pub async fn mark(&self, kind: &str, id: i64, season: Option<i64>, watched: bool) -> Result<(), ApiError> {
        let mut body = json!({ "type": kind, "id": id, "watched": watched });
        if let Some(n) = season {
            body["season"] = json!(n);
        }
        self.send(self.http.put(self.url("state")).json(&body)).await.map(|_| ())
    }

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
        assert_eq!((s.name.as_str(), s.api, s.user.username.as_str()), ("gregoarr", 1, "demo"));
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

        let c = Client::new(http(), "https://hote/gregoarr/", "secret").unwrap();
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
        for ok in ["server", "movies", "movies/12", "shows", "shows/4", "episodes/41", "search", "movies/12/related", "shows/4/related", "people/287"] {
            assert!(allowed_get(ok), "{ok}");
        }
        for ko in ["playback", "stream/x/y", "episodes", "movies/", "movies/12/x", "movies/../server", "movies/1a", "home", "progress", "", "/server", "server/1", "episodes/4/related", "people", "people/x", "movies/12/state", "movies/12/related/x"] {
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

    /// Faux gregoarr strict : seules les routes du contrat (v0.63.5) répondent ; toute autre
    /// route, ou un corps incomplet, est refusée comme le fait le vrai serveur.
    async fn strict(requests: usize) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let h = tokio::spawn(async move {
            let mut seen = Vec::new();
            for _ in 0..requests {
                let (mut s, _) = l.accept().await.unwrap();
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                let text = loop {
                    let n = s.read(&mut buf).await.unwrap();
                    req.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&req).into_owned();
                    if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                        let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                        if rest.len() >= len {
                            break text;
                        }
                    }
                    if n == 0 {
                        break text;
                    }
                };
                let line = text.lines().next().unwrap_or("").trim_end_matches(" HTTP/1.1").to_string();
                let body: Value = serde_json::from_str(text.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("")).unwrap_or(Value::Null);
                let has = |k: &str| !body[k].is_null();
                let item_state = line.strip_prefix("PUT /gregoarr/api/player/v1/").and_then(|p| p.strip_suffix("/state")).is_some_and(|p| {
                    let mut it = p.split('/');
                    matches!(it.next(), Some("movies" | "episodes")) && it.next().is_some_and(|n| n.parse::<i64>().is_ok()) && it.next().is_none()
                });
                let bad = "400 Bad Request";
                let (status, out) = match line.as_str() {
                    _ if !text.contains("authorization: Bearer mot-de-passe-appli") && !text.contains("Authorization: Bearer mot-de-passe-appli") => ("401 Unauthorized", r#"{"error":"Clé invalide","code":"unauthorized"}"#),
                    "POST /gregoarr/api/player/v1/progress" if has("type") && has("id") && has("sessionId") && has("positionMs") && has("durationMs") && has("state") => ("204 No Content", ""),
                    "PUT /gregoarr/api/player/v1/state" if has("type") && has("id") && body["watched"].is_boolean() && (body["type"] != "season" || has("season")) => ("204 No Content", ""),
                    // « state-dates » : un état daté d'avant celui du serveur (ici 2026-12-28T22:00:00Z) est refusé.
                    _ if item_state && body["updatedAt"].as_str().is_some_and(|d| d < "2026-12-28T22:00:00Z") => ("409 Conflict", r#"{"error":"État plus récent sur le serveur","code":"stale","state":{"positionMs":0,"watched":true}}"#),
                    _ if item_state && (body["watched"].is_boolean() || body["positionMs"].is_u64()) => ("200 OK", r#"{"positionMs":0,"durationMs":1000,"watched":true,"plays":0,"updatedAt":"2026-12-28T22:00:00Z"}"#),
                    "POST /gregoarr/api/player/v1/progress" | "PUT /gregoarr/api/player/v1/state" => (bad, r#"{"error":"Champ manquant","code":"bad_request"}"#),
                    _ if item_state => (bad, r#"{"error":"Champ manquant","code":"bad_request"}"#),
                    _ => ("404 Not Found", r#"{"error":"Route inconnue","code":"not_found"}"#),
                };
                seen.push(format!("{line} {body}"));
                let resp = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
                s.write_all(resp.as_bytes()).await.unwrap();
                let _ = s.shutdown().await;
            }
            seen
        });
        (format!("http://{addr}/gregoarr"), h)
    }

    #[tokio::test]
    async fn state_and_progress_follow_the_server_contract() {
        let (base, h) = strict(6).await;
        let c = Client::new(http(), &base, "mot-de-passe-appli").unwrap();
        // Lecture sur ce serveur : /progress, avec la session de /playback. 204 sans corps.
        c.progress("episode", 41, "seance-1", 600_000, 2_400_000, "playing").await.unwrap();
        // Position recopiée d'ailleurs, ou vu : PUT movies|episodes/{id}/state, qui rend l'état.
        let st = c.put_state("movies", 12, &json!({ "positionMs": 90_000 })).await.unwrap();
        assert_eq!(st["updatedAt"], "2026-12-28T22:00:00Z");
        c.put_state("episodes", 41, &json!({ "watched": true })).await.unwrap();
        // Une saison entière : un seul appel.
        c.mark("season", 7, Some(2), false).await.unwrap();
        // Route inconnue et corps vide : refusés, avec le message du serveur.
        assert_eq!(c.put_state("seasons", 7, &json!({ "watched": true })).await.unwrap_err().to_string(), "Route inconnue");
        assert!(c.put_state("movies", 12, &json!({})).await.is_err());
        let seen = h.await.unwrap();
        assert!(seen[0].starts_with("POST /gregoarr/api/player/v1/progress ") && seen[0].contains(r#""sessionId":"seance-1""#) && seen[0].contains(r#""state":"playing""#), "{}", seen[0]);
        assert!(seen[1].starts_with("PUT /gregoarr/api/player/v1/movies/12/state "));
        assert!(seen[3].starts_with("PUT /gregoarr/api/player/v1/state ") && seen[3].contains(r#""season":2"#) && seen[3].contains(r#""type":"season""#), "{}", seen[3]);
    }

    #[tokio::test]
    async fn dated_state_is_kept_or_refused_by_the_server() {
        let (base, h) = strict(3).await;
        let c = Client::new(http(), &base, "mot-de-passe-appli").unwrap();
        // Plus récent que l'état du serveur : écrit, avec les deux dates.
        assert!(c.put_state_dated("movies", 12, &json!({ "positionMs": 90_000 }), "2026-12-28T23:00:00Z").await.unwrap());
        // Plus ancien : 409 « stale », rien n'est écrit, ce n'est pas une erreur.
        assert!(!c.put_state_dated("episodes", 41, &json!({ "watched": true }), "2026-12-01T10:00:00Z").await.unwrap());
        // Une vraie erreur reste une erreur.
        assert!(c.put_state_dated("seasons", 7, &json!({ "watched": true }), "2026-12-28T23:00:00Z").await.is_err());
        let seen = h.await.unwrap();
        assert!(seen[0].contains(r#""updatedAt":"2026-12-28T23:00:00Z""#) && seen[0].contains(r#""lastPlayedAt":"2026-12-28T23:00:00Z""#) && seen[0].contains(r#""positionMs":90000"#), "{}", seen[0]);
    }

    #[tokio::test]
    async fn client_sends_bearer_and_makes_urls_absolute() {
        let (base, h) = one_shot("200 OK", fixture("movies.json")).await;
        let c = Client::new(http(), &base, "mot-de-passe-appli").unwrap();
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
        let c = Client::new(http(), &base, "s").unwrap();
        let p = c.playback("episode", 41).await.unwrap();
        let req = h.await.unwrap();
        assert!(req.starts_with("POST /gregoarr/api/player/v1/playback HTTP/1.1"));
        let body: Value = serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body, json!({ "type": "episode", "id": 41, "profile": { "direct": "any" } }));
        assert!(p.stream.unwrap().url.starts_with(&format!("{}/gregoarr/api/player/v1/stream/", c.origin())));

        let (base, _h) = one_shot("403 Forbidden", fixture("error_forbidden.json")).await;
        let c = Client::new(http(), &base, "s").unwrap();
        assert_eq!(c.server().await, Err(ApiError::Forbidden));

        let (base, _h) = one_shot("200 OK", "<html>pas l'API</html>".into()).await;
        let c = Client::new(http(), &base, "s").unwrap();
        assert_eq!(c.server().await, Err(ApiError::Decode));

        // Serveur injoignable : message sans adresse.
        let c = Client::new(http(), "http://127.0.0.1:9/gregoarr", "s").unwrap();
        let e = c.server().await.unwrap_err();
        assert!(matches!(e, ApiError::Network(_)));
        assert!(!e.to_string().contains("127.0.0.1"), "{e}");
    }

    #[test]
    fn unencrypted_addresses() {
        for public in ["http://demo.example.org/gregoarr", "http://8.8.8.8:8080", "http://100.128.0.1", "http://172.32.0.1", "http://[2001:db8::1]:80/x"] {
            assert!(unencrypted(public), "{public}");
        }
        for fine in [
            "https://demo.example.org", "http://10.1.2.3:8686", "http://172.16.0.9", "http://172.31.255.1", "http://192.168.1.20/gregoarr", "http://127.0.0.1:8686",
            "http://localhost:8686", "http://nas.local", "http://100.64.0.1", "http://100.127.255.254:8686", "http://[::1]:8686", "http://[fd00::1]", "pas une adresse",
        ] {
            assert!(!unencrypted(fine), "{fine}");
        }
    }

    #[test]
    fn redirect_targets() {
        let from = reqwest::Url::parse("http://hote:8080/gregoarr/api/player/v1/server").unwrap();
        // Même hôte en https : l'adresse à saisir garde le préfixe de base, pas le chemin de l'API.
        assert_eq!(redirect_target(&from, "https://hote/gregoarr/api/player/v1/server"), "https://hote/gregoarr");
        assert_eq!(redirect_target(&from, "https://u:p@autre.example:8443/api/player/v1/server?jeton=abc#x"), "https://autre.example:8443");
        // Relatif, ou vers une page de connexion : l'origine seule, jamais de paramètres.
        assert_eq!(redirect_target(&from, "/login?next=%2Fgregoarr&token=abc"), "http://hote:8080");
        assert_eq!(redirect_target(&from, "ftp://x/y"), "");
        assert_eq!(ApiError::Redirect("https://hote/gregoarr".into()).to_string(), "Adresse redirigée : utiliser https://hote/gregoarr");
        assert_eq!(ApiError::Redirect(String::new()).to_string(), "Adresse redirigée par le serveur vidéo");
    }

    #[tokio::test]
    async fn redirects_are_not_followed() {
        // La cible écoute : si la redirection était suivie, elle recevrait la requête (et le secret).
        let (target, followed) = one_shot("200 OK", fixture("server.json")).await;
        let location = format!("{target}/api/player/v1/server?jeton=abc");
        let status: &'static str = Box::leak(format!("302 Found\r\nLocation: {location}").into_boxed_str());
        let (base, h) = one_shot(status, String::new()).await;
        let c = Client::new(http(), &base, "mot-de-passe-appli").unwrap();
        let e = c.server().await.unwrap_err();
        assert_eq!(e, ApiError::Redirect(target.clone()));
        assert_eq!(e.to_string(), format!("Adresse redirigée : utiliser {target}"));
        assert!(h.await.unwrap().to_ascii_lowercase().contains("authorization: bearer"));
        // Le POST /playback non plus…
        let (base, _h) = one_shot(status, String::new()).await;
        let c = Client::new(http(), &base, "s").unwrap();
        assert_eq!(c.playback("movie", 1).await, Err(ApiError::Redirect(target)));
        // … et la cible n'a rien reçu.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!followed.is_finished());
        followed.abort();
    }
}

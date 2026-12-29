//! Films et séries servis par gregoarr (`/api/player/v1`), réunis à ceux de Plex par video.rs.
//!
//! gregoarr sert le fichier d'origine (« direct »), que l'iPhone lit s'il est de la famille MP4 en
//! H.264 ou HEVC. Si le serveur annonce « hls » dans `features`, il remet aussi en conteneur les
//! MKV et WebM ; sinon ils restent masqués. Les URL de lecture portent un jeton signé : elles ne
//! sont ni gardées ni affichées.
//!
//! Suivi : `progress` pendant une lecture (compte aussi l'écoute à 90 %) ; `…/state` pour recopier
//! une position ou marquer vu à la main. « state-dates » dans `features` : le serveur refuse
//! lui-même un état plus ancien que le sien ; sans elle, on compare avant d'écrire.

use crate::model::{PlaybackState, StreamInfo, VideoItem, VideoKind, VideoLibrary, VideoVersion};
use crate::store::key_subsonic;
use crate::util::{arr, n, opt, s, u32_of};
use crate::{CoreError, Inner, LarsenCore, Res};
use larsen_index::rules::{iso_utc, replay, Replay};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::OnceLock;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(12);
const PAGE: usize = 200;

/// Serveur gregoarr qui peut servir des vidéos à l'iPhone (mémorisé dans la config).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub source: String,
    /// Identifiant d'instance, pour les liens larsen://.
    pub sid: String,
    /// A au moins un film ou un épisode lisible sur l'iPhone.
    pub playable: bool,
    /// Sait remettre un MKV en HLS.
    pub hls: bool,
    /// Accepte la date d'un état, et refuse d'écraser plus récent.
    pub dates: bool,
}

/// Client sans redirection : la clé ne part jamais vers une adresse que l'on n'a pas saisie.
fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(5)).build().unwrap_or_default())
}

/// L'iPhone lit-il ce fichier ? H.264 ou HEVC, en MP4 tel quel, en MKV ou WebM si le serveur a HLS.
pub fn playable(media: &Value, hls: bool) -> bool {
    let c = s(media, "container").to_ascii_lowercase();
    let v = s(media, "videoCodec").to_ascii_lowercase();
    let is = |names: &[&str]| c.split(',').any(|p| names.contains(&p.trim()));
    (is(&["mp4", "mov", "m4v"]) || (hls && is(&["matroska", "mkv", "webm"]))) && matches!(v.as_str(), "h264" | "hevc" | "h265" | "avc")
}

/// URL donnée par le serveur (relative à son origine, préfixe compris) → URL absolue de la même origine.
pub fn absolute(base: &str, rel: &str) -> Option<String> {
    let origin = reqwest::Url::parse(base).ok()?.origin();
    let u = reqwest::Url::parse(base).ok()?.join(rel).ok()?;
    (rel.starts_with('/') && !rel.starts_with("//") && u.origin() == origin).then(|| u.to_string())
}

fn image(src: &str, v: &Value, k: &str) -> Option<String> {
    opt(v, k).filter(|p| p.starts_with('/')).map(|p| format!("{src}|{p}"))
}

fn number(id: &str) -> Res<i64> {
    id.parse().ok().filter(|x| *x > 0).ok_or_else(|| CoreError::msg("Vidéo gregoarr invalide."))
}

fn uid(src: &str, kind: &str, id: &str) -> String {
    format!("{src}|{kind}{id}")
}

/// Dernier changement d'un état, en secondes Unix (0 : jamais lu).
fn seen_at(state: &Value) -> i64 {
    ["updatedAt", "lastPlayedAt"].iter().filter_map(|k| state[*k].as_str()).map(larsen_index::iso_secs).max().unwrap_or(0)
}

/// Compte les épisodes vus d'une série ou d'une saison.
fn count(it: &mut VideoItem, eps: &[VideoItem]) {
    it.leaf_count = eps.len() as u32;
    it.viewed_leaf_count = eps.iter().filter(|e| e.watched).count() as u32;
    it.watched = !eps.is_empty() && it.viewed_leaf_count == it.leaf_count;
    it.last_viewed_at = eps.iter().map(|e| e.last_viewed_at).max().unwrap_or(0);
}

/// Film, série ou épisode de l'API lecteur.
pub fn item(v: &Value, src: &str) -> Option<VideoItem> {
    let kind = match v["type"].as_str()? {
        "movie" => VideoKind::Movie,
        "show" => VideoKind::Show,
        "episode" => VideoKind::Episode,
        _ => return None,
    };
    let id = n(v, "id");
    if id <= 0 {
        return None;
    }
    let id = id.to_string();
    let title = s(v, "title");
    let show = &v["show"];
    let ep = kind == VideoKind::Episode;
    let state = &v["state"];
    let watched = state["watched"].as_bool() == Some(true);
    Some(VideoItem {
        uid: uid(src, v["type"].as_str()?, &id),
        source_id: src.to_string(),
        id,
        kind,
        original_title: opt(v, "originalTitle").filter(|o| *o != title).unwrap_or_default(),
        title,
        year: u32_of(v, "year"),
        summary: s(v, "overview"),
        poster: image(src, v, "poster"),
        backdrop: if ep { image(src, v, "still") } else { None }.or_else(|| image(src, v, "backdrop")),
        duration_ms: match n(&v["media"], "durationMs") {
            d if d > 0 => d as u64,
            _ => n(v, "runtimeMin").max(0) as u64 * 60_000,
        },
        view_offset_ms: if watched { 0 } else { n(state, "positionMs").max(0) as u64 },
        watched,
        last_viewed_at: seen_at(state),
        added_at: v["addedAt"].as_str().map(larsen_index::iso_secs).unwrap_or(0),
        // Épisode : l'identifiant TMDB est celui de la série.
        tmdb: (!ep).then(|| n(v, "tmdbId")).filter(|x| *x > 0).map(|x| x.to_string()),
        imdb: None,
        tvdb: None,
        show_id: ep.then(|| n(show, "id").to_string()),
        show_title: if ep { s(show, "title") } else { String::new() },
        season: u32_of(v, "season"),
        episode: u32_of(v, "episode"),
        leaf_count: 0,
        viewed_leaf_count: 0,
        genres: Vec::new(),
        owned: true,
    })
}

/// Épisodes lisibles d'une série (réponse de `shows/{id}`).
pub fn episodes(show: &Value, src: &str, hls: bool) -> Vec<VideoItem> {
    arr(show, "seasons").iter().flat_map(|x| arr(x, "episodes")).filter(|e| e["available"].as_bool() == Some(true) && playable(&e["media"], hls)).filter_map(|e| item(e, src)).collect()
}

/// Saisons d'une série : identifiant « série-saison », nombre d'épisodes lisibles.
pub fn seasons(show: &Value, src: &str, hls: bool) -> Vec<VideoItem> {
    let Some(base) = item(show, src) else { return Vec::new() };
    arr(show, "seasons")
        .iter()
        .filter_map(|x| {
            let number = u32_of(x, "number");
            let eps = episodes(&json!({ "seasons": [x] }), src, hls);
            let id = format!("{}-{number}", base.id);
            let mut it = VideoItem {
                uid: uid(src, "season", &id),
                id,
                kind: VideoKind::Season,
                title: format!("Saison {number}"),
                original_title: String::new(),
                show_id: Some(base.id.clone()),
                show_title: base.title.clone(),
                season: number,
                tmdb: None,
                ..base.clone()
            };
            count(&mut it, &eps);
            (it.leaf_count > 0).then_some(it)
        })
        .collect()
}

/// Bibliothèque vidéo d'un serveur gregoarr, d'après son identifiant (« ss-…/movies »).
pub fn parse_library(id: &str) -> Option<(&str, VideoKind)> {
    let (src, kind) = id.split_once('/')?;
    let kind = match kind {
        "movies" => VideoKind::Movie,
        "shows" => VideoKind::Show,
        _ => return None,
    };
    src.starts_with("ss-").then_some((src, kind))
}

/// Recherche dans l'interface web de gregoarr, titre prérempli.
pub fn search_page(base: &str, query: &str, kind: VideoKind) -> Option<String> {
    let mut u = reqwest::Url::parse(&format!("{}/search", base.trim_end_matches('/'))).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
    let q = query.trim();
    if !q.is_empty() {
        u.query_pairs_mut().append_pair("q", q);
    }
    u.query_pairs_mut().append_pair("type", if kind == VideoKind::Movie { "movie" } else { "tv" });
    Some(u.to_string())
}

#[uniffi::export]
impl LarsenCore {
    /// Page web du gregoarr lié (source par clé d'appareil, sinon service musical), où demander
    /// un film ou une série. None s'il n'y en a pas.
    pub fn gregoarr_page(&self, query: String, kind: VideoKind) -> Option<String> {
        let c = self.inner.cfg();
        let url = c.subsonic.iter().find(|s| s.auth == "apikey").map(|s| s.url.clone()).or_else(|| (c.listens.kind == "gregoarr" && !c.listens.url.is_empty()).then(|| c.listens.url.clone()))?;
        search_page(&url, &query, kind)
    }
}

impl Inner {
    /// Bibliothèques vidéo : Plex, puis gregoarr.
    pub(crate) fn all_video_libraries(&self) -> Vec<VideoLibrary> {
        let c = self.cfg();
        let mut out = c.plex_video_libraries.clone();
        for g in c.gregoarr_video.iter().filter(|g| g.playable) {
            let Some(src) = c.subsonic.iter().find(|x| x.id == g.source && c.allows(x, "video")) else { continue };
            for (k, kind, title) in [("movies", VideoKind::Movie, "Films"), ("shows", VideoKind::Show, "Séries")] {
                out.push(VideoLibrary { id: format!("{}/{k}", src.id), source_id: src.id.clone(), kind, title: title.into(), server_name: src.name.clone(), owned: true });
            }
        }
        out
    }

    fn gregoarr(&self, src: &str) -> Res<(String, String)> {
        let c = self.cfg().subsonic.into_iter().find(|x| x.id == src).ok_or("Source gregoarr inconnue.")?;
        let key = self.secrets.get(&key_subsonic(src)).ok_or("Clé gregoarr introuvable : reconnectez la source.")?;
        Ok((c.url.trim_end_matches('/').to_string(), key))
    }

    fn gregoarr_server(&self, src: &str) -> Server {
        self.cfg().gregoarr_video.into_iter().find(|g| g.source == src).unwrap_or_default()
    }

    async fn gregoarr_send(&self, src: &str, method: Method, path: &str, body: Option<Value>) -> Res<Value> {
        let (base, key) = self.gregoarr(src)?;
        let url = format!("{base}{}{path}", crate::video::PREFIX);
        let mut req = http().request(method, url);
        if let Some(b) = &body {
            req = req.json(b);
        }
        // Jamais d'adresse dans l'erreur : celles des flux portent un jeton.
        let r = req.bearer_auth(key).timeout(TIMEOUT).send().await.map_err(|_| CoreError::msg("Serveur gregoarr injoignable."))?;
        match r.status().as_u16() {
            204 => Ok(Value::Null),
            // État plus récent sur le serveur : il est gardé, ce n'est pas un échec.
            409 => Ok(Value::Null),
            200..=299 => r.json().await.map_err(|_| CoreError::msg("Réponse inattendue de gregoarr.")),
            401 => Err(CoreError::msg("Clé refusée par gregoarr : reconnectez la source.")),
            403 => Err(CoreError::msg("Ce compte gregoarr n'a pas accès aux vidéos.")),
            404 | 410 => Err(CoreError::msg("Vidéo introuvable sur gregoarr.")),
            300..=399 => Err(CoreError::msg("gregoarr redirige vers une autre adresse : corrigez celle de la source.")),
            s => Err(CoreError::msg(format!("gregoarr a répondu {s}."))),
        }
    }

    pub(crate) async fn gregoarr_get(&self, src: &str, path: &str) -> Res<Value> {
        self.gregoarr_send(src, Method::GET, path, None).await
    }

    /// Films lisibles, ou séries qui ont au moins un épisode lisible.
    pub(crate) async fn gregoarr_list(&self, src: &str, kind: VideoKind) -> Res<Vec<VideoItem>> {
        let what = if kind == VideoKind::Movie { "movies" } else { "shows" };
        let hls = self.gregoarr_server(src).hls;
        let mut all: Vec<Value> = Vec::new();
        loop {
            let v = self.gregoarr_get(src, &format!("{what}?limit={PAGE}&offset={}", all.len())).await?;
            let page = arr(&v, "items").to_vec();
            let done = page.is_empty() || all.len() + page.len() >= n(&v, "total").max(0) as usize;
            all.extend(page);
            if done {
                break;
            }
        }
        all.retain(|v| v["available"].as_bool() == Some(true));
        if kind == VideoKind::Movie {
            return Ok(all.iter().filter(|v| playable(&v["media"], hls)).filter_map(|v| item(v, src)).collect());
        }
        use futures::stream::{self, StreamExt};
        let shows: Vec<Option<VideoItem>> = stream::iter(all.into_iter().filter_map(|v| item(&v, src)).map(|mut it| async move {
            let v = self.gregoarr_get(src, &format!("shows/{}", it.id)).await.ok()?;
            count(&mut it, &episodes(&v, src, hls));
            (it.leaf_count > 0).then_some(it)
        }))
        .buffered(6)
        .collect()
        .await;
        Ok(shows.into_iter().flatten().collect())
    }

    /// Enfants d'une série ou d'une saison gregoarr.
    pub(crate) async fn gregoarr_children(&self, v: &VideoItem) -> Res<Vec<VideoItem>> {
        let id = v.id.split('-').next().unwrap_or("");
        let hls = self.gregoarr_server(&v.source_id).hls;
        let show = self.gregoarr_get(&v.source_id, &format!("shows/{id}")).await?;
        Ok(match v.kind {
            VideoKind::Season => episodes(&show, &v.source_id, hls).into_iter().filter(|e| e.season == v.season).collect(),
            _ => seasons(&show, &v.source_id, hls),
        })
    }

    pub(crate) async fn gregoarr_episodes(&self, src: &str, show_id: &str) -> Res<Vec<VideoItem>> {
        Ok(episodes(&self.gregoarr_get(src, &format!("shows/{show_id}")).await?, src, self.gregoarr_server(src).hls))
    }

    /// Relit un élément avec son état (vu, position).
    pub(crate) async fn gregoarr_refresh(&self, v: &VideoItem) -> Res<VideoItem> {
        let show = v.id.split('-').next().unwrap_or("");
        match v.kind {
            VideoKind::Movie => self.gregoarr_item(&v.source_id, "movie", &v.id).await,
            VideoKind::Episode => self.gregoarr_item(&v.source_id, "episode", &v.id).await,
            VideoKind::Show | VideoKind::Season => {
                let mut eps = self.gregoarr_episodes(&v.source_id, show).await?;
                eps.retain(|e| v.kind == VideoKind::Show || e.season == v.season);
                let mut out = v.clone();
                count(&mut out, &eps);
                Ok(out)
            }
        }
    }

    /// Pendant une lecture : position, et lecture comptée par le serveur à 90 %.
    pub(crate) async fn gregoarr_progress(&self, v: &VideoItem, state: PlaybackState, position_ms: u64) -> Res<()> {
        let session = self.gregoarr_sessions.lock().unwrap().entry(v.uid.clone()).or_insert_with(|| uuid::Uuid::new_v4().to_string()).clone();
        let mut body = json!({
            "type": if v.kind == VideoKind::Movie { "movie" } else { "episode" },
            "id": number(&v.id)?,
            "sessionId": session,
            "positionMs": position_ms,
            "durationMs": v.duration_ms,
            "state": match state { PlaybackState::Playing => "playing", PlaybackState::Paused => "paused", PlaybackState::Stopped => "stopped" },
            "client": "Larsen iOS",
        });
        if self.gregoarr_server(&v.source_id).dates {
            body["updatedAt"] = json!(iso_utc(crate::now()));
        }
        if state == PlaybackState::Stopped {
            self.gregoarr_sessions.lock().unwrap().remove(&v.uid); // la prochaine lecture comptera
        }
        self.gregoarr_send(&v.source_id, Method::POST, "progress", Some(body)).await.map(drop)
    }

    /// Recopie un état daté (`at`, secondes Unix) : vu, pas vu ou position. Un état plus récent du
    /// serveur est gardé. `played` : l'état vient d'une lecture, pas d'une coche.
    pub(crate) async fn gregoarr_state(&self, v: &VideoItem, watched: Option<bool>, position_ms: u64, at: u64, played: bool) -> Res<()> {
        let late = at + 5 < crate::now();
        if matches!(v.kind, VideoKind::Show | VideoKind::Season) {
            let Some(w) = watched else { return Ok(()) };
            let show = v.id.split('-').next().unwrap_or("");
            if late {
                // Ces deux routes ne comparent pas les dates : épisode par épisode.
                for e in self.gregoarr_episodes(&v.source_id, show).await?.iter().filter(|e| (v.kind == VideoKind::Show || e.season == v.season) && e.watched != w) {
                    Box::pin(self.gregoarr_state(e, watched, 0, at, played)).await?;
                }
                return Ok(());
            }
            let (path, body) = match v.kind {
                VideoKind::Season => ("state".to_string(), json!({ "type": "season", "id": number(show)?, "season": v.season, "watched": w })),
                _ => (format!("shows/{}/state", number(show)?), json!({ "watched": w })),
            };
            return self.gregoarr_send(&v.source_id, Method::PUT, &path, Some(body)).await.map(drop);
        }
        let path = format!("{}/{}", if v.kind == VideoKind::Movie { "movies" } else { "episodes" }, number(&v.id)?);
        let mut body = match watched {
            Some(w) => json!({ "watched": w }),
            None => json!({ "positionMs": position_ms }),
        };
        if self.gregoarr_server(&v.source_id).dates {
            body["updatedAt"] = json!(iso_utc(at));
            if played {
                body["lastPlayedAt"] = json!(iso_utc(at));
            }
        } else if late {
            let now = self.gregoarr_get(&v.source_id, &path).await?;
            if replay(at as i64, watched == Some(true), Some(seen_at(&now["state"]))) == Replay::Skip {
                return Ok(());
            }
        }
        self.gregoarr_send(&v.source_id, Method::PUT, &format!("{path}/state"), Some(body)).await.map(drop)
    }

    /// Ferme une session de lecture (HLS).
    pub(crate) async fn gregoarr_close(&self, src: &str, session: &str) {
        if !session.is_empty() && session.len() <= 128 && session.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            let _ = self.gregoarr_send(src, Method::DELETE, &format!("playback/{session}"), None).await;
        }
    }

    /// Fiche d'un élément (`type` : movie, show ou episode), sans juger s'il est lisible.
    pub(crate) async fn gregoarr_item(&self, src: &str, kind: &str, id: &str) -> Res<VideoItem> {
        let list = match kind {
            "movie" => "movies",
            "show" => "shows",
            "episode" => "episodes",
            _ => return Err(CoreError::msg("Vidéo gregoarr invalide.")),
        };
        item(&self.gregoarr_get(src, &format!("{list}/{id}")).await?, src).ok_or_else(|| CoreError::msg("Réponse inattendue de gregoarr."))
    }

    pub(crate) async fn gregoarr_versions(&self, copy: &VideoItem, name: &str) -> Res<Vec<VideoVersion>> {
        let list = if copy.kind == VideoKind::Movie { "movies" } else { "episodes" };
        let v = self.gregoarr_get(&copy.source_id, &format!("{list}/{}", copy.id)).await?;
        let m = &v["media"];
        if !playable(m, self.gregoarr_server(&copy.source_id).hls) {
            return Ok(Vec::new());
        }
        let height = u32_of(m, "height");
        let res = if height >= 2000 { "4K".into() } else { format!("{height}p") };
        Ok(vec![VideoVersion {
            copy: copy.clone(),
            server_name: name.to_string(),
            media_index: 0,
            part_id: 0,
            label: format!("{res} · {}", s(m, "videoCodec").to_uppercase()),
            width: 0,
            height,
            audio: Vec::new(),
            subtitles: Vec::new(),
            markers: Vec::new(),
            chapters: crate::plex::chapters(m, "chapters", "startMs", "title"),
            native: false,
            part_key: String::new(),
            size: 0,
            bitrate: 0,
            hevc: false,
        }])
    }

    /// Flux à donner à AVPlayer (URL signée, sans la clé) : le fichier tel quel s'il le lit, sinon HLS.
    pub(crate) async fn gregoarr_stream(&self, copy: &VideoItem) -> Res<StreamInfo> {
        let kind = if copy.kind == VideoKind::Movie { "movie" } else { "episode" };
        let list = if copy.kind == VideoKind::Movie { "movies" } else { "episodes" };
        let id = number(&copy.id)?;
        let media = self.gregoarr_get(&copy.source_id, &format!("{list}/{id}")).await?;
        // Un MP4 se lit en direct ; demander « direct » pour un MKV rendrait un fichier illisible.
        let accept = if playable(&media["media"], false) { json!(["direct"]) } else { json!(["hls"]) };
        let v = self.gregoarr_send(&copy.source_id, Method::POST, "playback", Some(json!({ "type": kind, "id": id, "accept": accept, "profile": { "direct": "any" } }))).await?;
        let (base, _) = self.gregoarr(&copy.source_id)?;
        let url = v["stream"]["url"].as_str().and_then(|u| absolute(&base, u)).ok_or("gregoarr ne peut pas servir ce fichier.")?;
        let session = opt(&v, "sessionId");
        if let Some(s) = &session {
            self.gregoarr_sessions.lock().unwrap().insert(copy.uid.clone(), s.clone());
        }
        let hls = v["method"].as_str() == Some("hls");
        Ok(StreamInfo { url, headers: Default::default(), transcoded: hls, session: session.filter(|_| hls), h264_instead: false })
    }

    /// Adresse d'une image gregoarr (affiche, photo) : URL signée, à charger sans la clé.
    pub(crate) fn gregoarr_image(&self, src: &str, path: &str) -> Res<String> {
        let (base, _) = self.gregoarr(src)?;
        path.contains(&format!("{}images/", crate::video::PREFIX)).then(|| absolute(&base, path)).flatten().ok_or_else(|| CoreError::msg("Image invalide."))
    }

    /// Relit ce que servent les sources gregoarr liées ; une source injoignable garde son dernier état.
    pub(crate) async fn refresh_gregoarr_video(&self) {
        let old = self.cfg().gregoarr_video;
        let mut now: Vec<Server> = Vec::new();
        let c = self.cfg();
        for src in c.subsonic.iter().filter(|x| x.auth == "apikey") {
            // Vidéo coupée, ou pas pour ce compte : rien à demander.
            if !c.allows(src, "video") {
                now.extend(old.iter().find(|o| o.source == src.id).cloned());
                continue;
            }
            match self.gregoarr_get(&src.id, "server").await {
                Ok(v) if n(&v, "api") == 1 => {
                    let has = |f: &str| arr(&v, "features").iter().any(|x| x.as_str() == Some(f));
                    let sid = opt(&v, "sid").filter(|x| crate::open::valid_sid(x)).unwrap_or_default();
                    let mut g = Server { source: src.id.clone(), sid, playable: false, hls: has("hls"), dates: has("state-dates") };
                    // Les listes ci-dessous dépendent de ce que le serveur sait faire.
                    self.update(|c| match c.gregoarr_video.iter_mut().find(|o| o.source == src.id) {
                        Some(o) => (o.hls, o.dates) = (g.hls, g.dates),
                        None => c.gregoarr_video.push(g.clone()),
                    });
                    g.playable = match self.gregoarr_list(&src.id, VideoKind::Movie).await {
                        Ok(l) if !l.is_empty() => true,
                        _ => self.gregoarr_list(&src.id, VideoKind::Show).await.is_ok_and(|l| !l.is_empty()),
                    };
                    now.push(g);
                }
                _ => now.extend(old.iter().find(|o| o.source == src.id).cloned()),
            }
        }
        if now != self.cfg().gregoarr_video {
            self.update(|c| c.gregoarr_video = now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show() -> Value {
        json!({ "type": "show", "id": 4, "tmdbId": 70523, "title": "Essai", "year": 2017, "available": true, "seasons": [
            { "number": 1, "episodes": [
                { "type": "episode", "id": 41, "tmdbId": 70523, "title": "Un", "show": { "id": 4, "title": "Essai" }, "season": 1, "episode": 1, "available": true,
                  "still": "/g/api/player/v1/images/x/a.jpg", "media": { "container": "mp4", "durationMs": 3071000, "height": 1080, "videoCodec": "h264" } },
                { "type": "episode", "id": 42, "title": "Deux", "show": { "id": 4, "title": "Essai" }, "season": 1, "episode": 2, "available": true,
                  "media": { "container": "matroska", "videoCodec": "h264" } },
                { "type": "episode", "id": 43, "title": "Trois", "show": { "id": 4, "title": "Essai" }, "season": 1, "episode": 3, "available": false } ] },
            { "number": 2, "episodes": [] } ] })
    }

    #[test]
    fn lisible_sur_iphone() {
        assert!(playable(&json!({ "container": "mov,mp4,m4a", "videoCodec": "hevc" }), false));
        let mkv = json!({ "container": "matroska,webm", "videoCodec": "h264" });
        assert!(!playable(&mkv, false) && playable(&mkv, true), "MKV : seulement si le serveur a HLS");
        assert!(!playable(&json!({ "container": "mp4", "videoCodec": "av1" }), true));
        assert!(!playable(&json!({ "container": "avi", "videoCodec": "h264" }), true));
        assert!(!playable(&Value::Null, true), "fichier inconnu : masqué");
    }

    #[test]
    fn series() {
        assert_eq!(episodes(&show(), "ss-1", true).len(), 2, "le MKV aussi, avec HLS");
        let e = episodes(&show(), "ss-1", false);
        assert_eq!(e.len(), 1, "ni le MKV ni l'épisode absent");
        assert_eq!((e[0].uid.as_str(), e[0].show_id.as_deref(), e[0].season, e[0].episode, e[0].tmdb.as_deref()), ("ss-1|episode41", Some("4"), 1, 1, None));
        assert_eq!(e[0].backdrop.as_deref(), Some("ss-1|/g/api/player/v1/images/x/a.jpg"));
        let s = seasons(&show(), "ss-1", false);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].id.as_str(), s[0].leaf_count, s[0].show_title.as_str()), ("4-1", 1, "Essai"));
    }

    #[test]
    fn etats() {
        let mut v = show();
        v["seasons"][0]["episodes"][0]["state"] = json!({ "positionMs": 90000, "watched": false, "updatedAt": "2026-12-28T22:00:00Z" });
        let e = episodes(&v, "ss-1", false).remove(0);
        assert_eq!((e.view_offset_ms, e.watched, e.last_viewed_at), (90_000, false, 1_798_495_200));
        v["seasons"][0]["episodes"][0]["state"]["watched"] = json!(true);
        let s = seasons(&v, "ss-1", true).remove(0);
        assert_eq!((s.leaf_count, s.viewed_leaf_count, s.watched), (2, 1, false));
        assert!(seasons(&v, "ss-1", false)[0].watched);
        assert_eq!(seen_at(&Value::Null), 0);
    }

    #[test]
    fn page_de_demande() {
        assert_eq!(search_page("https://hote.exemple/g/", " Été 85 ", VideoKind::Movie).as_deref(), Some("https://hote.exemple/g/search?q=%C3%89t%C3%A9+85&type=movie"));
        assert_eq!(search_page("https://hote.exemple", "", VideoKind::Show).as_deref(), Some("https://hote.exemple/search?type=tv"));
        assert_eq!(search_page("https://hote.exemple", "a&b", VideoKind::Show).as_deref(), Some("https://hote.exemple/search?q=a%26b&type=tv"));
        assert_eq!(search_page("javascript:x", "a", VideoKind::Movie), None);
    }

    #[test]
    fn adresses() {
        assert_eq!(absolute("https://hote.exemple/g", "/g/api/x").as_deref(), Some("https://hote.exemple/g/api/x"));
        assert_eq!(absolute("https://hote.exemple/g", "//ailleurs.exemple/x"), None);
        assert_eq!(absolute("https://hote.exemple/g", "https://ailleurs.exemple/x"), None);
        assert_eq!(parse_library("ss-1/movies"), Some(("ss-1", VideoKind::Movie)));
        assert_eq!(parse_library("plex:a/1"), None);
    }
}

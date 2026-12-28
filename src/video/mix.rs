//! Bibliothèque vidéo commune : gregoarr et les serveurs Plex (maison, et amis sur demande).
//!
//! Dès qu'un serveur Plex a des films ou des séries, `video_get` ne relaie plus le serveur
//! gregoarr tel quel : il répond depuis un catalogue chargé ici (toutes les sources, rapprochées
//! par `vlib::merge`), trié et paginé de ce côté. Sans vidéo Plex, rien ne change.
//!
//! Les serveurs d'amis ne reçoivent AUCUN appel tant que l'option « Films et séries partagés par
//! des amis » est coupée. Quand elle est active : lecture des bibliothèques, lecture du fichier,
//! et l'état de lecture du compte de l'utilisateur sur ce serveur (reprise, vu). Rien d'autre.

use super::*;
use crate::plex::ServerInfo;
use crate::{multi, plex, pvideo, vlib};
use reqwest::Method;
use vlib::Ref;

/// Durée de validité du catalogue commun.
const CATALOG_TTL: Duration = Duration::from_secs(600);
/// Écart entre deux signalements de position à Plex.
const TIMELINE_EVERY: Duration = Duration::from_secs(10);
/// Pages demandées à gregoarr pour charger une liste entière.
const GREG_PAGE: usize = 200;
const GREG_MAX_PAGES: usize = 200;

/// Serveur Plex qui sert de la vidéo.
#[derive(Clone)]
pub(super) struct PlexSrc {
    pub info: ServerInfo,
    pub home: bool,
    /// Serveur dont l'utilisateur est propriétaire (le sien passe avant ceux de ses amis).
    pub owned: bool,
    pub sections: Vec<pvideo::Section>,
    pub error: String,
}

#[derive(Default)]
pub(super) struct PlexCache {
    key: String,
    at: Option<Instant>,
    list: Vec<PlexSrc>,
}

pub(super) struct Catalog {
    key: String,
    at: Instant,
    movies: Vec<Value>,
    shows: Vec<Value>,
    /// Diagnostic du dédoublonnage (`vlib::merge_report`), par type, et les sources lues.
    report: Value,
}

/// Lecture en cours d'un fichier Plex : de quoi signaler la position.
#[derive(Clone)]
pub(super) struct PlexLive {
    pub machine: String,
    pub rk: i64,
    pub duration_ms: i64,
    /// Épisode : (série, saison, numéro), pour retrouver le même épisode sur gregoarr.
    pub episode: Option<(i64, i64, i64)>,
    last: Option<Instant>,
    paused: bool,
}

/// Lecture d'un titre gregoarr : de quoi lui envoyer la position (toutes les dix secondes, à la
/// pause et à l'arrêt) et « vu » à 90 %.
#[derive(Clone)]
pub(super) struct GregLive {
    pub source: String,
    /// "movies" ou "episodes".
    pub list: &'static str,
    pub id: i64,
    pub duration_ms: i64,
    /// Session de lecture rendue par /playback : une session = une lecture comptée.
    pub session: String,
    /// Épisode : (série, saison, numéro), pour retrouver le même épisode sur les serveurs Plex.
    pub episode: Option<(i64, i64, i64)>,
    last: Option<Instant>,
    paused: bool,
}

impl GregLive {
    pub(super) fn new(source: &str, list: &'static str, id: i64, duration_ms: i64) -> Self {
        Self { source: source.to_string(), list, id, duration_ms, session: String::new(), episode: None, last: None, paused: false }
    }
    /// Position à envoyer maintenant ? Même rythme que pour Plex.
    pub(super) fn tick(&mut self, s: &PlayerState) -> bool {
        let due = self.last.is_none_or(|t| t.elapsed() >= TIMELINE_EVERY) || self.paused != s.paused;
        if !due || s.position_ms == 0 {
            return false;
        }
        self.last = Some(Instant::now());
        self.paused = s.paused;
        true
    }
}

/// Envoie à gregoarr l'avancement d'une lecture faite chez lui (POST /progress), sans attendre la
/// réponse. C'est le serveur qui compte la lecture et marque le titre vu à 90 % : `seen` (fin du
/// fichier comprise) envoie donc la durée entière. `state` : "playing", "paused" ou "stopped".
pub(super) fn greg_report(handle: &AppHandle, g: GregLive, position_ms: u64, seen: bool, state: &'static str) {
    let handle = handle.clone();
    tauri::async_runtime::spawn(async move {
        let app = handle.state::<App>();
        let v = handle.state::<Video>();
        if !has_feature(&v, &g.source, "state") {
            return;
        }
        if let Ok(c) = client_of(&app, &v, &g.source).await {
            let kind = if g.list == "movies" { "movie" } else { "episode" };
            let duration = g.duration_ms.max(0) as u64;
            let at = if seen && duration > 0 { duration } else { position_ms };
            // Sous 60 s le serveur n'enregistre rien : inutile d'envoyer.
            if at >= 60_000 {
                crate::sendlog::check("gregoarr", "avancement d'une lecture", c.progress(kind, g.id, &g.session, at, duration, state).await);
            }
            // Durée inconnue du lecteur : « vu » est dit explicitement.
            if seen && duration == 0 {
                crate::sendlog::check("gregoarr", "vu", c.put_state(g.list, g.id, &json!({ "watched": true })).await);
            }
        }
        // Le même titre sur des serveurs Plex : même position, ou vu, partout.
        let (r, episode) = match g.episode {
            Some((show, season, number)) => (vlib::greg_ref(&g.source, show), Some((season, number))),
            None => (vlib::greg_ref(&g.source, g.id), None),
        };
        if g.list == "movies" || episode.is_some() {
            let copies = v.catalog.lock().await.as_ref().map(|c| plex_copies(c, &r)).unwrap_or_default();
            mirror_plex(&app, &copies, episode, position_ms, seen, g.duration_ms).await;
        }
        if seen {
            // Titre vu : le catalogue est relu à la prochaine demande.
            expire(&v).await;
        }
    });
}

/// Ce que `video_play` charge dans mpv pour un titre Plex.
pub(super) struct Prepared {
    pub url: String,
    pub title: String,
    pub resume_ms: i64,
    pub duration_ms: i64,
    pub subs: Vec<SubSpec>,
    pub info: Value,
    pub live: PlexLive,
}

/// (vidéo Plex du serveur maison, vidéo des serveurs d'amis) : ce que les réglages demandent.
fn wanted(app: &App) -> (bool, bool) {
    let c = app.snapshot();
    let home = !c.video.off && !c.video.plex_off && c.server.is_some();
    (home, home && c.video.friends && c.user_token.is_some())
}

async fn sections_of(app: &App, info: &ServerInfo) -> Result<Vec<pvideo::Section>, String> {
    let v = multi::send_on(app, &info.machine_id, Method::GET, "/library/sections").await?;
    Ok(pvideo::sections(&v))
}

/// Serveurs Plex à interroger, avec leurs bibliothèques de films et de séries.
pub(super) async fn plex_sources(app: &App, v: &Video, refresh: bool) -> Vec<PlexSrc> {
    let (home_on, friends_on) = wanted(app);
    let c = app.snapshot();
    let Some(home) = c.server.clone().filter(|_| home_on) else {
        *v.plex.lock().unwrap() = PlexCache::default();
        return Vec::new();
    };
    let key = format!("{}|{friends_on}", home.machine_id);
    {
        let cache = v.plex.lock().unwrap();
        if !refresh && cache.key == key && cache.at.is_some_and(|t| t.elapsed() < DETECT_TTL) {
            return cache.list.clone();
        }
    }
    let mut list = Vec::new();
    let mut src = PlexSrc { info: home.clone(), home: true, owned: true, sections: Vec::new(), error: String::new() };
    match sections_of(app, &home).await {
        Ok(s) => src.sections = s,
        Err(e) => src.error = e,
    }
    list.push(src);
    if friends_on {
        let tok = c.user_token.clone().unwrap_or_default();
        match plex::resources(&app.http, &c.client_id, &tok).await {
            Ok(res) => {
                let jobs = res.iter().filter(|r| r.client_identifier != home.machine_id).map(|r| async move {
                    let info = multi::resolve(app, &r.client_identifier).await.ok()?;
                    let sections = sections_of(app, &info).await.ok()?;
                    (!sections.is_empty()).then_some(PlexSrc { info, home: false, owned: r.owned, sections, error: String::new() })
                });
                list.extend(futures::future::join_all(jobs).await.into_iter().flatten());
            }
            Err(e) => list[0].error = e,
        }
    }
    // Un essai raté ne chasse pas des serveurs qui répondaient : ils restent jusqu'au prochain.
    let mut cache = v.plex.lock().unwrap();
    if list.iter().all(|s| s.sections.is_empty()) && cache.key == key && !cache.list.is_empty() && !list[0].error.is_empty() {
        cache.at = Some(Instant::now());
        return cache.list.clone();
    }
    *cache = PlexCache { key, at: Some(Instant::now()), list: list.clone() };
    list
}

/// Vrai quand au moins un serveur Plex sert de la vidéo : le catalogue commun prend le relais.
pub(super) fn mixed(srcs: &[PlexSrc]) -> bool {
    srcs.iter().any(|s| !s.sections.is_empty())
}

/// Ce que `video_status` dit de la vidéo Plex (pour les Réglages).
pub(super) fn status(app: &App, srcs: &[PlexSrc]) -> Value {
    let c = app.snapshot();
    let count = |s: &PlexSrc, k: &str| s.sections.iter().filter(|x| x.kind == k).count();
    let servers: Vec<Value> = srcs.iter().map(|s| json!({ "id": s.info.machine_id, "name": s.info.name, "home": s.home, "movies": count(s, "movie"), "shows": count(s, "show"), "error": s.error })).collect();
    json!({ "account": c.server.is_some(), "on": !c.video.plex_off, "friends": c.video.friends, "canShare": c.user_token.is_some(), "servers": servers })
}

/// Oublie ce qui est en mémoire (réglages changés, sources changées).
pub(super) async fn forget(v: &Video) {
    *v.plex.lock().unwrap() = PlexCache::default();
    *v.catalog.lock().await = None;
}

/* ───────────────────────── gregoarr dans le catalogue ───────────────────────── */

fn greg_src(source: &str, name: &str) -> Value {
    json!({ "kind": "gregoarr", "id": source, "name": name, "home": true, "conn": "manual" })
}

/// Ajoute `ref` et `src` à tout titre d'une réponse de gregoarr (listes, saisons, `show`, `next`).
pub(super) fn decorate(v: &mut Value, source: &str, name: &str) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(|x| decorate(x, source, name)),
        Value::Object(m) => {
            let id = m.get("id").and_then(Value::as_i64).filter(|n| *n > 0);
            let typed = matches!(m.get("type").and_then(Value::as_str), Some("movie" | "show" | "episode"));
            if let Some(id) = id.filter(|_| typed) {
                m.insert("ref".into(), json!(vlib::greg_ref(source, id)));
                m.insert("src".into(), greg_src(source, name));
            }
            for (k, x) in m.iter_mut() {
                // `show` d'un épisode : `{ id, title }`, sans type.
                if k == "show" {
                    if let Some(id) = x["id"].as_i64().filter(|n| *n > 0) {
                        x["ref"] = json!(vlib::greg_ref(source, id));
                    }
                }
                decorate(x, source, name);
            }
        }
        _ => {}
    }
}

async fn greg_all(c: &Client, list: &str, source: &str, name: &str) -> Result<Vec<Value>, String> {
    let mut out: Vec<Value> = Vec::new();
    for _ in 0..GREG_MAX_PAGES {
        let params = [("sort".to_string(), "added".to_string()), ("limit".to_string(), GREG_PAGE.to_string()), ("offset".to_string(), out.len().to_string())];
        let mut r = c.get_value(list, &params).await.map_err(String::from)?;
        let total = r["total"].as_u64().unwrap_or(0) as usize;
        let Some(items) = r["items"].as_array_mut().map(std::mem::take).filter(|a| !a.is_empty()) else { break };
        out.extend(items);
        if out.len() >= total {
            break;
        }
    }
    let mut all = Value::Array(out);
    decorate(&mut all, source, name);
    Ok(match all {
        Value::Array(a) => a,
        _ => Vec::new(),
    })
}

/// Le serveur gregoarr actif, s'il y en a un : (source, nom, client).
async fn greg(app: &App, v: &Video) -> Option<(String, String, Client)> {
    let list = servers(app, v, false).await;
    let source = active(app, &list)?;
    let name = list.iter().find(|d| d.source == source).map(|d| d.name.clone()).unwrap_or_default();
    let c = client_of(app, v, &source).await.ok()?;
    Some((source, name, c))
}

/* ───────────────────────── Catalogue commun ───────────────────────── */

async fn load(app: &App, v: &Video, srcs: &[PlexSrc], key: String) -> Catalog {
    let mut movies: Vec<Value> = Vec::new();
    let mut shows: Vec<Value> = Vec::new();
    let mut sources: Vec<Value> = Vec::new();
    // gregoarr d'abord, puis Plex maison, puis les amis : à rang égal, l'ordre d'arrivée décide.
    if let Some((source, name, c)) = greg(app, v).await {
        let (m, s) = futures::join!(greg_all(&c, "movies", &source, &name), greg_all(&c, "shows", &source, &name));
        let (m, s) = (m.unwrap_or_default(), s.unwrap_or_default());
        sources.push(json!({ "kind": "gregoarr", "name": name, "home": true, "movies": m.len(), "shows": s.len() }));
        movies.extend(m);
        shows.extend(s);
    }
    let jobs = srcs.iter().flat_map(|s| s.sections.iter().map(move |sec| (s, sec))).map(|(s, sec)| async move {
        let kind = if sec.kind == "movie" { 1 } else { 2 };
        let path = format!("/library/sections/{}/all?type={kind}&includeGuids=1", sec.key);
        let r = multi::send_on(app, &s.info.machine_id, Method::GET, &path).await.ok()?;
        // L'adresse du serveur a pu changer entre-temps (reconnexion) : celle du moment sert aux images.
        let info = multi::resolve(app, &s.info.machine_id).await.unwrap_or_else(|_| s.info.clone());
        let items: Vec<Value> = pvideo::metadata(&r).iter().map(|md| pvideo::item(md, &info, s.home)).filter(|it| !it.is_null()).map(|mut it| { it["src"]["owned"] = json!(s.owned); it }).collect();
        Some((sec.kind.clone(), items, s.info.name.clone(), s.home, sec.title.clone()))
    });
    for (kind, items, name, home, section) in futures::future::join_all(jobs).await.into_iter().flatten() {
        let movie = kind == "movie";
        sources.push(json!({ "kind": "plex", "name": name, "home": home, "section": section, "movies": if movie { items.len() } else { 0 }, "shows": if movie { 0 } else { items.len() } }));
        if movie { movies.extend(items) } else { shows.extend(items) }
    }
    let (movies, rm) = vlib::merge_report(movies);
    let (shows, rs) = vlib::merge_report(shows);
    Catalog { key, at: Instant::now(), movies, shows, report: json!({ "sources": sources, "movies": rm, "shows": rs }) }
}

/// Applique `f` au catalogue, chargé au besoin.
async fn with_catalog<T>(app: &App, v: &Video, srcs: &[PlexSrc], f: impl FnOnce(&Catalog) -> T) -> T {
    let greg_now = active(app, &servers(app, v, false).await).unwrap_or_default();
    let key = format!("{greg_now}|{}", srcs.iter().map(|s| format!("{}:{}", s.info.machine_id, s.sections.len())).collect::<Vec<_>>().join(","));
    let mut cat = v.catalog.lock().await;
    if !cat.as_ref().is_some_and(|c| c.key == key && c.at.elapsed() < CATALOG_TTL) {
        *cat = Some(load(app, v, srcs, key).await);
    }
    f(cat.as_ref().unwrap())
}

/// Rapport du dédoublonnage du catalogue (chargé au besoin).
pub(super) async fn dedup_report(app: &App, v: &Video, srcs: &[PlexSrc]) -> Value {
    with_catalog(app, v, srcs, |c| c.report.clone()).await
}

/// Copie gregoarr d'un titre du catalogue, s'il en a une : (source, identifiant).
fn greg_copy(c: &Catalog, r: &str) -> Option<(String, i64)> {
    let it = c.movies.iter().chain(c.shows.iter()).find(|x| has_ref(x, r))?;
    let refs = it["alts"].as_array().map(|a| a.iter().filter_map(|x| x["ref"].as_str()).collect::<Vec<_>>()).unwrap_or_else(|| it["ref"].as_str().into_iter().collect());
    refs.into_iter().find_map(|x| match Ref::parse(x) {
        Some(Ref::Greg { source, id }) if !source.is_empty() => Some((source, id)),
        _ => None,
    })
}

fn has_feature(v: &Video, source: &str, feature: &str) -> bool {
    v.servers.lock().unwrap().iter().any(|d| d.source == source && d.features.iter().any(|f| f == feature))
}

fn has_ref(it: &Value, r: &str) -> bool {
    it["ref"].as_str() == Some(r) || it["alts"].as_array().is_some_and(|a| a.iter().any(|x| x["ref"].as_str() == Some(r)))
}

/// Met à jour l'état de lecture d'un titre du catalogue (après une lecture, ou « vu / pas vu »).
pub(super) async fn patch_state(v: &Video, r: &str, position_ms: i64, watched: bool) {
    let mut cat = v.catalog.lock().await;
    let Some(c) = cat.as_mut() else { return };
    for it in c.movies.iter_mut().chain(c.shows.iter_mut()).filter(|it| has_ref(it, r)) {
        let duration = it["state"]["durationMs"].as_i64().unwrap_or(0);
        it["state"] = json!({ "positionMs": if watched { 0 } else { position_ms }, "durationMs": duration, "watched": watched, "plays": i64::from(watched), "updatedAt": "9999" });
    }
}

/// Le catalogue ne connaît que l'état des films : après une lecture d'épisode, il est rechargé
/// à la prochaine demande (nombre d'épisodes à voir d'une série).
pub(super) async fn expire(v: &Video) {
    *v.catalog.lock().await = None;
}

/* ───────────────────────── Lecture de la bibliothèque ───────────────────────── */

fn param<'a>(params: &'a [(String, String)], k: &str) -> &'a str {
    params.iter().find(|(x, _)| x == k).map(|(_, v)| v.as_str()).unwrap_or("")
}

/// `video_get` quand la vidéo Plex est là.
pub(super) async fn get(app: &App, v: &Video, srcs: &[PlexSrc], endpoint: &str, params: &[(String, String)]) -> Result<Value, String> {
    let bad = || format!("Appel vidéo non pris en charge : {endpoint}");
    match endpoint.split_once('/') {
        None => match endpoint {
            "server" => match greg(app, v).await {
                Some((_, _, c)) => c.get_value("server", &[]).await.map_err(String::from),
                None => Ok(json!({})),
            },
            "movies" | "shows" => {
                let (sort, kind) = (param(params, "sort").to_string(), param(params, "kind").to_string());
                let (genre, unwatched) = (param(params, "genre").to_string(), param(params, "unwatched") == "1");
                let offset = param(params, "offset").parse().unwrap_or(0);
                let limit = param(params, "limit").parse().unwrap_or(60);
                let shows = endpoint == "shows";
                Ok(with_catalog(app, v, srcs, |c| {
                    let mut list: Vec<Value> = if shows { &c.shows } else { &c.movies }
                        .iter()
                        // « anime » : les animés ; « series » : le reste (Plex ne fait pas la différence).
                        .filter(|it| kind.is_empty() || !shows || (it["kind"].as_str() == Some("anime")) == (kind == "anime"))
                        .filter(|it| vlib::keeps(it, &genre, unwatched))
                        .filter(|it| sort != "resume" || (it["state"]["positionMs"].as_i64().unwrap_or(0) > 0 && it["state"]["watched"].as_bool() != Some(true)))
                        .cloned()
                        .collect();
                    if sort == "resume" {
                        list.sort_by(|a, b| b["state"]["updatedAt"].as_str().unwrap_or("").cmp(a["state"]["updatedAt"].as_str().unwrap_or("")));
                    } else {
                        vlib::sort(&mut list, &sort);
                    }
                    vlib::page(&list, offset, limit)
                })
                .await)
            }
            // Genres présents dans les films ou les séries (`kind` : « shows », sinon les films).
            "genres" => {
                let shows = param(params, "kind") == "shows";
                Ok(with_catalog(app, v, srcs, |c| json!(vlib::genres(if shows { &c.shows } else { &c.movies }))).await)
            }
            "search" => {
                let q = param(params, "q").to_string();
                let mut found = with_catalog(app, v, srcs, |c| vlib::cap(vec![vlib::search(&c.movies, &q, 40), vlib::search(&c.shows, &q, 40)])).await;
                let (shows, movies) = (found.pop().unwrap_or_default(), found.pop().unwrap_or_default());
                // Catalogue seul (sans attendre le serveur) : la page l'affiche d'abord.
                if param(params, "local") == "1" {
                    return Ok(json!({ "movies": movies, "shows": shows, "episodes": [] }));
                }
                // Épisodes : ceux que gregoarr trouve (Plex : les séries suffisent ici).
                let mut episodes = Value::Array(Vec::new());
                if let Some((source, name, c)) = greg(app, v).await {
                    if let Ok(mut r) = c.get_value("search", &[("q".to_string(), q.clone())]).await {
                        episodes = r["episodes"].take();
                        decorate(&mut episodes, &source, &name);
                    }
                }
                Ok(json!({ "movies": movies, "shows": shows, "episodes": if episodes.is_array() { episodes } else { json!([]) } }))
            }
            _ => Err(bad()),
        },
        // Personne (identifiant TMDB) : servie par gregoarr.
        Some(("people", id)) => {
            let id: i64 = id.parse().ok().filter(|n| *n > 0 && id.len() <= 18).ok_or_else(bad)?;
            let (source, name, c) = greg(app, v).await.ok_or("Aucun serveur vidéo.")?;
            let mut p = c.get_value(&format!("people/{id}"), params).await.map_err(String::from)?;
            decorate(&mut p, &source, &name);
            Ok(p)
        }
        // Titres associés : ceux de la copie gregoarr du titre (Plex n'en donne pas).
        Some((list @ ("movies" | "shows"), rest)) if rest.ends_with("/related") => {
            let r = rest.trim_end_matches("/related");
            let target = match Ref::parse(r).ok_or_else(bad)? {
                Ref::Greg { source, id } if source.is_empty() => greg(app, v).await.map(|(s, ..)| (s, id)),
                Ref::Greg { source, id } => Some((source, id)),
                Ref::Plex { .. } => with_catalog(app, v, srcs, |c| greg_copy(c, r)).await,
            };
            let Some((source, id)) = target.filter(|(s, _)| has_feature(v, s, "related")) else {
                // Titre présent seulement sur Plex : les titres du catalogue qui lui ressemblent (genres, année).
                let shows = list == "shows";
                let items = with_catalog(app, v, srcs, |c| {
                    let all = if shows { &c.shows } else { &c.movies };
                    all.iter().find(|x| has_ref(x, r)).map(|it| vlib::similar(all, it, 18)).unwrap_or_default()
                })
                .await;
                return Ok(json!({ "similar": { "items": items } }));
            };
            let c = client_of(app, v, &source).await?;
            let mut out = c.get_value(&format!("{list}/{id}/related"), &[]).await.map_err(String::from)?;
            decorate(&mut out, &source, "");
            Ok(out)
        }
        Some((list @ ("movies" | "shows" | "episodes"), r)) => {
            let r = Ref::parse(r).ok_or_else(bad)?;
            let mut it = item(app, v, list, &r).await?;
            // Les autres copies du même titre, pour le choix de version.
            if let (Some(own), true) = (it["ref"].as_str().map(str::to_string), list != "episodes") {
                let alts = with_catalog(app, v, srcs, |c| c.movies.iter().chain(c.shows.iter()).find(|x| has_ref(x, &own)).map(|x| x["alts"].clone())).await;
                if let Some(a) = alts.filter(Value::is_array) {
                    it["alts"] = a;
                }
                // Série présente sur plusieurs serveurs : leurs saisons se complètent.
                let others: Vec<Ref> = it["alts"].as_array().into_iter().flatten().filter_map(|a| a["ref"].as_str()).filter(|x| *x != own).filter_map(Ref::parse).collect();
                if list == "shows" && !others.is_empty() {
                    let more = futures::future::join_all(others.iter().map(|o| item(app, v, "shows", o))).await;
                    let mut copies = vec![it["seasons"].as_array().cloned().unwrap_or_default()];
                    copies.extend(more.into_iter().flatten().map(|mut x| x["seasons"].as_array_mut().map(std::mem::take).unwrap_or_default()));
                    let seasons = vlib::merge_seasons(copies);
                    let todo = seasons.iter().flat_map(|s| s["episodes"].as_array().into_iter().flatten()).filter(|e| e["available"].as_bool() == Some(true) && e["state"]["watched"].as_bool() != Some(true)).count();
                    it["unwatchedCount"] = json!(todo);
                    it["seasons"] = json!(seasons);
                }
            }
            Ok(it)
        }
        _ => Err(bad()),
    }
}

async fn plex_md(app: &App, machine: &str, rk: i64) -> Result<(ServerInfo, Value), String> {
    let r = multi::send_on(app, machine, Method::GET, &format!("/library/metadata/{rk}?includeGuids=1&includeMarkers=1")).await?;
    let md = pvideo::metadata(&r).first().cloned().ok_or("Ce titre n'est plus sur le serveur.")?;
    Ok((multi::resolve(app, machine).await?, md))
}

fn is_home(app: &App, machine: &str) -> bool {
    app.snapshot().server.is_some_and(|h| h.machine_id == machine)
}

/// Un serveur d'ami n'est lu que si l'option est active.
fn allowed(app: &App, machine: &str) -> Result<(), String> {
    let (home, friends) = wanted(app);
    match (is_home(app, machine), home, friends) {
        (true, true, _) | (false, _, true) => Ok(()),
        (true, ..) => Err("Les films et séries de Plex sont masqués (Réglages › Vidéo).".into()),
        _ => Err("Les films et séries partagés par des amis ne sont pas activés (Réglages › Vidéo).".into()),
    }
}

async fn item(app: &App, v: &Video, list: &str, r: &Ref) -> Result<Value, String> {
    match r {
        Ref::Greg { source, id } => {
            let (active_src, name, c) = greg(app, v).await.ok_or("Aucun serveur vidéo.")?;
            let (src, c) = if source.is_empty() || *source == active_src { (active_src, c) } else { (source.clone(), client_of(app, v, source).await?) };
            let mut it = c.get_value(&format!("{list}/{id}"), &[]).await.map_err(String::from)?;
            decorate(&mut it, &src, &name);
            Ok(it)
        }
        Ref::Plex { machine, rk } => {
            allowed(app, machine)?;
            let (info, md) = plex_md(app, machine, *rk).await?;
            let home = is_home(app, machine);
            let mut it = pvideo::item(&md, &info, home);
            let want = match list {
                "movies" => "movie",
                "shows" => "show",
                _ => "episode",
            };
            if it["type"].as_str() != Some(want) {
                return Err("Ce titre n'est plus sur le serveur.".into());
            }
            // Pistes du fichier : de quoi choisir l'audio et les sous-titres avant de lancer.
            if let Some(p) = pvideo::play(&md, &info).filter(|_| want != "show") {
                it["tracks"] = p.media["tracks"].clone();
            }
            if want == "show" {
                let leaves = multi::send_on(app, machine, Method::GET, &format!("/library/metadata/{rk}/allLeaves")).await?;
                it["seasons"] = json!(pvideo::seasons(pvideo::metadata(&leaves), &info, home));
            }
            Ok(it)
        }
    }
}

/* ───────────────────────── Lecture d'un titre Plex ───────────────────────── */

/// Prépare la lecture directe d'un film ou d'un épisode Plex.
/// Qualité vidéo : si le réglage (local ou distant) plafonne ce fichier, la lecture passe par le
/// flux converti du serveur. « Originale » par défaut : rien ne change.
pub(super) async fn apply_quality(app: &App, machine: &str, pre: &mut Prepared) {
    let c = app.snapshot();
    let Ok(s) = multi::resolve(app, machine).await else { return };
    let local = matches!(s.kind.as_str(), "local" | "manual" | "");
    let Some((kbps, res)) = crate::rules::video_cap(local, &c.video.quality_local, &c.video.quality_remote, pre.info["media"]["bitrate"].as_u64().unwrap_or(0)) else { return };
    if let Some(u) = pvideo::transcode_url(&s, &c.client_id, pre.live.rk, kbps, res, &uuid::Uuid::new_v4().to_string()) {
        pre.url = u;
        pre.info["method"] = json!("transcode");
        pre.info["quality"] = json!({ "kbps": kbps, "resolution": res });
    }
}

pub(super) async fn prepare(app: &App, machine: &str, rk: i64, kind: &str) -> Result<Prepared, String> {
    allowed(app, machine)?;
    let (info, md) = plex_md(app, machine, rk).await?;
    let home = is_home(app, machine);
    let item = pvideo::item(&md, &info, home);
    if item["type"].as_str() != Some(kind) {
        return Err("Titre vidéo invalide.".into());
    }
    let p = pvideo::play(&md, &info).ok_or(IMPOSSIBLE)?;
    let title = serde_json::from_value::<Item>(item.clone()).map(|i| i.display_title()).ok().filter(|t| !t.is_empty()).unwrap_or_else(|| "Vidéo".into());
    // Épisode : celui qui suit dans la série, s'il a un fichier.
    let mut next = Value::Null;
    if let (true, Some(show)) = (kind == "episode", item["show"]["id"].as_i64().filter(|n| *n > 0)) {
        if let Ok(leaves) = multi::send_on(app, machine, Method::GET, &format!("/library/metadata/{show}/allLeaves")).await {
            let all = pvideo::metadata(&leaves);
            if let Some(i) = all.iter().position(|m| m["ratingKey"].as_str() == Some(rk.to_string().as_str())) {
                next = all[i + 1..].iter().map(|m| pvideo::item(m, &info, home)).find(|n| n["available"].as_bool() == Some(true)).unwrap_or(Value::Null);
            }
        }
    }
    let info_json = json!({
        "type": kind, "id": rk, "ref": pvideo::make_ref(machine, rk), "title": title, "item": item,
        "method": "direct", "reasons": [], "media": p.media, "resume": { "positionMs": p.resume_ms }, "next": next,
        "markers": pvideo::markers(&md),
    });
    Ok(Prepared {
        url: p.url,
        title,
        resume_ms: p.resume_ms,
        duration_ms: p.duration_ms,
        subs: p.subs.into_iter().map(|(url, title, lang)| SubSpec { url, title, lang }).collect(),
        info: info_json,
        live: PlexLive { machine: machine.to_string(), rk, duration_ms: p.duration_ms, episode: (kind == "episode").then(|| (item["show"]["id"].as_i64().unwrap_or(0), item["season"].as_i64().unwrap_or(-1), item["episode"].as_i64().unwrap_or(-1))), last: None, paused: false },
    })
}

impl PlexLive {
    /// Position à signaler maintenant ? Toutes les dix secondes, et à chaque pause ou reprise.
    pub(super) fn tick(&mut self, s: &PlayerState) -> Option<(String, String)> {
        let due = self.last.is_none_or(|t| t.elapsed() >= TIMELINE_EVERY) || self.paused != s.paused;
        if !due || s.position_ms == 0 {
            return None;
        }
        self.last = Some(Instant::now());
        self.paused = s.paused;
        Some((self.machine.clone(), pvideo::timeline_path(self.rk, if s.paused { "paused" } else { "playing" }, s.position_ms, self.duration_ms)))
    }
}

/// Envoie un signalement à Plex sans attendre la réponse (la lecture ne dépend pas de lui).
pub(super) fn report(handle: &AppHandle, machine: String, path: String) {
    let handle = handle.clone();
    tauri::async_runtime::spawn(async move {
        let app = handle.state::<App>();
        crate::sendlog::check("plex", "position", multi::send_on(&app, &machine, Method::GET, &path).await);
    });
}

/// Autres copies disponibles d'un film du catalogue, dans l'ordre de préférence (références).
pub(super) async fn other_copies(v: &Video, r: &str) -> Vec<String> {
    let cat = v.catalog.lock().await;
    let Some(it) = cat.as_ref().and_then(|c| c.movies.iter().find(|x| has_ref(x, r))) else { return Vec::new() };
    it["alts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["available"].as_bool() == Some(true))
        .filter_map(|a| a["ref"].as_str())
        .filter(|x| *x != r)
        .map(str::to_string)
        .collect()
}

/// Recopie une position, ou « vu », sur les copies Plex d'un titre. Film : `copies` sont celles du
/// film. Épisode : celles de la série ; l'épisode y est retrouvé par sa saison et son numéro.
pub(super) async fn mirror_plex(app: &App, copies: &[(String, i64)], episode: Option<(i64, i64)>, position_ms: u64, seen: bool, duration_ms: i64) {
    if !seen && position_ms == 0 {
        return;
    }
    for (machine, key) in copies {
        if allowed(app, machine).is_err() {
            continue;
        }
        let rk = match episode {
            None => Some(*key),
            Some((season, number)) => match multi::send_on(app, machine, Method::GET, &format!("/library/metadata/{key}/allLeaves")).await {
                Ok(leaves) => pvideo::episode_key(pvideo::metadata(&leaves), season, number),
                Err(_) => None,
            },
        };
        if let Some(rk) = rk {
            let path = if seen { pvideo::watched_path(rk, true) } else { pvideo::timeline_path(rk, "stopped", position_ms, duration_ms) };
            crate::sendlog::check("plex", if seen { "vu, sur une autre copie" } else { "position, sur une autre copie" }, multi::send_on(app, machine, Method::GET, &path).await);
        }
    }
}

/// État d'une lecture hors ligne, envoyé à un serveur Plex au retour du réseau. Le serveur est
/// lu d'abord : un état plus récent que `at` n'est pas remplacé. Erreur : serveur injoignable.
pub(super) async fn plex_replay(app: &App, machine: &str, rk: i64, position_ms: u64, seen: bool, at: &str) -> Result<crate::rules::Replay, String> {
    let r = multi::send_on(app, machine, Method::GET, &format!("/library/metadata/{rk}")).await?;
    let server_at = pvideo::metadata(&r).first().and_then(|m| m["lastViewedAt"].as_u64()).map(crate::rules::iso_utc);
    let what = crate::rules::replay(at, seen, server_at.as_deref());
    match what {
        crate::rules::Replay::Skip => {}
        crate::rules::Replay::Seen => drop(multi::send_on(app, machine, Method::GET, &pvideo::watched_path(rk, true)).await?),
        crate::rules::Replay::Position => drop(multi::send_on(app, machine, Method::GET, &pvideo::timeline_path(rk, "stopped", position_ms, 0)).await?),
    }
    Ok(what)
}

/// Autres copies Plex d'un film ou d'une série du catalogue (même titre sur un autre serveur) : (machine, clé).
fn plex_copies(c: &Catalog, r: &str) -> Vec<(String, i64)> {
    let Some(it) = c.movies.iter().chain(c.shows.iter()).find(|x| has_ref(x, r)) else { return Vec::new() };
    it["alts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x["ref"].as_str())
        .filter(|x| *x != r)
        .filter_map(|x| match Ref::parse(x) {
            Some(Ref::Plex { machine, rk }) => Some((machine, rk)),
            _ => None,
        })
        .collect()
}

/// Fin d'une lecture Plex : dernière position (« stopped »), et « vu » à 90 % de la durée
/// (`eof` : le titre est vu). L'état est recopié sur les autres copies du titre.
pub(super) fn end(handle: &AppHandle, live: PlexLive, position_ms: u64, eof: bool, episode: bool) {
    let handle = handle.clone();
    tauri::async_runtime::spawn(async move {
        let app = handle.state::<App>();
        let v = handle.state::<Video>();
        let at = if eof { live.duration_ms.max(0) as u64 } else { position_ms };
        crate::sendlog::check("plex", "position à l'arrêt", multi::send_on(&app, &live.machine, Method::GET, &pvideo::timeline_path(live.rk, "stopped", at, live.duration_ms)).await);
        if eof {
            crate::sendlog::check("plex", "vu", multi::send_on(&app, &live.machine, Method::GET, &pvideo::watched_path(live.rk, true)).await);
        }
        if episode {
            // La même série existe sur gregoarr : la reprise de l'épisode (saison + numéro) y est recopiée.
            if let Some((show, season, number)) = live.episode.filter(|(s, se, n)| *s > 0 && *se >= 0 && *n >= 0 && (eof || position_ms > 0)) {
                let r = pvideo::make_ref(&live.machine, show);
                // La même série sur d'autres serveurs Plex : même épisode (saison + numéro), même état.
                let others = v.catalog.lock().await.as_ref().map(|c| plex_copies(c, &r)).unwrap_or_default();
                mirror_plex(&app, &others, Some((season, number)), position_ms, eof, live.duration_ms).await;
                let copy = v.catalog.lock().await.as_ref().and_then(|c| greg_copy(c, &r));
                if let Some((source, id)) = copy.filter(|(s, _)| has_feature(&v, s, "state")) {
                    if let Ok(c) = client_of(&app, &v, &source).await {
                        let found = c.get_value(&format!("shows/{id}"), &[]).await.ok().and_then(|s| vlib::episode_id(&s, season, number));
                        if let Some(ep) = found {
                            crate::sendlog::check("gregoarr", "état d'un épisode lu sur Plex", greg_put(&v, &c, &source, "episodes", ep, position_ms, eof, &now_iso()).await);
                        }
                    }
                }
            }
            expire(&v).await;
        } else if eof || position_ms > 0 {
            let r = pvideo::make_ref(&live.machine, live.rk);
            // Le même film sur d'autres serveurs Plex : même position, ou vu, partout.
            let others = v.catalog.lock().await.as_ref().map(|c| plex_copies(c, &r)).unwrap_or_default();
            mirror_plex(&app, &others, None, position_ms, eof, live.duration_ms).await;
            // Le même film existe sur gregoarr : la reprise y est recopiée, pour qu'elle soit la même partout.
            let copy = v.catalog.lock().await.as_ref().and_then(|c| greg_copy(c, &r));
            if let Some((source, id)) = copy.filter(|(s, _)| has_feature(&v, s, "state")) {
                if let Ok(c) = client_of(&app, &v, &source).await {
                    crate::sendlog::check("gregoarr", "état d'un film lu sur Plex", greg_put(&v, &c, &source, "movies", id, position_ms, eof, &now_iso()).await);
                }
            }
            patch_state(&v, &r, position_ms as i64, eof).await;
        }
    });
}

/// Envoie l'état daté d'une lecture faite hors ligne : « vu », ou la position, sauf si le serveur
/// a un état plus récent. Erreur : serveur injoignable (l'état reste au journal).
pub(super) async fn send_state(app: &App, v: &Video, kind: &str, r: &str, position_ms: u64, seen: bool, at: &str) -> Result<(), String> {
    match Ref::parse(r).ok_or("Titre vidéo invalide.")? {
        Ref::Plex { machine, rk } => {
            if plex_replay(app, &machine, rk, position_ms, seen, at).await? == crate::rules::Replay::Seen {
                patch_state(v, r, 0, true).await;
            }
            Ok(())
        }
        Ref::Greg { source, id } => {
            let source = match source.is_empty() {
                true => active(app, &servers(app, v, false).await).ok_or("Aucun serveur vidéo.")?,
                false => source,
            };
            let list = if kind == "movie" { "movies" } else { "episodes" };
            let c = client_of(app, v, &source).await?;
            // Serveur « state-dates » : il compare lui-même les dates, sans lecture préalable ni course.
            if has_feature(v, &source, "state-dates") {
                return greg_put(v, &c, &source, list, id, position_ms, seen, at).await;
            }
            let now = c.get_value(&format!("{list}/{id}"), &[]).await.map_err(String::from)?;
            let body = match crate::rules::replay(at, seen, now["state"]["updatedAt"].as_str()) {
                crate::rules::Replay::Skip => return Ok(()),
                crate::rules::Replay::Seen => json!({ "watched": true }),
                crate::rules::Replay::Position => json!({ "positionMs": position_ms }),
            };
            c.put_state(list, id, &body).await.map(|_| ()).map_err(String::from)
        }
    }
}

/// Écrit sur gregoarr un état venu d'ailleurs (lecture sur Plex, journal hors ligne), daté de `at`.
/// Serveur « state-dates » : la date part avec l'état, et c'est le serveur qui refuse s'il garde
/// plus récent (rien n'est alors écrit, sans erreur). Serveur plus ancien : écriture simple.
async fn greg_put(v: &Video, c: &larsen_video::api::Client, source: &str, list: &str, id: i64, position_ms: u64, seen: bool, at: &str) -> Result<(), String> {
    let body = if seen { json!({ "watched": true }) } else { json!({ "positionMs": position_ms }) };
    if has_feature(v, source, "state-dates") {
        return c.put_state_dated(list, id, &body, at).await.map(|_| ()).map_err(String::from);
    }
    c.put_state(list, id, &body).await.map(|_| ()).map_err(String::from)
}

fn now_iso() -> String {
    crate::rules::iso_utc(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0))
}

/// Références des autres copies d'un film ou d'une série du catalogue, dans l'ordre de préférence.
fn alt_refs(c: &Catalog, r: &str) -> Vec<String> {
    let Some(it) = c.movies.iter().chain(c.shows.iter()).find(|x| has_ref(x, r)) else { return Vec::new() };
    it["alts"].as_array().into_iter().flatten().filter_map(|x| x["ref"].as_str()).filter(|x| *x != r).map(str::to_string).collect()
}

/// Autres copies d'un titre, catalogue chargé au besoin.
async fn copies_of(app: &App, v: &Video, r: &str) -> Vec<String> {
    let srcs = plex_sources(app, v, false).await;
    with_catalog(app, v, &srcs, |c| alt_refs(c, r)).await
}

/// Où se trouve un épisode : (référence de sa série, saison, numéro).
async fn episode_place(app: &App, v: &Video, r: &str) -> Option<(String, i64, i64)> {
    let int = |x: &Value| x.as_i64().or_else(|| x.as_str().and_then(|s| s.parse().ok()));
    match Ref::parse(r)? {
        Ref::Plex { machine, rk } => {
            let (_, md) = plex_md(app, &machine, rk).await.ok()?;
            Some((pvideo::make_ref(&machine, int(&md["grandparentRatingKey"])?), int(&md["parentIndex"])?, int(&md["index"])?))
        }
        Ref::Greg { source, id } => {
            let source = if source.is_empty() { active(app, &servers(app, v, false).await)? } else { source };
            let ep = client_of(app, v, &source).await.ok()?.get_value(&format!("episodes/{id}"), &[]).await.ok()?;
            Some((vlib::greg_ref(&source, int(&ep["show"]["id"])?), int(&ep["season"])?, int(&ep["episode"])?))
        }
    }
}

/// Le même épisode (saison, numéro) dans une autre copie de sa série : sa référence.
async fn episode_in(app: &App, v: &Video, show: &str, season: i64, number: i64) -> Option<String> {
    match Ref::parse(show)? {
        Ref::Plex { machine, rk } => {
            allowed(app, &machine).ok()?;
            let leaves = multi::send_on(app, &machine, Method::GET, &format!("/library/metadata/{rk}/allLeaves")).await.ok()?;
            pvideo::episode_key(pvideo::metadata(&leaves), season, number).map(|k| pvideo::make_ref(&machine, k))
        }
        Ref::Greg { source, id } if !source.is_empty() => {
            let s = client_of(app, v, &source).await.ok()?.get_value(&format!("shows/{id}"), &[]).await.ok()?;
            vlib::episode_id(&s, season, number).map(|e| vlib::greg_ref(&source, e))
        }
        _ => None,
    }
}

/// Autres copies d'un épisode (même série selon la règle des doublons, puis même saison et même
/// numéro), dans l'ordre de préférence : pour basculer quand une copie ne se lit pas.
pub(super) async fn episode_copies(app: &App, v: &Video, r: &str) -> Vec<String> {
    let Some((show, season, number)) = episode_place(app, v, r).await else { return Vec::new() };
    let mut out = Vec::new();
    for other in copies_of(app, v, &show).await {
        if let Some(ep) = episode_in(app, v, &other, season, number).await {
            out.push(ep);
        }
    }
    out
}

/// Marque vue ou non vue la saison `season` d'une série Plex. Saison absente de cette copie : rien.
async fn plex_season_mark(app: &App, machine: &str, show: i64, season: i64, watched: bool) -> Result<(), String> {
    allowed(app, machine)?;
    let kids = multi::send_on(app, machine, Method::GET, &format!("/library/metadata/{show}/children")).await?;
    let key = pvideo::metadata(&kids).iter().find(|m| m["index"].as_i64() == Some(season)).and_then(|m| m["ratingKey"].as_str().and_then(|s| s.parse::<i64>().ok()).or_else(|| m["ratingKey"].as_i64()));
    match key {
        Some(rk) => multi::send_on(app, machine, Method::GET, &pvideo::watched_path(rk, watched)).await.map(|_| ()),
        None => Ok(()),
    }
}

/// Écrit « vu » ou « non vu » sur une copie, sans rien d'autre (ni catalogue, ni recopie).
async fn mark_one(app: &App, v: &Video, kind: &str, r: &str, watched: bool) -> Result<(), String> {
    match Ref::parse(r).ok_or("Titre vidéo invalide.")? {
        Ref::Plex { machine, rk } => {
            allowed(app, &machine)?;
            multi::send_on(app, &machine, Method::GET, &pvideo::watched_path(rk, watched)).await.map(|_| ())
        }
        Ref::Greg { source, id } => {
            if source.is_empty() || !has_feature(v, &source, "state") {
                return Ok(());
            }
            let list = match kind {
                "movie" => "movies",
                "show" => "shows",
                _ => "episodes",
            };
            client_of(app, v, &source).await?.put_state(list, id, &json!({ "watched": watched })).await.map(|_| ()).map_err(String::from)
        }
    }
}

/// « Vu » ou « non vu » marqué à la main : recopié sur toutes les autres copies du titre (Plex et
/// gregoarr), comme après une lecture. Un refus est noté, il n'annule pas le marquage.
async fn mark_copies(app: &App, v: &Video, kind: &str, r: &str, watched: bool) {
    let copies = match kind {
        "episode" => episode_copies(app, v, r).await,
        _ => copies_of(app, v, r).await,
    };
    for other in copies {
        crate::sendlog::check("copie", if watched { "vu, marqué à la main" } else { "non vu, marqué à la main" }, mark_one(app, v, kind, &other, watched).await);
        patch_state(v, &other, 0, watched).await;
    }
}

/// Marque une saison entière vue ou non vue en un seul appel, quand le serveur de la série le
/// sait (gregoarr). Rend `false` pour une série Plex : la page marque alors chaque épisode.
pub(super) async fn set_season_watched(app: &App, v: &Video, r: &str, season: i64, watched: bool) -> Result<bool, String> {
    let Some(Ref::Greg { source, id }) = Ref::parse(r) else { return Ok(false) };
    let source = match source.is_empty() {
        true => active(app, &servers(app, v, false).await).ok_or("Aucun serveur vidéo.")?,
        false => source,
    };
    if !has_feature(v, &source, "state") {
        return Err("Ce serveur ne sait pas encore enregistrer « vu ».".into());
    }
    client_of(app, v, &source).await?.mark("season", id, Some(season), watched).await.map_err(String::from)?;
    // La même série sur des serveurs Plex : la saison de même numéro y est marquée aussi.
    for other in copies_of(app, v, &vlib::greg_ref(&source, id)).await {
        if let Some(Ref::Plex { machine, rk }) = Ref::parse(&other) {
            crate::sendlog::check("plex", "saison marquée à la main", plex_season_mark(app, &machine, rk, season, watched).await);
        }
    }
    expire(v).await;
    Ok(true)
}

/// Marque un film, un épisode ou une série vu ou pas vu sur son serveur Plex.
pub(super) async fn set_watched(app: &App, v: &Video, kind: &str, r: &str, watched: bool) -> Result<(), String> {
    let list = match kind {
        "movie" => "movies",
        "show" => "shows",
        "episode" => "episodes",
        _ => return Err("Titre vidéo invalide.".into()),
    };
    match Ref::parse(r).ok_or("Titre vidéo invalide.")? {
        Ref::Plex { machine, rk } => {
            allowed(app, &machine)?;
            multi::send_on(app, &machine, Method::GET, &pvideo::watched_path(rk, watched)).await?;
            patch_state(v, r, 0, watched).await;
            mark_copies(app, v, kind, r, watched).await;
            Ok(())
        }
        Ref::Greg { source, id } => {
            let source = match source.is_empty() {
                true => active(app, &servers(app, v, false).await).ok_or("Aucun serveur vidéo.")?,
                false => source,
            };
            if !has_feature(v, &source, "state") {
                return Err("Ce serveur ne sait pas encore enregistrer « vu ».".into());
            }
            client_of(app, v, &source).await?.put_state(list, id, &json!({ "watched": watched })).await.map_err(String::from)?;
            patch_state(v, &vlib::greg_ref(&source, id), 0, watched).await;
            mark_copies(app, v, kind, &vlib::greg_ref(&source, id), watched).await;
            Ok(())
        }
    }
}

/* ───────────────────────── Pistes choisies avant de lancer ───────────────────────── */

/// Piste audio ou de sous-titres choisie sur la fiche (bouton « Version »), avant la lecture.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct TrackPick {
    /// Sous-titres : aucun.
    pub off: bool,
    /// Rang parmi les pistes de ce type (à partir de 1) : celles du fichier, puis les fichiers séparés.
    pub n: Option<usize>,
    /// Langue attendue (« fr ») : seule indication quand le serveur ne détaille pas les pistes.
    pub lang: String,
}

/// Code de langue court : mpv donne souvent trois lettres (« fre », « eng »).
fn short_lang(l: &str) -> String {
    let l = l.trim().to_lowercase();
    let l = l.split(['-', '_']).next().unwrap_or("");
    match l {
        "fre" | "fra" => "fr",
        "eng" => "en",
        "ger" | "deu" => "de",
        "spa" => "es",
        "ita" => "it",
        "jpn" => "ja",
        "por" => "pt",
        "kor" => "ko",
        "chi" | "zho" => "zh",
        "rus" => "ru",
        "dut" | "nld" => "nl",
        "ara" => "ar",
        "swe" => "sv",
        "dan" => "da",
        "nor" | "nob" => "no",
        "fin" => "fi",
        "pol" => "pl",
        "tur" => "tr",
        other => other,
    }
    .to_string()
}

/// Identifiant mpv de la piste demandée. `None` : pas (encore) trouvée dans la liste du lecteur ;
/// `Some(None)` : aucun sous-titre.
pub(super) fn pick_track(tracks: &[PlayerTrack], kind: &str, p: &TrackPick) -> Option<Option<i64>> {
    if p.off {
        return Some(None);
    }
    let mut list: Vec<&PlayerTrack> = tracks.iter().filter(|t| t.kind == kind).collect();
    list.sort_by_key(|t| (t.external, t.id));
    let lang = short_lang(&p.lang);
    if let Some(t) = p.n.and_then(|n| n.checked_sub(1)).and_then(|i| list.get(i)) {
        let have = short_lang(&t.lang);
        if lang.is_empty() || have.is_empty() || have == lang {
            return Some(Some(t.id));
        }
    }
    if lang.is_empty() {
        return None;
    }
    list.iter().find(|t| short_lang(&t.lang) == lang).map(|t| Some(t.id))
}

/// Commandes à envoyer quand la liste des pistes arrive ; un choix appliqué est oublié.
pub(super) fn apply_picks(picks: &mut (Option<TrackPick>, Option<TrackPick>), tracks: &[PlayerTrack]) -> Vec<Command> {
    let mut out = Vec::new();
    if let Some(id) = picks.0.as_ref().and_then(|p| pick_track(tracks, "audio", p)) {
        picks.0 = None;
        out.push(Command::Audio(id));
    }
    if let Some(id) = picks.1.as_ref().and_then(|p| pick_track(tracks, "subtitle", p)) {
        picks.1 = None;
        out.push(Command::Subtitle(id));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakeplex::{app_with, Fake};

    /// Faux serveur Plex : la série 900 a trois épisodes ; le film 70 a été vu plus tard que le 71.
    fn route(path: &str) -> Option<String> {
        let p = path.split('?').next().unwrap_or("");
        Some(match p {
            "/library/metadata/900/allLeaves" => r#"{"MediaContainer":{"Metadata":[
                {"ratingKey":"911","parentIndex":1,"index":1},{"ratingKey":"923","parentIndex":2,"index":3},{"ratingKey":"924","parentIndex":2,"index":4}]}}"#.to_string(),
            "/library/metadata/70" => r#"{"MediaContainer":{"Metadata":[{"ratingKey":"70","viewCount":1,"lastViewedAt":1798495200}]}}"#.to_string(),
            "/library/metadata/71" => r#"{"MediaContainer":{"Metadata":[{"ratingKey":"71","lastViewedAt":1798400000}]}}"#.to_string(),
            "/library/metadata/72" => r#"{"MediaContainer":{"Metadata":[{"ratingKey":"72"}]}}"#.to_string(),
            "/library/metadata/900/children" => r#"{"MediaContainer":{"Metadata":[{"ratingKey":"901","index":1},{"ratingKey":"902","index":2}]}}"#.to_string(),
            "/library/metadata/923" => r#"{"MediaContainer":{"Metadata":[{"ratingKey":"923","type":"episode","grandparentRatingKey":"900","parentIndex":2,"index":3}]}}"#.to_string(),
            "/:/timeline" | "/:/scrobble" | "/:/unscrobble" => "{}".to_string(),
            _ => return None,
        })
    }

    #[test]
    fn episode_recopie_sur_les_autres_serveurs_plex() {
        tauri::async_runtime::block_on(episode_recopie_sur_les_autres_serveurs_plex_run());
    }
    async fn episode_recopie_sur_les_autres_serveurs_plex_run() {
        let fake = Fake::start(route);
        let app = app_with(&fake.uri);
        multi::test_insert(&app, "friend-1", "Chez Léa", &fake.uri, "jeton-factice-2");
        let copies = vec![("friend-1".to_string(), 900)];
        // Serveurs d'amis coupés (réglage par défaut) : rien ne leur est envoyé.
        mirror_plex(&app, &copies, Some((2, 3)), 600_000, false, 2_400_000).await;
        assert!(fake.hits.lock().unwrap().is_empty());
        {
            let mut c = app.cfg.lock().unwrap();
            c.video.friends = true;
            c.user_token = Some("jeton-compte-factice".into());
        }
        // Position : même épisode (saison 2, épisode 3) retrouvé par son numéro.
        mirror_plex(&app, &copies, Some((2, 3)), 600_000, false, 2_400_000).await;
        let t = fake.asked("/:/timeline");
        assert_eq!(t.len(), 1);
        assert!(t[0].contains("ratingKey=923") && t[0].contains("state=stopped") && t[0].contains("time=600000"), "{}", t[0]);
        // Vu : l'épisode est marqué vu, pas la série.
        mirror_plex(&app, &copies, Some((2, 4)), 2_300_000, true, 2_400_000).await;
        assert_eq!(fake.asked("/:/scrobble"), vec!["/:/scrobble?identifier=com.plexapp.plugins.library&key=924".to_string()]);
        // Épisode absent de cette copie, ou rien à dire : aucun envoi.
        mirror_plex(&app, &copies, Some((5, 1)), 600_000, false, 0).await;
        mirror_plex(&app, &copies, Some((2, 3)), 0, false, 0).await;
        assert_eq!(fake.asked("/:/timeline").len(), 1);
        // Film : la clé de la copie sert telle quelle.
        mirror_plex(&app, &[("home-1".to_string(), 72)], None, 42_000, false, 0).await;
        assert!(fake.asked("/:/timeline").iter().any(|p| p.contains("ratingKey=72") && p.contains("time=42000")));
    }

    #[test]
    fn marquage_a_la_main_et_copies_d_un_episode() {
        tauri::async_runtime::block_on(async {
            let fake = Fake::start(route);
            let app = app_with(&fake.uri);
            let dir = std::env::temp_dir().join("larsen-mix-test");
            let v = Video::new(dir.clone(), dir);
            // Un épisode sait où il est : série, saison, numéro.
            assert_eq!(episode_place(&app, &v, &pvideo::make_ref("home-1", 923)).await, Some((pvideo::make_ref("home-1", 900), 2, 3)));
            // Le même épisode dans une autre copie de la série ; absent : pas de copie.
            assert_eq!(episode_in(&app, &v, &pvideo::make_ref("home-1", 900), 2, 4).await, Some(pvideo::make_ref("home-1", 924)));
            assert_eq!(episode_in(&app, &v, &pvideo::make_ref("home-1", 900), 9, 9).await, None);
            // Vu et non vu vont à la copie nommée, et à elle seule.
            mark_one(&app, &v, "episode", &pvideo::make_ref("home-1", 924), false).await.unwrap();
            assert_eq!(fake.asked("/:/unscrobble"), vec!["/:/unscrobble?identifier=com.plexapp.plugins.library&key=924".to_string()]);
            mark_one(&app, &v, "movie", &pvideo::make_ref("home-1", 72), true).await.unwrap();
            assert!(fake.asked("/:/scrobble")[0].ends_with("key=72"));
            // Serveur d'ami coupé (réglage par défaut) : refusé, rien n'est envoyé.
            assert!(mark_one(&app, &v, "movie", &pvideo::make_ref("friend-1", 72), true).await.is_err());
            // Saison entière sur une copie Plex : la saison de même numéro, pas la série.
            plex_season_mark(&app, "home-1", 900, 2, true).await.unwrap();
            assert!(fake.asked("/:/scrobble").iter().any(|p| p.ends_with("key=902")));
            plex_season_mark(&app, "home-1", 900, 7, true).await.unwrap();
            assert_eq!(fake.asked("/:/scrobble").len(), 2);
        });
    }

    #[test]
    fn journal_hors_ligne_respecte_un_etat_plus_recent() {
        tauri::async_runtime::block_on(journal_hors_ligne_respecte_un_etat_plus_recent_run());
    }
    async fn journal_hors_ligne_respecte_un_etat_plus_recent_run() {
        use crate::rules::Replay;
        let fake = Fake::start(route);
        let app = app_with(&fake.uri);
        let at = "2026-12-28T12:00:00Z";
        // 70 : vu sur le serveur après la lecture hors ligne → on n'envoie rien.
        assert_eq!(plex_replay(&app, "home-1", 70, 300_000, false, at).await, Ok(Replay::Skip));
        assert!(fake.asked("/:/timeline").is_empty() && fake.asked("/:/scrobble").is_empty());
        // 71 : état du serveur plus ancien → la position part. 72 : jamais lu → vu.
        assert_eq!(plex_replay(&app, "home-1", 71, 300_000, false, at).await, Ok(Replay::Position));
        assert_eq!(plex_replay(&app, "home-1", 72, 0, true, at).await, Ok(Replay::Seen));
        assert!(fake.asked("/:/timeline")[0].contains("ratingKey=71"));
        assert!(fake.asked("/:/scrobble")[0].ends_with("key=72"));
        // Serveur qui ne connaît pas le titre : erreur, l'état reste au journal.
        assert!(plex_replay(&app, "home-1", 99, 1, false, at).await.is_err());
    }

    #[test]
    fn picks_tracks_by_rank_then_language() {
        let t = |id: i64, kind: &str, lang: &str, external: bool| PlayerTrack { id, kind: kind.into(), lang: lang.into(), external, ..Default::default() };
        let tracks = [t(1, "video", "", false), t(1, "audio", "fre", false), t(2, "audio", "eng", false), t(1, "subtitle", "fre", false), t(3, "subtitle", "eng", true), t(2, "subtitle", "eng", false)];
        let pick = |n: Option<usize>, lang: &str| TrackPick { off: false, n, lang: lang.into() };
        assert_eq!(pick_track(&tracks, "audio", &pick(Some(2), "en")), Some(Some(2)));
        // Les fichiers séparés viennent après les pistes du fichier.
        assert_eq!(pick_track(&tracks, "subtitle", &pick(Some(3), "en")), Some(Some(3)));
        // Le rang ne correspond pas à la langue attendue : la langue décide.
        assert_eq!(pick_track(&tracks, "audio", &pick(Some(1), "en")), Some(Some(2)));
        assert_eq!(pick_track(&tracks, "audio", &pick(None, "fr")), Some(Some(1)));
        // Pas encore dans la liste (fichier séparé en cours d'ajout), langue absente : on attend.
        assert_eq!(pick_track(&tracks, "subtitle", &pick(Some(4), "")), None);
        assert_eq!(pick_track(&tracks, "audio", &pick(None, "ja")), None);
        assert_eq!(pick_track(&tracks, "subtitle", &TrackPick { off: true, ..Default::default() }), Some(None));
        let mut picks = (Some(pick(Some(2), "en")), Some(pick(Some(4), "")));
        assert_eq!(apply_picks(&mut picks, &tracks), [Command::Audio(Some(2))]);
        assert_eq!(picks, (None, Some(pick(Some(4), ""))));
    }

    #[test]
    fn decorates_gregoarr_items_at_any_depth() {
        let mut v = json!({ "type": "show", "id": 7, "title": "Les Quais", "seasons": [{ "number": 1, "episodes": [
            { "type": "episode", "id": 71, "show": { "id": 7, "title": "Les Quais" } }, { "type": "episode", "id": 0 }] }],
            "next": { "type": "episode", "id": 72 }, "media": { "id": 3 } });
        decorate(&mut v, "ss-1a", "Maison");
        assert_eq!(v["ref"].as_str(), Some("g~ss-1a~7"));
        assert_eq!((v["src"]["kind"].as_str(), v["src"]["home"].as_bool(), v["src"]["name"].as_str()), (Some("gregoarr"), Some(true), Some("Maison")));
        let ep = &v["seasons"][0]["episodes"][0];
        assert_eq!((ep["ref"].as_str(), ep["show"]["ref"].as_str()), (Some("g~ss-1a~71"), Some("g~ss-1a~7")));
        assert_eq!(v["next"]["ref"].as_str(), Some("g~ss-1a~72"));
        // Sans identifiant, ou sans type : rien n'est ajouté.
        assert!(v["seasons"][0]["episodes"][1].get("ref").is_none() && v["media"].get("ref").is_none());
    }

    #[test]
    fn timeline_is_reported_every_ten_seconds_and_on_pause() {
        let mut l = PlexLive { machine: "abc123".into(), rk: 812, duration_ms: 6_720_000, episode: None, last: None, paused: false };
        let at = |ms: u64, paused: bool| PlayerState { position_ms: ms, paused, ..Default::default() };
        // Rien tant que la lecture n'a pas commencé.
        assert!(l.tick(&at(0, false)).is_none());
        let (m, p) = l.tick(&at(5_000, false)).unwrap();
        assert_eq!(m, "abc123");
        assert!(p.contains("state=playing&time=5000&duration=6720000"));
        // Moins de dix secondes après : rien ; mais une pause est signalée tout de suite.
        assert!(l.tick(&at(6_000, false)).is_none());
        assert!(l.tick(&at(6_500, true)).unwrap().1.contains("state=paused&time=6500"));
        assert!(l.tick(&at(6_500, true)).is_none());
    }
}

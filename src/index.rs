//! Index local (optionnel, désactivé par défaut) de la bibliothèque commune.
//!
//! Sur demande explicite de l'utilisateur (Réglages › Bibliothèque commune ›
//! Index local), Larsen recopie dans un fichier SQLite les MÉTADONNÉES des
//! bibliothèques choisies — titres, artistes, albums, identifiants, chemins de
//! pochettes, durées — jamais l'audio. Il sert à parcourir toutes les
//! bibliothèques comme une seule (Albums / Artistes de A à Z).
//!
//! Rien n'est créé tant que l'option est coupée ; « Supprimer l'index » efface
//! le fichier. La synchronisation est lancée à la main (ou au démarrage si
//! l'utilisateur l'a demandé), pagine `/library/sections/{id}/all`, reste
//! douce avec les serveurs des amis (2 requêtes à la fois au plus par serveur,
//! une bibliothèque à la fois par serveur), peut être annulée, et passe les
//! serveurs hors ligne en le signalant.
//!
//! Sources Subsonic (identifiants « ss-… ») : getArtists, puis getAlbumList2 (ordre
//! alphabétique, par pages de 500), puis getAlbum pour les titres (2 requêtes à la fois),
//! convertis en objets façon Plex (subsonic.rs). Dédoublonnage entre sources : GUID Plex,
//! sinon identifiant MusicBrainz quand les deux en ont un, sinon artiste / album / titre
//! normalisés (± 2 s de durée pour un titre) — voir `link_sources`.

use crate::App;
use futures::future::join_all;
use reqwest::Method;
use larsen_index::matching::{approx, Query};
use larsen_index::search::{groups, Found, Limits, Music};
use larsen_index::{init, link_sources, upsert, Shape};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};

const FILE: &str = "onde-index.sqlite";
const PAGE: usize = 200;

#[derive(Default)]
pub struct Index {
    db: Mutex<Option<Connection>>,
    running: AtomicBool,
    cancel: AtomicBool,
    progress: Mutex<Vec<SrvProgress>>,
    /// Index musical en mémoire, pour la recherche. Relu après chaque synchronisation.
    music: Mutex<Option<Arc<Music>>>,
    /// Recherche en cours de chaque champ de recherche : la suivante l'abandonne.
    stops: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

#[derive(Clone, Serialize, Default)]
pub struct SrvProgress {
    pub machine_id: String,
    pub name: String,
    /// « attente » | « artistes » | « albums » | « titres » | « ok » | « erreur » | « annulé »
    pub phase: String,
    pub done: u64,
    pub total: u64,
    pub error: String,
}

#[derive(Deserialize, Clone)]
pub struct LibReq {
    pub machine_id: String,
    pub key: String,
    pub title: String,
    pub name: String,
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn path(h: &AppHandle) -> Result<PathBuf, String> {
    Ok(h.path().app_data_dir().map_err(|e| e.to_string())?.join(FILE))
}

fn s(v: &Value, k: &str) -> String {
    match &v[k] {
        Value::String(x) => x.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}
fn n(v: &Value, k: &str) -> i64 {
    match &v[k] {
        Value::Number(x) => x.as_i64().unwrap_or(0),
        Value::String(x) => x.parse().unwrap_or(0),
        _ => 0,
    }
}

/// Index écrit avec une règle plus ancienne : ses clés ne sont plus comparables aux nouvelles.
/// La prochaine synchronisation relit donc tout (pas d'incrémental), une seule fois.
fn adopt_rule(c: &Connection) -> rusqlite::Result<()> {
    // La date effacée suffit : une bibliothèque ne la retrouve qu'après une synchro complète réussie.
    if larsen_index::rule_version(c) < larsen_index::RULE_VERSION {
        c.execute("UPDATE libraries SET synced_at=NULL", [])?;
        larsen_index::set_rule_version(c)?;
    }
    Ok(())
}

impl Index {
    /// Ouvre (et crée au besoin) la base. Appelé seulement quand l'utilisateur a activé l'index.
    fn with<T>(&self, h: &AppHandle, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T, String> {
        let mut g = self.db.lock().unwrap();
        if g.is_none() {
            let p = path(h)?;
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            let c = Connection::open(&p).map_err(|e| e.to_string())?;
            init(&c).map_err(|e| e.to_string())?;
            adopt_rule(&c).map_err(|e| e.to_string())?;
            *g = Some(c);
        }
        f(g.as_ref().unwrap()).map_err(|e| e.to_string())
    }
    /// L'index musical en mémoire (vide tant que le fichier n'existe pas).
    fn music(&self, h: &AppHandle) -> Result<Arc<Music>, String> {
        if let Some(m) = self.music.lock().unwrap().clone() {
            return Ok(m);
        }
        let m = Arc::new(self.read(h, Music::load)?);
        *self.music.lock().unwrap() = Some(m.clone());
        Ok(m)
    }
    /// Lecture seule : ne crée jamais le fichier.
    fn read<T: Default>(&self, h: &AppHandle, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T, String> {
        if self.db.lock().unwrap().is_none() && !path(h)?.exists() {
            return Ok(T::default());
        }
        self.with(h, f)
    }
}

fn enabled(app: &App) -> bool {
    let m = app.snapshot().multi;
    m.enabled && m.index
}

/* ───────────────────────── Synchronisation ───────────────────────── */

struct Kind {
    ty: u8,
    table: &'static str,
    phase: &'static str,
}
const KINDS: [Kind; 3] = [
    Kind { ty: 8, table: "artists", phase: "artistes" },
    Kind { ty: 9, table: "albums", phase: "albums" },
    Kind { ty: 10, table: "tracks", phase: "titres" },
];

fn emit(h: &AppHandle, ix: &Index) {
    let p = ix.progress.lock().unwrap().clone();
    let _ = h.emit("onde://index", json!({ "running": ix.running.load(Ordering::SeqCst), "progress": p }));
}
fn set_prog(h: &AppHandle, ix: &Index, mid: &str, f: impl FnOnce(&mut SrvProgress)) {
    if let Some(p) = ix.progress.lock().unwrap().iter_mut().find(|p| p.machine_id == mid) {
        f(p);
    }
    emit(h, ix);
}

/// Une page, avec un nouvel essai (le serveur d'un ami peut être lent ou passer par relais).
async fn page(h: &AppHandle, mid: &str, path: &str) -> Result<Value, String> {
    let app = h.state::<App>();
    match crate::multi::send_on(&app, mid, Method::GET, path).await {
        Ok(v) => Ok(v),
        Err(_) => {
            tokio_sleep(1500).await;
            crate::multi::send_on(&app, mid, Method::GET, path).await
        }
    }
}
async fn tokio_sleep(ms: u64) {
    let (tx, rx) = futures::channel::oneshot::channel::<()>();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        let _ = tx.send(());
    });
    let _ = rx.await;
}

/// Requête Subsonic avec un nouvel essai (serveur lent).
async fn sub_page(h: &AppHandle, mid: &str, endpoint: &str, params: &[(String, String)]) -> Result<Value, String> {
    let app = h.state::<App>();
    match crate::subsonic::get(&app, mid, endpoint, params).await {
        Ok(v) => Ok(v),
        Err(_) => {
            tokio_sleep(1500).await;
            crate::subsonic::get(&app, mid, endpoint, params).await
        }
    }
}

/// Synchronisation d'une source Subsonic (toujours complète : l'API n'a pas de « modifié depuis »).
async fn sync_sub(h: &AppHandle, lib: &LibReq) -> Result<(), String> {
    use crate::subsonic::{album_to_plex, artist_to_plex, song_to_plex};
    let ix = h.state::<Index>();
    let id = format!("{}/{}", lib.machine_id, lib.key);
    let mid = lib.machine_id.as_str();
    ix.with(h, |c| {
        c.execute(
            "INSERT INTO libraries(id, machine_id, key, title) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET title=excluded.title",
            params![id, mid, lib.key, lib.title],
        )?;
        c.execute("INSERT OR REPLACE INTO servers VALUES(?1,?2)", params![mid, lib.name])
    })?;
    let started = now();
    let gen = started;
    let folder: Vec<(String, String)> = if lib.key == "all" || lib.key.is_empty() { vec![] } else { vec![("musicFolderId".into(), lib.key.clone())] };
    let cancelled = || ix.cancel.load(Ordering::SeqCst);
    // Artistes
    set_prog(h, &ix, mid, |p| { p.phase = "artistes".into(); p.done = 0; p.total = 0; });
    let v = sub_page(h, mid, "getArtists", &folder).await?;
    let artists: Vec<Value> = v["artists"]["index"].as_array().into_iter().flatten()
        .flat_map(|i| i["artist"].as_array().cloned().unwrap_or_default()).collect();
    let n_albums: u64 = artists.iter().map(|a| n(a, "albumCount").max(0) as u64).sum();
    let list: Vec<Value> = artists.iter().map(|a| artist_to_plex(a, mid)).collect();
    ix.with(h, |c| upsert(c, "artists", &id, mid, gen, &list))?;
    set_prog(h, &ix, mid, |p| { p.done = list.len() as u64; p.total = list.len() as u64; });
    // Albums (ordre alphabétique, pages de 500)
    set_prog(h, &ix, mid, |p| { p.phase = "albums".into(); p.done = 0; p.total = n_albums; });
    const SUB_PAGE: usize = 500;
    let mut albums: Vec<(String, u64)> = Vec::new();
    let mut offset = 0usize;
    loop {
        if cancelled() {
            return Err("annulé".into());
        }
        let mut p = folder.clone();
        p.extend([("type".into(), "alphabeticalByName".into()), ("size".into(), SUB_PAGE.to_string()), ("offset".into(), offset.to_string())]);
        let v = sub_page(h, mid, "getAlbumList2", &p).await?;
        let page = v["albumList2"]["album"].as_array().cloned().unwrap_or_default();
        albums.extend(page.iter().map(|a| (s(a, "id"), n(a, "songCount").max(0) as u64)));
        let list: Vec<Value> = page.iter().map(|a| album_to_plex(a, mid)).collect();
        ix.with(h, |c| upsert(c, "albums", &id, mid, gen, &list))?;
        set_prog(h, &ix, mid, |p| { p.done += list.len() as u64; p.total = p.total.max(p.done); });
        if page.len() < SUB_PAGE {
            break;
        }
        offset += SUB_PAGE;
    }
    // Titres : getAlbum, deux albums à la fois
    let total_tracks: u64 = albums.iter().map(|a| a.1).sum();
    set_prog(h, &ix, mid, |p| { p.phase = "titres".into(); p.done = 0; p.total = total_tracks; });
    for pair in albums.chunks(2) {
        if cancelled() {
            return Err("annulé".into());
        }
        let got = join_all(pair.iter().map(|(aid, _)| async move {
            let p = [("id".to_string(), aid.clone())];
            sub_page(h, mid, "getAlbum", &p).await
        }))
        .await;
        let mut list = Vec::new();
        for r in got {
            let v = r?;
            list.extend(v["album"]["song"].as_array().into_iter().flatten().map(|t| song_to_plex(t, mid)));
        }
        ix.with(h, |c| upsert(c, "tracks", &id, mid, gen, &list))?;
        set_prog(h, &ix, mid, |p| { p.done += list.len() as u64; p.total = p.total.max(p.done); });
    }
    ix.with(h, |c| {
        for t in ["artists", "albums", "tracks"] {
            c.execute(&format!("DELETE FROM {t} WHERE lib=?1 AND gen<?2"), params![id, gen])?;
        }
        c.execute("UPDATE libraries SET synced_at=?2, error=NULL WHERE id=?1", params![id, started])
    })?;
    Ok(())
}

async fn sync_lib(h: &AppHandle, lib: &LibReq) -> Result<(), String> {
    if lib.machine_id.starts_with("ss-") {
        return sync_sub(h, lib).await;
    }
    let ix = h.state::<Index>();
    let id = format!("{}/{}", lib.machine_id, lib.key);
    let mid = lib.machine_id.as_str();
    let prev: Option<i64> = ix.with(h, |c| {
        c.execute(
            "INSERT INTO libraries(id, machine_id, key, title) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET title=excluded.title",
            params![id, mid, lib.key, lib.title],
        )?;
        c.execute("INSERT OR REPLACE INTO servers VALUES(?1,?2)", params![mid, lib.name])?;
        c.query_row("SELECT synced_at FROM libraries WHERE id=?1", params![id], |r| r.get::<_, Option<i64>>(0))
    })?;
    let started = now();
    let gen = started;
    for k in KINDS.iter() {
        // includeGuids=1 : identifiants MusicBrainz (rapprochement avec les sources Subsonic).
        let base = format!("/library/sections/{}/all?type={}&includeGuids=1", lib.key, k.ty);
        // Taille côté serveur (requête légère) : sert à la progression et à décider incrémental / complet.
        let head = page(h, mid, &format!("{base}&X-Plex-Container-Start=0&X-Plex-Container-Size=0")).await?;
        let total = n(&head["MediaContainer"], "totalSize").max(0) as u64;
        let local: i64 = ix.with(h, |c| c.query_row(&format!("SELECT COUNT(*) FROM {} WHERE lib=?1", k.table), params![id], |r| r.get(0)))?;
        set_prog(h, &ix, mid, |p| { p.phase = k.phase.into(); p.done = 0; p.total = total; });
        // Incrémental : seulement les éléments modifiés depuis la dernière synchro, si le compte n'a pas bougé
        // (sinon des éléments ont été supprimés côté serveur : on refait la liste complète).
        let incremental = prev.is_some() && local as u64 == total;
        let url = if incremental { format!("{base}&updatedAt>>={}", prev.unwrap() - 300) } else { base.clone() };
        let mut start = 0usize;
        loop {
            if ix.cancel.load(Ordering::SeqCst) {
                return Err("annulé".into());
            }
            // Deux pages à la fois au plus pour un même serveur.
            let urls = [start, start + PAGE].map(|st| format!("{url}&X-Plex-Container-Start={st}&X-Plex-Container-Size={PAGE}"));
            let got = join_all(urls.iter().map(|u| page(h, mid, u))).await;
            let mut n_got = 0usize;
            let mut end = false;
            for r in got {
                let v = r?;
                let list = v["MediaContainer"]["Metadata"].as_array().cloned().unwrap_or_default();
                n_got += list.len();
                if list.len() < PAGE {
                    end = true;
                }
                ix.with(h, |c| upsert(c, k.table, &id, mid, gen, &list))?;
            }
            start += 2 * PAGE;
            set_prog(h, &ix, mid, |p| p.done += n_got as u64);
            if end || n_got == 0 {
                break;
            }
        }
        if !incremental {
            ix.with(h, |c| c.execute(&format!("DELETE FROM {} WHERE lib=?1 AND gen<?2", k.table), params![id, gen]))?;
        }
    }
    ix.with(h, |c| c.execute("UPDATE libraries SET synced_at=?2, error=NULL WHERE id=?1", params![id, started]))?;
    Ok(())
}

async fn run(h: AppHandle, libs: Vec<LibReq>) {
    let ix = h.state::<Index>();
    let mut by: HashMap<String, Vec<LibReq>> = HashMap::new();
    for l in libs {
        by.entry(l.machine_id.clone()).or_default().push(l);
    }
    *ix.progress.lock().unwrap() = by
        .iter()
        .map(|(m, l)| SrvProgress { machine_id: m.clone(), name: l[0].name.clone(), phase: "attente".into(), ..Default::default() })
        .collect();
    emit(&h, &ix);
    // Serveurs en parallèle ; sur un même serveur, une bibliothèque après l'autre.
    let jobs = by.into_iter().map(|(mid, libs)| {
        let h = h.clone();
        async move {
            let ix = h.state::<Index>();
            for l in &libs {
                if let Err(e) = sync_lib(&h, l).await {
                    let cancelled = e == "annulé";
                    let _ = ix.with(&h, |c| c.execute("UPDATE libraries SET error=?2 WHERE id=?1", params![format!("{}/{}", l.machine_id, l.key), e]));
                    set_prog(&h, &ix, &mid, |p| {
                        p.phase = if cancelled { "annulé" } else { "erreur" }.into();
                        p.error = if cancelled { String::new() } else { e.clone() };
                    });
                    return;
                }
            }
            set_prog(&h, &ix, &mid, |p| { p.phase = "ok".into(); p.done = p.total; });
        }
    });
    join_all(jobs).await;
    let _ = ix.with(&h, link_sources);
    *ix.music.lock().unwrap() = None;
    // Synchro annulée : la date de dernière synchro reste celle de la précédente synchro complète.
    if !ix.cancel.load(Ordering::SeqCst) {
        let _ = ix.with(&h, |c| c.execute("INSERT OR REPLACE INTO meta VALUES('last_sync', ?1)", params![now().to_string()]));
    }
    ix.running.store(false, Ordering::SeqCst);
    emit(&h, &ix);
}

/* ───────────────────────── Commandes ───────────────────────── */

#[derive(Serialize, Default)]
pub struct Status {
    pub enabled: bool,
    pub auto: bool,
    pub path: String,
    pub exists: bool,
    pub size_bytes: u64,
    pub albums: i64,
    pub artists: i64,
    pub tracks: i64,
    pub last_sync: Option<i64>,
    pub running: bool,
    pub progress: Vec<SrvProgress>,
    pub libraries: Vec<Value>,
}

#[tauri::command]
pub fn index_status(h: AppHandle, app: State<App>, ix: State<Index>) -> Result<Status, String> {
    let p = path(&h)?;
    let m = app.snapshot().multi;
    #[derive(Default)]
    struct Counts(i64, i64, i64, Option<i64>, Vec<Value>);
    let c = ix.read(&h, |c| {
        let q = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0));
        let last = c.query_row("SELECT v FROM meta WHERE k='last_sync'", [], |r| r.get::<_, String>(0)).ok().and_then(|v| v.parse().ok());
        let mut st = c.prepare("SELECT l.id, l.title, s.name, l.synced_at, l.error FROM libraries l LEFT JOIN servers s ON s.machine_id=l.machine_id")?;
        let libs = st
            .query_map([], |r| Ok(json!({ "id": r.get::<_, String>(0)?, "title": r.get::<_, Option<String>>(1)?, "server": r.get::<_, Option<String>>(2)?,
                "synced_at": r.get::<_, Option<i64>>(3)?, "error": r.get::<_, Option<String>>(4)? })))?
            .filter_map(Result::ok)
            .collect();
        Ok(Counts(q("SELECT COUNT(DISTINCT dkey) FROM albums")?, q("SELECT COUNT(DISTINCT dkey) FROM artists")?, q("SELECT COUNT(*) FROM tracks")?, last, libs))
    })?;
    Ok(Status {
        enabled: m.enabled && m.index,
        auto: m.index_auto,
        path: p.to_string_lossy().into_owned(),
        exists: p.exists(),
        size_bytes: std::fs::metadata(&p).map(|x| x.len()).unwrap_or(0),
        albums: c.0,
        artists: c.1,
        tracks: c.2,
        last_sync: c.3,
        running: ix.running.load(Ordering::SeqCst),
        progress: ix.progress.lock().unwrap().clone(),
        libraries: c.4,
    })
}

/// Lance une synchronisation (retour immédiat ; progression par l'événement « onde://index »).
#[tauri::command]
pub fn index_sync(libs: Vec<LibReq>, h: AppHandle, ix: State<Index>) -> Result<(), String> {
    // L'index est tenu pour tout le monde : la recherche y puise. Parcourir les bibliothèques par
    // l'index (index_query) reste, lui, un réglage.
    if ix.running.swap(true, Ordering::SeqCst) {
        return Err("Synchronisation déjà en cours.".into());
    }
    ix.cancel.store(false, Ordering::SeqCst);
    // Bibliothèques décochées depuis : retirées de l'index.
    let keep: Vec<String> = libs.iter().map(|l| format!("{}/{}", l.machine_id, l.key)).collect();
    let keep_json = serde_json::to_string(&keep).unwrap_or_else(|_| "[]".into());
    ix.with(&h, |c| {
        for t in ["artists", "albums", "tracks", "libraries"] {
            let col = if t == "libraries" { "id" } else { "lib" };
            c.execute(&format!("DELETE FROM {t} WHERE {col} NOT IN (SELECT value FROM json_each(?1))"), params![keep_json])?;
        }
        Ok(())
    })?;
    tauri::async_runtime::spawn(run(h.clone(), libs));
    Ok(())
}

#[tauri::command]
pub fn index_cancel(ix: State<Index>) {
    ix.cancel.store(true, Ordering::SeqCst);
}

/// Supprime le fichier de l'index (et coupe toute synchro en cours).
#[tauri::command]
pub fn index_delete(h: AppHandle, ix: State<Index>) -> Result<(), String> {
    if ix.running.load(Ordering::SeqCst) {
        return Err("Annule d'abord la synchronisation en cours.".into());
    }
    *ix.db.lock().unwrap() = None;
    *ix.music.lock().unwrap() = None;
    ix.progress.lock().unwrap().clear();
    let p = path(&h)?;
    for f in [p.clone(), p.with_extension("sqlite-journal")] {
        if f.exists() {
            std::fs::remove_file(&f).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Recherche dans l'index (règle commune, fautes de frappe tolérées), sans appel aux serveurs.
/// `chan` nomme le champ de recherche : sa recherche précédente, encore en cours, est abandonnée
/// (vide : recherche indépendante, jamais abandonnée).
/// Rend `null` si la recherche est abandonnée, vide, ou si l'index n'a encore rien.
#[tauri::command(async)]
pub fn index_search(q: String, libs: Vec<String>, chan: String, h: AppHandle, ix: State<Index>) -> Result<Value, String> {
    let stop = Arc::new(AtomicBool::new(false));
    if !chan.is_empty() {
        if let Some(old) = ix.stops.lock().unwrap().insert(chan, stop.clone()) {
            old.store(true, Ordering::SeqCst);
        }
    }
    let query = Query::new(&q);
    if query.is_empty() {
        return Ok(Value::Null);
    }
    let music = ix.music(&h)?;
    if music.is_empty() {
        return Ok(Value::Null);
    }
    let Some(found) = music.search(&query, &libs, Limits::default(), &stop) else {
        return Ok(Value::Null);
    };
    ix.read(&h, |c| found_json(c, &found, &libs))
}

/// Les groupes trouvés, avec leurs copies : `{ artists, albums, tracks }`, chacun une liste de
/// `{ score, approx, copies }` dans l'ordre de pertinence.
fn found_json(c: &Connection, found: &larsen_index::search::MusicFound, libs: &[String]) -> rusqlite::Result<Value> {
    let list = |kind: &str, f: &[Found]| -> rusqlite::Result<Value> {
        let rows = groups(c, kind, f, libs, Shape::Plex)?;
        Ok(f.iter().zip(rows).filter(|(_, g)| !g.is_empty()).map(|(f, g)| json!({ "score": f.score, "approx": approx(f.score), "copies": g })).collect())
    };
    Ok(json!({ "artists": list("artists", &found.artists)?, "albums": list("albums", &found.albums)?, "tracks": list("tracks", &found.tracks)? }))
}

/// Page fusionnée (dédoublonnée par GUID) d'albums ou d'artistes des bibliothèques données.
#[tauri::command]
pub fn index_query(kind: String, sort: String, start: i64, size: i64, libs: Vec<String>, h: AppHandle, app: State<App>, ix: State<Index>) -> Result<Value, String> {
    if !enabled(&app) {
        return Err("L'index local est désactivé.".into());
    }
    ix.read(&h, |c| larsen_index::query(c, &kind, &sort, start, size, &libs, Shape::Plex))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_index_is_fully_resynced_once() {
        let c = Connection::open_in_memory().unwrap();
        init(&c).unwrap();
        c.execute("INSERT INTO libraries(id, machine_id, key, title, synced_at) VALUES('abc/3','abc','3','Musique',1700000000)", []).unwrap();
        let synced = |c: &Connection| c.query_row("SELECT synced_at FROM libraries WHERE id='abc/3'", [], |r| r.get::<_, Option<i64>>(0)).unwrap();
        // Index d'une version précédente : la date de synchro est effacée, la prochaine relit tout.
        adopt_rule(&c).unwrap();
        assert_eq!(synced(&c), None);
        // Une fois la règle adoptée, les synchros suivantes redeviennent incrémentales.
        c.execute("UPDATE libraries SET synced_at=1800000000", []).unwrap();
        adopt_rule(&c).unwrap();
        assert_eq!(synced(&c), Some(1_800_000_000));
    }
    /// Recherche dans l'index : fautes de frappe, mot incomplet, abandon.
    #[test]
    fn recherche_tolerante_dans_l_index() {
        let c = Connection::open_in_memory().unwrap();
        init(&c).unwrap();
        let libs = vec!["abc/3".to_string()];
        let artist = |rk: &str, t: &str| json!({ "ratingKey": rk, "guid": format!("plex://artist/{rk}"), "title": t });
        upsert(&c, "artists", "abc/3", "abc", 1, &[artist("1", "Radiohead"), artist("2", "Ben PLG"), artist("3", "Queen"), artist("4", "Radio Elvis")]).unwrap();
        let track = |rk: &str, t: &str, al: &str, ar: &str| json!({ "ratingKey": rk, "guid": format!("plex://track/{rk}"), "title": t, "parentTitle": al, "grandparentTitle": ar, "duration": 200000 });
        upsert(&c, "tracks", "abc/3", "abc", 1, &[track("10", "Bohemian Rhapsody", "A Night at the Opera", "Queen"), track("11", "Creep", "Pablo Honey", "Radiohead"),
            track("12", "Øresund", "Nord", "Ben PLG")]).unwrap();
        link_sources(&c).unwrap();
        let music = Music::load(&c).unwrap();
        let go = AtomicBool::new(false);
        let find = |q: &str| found_json(&c, &music.search(&Query::new(q), &libs, Limits::default(), &go).unwrap(), &libs).unwrap();
        let titles = |v: &Value, k: &str| v[k].as_array().unwrap().iter().map(|g| g["copies"][0]["title"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let r = find("radiohaed");
        assert_eq!(titles(&r, "artists"), ["Radiohead"], "{r}");
        assert_eq!(r["artists"][0]["approx"], true);
        // Les titres de l'artiste répondent aussi (champ artiste).
        assert_eq!(titles(&r, "tracks"), ["Creep"]);
        assert_eq!(titles(&find("bohemain rapsody"), "tracks"), ["Bohemian Rhapsody"]);
        assert_eq!(titles(&find("oresund"), "tracks"), ["Øresund"]);
        assert_eq!(titles(&find("ben plg"), "artists"), ["Ben PLG"]);
        // Sans faute : pas marqué approché.
        assert_eq!(find("queen")["artists"][0]["approx"], false);
        // Autre bibliothèque : rien. Recherche abandonnée : rien non plus.
        assert!(music.search(&Query::new("queen"), &["zzz/1".to_string()], Limits::default(), &go).unwrap().artists.is_empty());
        assert!(music.search(&Query::new("queen"), &libs, Limits::default(), &AtomicBool::new(true)).is_none());
    }
    /// Plex + Subsonic : rapprochement par MusicBrainz, sinon par texte (pas si les MBID diffèrent).
    #[test]
    fn merge_subsonic() {
        use crate::subsonic::{album_to_plex, song_to_plex};
        let c = Connection::open_in_memory().unwrap();
        init(&c).unwrap();
        let plex = |rk: &str, guid: &str, t: &str, mb: Option<&str>| {
            let mut v = json!({ "ratingKey": rk, "guid": guid, "title": t, "parentTitle": "Daft Punk", "year": 2001 });
            if let Some(m) = mb { v["Guid"] = json!([{ "id": format!("mbid://{m}") }]); }
            v
        };
        upsert(&c, "albums", "abc/3", "abc", 1, &[plex("1", "plex://album/a", "Discovery", Some("mb-disc")), plex("2", "plex://album/b", "Homework", None),
            plex("3", "plex://album/c", "Alive", Some("mb-alive-1997"))]).unwrap();
        let ss = |id: &str, name: &str, mb: Option<&str>| {
            let mut a = json!({ "id": id, "name": name, "artist": "Daft Punk", "artistId": "ar-1", "songCount": 10 });
            if let Some(m) = mb { a["musicBrainzId"] = json!(m); }
            album_to_plex(&a, "ss-x")
        };
        // Discovery : même MBID (titre différent) ; Homework : texte ; Alive : MBID différents → pas de fusion ; Random : seul.
        upsert(&c, "albums", "ss-x/all", "ss-x", 1, &[ss("al-1", "Discovery (Remaster)", Some("mb-disc")), ss("al-2", "Homework", Some("mb-home")),
            ss("al-3", "Alive", Some("mb-alive-2007")), ss("al-4", "Random Access Memories", None)]).unwrap();
        link_sources(&c).unwrap();
        let v = larsen_index::query(&c, "albums", "titleSort", 0, 50, &["abc/3".into(), "ss-x/all".into()], Shape::Plex).unwrap();
        assert_eq!(v["total"], 5, "{v}");
        let group = |t: &str| v["items"].as_array().unwrap().iter().find(|g| g.as_array().unwrap().iter().any(|x| x["title"] == t)).unwrap().as_array().unwrap().len();
        assert_eq!(group("Discovery"), 2);
        assert_eq!(group("Homework"), 2);
        assert_eq!(group("Random Access Memories"), 1);
        assert_eq!(v["items"].as_array().unwrap().iter().filter(|g| g[0]["title"] == "Alive").count(), 2);
        // Titres : ± 2 s
        let pt = |rk: &str, d: i64| json!({ "ratingKey": rk, "guid": format!("plex://track/{rk}"), "title": "One More Time", "parentTitle": "Discovery", "grandparentTitle": "Daft Punk", "duration": d });
        upsert(&c, "tracks", "abc/3", "abc", 1, &[pt("10", 320000)]).unwrap();
        let st = |id: &str, d: i64| song_to_plex(&json!({ "id": id, "title": "One More Time", "album": "Discovery", "artist": "Daft Punk", "duration": d }), "ss-x");
        upsert(&c, "tracks", "ss-x/all", "ss-x", 1, &[st("t1", 321), st("t2", 330)]).unwrap();
        link_sources(&c).unwrap();
        let t = larsen_index::query(&c, "tracks", "titleSort", 0, 50, &["abc/3".into(), "ss-x/all".into()], Shape::Plex).unwrap();
        assert_eq!(t["total"], 2, "{t}");
    }

    /// Ordre de grandeur de la taille du fichier (volumes de la maquette : 1 480 albums, 174 artistes, ~12 000 titres).
    /// cargo test --release index::tests::size_estimate -- --ignored --nocapture
    #[test]
    #[ignore]
    fn size_estimate() {
        let p = std::env::temp_dir().join("onde-index-size-test.sqlite");
        let _ = std::fs::remove_file(&p);
        let c = Connection::open(&p).unwrap();
        init(&c).unwrap();
        let ar: Vec<Value> = (0..174).map(|i| json!({ "ratingKey": i.to_string(), "guid": format!("plex://artist/{i}"), "title": format!("Artiste numéro {i}"), "thumb": format!("/library/metadata/{i}/thumb/1700000000"), "addedAt": 1700000000 })).collect();
        let al: Vec<Value> = (0..1480).map(|i| json!({ "ratingKey": (20000 + i).to_string(), "guid": format!("plex://album/5d07bbfc403c6402904a{i:04}"), "title": format!("Un titre d'album {i}"), "parentTitle": format!("Artiste numéro {}", i % 174), "parentRatingKey": (i % 174).to_string(), "year": 1999, "leafCount": 9, "thumb": format!("/library/metadata/{}/thumb/1700000000", 20000 + i), "addedAt": 1700000000 })).collect();
        let tr: Vec<Value> = (0..12113).map(|i| json!({ "ratingKey": (2000000 + i).to_string(), "guid": format!("plex://track/5d07bbfc403c6402904b{i:05}"), "title": format!("Titre {i}"), "parentTitle": "Un titre d'album", "grandparentTitle": "Artiste", "parentRatingKey": "20000", "grandparentRatingKey": "1", "duration": 215000, "index": 3, "parentThumb": "/library/metadata/20000/thumb/1700000000", "Media": [{ "audioCodec": "flac", "bitrate": 950, "Part": [{ "key": format!("/library/parts/{i}/1700000000/file.flac") }] }] })).collect();
        upsert(&c, "artists", "abc/3", "abc", 1, &ar).unwrap();
        upsert(&c, "albums", "abc/3", "abc", 1, &al).unwrap();
        upsert(&c, "tracks", "abc/3", "abc", 1, &tr).unwrap();
        drop(c);
        println!("TAILLE {} octets", std::fs::metadata(&p).unwrap().len());
        let _ = std::fs::remove_file(&p);
    }
}

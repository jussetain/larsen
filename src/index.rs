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

use crate::App;
use futures::future::join_all;
use reqwest::Method;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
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

/// Clé de tri : minuscules, sans accents courants.
fn fold(s: &str) -> String {
    s.chars()
        .flat_map(|c| c.to_lowercase())
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
            'ç' | 'č' => 'c',
            'è' | 'é' | 'ê' | 'ë' | 'ē' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' => 'u',
            'ý' | 'ÿ' => 'y',
            'œ' => 'o',
            'æ' => 'a',
            other => other,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn letter(sort_key: &str) -> String {
    match sort_key.chars().next() {
        Some(c) if c.is_ascii_lowercase() => c.to_ascii_uppercase().to_string(),
        _ => "#".into(),
    }
}
fn plex_guid(v: &Value) -> Option<String> {
    v["guid"].as_str().filter(|g| g.starts_with("plex://")).map(str::to_string)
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

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v TEXT);
CREATE TABLE IF NOT EXISTS servers(machine_id TEXT PRIMARY KEY, name TEXT);
CREATE TABLE IF NOT EXISTS libraries(id TEXT PRIMARY KEY, machine_id TEXT, key TEXT, title TEXT, synced_at INTEGER, error TEXT);
CREATE TABLE IF NOT EXISTS artists(lib TEXT, rk TEXT, machine_id TEXT, guid TEXT, title TEXT, title_sort TEXT, sort_key TEXT, letter TEXT,
  thumb TEXT, added_at INTEGER, updated_at INTEGER, dkey TEXT, gen INTEGER, PRIMARY KEY(lib, rk));
CREATE TABLE IF NOT EXISTS albums(lib TEXT, rk TEXT, machine_id TEXT, guid TEXT, title TEXT, title_sort TEXT, sort_key TEXT, letter TEXT,
  parent_rk TEXT, parent_title TEXT, artist_sort TEXT, year INTEGER, leaf_count INTEGER, thumb TEXT, added_at INTEGER, updated_at INTEGER,
  dkey TEXT, gen INTEGER, PRIMARY KEY(lib, rk));
CREATE TABLE IF NOT EXISTS tracks(lib TEXT, rk TEXT, machine_id TEXT, guid TEXT, title TEXT, sort_key TEXT, parent_rk TEXT, parent_title TEXT,
  gp_rk TEXT, gp_title TEXT, duration INTEGER, idx INTEGER, thumb TEXT, part_key TEXT, codec TEXT, bitrate INTEGER,
  added_at INTEGER, updated_at INTEGER, dkey TEXT, gen INTEGER, PRIMARY KEY(lib, rk));
CREATE INDEX IF NOT EXISTS albums_sort ON albums(sort_key);
CREATE INDEX IF NOT EXISTS albums_dkey ON albums(dkey);
CREATE INDEX IF NOT EXISTS artists_sort ON artists(sort_key);
CREATE INDEX IF NOT EXISTS artists_dkey ON artists(dkey);
";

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
            c.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
            *g = Some(c);
        }
        f(g.as_ref().unwrap()).map_err(|e| e.to_string())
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

fn upsert(c: &Connection, table: &str, lib: &str, mid: &str, gen: i64, list: &[Value]) -> rusqlite::Result<()> {
    let tx = c.unchecked_transaction()?;
    for v in list {
        let rk = s(v, "ratingKey");
        if rk.is_empty() {
            continue;
        }
        let title = s(v, "title");
        let ts = { let t = s(v, "titleSort"); if t.is_empty() { title.clone() } else { t } };
        let sk = fold(&ts);
        let guid = s(v, "guid");
        match table {
            "artists" => {
                let dkey = plex_guid(v).unwrap_or_else(|| format!("t:{}", fold(&title)));
                tx.execute(
                    "INSERT OR REPLACE INTO artists VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                    params![lib, rk, mid, guid, title, ts, sk, letter(&sk), s(v, "thumb"), n(v, "addedAt"), n(v, "updatedAt"), dkey, gen],
                )?;
            }
            "albums" => {
                let pt = s(v, "parentTitle");
                let dkey = plex_guid(v).unwrap_or_else(|| format!("t:{}|{}", fold(&pt), fold(&title)));
                tx.execute(
                    "INSERT OR REPLACE INTO albums VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
                    params![lib, rk, mid, guid, title, ts, sk, letter(&sk), s(v, "parentRatingKey"), pt, fold(&pt), n(v, "year"),
                        n(v, "leafCount"), s(v, "thumb"), n(v, "addedAt"), n(v, "updatedAt"), dkey, gen],
                )?;
            }
            _ => {
                let gp = s(v, "grandparentTitle");
                let dkey = plex_guid(v).unwrap_or_else(|| format!("t:{}|{}|{}", fold(&gp), fold(&s(v, "parentTitle")), fold(&title)));
                let m = &v["Media"][0];
                tx.execute(
                    "INSERT OR REPLACE INTO tracks VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)",
                    params![lib, rk, mid, guid, title, sk, s(v, "parentRatingKey"), s(v, "parentTitle"), s(v, "grandparentRatingKey"), gp,
                        n(v, "duration"), n(v, "index"), s(v, "parentThumb"), s(&m["Part"][0], "key"), s(m, "audioCodec"), n(m, "bitrate"),
                        n(v, "addedAt"), n(v, "updatedAt"), dkey, gen],
                )?;
            }
        }
    }
    tx.commit()
}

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

async fn sync_lib(h: &AppHandle, lib: &LibReq) -> Result<(), String> {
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
        let base = format!("/library/sections/{}/all?type={}", lib.key, k.ty);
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
pub fn index_sync(libs: Vec<LibReq>, h: AppHandle, app: State<App>, ix: State<Index>) -> Result<(), String> {
    if !enabled(&app) {
        return Err("L'index local est désactivé.".into());
    }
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
    ix.progress.lock().unwrap().clear();
    let p = path(&h)?;
    for f in [p.clone(), p.with_extension("sqlite-journal")] {
        if f.exists() {
            std::fs::remove_file(&f).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Page fusionnée (dédoublonnée par GUID) d'albums ou d'artistes des bibliothèques données.
#[tauri::command]
pub fn index_query(kind: String, sort: String, start: i64, size: i64, libs: Vec<String>, h: AppHandle, app: State<App>, ix: State<Index>) -> Result<Value, String> {
    if !enabled(&app) {
        return Err("L'index local est désactivé.".into());
    }
    let libs = serde_json::to_string(&libs).unwrap_or_else(|_| "[]".into());
    ix.read(&h, |c| query_db(c, &kind, &sort, start, size, &libs))
}

fn query_db(c: &Connection, kind: &str, sort: &str, start: i64, size: i64, libs: &str) -> rusqlite::Result<Value> {
    if kind == "tracks" {
        return query_tracks(c, sort, start, size, libs);
    }
    let albums = kind == "albums";
    let table = if albums { "albums" } else { "artists" };
    let order = match (albums, sort) {
        (true, "artist.titleSort,album.titleSort") => "ask, sk",
        (true, "year:desc") => "yr DESC, sk",
        (_, "addedAt:desc") => "ad DESC, sk",
        _ => "sk",
    };
    let alt = if albums {
        "json_object('srv',machine_id,'lib',lib,'ratingKey',rk,'guid',guid,'title',title,'titleSort',title_sort,'parentTitle',parent_title,'parentRatingKey',parent_rk,'year',year,'leafCount',leaf_count,'thumb',thumb,'addedAt',added_at)"
    } else {
        "json_object('srv',machine_id,'lib',lib,'ratingKey',rk,'guid',guid,'title',title,'titleSort',title_sort,'thumb',thumb,'addedAt',added_at)"
    };
    let extra = if albums { ", MIN(artist_sort) ask, MAX(year) yr" } else { "" };
    let w = "lib IN (SELECT value FROM json_each(?1))";
    let total: i64 = c.query_row(&format!("SELECT COUNT(DISTINCT dkey) FROM {table} WHERE {w}"), params![libs], |r| r.get(0))?;
    let sql = format!("SELECT json_group_array({alt}), MIN(sort_key) sk, MAX(added_at) ad{extra} FROM {table} WHERE {w} GROUP BY dkey ORDER BY {order} LIMIT ?2 OFFSET ?3");
    let mut st = c.prepare(&sql)?;
    let items: Vec<Value> = st
        .query_map(params![libs, size, start], |r| r.get::<_, String>(0))?
        .filter_map(Result::ok)
        .map(|j| serde_json::from_str(&j).unwrap_or(Value::Null))
        .collect();
    let mut letters = Vec::new();
    if order == "sk" {
        let mut st = c.prepare(&format!("SELECT l, COUNT(*) FROM (SELECT MIN(letter) l, MIN(sort_key) sk FROM {table} WHERE {w} GROUP BY dkey) GROUP BY l ORDER BY MIN(sk)"))?;
        letters = st.query_map(params![libs], |r| Ok(json!({ "l": r.get::<_, String>(0)?, "n": r.get::<_, i64>(1)? })))?.filter_map(Result::ok).collect();
    }
    Ok(json!({ "total": total, "items": items, "letters": letters }))
}

/// Page fusionnée de titres (dédoublonnés par GUID). Tris : titre, artiste, album, durée,
/// date d'ajout (chacun inversable avec « :desc ») et « random » pour la lecture aléatoire.
fn query_tracks(c: &Connection, sort: &str, start: i64, size: i64, libs: &str) -> rusqlite::Result<Value> {
    let first = sort.split(',').next().unwrap_or("");
    let desc = first.ends_with(":desc");
    let key = first.trim_end_matches(":desc");
    let dir = if desc { "DESC" } else { "ASC" };
    let order = match key {
        "random" => "random()".to_string(),
        "artist.titleSort" => format!("ark {dir}, alk {dir}, ix, sk"),
        "album.titleSort" => format!("alk {dir}, ix, sk"),
        "duration" => format!("dur {dir}, sk"),
        "addedAt" => format!("ad {dir}, sk"),
        _ => format!("sk {dir}"),
    };
    let alt = "json_object('srv',machine_id,'lib',lib,'ratingKey',rk,'guid',guid,'title',title,'parentRatingKey',parent_rk,'parentTitle',parent_title,\
        'grandparentRatingKey',gp_rk,'grandparentTitle',gp_title,'duration',duration,'index',idx,'parentThumb',thumb,'partKey',part_key,'codec',codec,'bitrate',bitrate,'addedAt',added_at)";
    let w = "lib IN (SELECT value FROM json_each(?1))";
    let total: i64 = c.query_row(&format!("SELECT COUNT(DISTINCT dkey) FROM tracks WHERE {w}"), params![libs], |r| r.get(0))?;
    let sql = format!(
        "SELECT json_group_array({alt}), MIN(sort_key) sk, MAX(added_at) ad, MIN(lower(gp_title)) ark, MIN(lower(parent_title)) alk, MIN(idx) ix, MAX(duration) dur \
         FROM tracks WHERE {w} GROUP BY dkey ORDER BY {order} LIMIT ?2 OFFSET ?3"
    );
    let mut st = c.prepare(&sql)?;
    let items: Vec<Value> = st
        .query_map(params![libs, size, start], |r| r.get::<_, String>(0))?
        .filter_map(Result::ok)
        .map(|j| serde_json::from_str(&j).unwrap_or(Value::Null))
        .collect();
    Ok(json!({ "total": total, "items": items, "letters": [] }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merge_and_query() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(SCHEMA).unwrap();
        let a = |rk: &str, guid: &str, t: &str| json!({ "ratingKey": rk, "guid": guid, "title": t, "parentTitle": "Daft Punk", "year": 2001, "addedAt": 5 });
        upsert(&c, "albums", "abc/3", "abc", 1, &[a("1", "plex://album/x", "Discovery"), a("2", "local://2", "Électrique")]).unwrap();
        upsert(&c, "albums", "lea/7", "lea", 1, &[a("9", "plex://album/x", "Discovery"), a("8", "local://8", "Zéro")]).unwrap();
        let v = query_db(&c, "albums", "titleSort", 0, 50, r#"["abc/3","lea/7"]"#).unwrap();
        assert_eq!(v["total"], 3);
        assert_eq!(v["items"][0][0]["title"], "Discovery");
        assert_eq!(v["items"][0].as_array().unwrap().len(), 2);
        assert_eq!(v["items"][1][0]["title"], "Électrique");
        assert_eq!(v["letters"][1]["l"], "E");
        let only = query_db(&c, "albums", "titleSort", 0, 50, r#"["lea/7"]"#).unwrap();
        assert_eq!(only["total"], 2);
    }

    /// Ordre de grandeur de la taille du fichier (volumes de la maquette : 1 480 albums, 174 artistes, ~12 000 titres).
    /// cargo test --release index::tests::size_estimate -- --ignored --nocapture
    #[test]
    #[ignore]
    fn size_estimate() {
        let p = std::env::temp_dir().join("onde-index-size-test.sqlite");
        let _ = std::fs::remove_file(&p);
        let c = Connection::open(&p).unwrap();
        c.execute_batch(SCHEMA).unwrap();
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

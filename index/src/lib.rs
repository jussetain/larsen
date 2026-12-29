//! Index local de la bibliothèque commune : base SQLite des MÉTADONNÉES (jamais l'audio) des
//! bibliothèques choisies, pour les parcourir toutes comme une seule (Albums / Artistes /
//! Titres de A à Z). Partagé par l'app de bureau (src/index.rs) et le cœur iOS (core/src/index.rs),
//! qui gardent chacun leur synchronisation (réseau propre à chaque app).
//!
//! Dédoublonnage entre sources : règle commune du module [`dedupe`] (la même que le bureau et le
//! cœur iOS). Chaque ligne garde son GUID, son MBID, sa clé texte et sa durée ; `link_sources`
//! calcule ensuite la clé de groupe `dkey` de toutes les lignes, après la synchronisation.
//!
//! Colonne `obj` : objet déjà converti par l'app (le cœur iOS y range son Album / Artist / Track
//! en JSON) ; vide pour le bureau, qui relit les colonnes.

use rusqlite::{params, Connection};
use serde_json::{json, Value};

pub use rusqlite;

pub mod dedupe;
pub mod matching;
pub mod rules;
pub mod search;
pub use dedupe::norm;

/// Clé de tri : la normalisation du dédoublonnage (`norm`), après avoir replié les lettres
/// que la NFD ne décompose pas (ø, œ, æ, ß, ł, đ) : « Øresund » se range sous O, pas sous #.
/// Les clés de dédoublonnage, elles, restent celles de `norm`.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            'ø' | 'Ø' => out.push('o'),
            'œ' | 'Œ' => out.push_str("oe"),
            'æ' | 'Æ' => out.push_str("ae"),
            'ß' | 'ẞ' => out.push_str("ss"),
            'ł' | 'Ł' => out.push('l'),
            'đ' | 'Đ' => out.push('d'),
            c => out.push(c),
        }
    }
    norm(&out)
}

/// Lettre de l'index alphabétique (« # » hors A–Z).
pub fn letter(sort_key: &str) -> String {
    match sort_key.chars().next() {
        Some(c) if c.is_ascii_lowercase() => c.to_ascii_uppercase().to_string(),
        _ => "#".into(),
    }
}

/// « 2023-01-02T03:04:05.123Z » (ou « +01:00 ») → secondes depuis 1970 (UTC) ; 0 si illisible.
pub fn iso_secs(t: &str) -> i64 {
    let b = t.as_bytes();
    let num = |a: usize, l: usize| -> Option<i64> { t.get(a..a + l)?.parse().ok() };
    let (Some(y), Some(mo), Some(d)) = (num(0, 4), num(5, 2), num(8, 2)) else { return 0 };
    let (h, mi, se) = if b.len() >= 19 { (num(11, 2).unwrap_or(0), num(14, 2).unwrap_or(0), num(17, 2).unwrap_or(0)) } else { (0, 0, 0) };
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let mut secs = days * 86400 + h * 3600 + mi * 60 + se;
    if let Some(r) = t.get(19..) {
        if let Some(i) = r.rfind(['+', '-']) {
            let off = &r[i + 1..];
            let oh: i64 = off.get(0..2).and_then(|x| x.parse().ok()).unwrap_or(0);
            let om: i64 = off.get(3..5).or_else(|| off.get(2..4)).and_then(|x| x.parse().ok()).unwrap_or(0);
            let sign = if r.as_bytes()[i] == b'+' { 1 } else { -1 };
            secs -= sign * (oh * 3600 + om * 60);
        }
    }
    secs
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

/// Une ligne de l'index (artiste, album ou titre ; les champs inutiles restent vides).
#[derive(Debug, Clone, Default)]
pub struct Row {
    pub rk: String,
    pub guid: String,
    pub mbid: Option<String>,
    pub title: String,
    /// Titre de tri (vide : le titre).
    pub title_sort: String,
    pub thumb: String,
    /// Titre : pochette de l'album (c'est elle que l'index garde).
    pub parent_thumb: String,
    pub added_at: i64,
    pub updated_at: i64,
    /// Album : artiste ; titre : album.
    pub parent_rk: String,
    pub parent_title: String,
    /// Titre : artiste de l'album.
    pub gp_rk: String,
    pub gp_title: String,
    /// Titre : artiste du titre, s'il diffère de celui de l'album (Plex : originalTitle).
    pub artist: String,
    pub year: i64,
    pub leaf_count: i64,
    pub duration: i64,
    pub idx: i64,
    pub part_key: String,
    pub codec: String,
    pub bitrate: i64,
    /// Objet converti par l'app (JSON), voir l'en-tête.
    pub obj: Option<String>,
}

impl Row {
    /// Élément au format Plex (`/library/sections/{id}/all`, includeGuids=1).
    pub fn from_plex(v: &Value) -> Row {
        let m = &v["Media"][0];
        let mbid = {
            let from = |g: &str| g.strip_prefix("mbid://").map(str::to_string).filter(|m| !m.is_empty());
            v["Guid"].as_array().and_then(|a| a.iter().find_map(|g| g["id"].as_str().and_then(from))).or_else(|| v["guid"].as_str().and_then(from))
        };
        Row {
            rk: s(v, "ratingKey"),
            guid: s(v, "guid"),
            mbid,
            title: s(v, "title"),
            title_sort: s(v, "titleSort"),
            thumb: s(v, "thumb"),
            parent_thumb: s(v, "parentThumb"),
            added_at: n(v, "addedAt"),
            updated_at: n(v, "updatedAt"),
            parent_rk: s(v, "parentRatingKey"),
            parent_title: s(v, "parentTitle"),
            gp_rk: s(v, "grandparentRatingKey"),
            gp_title: s(v, "grandparentTitle"),
            artist: s(v, "originalTitle"),
            year: n(v, "year"),
            leaf_count: n(v, "leafCount"),
            duration: n(v, "duration"),
            idx: n(v, "index"),
            part_key: s(&m["Part"][0], "key"),
            codec: s(m, "audioCodec"),
            bitrate: n(m, "bitrate"),
            obj: None,
        }
    }
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v TEXT);
CREATE TABLE IF NOT EXISTS servers(machine_id TEXT PRIMARY KEY, name TEXT);
CREATE TABLE IF NOT EXISTS libraries(id TEXT PRIMARY KEY, machine_id TEXT, key TEXT, title TEXT, synced_at INTEGER, error TEXT);
CREATE TABLE IF NOT EXISTS artists(lib TEXT, rk TEXT, machine_id TEXT, guid TEXT, title TEXT, title_sort TEXT, sort_key TEXT, letter TEXT,
  thumb TEXT, added_at INTEGER, updated_at INTEGER, dkey TEXT, gen INTEGER, mbid TEXT, tkey TEXT, PRIMARY KEY(lib, rk));
CREATE TABLE IF NOT EXISTS albums(lib TEXT, rk TEXT, machine_id TEXT, guid TEXT, title TEXT, title_sort TEXT, sort_key TEXT, letter TEXT,
  parent_rk TEXT, parent_title TEXT, artist_sort TEXT, year INTEGER, leaf_count INTEGER, thumb TEXT, added_at INTEGER, updated_at INTEGER,
  dkey TEXT, gen INTEGER, mbid TEXT, tkey TEXT, PRIMARY KEY(lib, rk));
CREATE TABLE IF NOT EXISTS tracks(lib TEXT, rk TEXT, machine_id TEXT, guid TEXT, title TEXT, sort_key TEXT, parent_rk TEXT, parent_title TEXT,
  gp_rk TEXT, gp_title TEXT, duration INTEGER, idx INTEGER, thumb TEXT, part_key TEXT, codec TEXT, bitrate INTEGER,
  added_at INTEGER, updated_at INTEGER, dkey TEXT, gen INTEGER, mbid TEXT, tkey TEXT, PRIMARY KEY(lib, rk));
CREATE TABLE IF NOT EXISTS episodes(lib TEXT, rk TEXT, machine_id TEXT, title TEXT, show TEXT, show_rk TEXT, season INTEGER, idx INTEGER,
  year INTEGER, duration INTEGER, thumb TEXT, tmdb TEXT, imdb TEXT, tvdb TEXT, gen INTEGER, PRIMARY KEY(lib, rk));
";
/// Index créés après la migration (colonnes ajoutées aux bases existantes).
const SCHEMA_IDX: &str = "
CREATE INDEX IF NOT EXISTS albums_sort ON albums(sort_key);
CREATE INDEX IF NOT EXISTS albums_dkey ON albums(dkey);
CREATE INDEX IF NOT EXISTS artists_sort ON artists(sort_key);
CREATE INDEX IF NOT EXISTS artists_dkey ON artists(dkey);
CREATE INDEX IF NOT EXISTS albums_tkey ON albums(tkey);
CREATE INDEX IF NOT EXISTS artists_tkey ON artists(tkey);
CREATE INDEX IF NOT EXISTS tracks_tkey ON tracks(tkey);
CREATE INDEX IF NOT EXISTS tracks_dkey ON tracks(dkey);
";

pub const TABLES: [&str; 3] = ["artists", "albums", "tracks"];

/// Crée les tables, ajoute les colonnes des versions récentes à un index plus ancien.
pub fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(SCHEMA)?;
    for t in TABLES {
        for col in ["mbid", "tkey", "obj"] {
            let _ = c.execute(&format!("ALTER TABLE {t} ADD COLUMN {col} TEXT"), []); // déjà là : erreur ignorée
        }
    }
    c.execute_batch(SCHEMA_IDX)
}

/// Enregistre (ou met à jour) une bibliothèque et son serveur ; rend la date de sa dernière synchro.
pub fn register_library(c: &Connection, id: &str, mid: &str, key: &str, title: &str, server: &str) -> rusqlite::Result<Option<i64>> {
    c.execute(
        "INSERT INTO libraries(id, machine_id, key, title) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET title=excluded.title",
        params![id, mid, key, title],
    )?;
    c.execute("INSERT OR REPLACE INTO servers VALUES(?1,?2)", params![mid, server])?;
    c.query_row("SELECT synced_at FROM libraries WHERE id=?1", params![id], |r| r.get::<_, Option<i64>>(0))
}

/// Éléments d'une table pour une bibliothèque.
pub fn count(c: &Connection, table: &str, lib: &str) -> rusqlite::Result<i64> {
    c.query_row(&format!("SELECT COUNT(*) FROM {table} WHERE lib=?1"), params![lib], |r| r.get(0))
}

/// Éléments écrits par la synchro `gen` (ou après).
pub fn count_since(c: &Connection, table: &str, lib: &str, gen: i64) -> rusqlite::Result<i64> {
    c.query_row(&format!("SELECT COUNT(*) FROM {table} WHERE lib=?1 AND gen>=?2"), params![lib, gen], |r| r.get(0))
}

/// Retire les éléments d'une synchro antérieure (supprimés côté serveur).
pub fn drop_older(c: &Connection, table: &str, lib: &str, gen: i64) -> rusqlite::Result<usize> {
    c.execute(&format!("DELETE FROM {table} WHERE lib=?1 AND gen<?2"), params![lib, gen])
}

pub fn mark_synced(c: &Connection, lib: &str, at: i64) -> rusqlite::Result<usize> {
    c.execute("UPDATE libraries SET synced_at=?2, error=NULL WHERE id=?1", params![lib, at])
}

/// Bibliothèques jamais lues, ou lues avant `before` (secondes depuis 1970).
pub fn due(c: &Connection, libs: &[String], before: i64) -> rusqlite::Result<Vec<String>> {
    let mut st = c.prepare("SELECT 1 FROM libraries WHERE id=?1 AND synced_at>=?2")?;
    let mut out = Vec::new();
    for l in libs {
        if !st.exists(params![l, before])? {
            out.push(l.clone());
        }
    }
    Ok(out)
}

pub fn mark_error(c: &Connection, lib: &str, error: &str) -> rusqlite::Result<usize> {
    c.execute("UPDATE libraries SET error=?2 WHERE id=?1", params![lib, error])
}

pub fn set_last_sync(c: &Connection, at: i64) -> rusqlite::Result<usize> {
    c.execute("INSERT OR REPLACE INTO meta VALUES('last_sync', ?1)", params![at.to_string()])
}

/// Version de la règle de dédoublonnage (clés `tkey` et `dkey`). Un index écrit avec une
/// version plus ancienne doit être relu en entier une fois (une synchro incrémentale ne
/// réécrit que les éléments modifiés).
pub const RULE_VERSION: i64 = 2;

/// Version de règle de l'index (1 : avant la règle commune).
pub fn rule_version(c: &Connection) -> i64 {
    c.query_row("SELECT v FROM meta WHERE k='rule'", [], |r| r.get::<_, String>(0)).ok().and_then(|v| v.parse().ok()).unwrap_or(1)
}

/// À appeler après une synchro complète réussie de toutes les bibliothèques.
pub fn set_rule_version(c: &Connection) -> rusqlite::Result<usize> {
    c.execute("INSERT OR REPLACE INTO meta VALUES('rule', ?1)", params![RULE_VERSION.to_string()])
}

pub fn last_sync(c: &Connection) -> Option<i64> {
    c.query_row("SELECT v FROM meta WHERE k='last_sync'", [], |r| r.get::<_, String>(0)).ok().and_then(|v| v.parse().ok())
}

/// Retire de l'index les bibliothèques qui ne sont plus choisies.
pub fn keep_only(c: &Connection, libs: &[String]) -> rusqlite::Result<()> {
    let keep = serde_json::to_string(libs).unwrap_or_else(|_| "[]".into());
    for t in ["artists", "albums", "tracks", "episodes", "libraries"] {
        let col = if t == "libraries" { "id" } else { "lib" };
        c.execute(&format!("DELETE FROM {t} WHERE {col} NOT IN (SELECT value FROM json_each(?1))"), params![keep])?;
    }
    Ok(())
}

/// Albums, artistes (dédoublonnés) et titres de l'index.
pub fn totals(c: &Connection) -> rusqlite::Result<(i64, i64, i64)> {
    let q = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0));
    Ok((q("SELECT COUNT(DISTINCT dkey) FROM albums")?, q("SELECT COUNT(DISTINCT dkey) FROM artists")?, q("SELECT COUNT(*) FROM tracks")?))
}

/// Écrit des éléments au format Plex (voir `Row::from_plex`).
pub fn upsert(c: &Connection, table: &str, lib: &str, mid: &str, gen: i64, list: &[Value]) -> rusqlite::Result<()> {
    let rows: Vec<Row> = list.iter().map(Row::from_plex).collect();
    upsert_rows(c, table, lib, mid, gen, &rows)
}

pub fn upsert_rows(c: &Connection, table: &str, lib: &str, mid: &str, gen: i64, rows: &[Row]) -> rusqlite::Result<()> {
    let tx = c.unchecked_transaction()?;
    for v in rows {
        if v.rk.is_empty() {
            continue;
        }
        let ts = if v.title_sort.is_empty() { v.title.clone() } else { v.title_sort.clone() };
        let sk = fold(&ts);
        // Clé provisoire (la ligne seule) jusqu'au regroupement de `link_sources`.
        let dk = solo_key(mid, &v.rk);
        match table {
            "artists" => {
                let tk = dedupe::artist_key(&v.title);
                tx.execute(
                    "INSERT OR REPLACE INTO artists(lib, rk, machine_id, guid, title, title_sort, sort_key, letter, thumb, added_at, updated_at, dkey, gen, mbid, tkey, obj)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
                    params![lib, v.rk, mid, v.guid, v.title, ts, sk, letter(&sk), v.thumb, v.added_at, v.updated_at, dk, gen, v.mbid, tk, v.obj],
                )?;
            }
            "albums" => {
                let tk = dedupe::album_key(&v.parent_title, &v.title);
                tx.execute(
                    "INSERT OR REPLACE INTO albums(lib, rk, machine_id, guid, title, title_sort, sort_key, letter, parent_rk, parent_title, artist_sort, year,
                       leaf_count, thumb, added_at, updated_at, dkey, gen, mbid, tkey, obj)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21)",
                    params![lib, v.rk, mid, v.guid, v.title, ts, sk, letter(&sk), v.parent_rk, v.parent_title, fold(&v.parent_title), v.year,
                        v.leaf_count, v.thumb, v.added_at, v.updated_at, dk, gen, v.mbid, tk, v.obj],
                )?;
            }
            _ => {
                let tk = dedupe::track_key(&v.artist, &v.gp_title, &v.parent_title, &v.title);
                tx.execute(
                    "INSERT OR REPLACE INTO tracks(lib, rk, machine_id, guid, title, sort_key, parent_rk, parent_title, gp_rk, gp_title, duration, idx,
                       thumb, part_key, codec, bitrate, added_at, updated_at, dkey, gen, mbid, tkey, obj)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)",
                    params![lib, v.rk, mid, v.guid, v.title, sk, v.parent_rk, v.parent_title, v.gp_rk, v.gp_title, v.duration, v.idx,
                        v.parent_thumb, v.part_key, v.codec, v.bitrate, v.added_at, v.updated_at, dk, gen, v.mbid, tk, v.obj],
                )?;
            }
        }
    }
    tx.commit()
}

/// Un épisode du catalogue léger de la recherche (identifiants et titres seulement).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Episode {
    pub lib: String,
    pub rk: String,
    pub machine_id: String,
    pub title: String,
    pub show: String,
    pub show_rk: String,
    pub season: i64,
    pub idx: i64,
    pub year: i64,
    pub duration: i64,
    /// Affiche de la série.
    pub thumb: String,
    pub tmdb: Option<String>,
    pub imdb: Option<String>,
    pub tvdb: Option<String>,
}

pub fn upsert_episodes(c: &Connection, gen: i64, rows: &[Episode]) -> rusqlite::Result<()> {
    let tx = c.unchecked_transaction()?;
    {
        let mut st = tx.prepare(
            "INSERT OR REPLACE INTO episodes(lib, rk, machine_id, title, show, show_rk, season, idx, year, duration, thumb, tmdb, imdb, tvdb, gen)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
        )?;
        for e in rows.iter().filter(|e| !e.rk.is_empty()) {
            st.execute(params![e.lib, e.rk, e.machine_id, e.title, e.show, e.show_rk, e.season, e.idx, e.year, e.duration, e.thumb, e.tmdb, e.imdb, e.tvdb, gen])?;
        }
    }
    tx.commit()
}

/// Clé d'une ligne seule : serveur et identifiant.
fn solo_key(mid: &str, rk: &str) -> String {
    format!("{mid}\u{1f}{rk}")
}

/// Regroupe les copies de toutes les sources (règle de [`dedupe::cluster`]) et écrit la clé de
/// groupe `dkey` de chaque ligne. À appeler après une synchronisation.
pub fn link_sources(c: &Connection) -> rusqlite::Result<()> {
    let tx = c.unchecked_transaction()?;
    for t in TABLES {
        let track = t == "tracks";
        let dur = if track { "duration" } else { "0" };
        let mut st = tx.prepare(&format!("SELECT rowid, machine_id, rk, guid, mbid, tkey, {dur}, dkey FROM {t}"))?;
        let rows: Vec<(i64, dedupe::Item, String)> = st
            .query_map([], |r| {
                let opt = |i: usize| -> rusqlite::Result<String> { Ok(r.get::<_, Option<String>>(i)?.unwrap_or_default()) };
                let mbid = opt(4)?;
                Ok((
                    r.get(0)?,
                    dedupe::Item {
                        server: opt(1)?,
                        id: opt(2)?,
                        guid: dedupe::plex_guid(&opt(3)?),
                        mbid: (!mbid.is_empty()).then_some(mbid),
                        tkey: opt(5)?,
                        duration_ms: r.get::<_, Option<i64>>(6)?.unwrap_or(0).max(0),
                        track,
                    },
                    opt(7)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        drop(st);
        let items: Vec<dedupe::Item> = rows.iter().map(|(_, it, _)| it.clone()).collect();
        let groups = dedupe::cluster(&items);
        let mut up = tx.prepare(&format!("UPDATE {t} SET dkey=?2 WHERE rowid=?1"))?;
        for (k, (rowid, _, old)) in rows.iter().enumerate() {
            let head = &items[groups[k]];
            let key = solo_key(&head.server, &head.id);
            if *old != key {
                up.execute(params![rowid, key])?;
            }
        }
    }
    tx.commit()
}

/// Forme des éléments rendus par `query` : colonnes façon Plex (bureau) ou objet de l'app (iOS).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Plex,
    Obj,
}

/// Une copie en JSON (expression SQL), dans la forme voulue.
pub(crate) fn copy_sql(table: &str, shape: Shape) -> &'static str {
    match (shape, table) {
        (Shape::Obj, _) => "json_object('srv',machine_id,'lib',lib,'obj',json(obj))",
        (_, "albums") => "json_object('srv',machine_id,'lib',lib,'ratingKey',rk,'guid',guid,'title',title,'titleSort',title_sort,'parentTitle',parent_title,'parentRatingKey',parent_rk,'year',year,'leafCount',leaf_count,'thumb',thumb,'addedAt',added_at)",
        (_, "artists") => "json_object('srv',machine_id,'lib',lib,'ratingKey',rk,'guid',guid,'title',title,'titleSort',title_sort,'thumb',thumb,'addedAt',added_at)",
        _ => "json_object('srv',machine_id,'lib',lib,'ratingKey',rk,'guid',guid,'title',title,'parentRatingKey',parent_rk,'parentTitle',parent_title,\
            'grandparentRatingKey',gp_rk,'grandparentTitle',gp_title,'duration',duration,'index',idx,'parentThumb',thumb,'partKey',part_key,'codec',codec,'bitrate',bitrate,'addedAt',added_at)",
    }
}

/// Page fusionnée (dédoublonnée) d'albums, d'artistes ou de titres des bibliothèques données :
/// `{ total, items: [[copie, …], …], letters: [{ l, n }, …] }`. Tris (format du bureau) :
/// albums « titleSort », « artist.titleSort,album.titleSort », « year:desc », « addedAt:desc » ;
/// artistes « titleSort », « addedAt:desc » ; titres, voir `query_tracks`.
pub fn query(c: &Connection, kind: &str, sort: &str, start: i64, size: i64, libs: &[String], shape: Shape) -> rusqlite::Result<Value> {
    let libs = serde_json::to_string(libs).unwrap_or_else(|_| "[]".into());
    if kind == "tracks" {
        return query_tracks(c, sort, start, size, &libs, shape);
    }
    let albums = kind == "albums";
    let table = if albums { "albums" } else { "artists" };
    let order = match (albums, sort) {
        (true, "artist.titleSort,album.titleSort") => "ask, sk",
        (true, "year:desc") => "yr DESC, sk",
        (_, "addedAt:desc") => "ad DESC, sk",
        _ => "sk",
    };
    let alt = copy_sql(table, shape);
    let extra = if albums { ", MIN(artist_sort) ask, MAX(year) yr" } else { "" };
    let w = format!("lib IN (SELECT value FROM json_each(?1)){}", if shape == Shape::Obj { " AND obj IS NOT NULL" } else { "" });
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

/// Page fusionnée de titres. Tris : titre, artiste, album, durée, date d'ajout (chacun
/// inversable avec « :desc ») et « random » pour la lecture aléatoire.
fn query_tracks(c: &Connection, sort: &str, start: i64, size: i64, libs: &str, shape: Shape) -> rusqlite::Result<Value> {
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
    let alt = copy_sql("tracks", shape);
    let w = format!("lib IN (SELECT value FROM json_each(?1)){}", if shape == Shape::Obj { " AND obj IS NOT NULL" } else { "" });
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
    let mut letters = Vec::new();
    if (key == "titleSort" || key.is_empty()) && !desc {
        {
            let mut st = c.prepare(&format!(
                "SELECT l, COUNT(*) FROM (SELECT MIN(sort_key) sk, \
                 CASE WHEN substr(MIN(sort_key),1,1) BETWEEN 'a' AND 'z' THEN upper(substr(MIN(sort_key),1,1)) ELSE '#' END l FROM tracks WHERE {w} GROUP BY dkey) \
                 GROUP BY l ORDER BY MIN(sk)"
            ))?;
            letters = st.query_map(params![libs], |r| Ok(json!({ "l": r.get::<_, String>(0)?, "n": r.get::<_, i64>(1)? })))?.filter_map(Result::ok).collect();
        }
    }
    Ok(json!({ "total": total, "items": items, "letters": letters }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn libs(l: &[&str]) -> Vec<String> {
        l.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn merge_and_query() {
        let c = Connection::open_in_memory().unwrap();
        init(&c).unwrap();
        let a = |rk: &str, guid: &str, t: &str| json!({ "ratingKey": rk, "guid": guid, "title": t, "parentTitle": "Daft Punk", "year": 2001, "addedAt": 5 });
        upsert(&c, "albums", "abc/3", "abc", 1, &[a("1", "plex://album/x", "Discovery"), a("2", "local://2", "Électrique")]).unwrap();
        upsert(&c, "albums", "lea/7", "lea", 1, &[a("9", "plex://album/x", "Discovery"), a("8", "local://8", "Zéro"), a("6", "local://6", "ELECTRIQUE")]).unwrap();
        link_sources(&c).unwrap();
        let v = query(&c, "albums", "titleSort", 0, 50, &libs(&["abc/3", "lea/7"]), Shape::Plex).unwrap();
        assert_eq!(v["total"], 3);
        assert_eq!(v["items"][0][0]["title"], "Discovery");
        assert_eq!(v["items"][0].as_array().unwrap().len(), 2);
        assert_eq!(v["items"][1][0]["title"], "Électrique");
        assert_eq!(v["items"][1].as_array().unwrap().len(), 2, "un local:// ne compte pas : réunis par le texte");
        assert_eq!(v["letters"][1]["l"], "E");
        let only = query(&c, "albums", "titleSort", 0, 50, &libs(&["lea/7"]), Shape::Plex).unwrap();
        assert_eq!(only["total"], 3);
    }

    #[test]
    fn objects_and_cleanup() {
        let c = Connection::open_in_memory().unwrap();
        init(&c).unwrap();
        let row = |rk: &str, t: &str, obj: &str| Row { rk: rk.into(), title: t.into(), gp_title: "A".into(), parent_title: "B".into(), obj: Some(obj.into()), ..Default::default() };
        upsert_rows(&c, "tracks", "plex:m/1", "plex:m", 1, &[row("1", "Un", r#"{"id":"1"}"#), row("2", "Deux", r#"{"id":"2"}"#)]).unwrap();
        upsert_rows(&c, "tracks", "ss-1", "ss-1", 1, &[row("x", "Un", r#"{"id":"x"}"#)]).unwrap();
        link_sources(&c).unwrap();
        let v = query(&c, "tracks", "titleSort", 0, 50, &libs(&["plex:m/1", "ss-1"]), Shape::Obj).unwrap();
        assert_eq!(v["total"], 2, "{v}");
        assert_eq!(v["items"][1].as_array().unwrap().len(), 2, "« Un » existe sur Plex et Subsonic");
        assert_eq!(v["items"][0][0]["obj"]["id"], "2");
        assert_eq!(v["letters"][0]["l"], "D");
        // Deuxième synchro de Plex sans « Deux » : retiré ; bibliothèque Subsonic décochée : retirée.
        upsert_rows(&c, "tracks", "plex:m/1", "plex:m", 2, &[row("1", "Un", r#"{"id":"1"}"#)]).unwrap();
        drop_older(&c, "tracks", "plex:m/1", 2).unwrap();
        keep_only(&c, &libs(&["plex:m/1"])).unwrap();
        assert_eq!(totals(&c).unwrap().2, 1);
    }

    #[test]
    fn lettres_repliees() {
        for (name, l) in [("Øresund", "O"), ("Œuvres", "O"), ("Æon", "A"), ("ßtraße", "S"), ("Łódź", "L"), ("Đorđe", "D"), ("Élodie", "E"), ("1979", "#")] {
            assert_eq!(letter(&fold(name)), l, "{name}");
        }
        assert_eq!(fold("Œuvres complètes"), "oeuvres completes");
        assert_eq!(fold("Straße"), "strasse");
        assert_eq!(norm("Øresund"), "øresund", "les clés de dédoublonnage ne changent pas");
    }

    #[test]
    fn version_de_regle() {
        let c = Connection::open_in_memory().unwrap();
        init(&c).unwrap();
        assert_eq!(rule_version(&c), 1, "index ancien ou neuf : à relire en entier");
        set_rule_version(&c).unwrap();
        assert_eq!(rule_version(&c), RULE_VERSION);
    }

    #[test]
    fn dates() {
        assert_eq!(iso_secs("1970-01-02T00:00:00Z"), 86400);
        assert_eq!(iso_secs("1970-01-02T01:00:00+01:00"), 86400);
        assert_eq!(iso_secs("n'importe quoi"), 0);
    }
}

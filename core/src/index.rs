//! Index local de la bibliothèque commune (iOS), comme Réglages › Bibliothèque commune › Index
//! local sur le bureau : sur demande, Larsen recopie dans `index.sqlite` les MÉTADONNÉES des
//! bibliothèques choisies (jamais l'audio) pour les parcourir toutes comme une seule.
//!
//! La base, le dédoublonnage et les requêtes sont ceux du bureau (paquet `larsen-index`) ; ici,
//! la synchronisation avec le réseau du cœur. Douce avec les serveurs des amis : serveurs en
//! parallèle, mais une bibliothèque à la fois et 2 requêtes à la fois au plus par serveur ;
//! annulable ; un serveur hors ligne est signalé et n'arrête pas les autres. Plex : incrémental
//! (`updatedAt>>=`) tant que rien n'a disparu, sinon liste complète.

use crate::model::*;
use crate::util::{arr, n, opt, s};
use crate::{on_rt, parse_library, plex, subsonic, CoreError, Inner, LarsenCore, Lib, Res};
use futures::future::join_all;
use larsen_index::matching::Query;
use larsen_index::rusqlite::{Connection, OpenFlags};
use larsen_index::search::{groups, Episodes, Limits, Music};
use larsen_index::{Episode, Row, Shape};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const FILE: &str = "index.sqlite";
const PAGE: usize = 200;
const SUB_PAGE: usize = 500;
/// Épisodes montrés par une recherche.
const MAX_EPISODES: usize = 20;

#[derive(Default)]
pub(crate) struct IndexState {
    db: Mutex<Option<Connection>>,
    running: AtomicBool,
    cancel: AtomicBool,
    progress: Mutex<Vec<IndexProgress>>,
    /// Copie en mémoire pour la recherche, relue après chaque synchronisation.
    search: Mutex<Option<Arc<Loaded>>>,
    /// Drapeau d'abandon de la recherche en cours : une nouvelle saisie arrête la précédente.
    stop: Mutex<Arc<AtomicBool>>,
}

#[derive(Default)]
struct Loaded {
    music: Music,
    episodes: Episodes,
}

/// Copies trouvées dans l'index, avec leur score, les meilleures d'abord.
#[derive(Default)]
pub(crate) struct LocalFound {
    pub artists: Vec<(u32, Artist)>,
    pub albums: Vec<(u32, Album)>,
    pub tracks: Vec<(u32, Track)>,
}

/// Avancement de la synchronisation d'un serveur.
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct IndexProgress {
    pub source_id: String,
    pub name: String,
    /// « attente », « artistes », « albums », « titres », « ok », « erreur », « annulé ».
    pub phase: String,
    pub done: u64,
    pub total: u64,
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct IndexStatus {
    pub exists: bool,
    pub size_bytes: u64,
    pub albums: u64,
    pub artists: u64,
    pub tracks: u64,
    /// Dernière synchronisation complète (secondes Unix).
    pub last_sync: Option<i64>,
    pub running: bool,
    pub progress: Vec<IndexProgress>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum IndexSort {
    Title,
    /// Albums et titres.
    Artist,
    /// Titres.
    Album,
    /// Albums, du plus récent au plus ancien.
    Year,
    RecentlyAdded,
    /// Titres.
    Random,
}

/// Début d'une lettre dans la liste triée par titre (index A–Z).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct IndexLetter {
    pub letter: String,
    pub count: u32,
}

/// Élément fusionné : la copie à ouvrir (de préférence sur un serveur à soi) et ses serveurs.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MergedAlbum {
    pub album: Album,
    pub servers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MergedArtist {
    pub artist: Artist,
    pub servers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct IndexAlbums {
    pub total: u32,
    pub items: Vec<MergedAlbum>,
    pub letters: Vec<IndexLetter>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct IndexArtists {
    pub total: u32,
    pub items: Vec<MergedArtist>,
    pub letters: Vec<IndexLetter>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct IndexTracks {
    pub total: u32,
    pub items: Vec<Track>,
    pub letters: Vec<IndexLetter>,
}

fn now() -> i64 {
    crate::now() as i64
}

fn db_err(e: larsen_index::rusqlite::Error) -> CoreError {
    CoreError::msg(format!("Index local : {e}"))
}

impl Inner {
    fn index_path(&self) -> PathBuf {
        self.dir.join(FILE)
    }

    /// Ouvre (et crée au besoin) la base.
    fn with_index<T>(&self, f: impl FnOnce(&Connection) -> larsen_index::rusqlite::Result<T>) -> Res<T> {
        let mut g = self.index.db.lock().unwrap();
        if g.is_none() {
            let c = Connection::open(self.index_path()).map_err(db_err)?;
            larsen_index::init(&c).map_err(db_err)?;
            *g = Some(c);
        }
        f(g.as_ref().unwrap()).map_err(db_err)
    }

    /// Lecture seule : ne crée jamais le fichier.
    fn read_index<T: Default>(&self, f: impl FnOnce(&Connection) -> larsen_index::rusqlite::Result<T>) -> Res<T> {
        if self.index.db.lock().unwrap().is_none() && !self.index_path().exists() {
            return Ok(T::default());
        }
        self.with_index(f)
    }

    /// Index relu en mémoire si besoin ; None s'il n'existe pas.
    fn loaded(&self) -> Option<Arc<Loaded>> {
        let mut g = self.index.search.lock().unwrap();
        if g.is_none() {
            // Le fichier existe et ses tables sont à jour.
            self.read_index(|_| Ok(Some(()))).ok()??;
            // Connexion à part : la lecture ne retient pas la synchronisation.
            let c = Connection::open_with_flags(self.index_path(), OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
            *g = Some(Arc::new(Loaded { music: Music::load(&c).ok()?, episodes: Episodes::load(&c).ok()? }));
        }
        g.clone()
    }

    fn forget_loaded(&self) {
        *self.index.search.lock().unwrap() = None;
    }

    /// Drapeau d'une nouvelle recherche ; la précédente s'arrête.
    fn next_search(&self) -> Arc<AtomicBool> {
        let mut g = self.index.stop.lock().unwrap();
        g.store(true, Ordering::Relaxed);
        *g = Arc::default();
        g.clone()
    }

    /// Recherche tolérante aux fautes dans l'index (règle commune de larsen-index).
    pub(crate) fn find_local(&self, libs: &[String], q: &Query, stop: &AtomicBool) -> LocalFound {
        let mut out = LocalFound::default();
        let Some(l) = self.loaded() else { return out };
        let Some(f) = l.music.search(q, libs, Limits::default(), stop) else { return out };
        fn read<T: DeserializeOwned>(i: &Inner, kind: &str, found: &[larsen_index::search::Found], libs: &[String]) -> Vec<(u32, T)> {
            let rows = if found.is_empty() { Vec::new() } else { i.read_index(|c| groups(c, kind, found, libs, Shape::Obj)).unwrap_or_default() };
            let one = |(f, g): (&larsen_index::search::Found, Vec<Value>)| {
                let score = f.score;
                g.into_iter().filter_map(move |mut x| Some((score, serde_json::from_value(x["obj"].take()).ok()?))).collect::<Vec<_>>()
            };
            found.iter().zip(rows).flat_map(one).collect()
        }
        out.artists = read(self, "artists", &f.artists, libs);
        out.albums = read(self, "albums", &f.albums, libs);
        out.tracks = read(self, "tracks", &f.tracks, libs);
        out
    }

    /// Épisodes d'une bibliothèque de séries Plex : titres et identifiants seulement. Rien n'est
    /// relu si le nombre d'épisodes et la date du dernier changement n'ont pas bougé.
    async fn sync_episodes(&self, lib: &Library, section: &str) -> Res<()> {
        let (src, id) = (lib.source_id.as_str(), lib.id.as_str());
        let prev = self.with_index(|c| larsen_index::register_library(c, id, src, section, &lib.title, &lib.server_name))?;
        let gen = now();
        let base = format!("/library/sections/{section}/all?type=4&includeGuids=1");
        let head = self.plex_page(src, &format!("{base}&X-Plex-Container-Start=0&X-Plex-Container-Size=0")).await?;
        let total = n(&head["MediaContainer"], "totalSize").max(0) as usize;
        let local = self.with_index(|c| larsen_index::count(c, "episodes", id))? as usize;
        self.set_prog(src, |p| {
            p.phase = "épisodes".into();
            p.done = 0;
            p.total = total as u64;
        });
        let mut since = changes_since(prev, local, total);
        let mut start = 0usize;
        loop {
            if self.cancelled() {
                return Err(CoreError::msg("annulé"));
            }
            let url = page_url(&base, since, start, SUB_PAGE);
            let v = self.plex_page(src, &url).await?;
            let list = arr(&v["MediaContainer"], "Metadata");
            let rows: Vec<Episode> = list.iter().map(|m| plex::light_episode(m, src, id)).collect();
            self.with_index(|c| larsen_index::upsert_episodes(c, gen, &rows))?;
            start += list.len();
            self.set_prog(src, |p| p.done += list.len() as u64);
            if list.len() < SUB_PAGE {
                if since.is_some() && self.with_index(|c| larsen_index::count(c, "episodes", id))? as usize != total {
                    since = None;
                    start = 0;
                    self.set_prog(src, |p| p.done = 0);
                    continue;
                }
                break;
            }
        }
        if since.is_none() {
            self.with_index(|c| larsen_index::drop_older(c, "episodes", id, gen))?;
        }
        self.with_index(|c| larsen_index::mark_synced(c, id, gen))?;
        Ok(())
    }

    fn set_prog(&self, src: &str, f: impl FnOnce(&mut IndexProgress)) {
        if let Some(p) = self.index.progress.lock().unwrap().iter_mut().find(|p| p.source_id == src) {
            f(p);
        }
    }

    fn cancelled(&self) -> bool {
        self.index.cancel.load(Ordering::SeqCst)
    }

    /// Une page Plex, avec un nouvel essai (le serveur d'un ami peut être lent ou passer par relais).
    async fn plex_page(&self, src: &str, path: &str) -> Res<Value> {
        match self.plex_get(src, path).await {
            Ok(v) => Ok(v),
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                self.plex_get(src, path).await
            }
        }
    }

    async fn ss_page(&self, src: &str, endpoint: &str, extra: &[(&str, String)]) -> Res<Value> {
        match self.ss_call(src, endpoint, extra).await {
            Ok(v) => Ok(v),
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                self.ss_call(src, endpoint, extra).await
            }
        }
    }

    async fn sync_plex(&self, lib: &Library, section: &str) -> Res<()> {
        let src = lib.source_id.as_str();
        let id = lib.id.as_str();
        let prev = self.with_index(|c| larsen_index::register_library(c, id, src, section, &lib.title, &lib.server_name))?;
        // Index écrit avec une règle de dédoublonnage plus ancienne : relecture complète, une fois.
        let outdated = self.with_index(|c| Ok(larsen_index::rule_version(c)))? < larsen_index::RULE_VERSION;
        let prev = if outdated { None } else { prev };
        let gen = now();
        for (ty, table, phase) in [(8, "artists", "artistes"), (9, "albums", "albums"), (10, "tracks", "titres")] {
            let base = format!("/library/sections/{section}/all?type={ty}&includeGuids=1");
            let head = self.plex_page(src, &format!("{base}&X-Plex-Container-Start=0&X-Plex-Container-Size=0")).await?;
            let total = n(&head["MediaContainer"], "totalSize").max(0) as u64;
            let local = self.with_index(|c| larsen_index::count(c, table, id))?;
            self.set_prog(src, |p| {
                p.phase = phase.into();
                p.done = 0;
                p.total = total;
            });
            let mut since = changes_since(prev, local as usize, total as usize);
            let mut start = 0usize;
            loop {
                if self.cancelled() {
                    return Err(CoreError::msg("annulé"));
                }
                // Deux pages à la fois au plus pour un même serveur.
                let urls = [start, start + PAGE].map(|st| page_url(&base, since, st, PAGE));
                let got = join_all(urls.iter().map(|u| self.plex_page(src, u))).await;
                let mut n_got = 0usize;
                let mut end = false;
                for r in got {
                    let v = r?;
                    let list = arr(&v["MediaContainer"], "Metadata");
                    n_got += list.len();
                    end |= list.len() < PAGE;
                    let rows: Vec<Row> = list
                        .iter()
                        .map(|m| {
                            let mut row = Row::from_plex(m);
                            row.obj = match ty {
                                8 => serde_json::to_string(&plex::artist(m, src)).ok(),
                                9 => serde_json::to_string(&plex::album(m, src)).ok(),
                                _ => serde_json::to_string(&plex::track(m, src)).ok(),
                            };
                            row
                        })
                        .collect();
                    self.with_index(|c| larsen_index::upsert_rows(c, table, id, src, gen, &rows))?;
                }
                start += 2 * PAGE;
                self.set_prog(src, |p| p.done += n_got as u64);
                if end || n_got == 0 {
                    if since.is_some() && self.with_index(|c| larsen_index::count(c, table, id))? as u64 != total {
                        since = None;
                        start = 0;
                        self.set_prog(src, |p| p.done = 0);
                        continue;
                    }
                    break;
                }
            }
            if since.is_none() {
                self.with_index(|c| larsen_index::drop_older(c, table, id, gen))?;
            }
        }
        self.with_index(|c| larsen_index::mark_synced(c, id, gen))?;
        Ok(())
    }

    /// Source Subsonic : toujours complète (l'API n'a pas de « modifié depuis »).
    async fn sync_subsonic(&self, lib: &Library) -> Res<()> {
        let src = lib.source_id.as_str();
        let id = lib.id.as_str();
        self.with_index(|c| larsen_index::register_library(c, id, src, "all", &lib.title, &lib.server_name))?;
        let gen = now();
        // Artistes
        self.set_prog(src, |p| {
            p.phase = "artistes".into();
            p.done = 0;
            p.total = 0;
        });
        let r = self.ss_page(src, "getArtists", &[]).await?;
        let artists = subsonic::artist_index(&r);
        let n_albums: u64 = artists.iter().map(|a| n(a, "albumCount").max(0) as u64).sum();
        let rows: Vec<Row> = artists.iter().map(|a| ss_artist_row(a, src)).collect();
        self.with_index(|c| larsen_index::upsert_rows(c, "artists", id, src, gen, &rows))?;
        self.set_prog(src, |p| {
            p.done = rows.len() as u64;
            p.total = rows.len() as u64;
        });
        // Albums (ordre alphabétique, pages de 500)
        self.set_prog(src, |p| {
            p.phase = "albums".into();
            p.done = 0;
            p.total = n_albums;
        });
        let mut albums: Vec<(String, u64)> = Vec::new();
        let mut offset = 0usize;
        loop {
            if self.cancelled() {
                return Err(CoreError::msg("annulé"));
            }
            let p = [("type", "alphabeticalByName".to_string()), ("size", SUB_PAGE.to_string()), ("offset", offset.to_string())];
            let v = self.ss_page(src, "getAlbumList2", &p).await?;
            let page = arr(&v["albumList2"], "album");
            albums.extend(page.iter().map(|a| (s(a, "id"), n(a, "songCount").max(0) as u64)));
            let rows: Vec<Row> = page.iter().map(|a| ss_album_row(a, src)).collect();
            self.with_index(|c| larsen_index::upsert_rows(c, "albums", id, src, gen, &rows))?;
            self.set_prog(src, |p| {
                p.done += rows.len() as u64;
                p.total = p.total.max(p.done);
            });
            if page.len() < SUB_PAGE {
                break;
            }
            offset += SUB_PAGE;
        }
        // Titres
        let total: u64 = albums.iter().map(|a| a.1).sum();
        self.set_prog(src, |p| {
            p.phase = "titres".into();
            p.done = 0;
            p.total = total;
        });
        // D'un bloc, par pages : la recherche vide rend tout (OpenSubsonic). Un serveur qui ne le
        // fait pas, ou pas en entier : album par album, deux à la fois.
        let whole = self.all_songs(id, src, gen, total).await?;
        for pair in albums.chunks(2).filter(|_| !whole) {
            if self.cancelled() {
                return Err(CoreError::msg("annulé"));
            }
            let got = join_all(pair.iter().map(|(aid, _)| async move { self.ss_page(src, "getAlbum", &[("id", aid.clone())]).await })).await;
            let mut rows = Vec::new();
            for r in got {
                let v = r?;
                rows.extend(arr(&v["album"], "song").iter().map(|t| ss_track_row(t, src)));
            }
            self.with_index(|c| larsen_index::upsert_rows(c, "tracks", id, src, gen, &rows))?;
            self.set_prog(src, |p| {
                p.done += rows.len() as u64;
                p.total = p.total.max(p.done);
            });
        }
        self.with_index(|c| {
            for t in larsen_index::TABLES {
                larsen_index::drop_older(c, t, id, gen)?;
            }
            larsen_index::mark_synced(c, id, gen)
        })?;
        Ok(())
    }

    /// Tous les titres par la recherche vide, 500 à la fois ; faux si le serveur n'en rend pas autant
    /// que ses albums l'annoncent.
    async fn all_songs(&self, id: &str, src: &str, gen: i64, total: u64) -> Res<bool> {
        let (mut got, mut offset) = (0u64, 0usize);
        loop {
            if self.cancelled() {
                return Err(CoreError::msg("annulé"));
            }
            let p = [("query", String::new()), ("artistCount", "0".into()), ("albumCount", "0".into()), ("songCount", SUB_PAGE.to_string()), ("songOffset", offset.to_string())];
            let Ok(v) = self.ss_call(src, "search3", &p).await else { break };
            let list = arr(&v["searchResult3"], "song");
            let rows: Vec<Row> = list.iter().map(|t| ss_track_row(t, src)).collect();
            self.with_index(|c| larsen_index::upsert_rows(c, "tracks", id, src, gen, &rows))?;
            got += list.len() as u64;
            offset += list.len();
            self.set_prog(src, |p| p.done = got.min(p.total));
            // Page courte : fini. Bien au-delà du compte : ce serveur ignore les pages.
            if list.len() < SUB_PAGE || got > total + total / 5 + SUB_PAGE as u64 {
                break;
            }
        }
        let have = self.with_index(|c| larsen_index::count_since(c, "tracks", id, gen))? as u64;
        let whole = have > 0 && have >= total;
        if !whole {
            self.set_prog(src, |p| p.done = 0);
        }
        Ok(whole)
    }

    async fn sync_library(&self, lib: &Library) -> Res<()> {
        if self.cfg().plex_video_libraries.iter().any(|l| l.id == lib.id) {
            let Lib::Plex { section, .. } = parse_library(&lib.id)? else { return Ok(()) };
            return self.sync_episodes(lib, &section).await;
        }
        match parse_library(&lib.id)? {
            Lib::Plex { section, .. } => self.sync_plex(lib, &section).await,
            Lib::Subsonic { .. } => self.sync_subsonic(lib).await,
        }
    }

    async fn run_index(self: Arc<Self>, libs: Vec<Library>) {
        let mut by: HashMap<String, Vec<Library>> = HashMap::new();
        for l in libs {
            by.entry(l.source_id.clone()).or_default().push(l);
        }
        *self.index.progress.lock().unwrap() = by
            .iter()
            .map(|(src, l)| IndexProgress { source_id: src.clone(), name: l[0].server_name.clone(), phase: "attente".into(), ..Default::default() })
            .collect();
        // Serveurs en parallèle ; sur un même serveur, une bibliothèque après l'autre.
        let jobs = by.into_iter().map(|(src, libs)| {
            let i = self.clone();
            async move {
                for l in &libs {
                    if let Err(e) = i.sync_library(l).await {
                        let e = e.to_string();
                        let cancelled = e == "annulé";
                        let _ = i.with_index(|c| larsen_index::mark_error(c, &l.id, &e));
                        i.set_prog(&src, |p| {
                            p.phase = if cancelled { "annulé" } else { "erreur" }.into();
                            p.error = if cancelled { String::new() } else { e.clone() };
                        });
                        return false;
                    }
                    // Tout premier index : cherchable dès la première bibliothèque lue.
                    i.forget_loaded();
                }
                i.set_prog(&src, |p| {
                    p.phase = "ok".into();
                    p.done = p.total;
                });
                true
            }
        });
        let all_ok = join_all(jobs).await.into_iter().all(|ok| ok);
        let _ = self.with_index(larsen_index::link_sources);
        self.forget_loaded();
        // Synchro annulée : la date reste celle de la précédente synchro complète.
        if !self.cancelled() {
            let _ = self.with_index(|c| larsen_index::set_last_sync(c, now()));
            // Toutes les bibliothèques relues avec la règle actuelle : plus besoin de tout relire.
            if all_ok {
                let _ = self.with_index(larsen_index::set_rule_version);
            }
        }
        self.index.running.store(false, Ordering::SeqCst);
    }

    /// Page fusionnée : chaque groupe de copies devient la copie préférée (serveur à soi, source
    /// toujours configurée) et la liste de ses serveurs.
    fn merged<T: DeserializeOwned>(&self, kind: &str, sort: &str, offset: u32, limit: u32, libs: &[String]) -> Res<(u32, Vec<(T, Vec<String>)>, Vec<IndexLetter>)> {
        let ranks = self.ranks();
        let known: HashMap<String, String> = self.libraries().into_iter().map(|l| (l.source_id, l.server_name)).collect();
        let v = self.read_index(|c| larsen_index::query(c, kind, sort, offset as i64, limit as i64, libs, Shape::Obj).map(Some))?;
        let Some(v) = v else { return Ok((0, Vec::new(), Vec::new())) };
        let items = v["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|group| {
                let mut copies: Vec<&Value> = group.as_array()?.iter().filter(|x| known.contains_key(x["srv"].as_str().unwrap_or(""))).collect();
                copies.sort_by_key(|x| crate::multi::rank_in(&ranks, x["srv"].as_str().unwrap_or("")));
                let mut servers: Vec<String> = Vec::new();
                for x in &copies {
                    let name = known[x["srv"].as_str().unwrap_or("")].clone();
                    if !servers.contains(&name) {
                        servers.push(name);
                    }
                }
                let first = serde_json::from_value::<T>(copies.first()?["obj"].clone()).ok()?;
                Some((first, servers))
            })
            .collect();
        let letters = v["letters"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|l| IndexLetter { letter: s(l, "l"), count: n(l, "n").max(0) as u32 })
            .collect();
        Ok((n(&v, "total").max(0) as u32, items, letters))
    }
}

/* Lignes de l'index pour une source Subsonic (l'objet du cœur est rangé dans `obj`). */

/// Date à partir de laquelle demander les changements ; `None` : liste complète. Rien n'a disparu si
/// le serveur en a au moins autant que nous. Après coup, si le compte ne tombe pas juste (des ajouts
/// ET des suppressions), l'appelant relit tout.
fn changes_since(prev: Option<i64>, local: usize, total: usize) -> Option<i64> {
    prev.filter(|_| local > 0 && total >= local).map(|t| t - 300)
}

fn page_url(base: &str, since: Option<i64>, start: usize, size: usize) -> String {
    let changed = since.map(|t| format!("&updatedAt>>={t}")).unwrap_or_default();
    format!("{base}{changed}&X-Plex-Container-Start={start}&X-Plex-Container-Size={size}")
}

fn mbid(v: &Value) -> Option<String> {
    opt(v, "musicBrainzId")
}

fn ss_artist_row(a: &Value, src: &str) -> Row {
    let id = s(a, "id");
    Row {
        guid: format!("subsonic://{src}/artist/{id}"),
        mbid: mbid(a),
        title: s(a, "name"),
        title_sort: s(a, "sortName"),
        thumb: s(a, "coverArt"),
        obj: serde_json::to_string(&subsonic::artist(a, src)).ok(),
        rk: id,
        ..Default::default()
    }
}

fn ss_album_row(a: &Value, src: &str) -> Row {
    let id = s(a, "id");
    let created = a["created"].as_str().map(larsen_index::iso_secs).unwrap_or(0);
    Row {
        guid: format!("subsonic://{src}/album/{id}"),
        mbid: mbid(a),
        title: opt(a, "name").unwrap_or_else(|| s(a, "title")),
        title_sort: s(a, "sortName"),
        thumb: s(a, "coverArt"),
        added_at: created,
        updated_at: created,
        parent_rk: s(a, "artistId"),
        parent_title: s(a, "artist"),
        year: n(a, "year"),
        leaf_count: n(a, "songCount"),
        obj: serde_json::to_string(&subsonic::album(a, src)).ok(),
        rk: id,
        ..Default::default()
    }
}

fn ss_track_row(t: &Value, src: &str) -> Row {
    let id = s(t, "id");
    // Artiste de l'album (OpenSubsonic) pour le regroupement, sinon l'artiste du titre.
    let aa = arr(t, "albumArtists").first().cloned().unwrap_or(Value::Null);
    let (gp_title, gp_rk) = match (opt(t, "displayAlbumArtist"), opt(&aa, "name")) {
        (Some(d), _) => (d, if aa.is_null() { s(t, "artistId") } else { s(&aa, "id") }),
        (None, Some(name)) => (name, s(&aa, "id")),
        _ => (s(t, "artist"), s(t, "artistId")),
    };
    let created = t["created"].as_str().map(larsen_index::iso_secs).unwrap_or(0);
    Row {
        guid: format!("subsonic://{src}/track/{id}"),
        mbid: mbid(t),
        title: s(t, "title"),
        parent_thumb: s(t, "coverArt"),
        added_at: created,
        updated_at: created,
        parent_rk: s(t, "albumId"),
        parent_title: s(t, "album"),
        gp_rk,
        gp_title,
        artist: s(t, "artist"),
        duration: n(t, "duration") * 1000,
        idx: n(t, "track"),
        part_key: id.clone(),
        codec: subsonic::codec(&s(t, "suffix"), &s(t, "contentType")),
        bitrate: n(t, "bitRate"),
        obj: serde_json::to_string(&subsonic::track(t, src)).ok(),
        rk: id,
        ..Default::default()
    }
}

fn sort_key(kind: &str, sort: IndexSort) -> &'static str {
    match (kind, sort) {
        ("albums", IndexSort::Artist) => "artist.titleSort,album.titleSort",
        ("albums", IndexSort::Year) => "year:desc",
        ("tracks", IndexSort::Artist) => "artist.titleSort",
        ("tracks", IndexSort::Album) => "album.titleSort",
        ("tracks", IndexSort::Random) => "random",
        ("tracks", IndexSort::RecentlyAdded) => "addedAt:desc",
        (_, IndexSort::RecentlyAdded) => "addedAt:desc",
        _ => "titleSort",
    }
}

#[uniffi::export]
impl LarsenCore {
    /// État de l'index (sans le créer).
    pub fn index_status(&self) -> IndexStatus {
        let i = &self.inner;
        let p = i.index_path();
        let (totals, last) = i.read_index(|c| Ok((Some(larsen_index::totals(c)?), larsen_index::last_sync(c)))).unwrap_or((None, None));
        let (albums, artists, tracks) = totals.unwrap_or((0, 0, 0));
        IndexStatus {
            exists: p.exists(),
            size_bytes: std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0),
            albums: albums.max(0) as u64,
            artists: artists.max(0) as u64,
            tracks: tracks.max(0) as u64,
            last_sync: last,
            running: i.index.running.load(Ordering::SeqCst),
            progress: i.index.progress.lock().unwrap().clone(),
        }
    }

    /// Bibliothèques à relire : jamais lues, ou pas depuis `max_age_secs`.
    pub fn index_due(&self, library_ids: Vec<String>, max_age_secs: u64) -> Vec<String> {
        let i = &self.inner;
        if !i.index_path().exists() {
            return library_ids;
        }
        i.with_index(|c| larsen_index::due(c, &library_ids, now() - max_age_secs as i64)).unwrap_or_default()
    }

    /// Lance la synchronisation des bibliothèques données, musique ou séries Plex (leurs épisodes) :
    /// retour immédiat ; suivre avec `index_status`. Les bibliothèques qui ne sont ni là ni dans
    /// `keep_ids` sont retirées de l'index.
    pub fn index_sync(&self, library_ids: Vec<String>, keep_ids: Vec<String>) -> Res<()> {
        let i = self.inner.clone();
        let shows = i.cfg().plex_video_libraries.into_iter().filter(|l| l.kind == VideoKind::Show).map(|l| Library {
            id: l.id, source_id: l.source_id, kind: SourceKind::Plex, title: l.title, server_name: l.server_name, owned: l.owned,
        });
        let libs: Vec<Library> = i.libraries().into_iter().chain(shows).filter(|l| library_ids.contains(&l.id)).collect();
        if libs.is_empty() {
            return Err(CoreError::msg("Aucune bibliothèque à indexer."));
        }
        if i.index.running.swap(true, Ordering::SeqCst) {
            return Err(CoreError::msg("Synchronisation déjà en cours."));
        }
        i.index.cancel.store(false, Ordering::SeqCst);
        let mut keep: Vec<String> = libs.iter().map(|l| l.id.clone()).collect();
        // Index écrit avec une ancienne règle : tout doit être relu, on ne garde que ce qui l'est.
        if i.with_index(|c| Ok(larsen_index::rule_version(c))).unwrap_or(0) >= larsen_index::RULE_VERSION {
            keep.extend(keep_ids);
        }
        if let Err(e) = i.with_index(|c| larsen_index::keep_only(c, &keep)) {
            i.index.running.store(false, Ordering::SeqCst);
            return Err(e);
        }
        crate::runtime().spawn(i.run_index(libs));
        Ok(())
    }

    /// Recherche immédiate, sur l'iPhone seulement : à appeler à chaque lettre (une nouvelle
    /// recherche abandonne la précédente). `search_multi` y ajoute ensuite les serveurs, sans
    /// changer l'ordre de ce qui est déjà là. Épisodes : bibliothèques de séries `show_ids`.
    pub async fn search_local(&self, library_ids: Vec<String>, show_ids: Vec<String>, query: String) -> Res<LocalResults> {
        let i = self.inner.clone();
        let stop = i.next_search();
        on_rt(async move {
            let q = Query::new(&query);
            if q.is_empty() {
                return Ok(LocalResults::default());
            }
            let found = i.find_local(&library_ids, &q, &stop);
            let episodes = i.loaded().and_then(|l| i.read_index(|c| Ok(l.episodes.search(c, &q, &show_ids, MAX_EPISODES * 2, &stop).transpose()?)).ok()?).unwrap_or_default();
            let ranks = i.ranks();
            let owned: HashMap<String, bool> = i.cfg().plex_video_libraries.into_iter().map(|l| (l.id, l.owned)).collect();
            let items: Vec<VideoItem> = episodes.iter().map(|(_, e)| plex::episode_item(e, owned.get(&e.lib) == Some(&true))).collect();
            let place: HashMap<String, usize> = items.iter().enumerate().map(|(k, v)| (v.uid.clone(), k)).collect();
            let mut entries = crate::video::group(items, |v| crate::video::video_rank(&ranks, &v.source_id));
            entries.sort_by_key(|e| e.copies.iter().filter_map(|c| place.get(&c.uid)).min().copied());
            entries.truncate(MAX_EPISODES);
            Ok(LocalResults { music: i.merge_search(&q, found, Vec::new()), episodes: entries })
        })
        .await
    }

    pub fn index_cancel(&self) {
        self.inner.index.cancel.store(true, Ordering::SeqCst);
    }

    /// Supprime le fichier de l'index.
    pub fn index_delete(&self) -> Res<()> {
        let i = &self.inner;
        if i.index.running.load(Ordering::SeqCst) {
            return Err(CoreError::msg("Annulez d'abord la synchronisation en cours."));
        }
        *i.index.db.lock().unwrap() = None;
        i.forget_loaded();
        i.index.progress.lock().unwrap().clear();
        let p = i.index_path();
        for f in [p.clone(), p.with_extension("sqlite-journal")] {
            if f.exists() {
                std::fs::remove_file(&f).map_err(|e| CoreError::msg(format!("Index local : {e}")))?;
            }
        }
        Ok(())
    }

    /// Albums de toutes les bibliothèques données, fusionnés.
    pub async fn index_albums(&self, library_ids: Vec<String>, sort: IndexSort, offset: u32, limit: u32) -> Res<IndexAlbums> {
        let i = self.inner.clone();
        on_rt(async move {
            let (total, items, letters) = i.merged::<Album>("albums", sort_key("albums", sort), offset, limit, &library_ids)?;
            Ok(IndexAlbums { total, items: items.into_iter().map(|(album, servers)| MergedAlbum { album, servers }).collect(), letters })
        })
        .await
    }

    pub async fn index_artists(&self, library_ids: Vec<String>, sort: IndexSort, offset: u32, limit: u32) -> Res<IndexArtists> {
        let i = self.inner.clone();
        on_rt(async move {
            let (total, items, letters) = i.merged::<Artist>("artists", sort_key("artists", sort), offset, limit, &library_ids)?;
            Ok(IndexArtists { total, items: items.into_iter().map(|(artist, servers)| MergedArtist { artist, servers }).collect(), letters })
        })
        .await
    }

    pub async fn index_tracks(&self, library_ids: Vec<String>, sort: IndexSort, offset: u32, limit: u32) -> Res<IndexTracks> {
        let i = self.inner.clone();
        on_rt(async move {
            let (total, items, letters) = i.merged::<Track>("tracks", sort_key("tracks", sort), offset, limit, &library_ids)?;
            Ok(IndexTracks { total, items: items.into_iter().map(|(t, _)| t).collect(), letters })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn subsonic_rows() {
        let song = json!({ "id": "t1", "title": "Un", "album": "B", "albumId": "al", "artist": "X feat. Y", "displayAlbumArtist": "X",
            "duration": 200, "track": 3, "suffix": "flac", "musicBrainzId": "mb-1", "created": "1970-01-02T00:00:00Z" });
        let r = ss_track_row(&song, "ss-1");
        assert_eq!((r.gp_title.as_str(), r.duration, r.idx, r.added_at), ("X", 200_000, 3, 86400));
        assert_eq!(r.mbid.as_deref(), Some("mb-1"));
        let t: Track = serde_json::from_str(r.obj.as_deref().unwrap()).unwrap();
        assert_eq!(t.uid, "ss-1|t1");
        assert_eq!(sort_key("albums", IndexSort::Year), "year:desc");
        assert_eq!(sort_key("artists", IndexSort::Year), "titleSort");
    }

    #[test]
    fn synchro_partielle() {
        assert_eq!(changes_since(None, 0, 10), None, "jamais lue");
        assert_eq!(changes_since(Some(1000), 10, 10), Some(700), "rien de neuf ou des retouches");
        assert_eq!(changes_since(Some(1000), 10, 12), Some(700), "des ajouts seulement");
        assert_eq!(changes_since(Some(1000), 10, 9), None, "des suppressions");
        assert_eq!(page_url("/x?type=8", Some(700), 0, 200), "/x?type=8&updatedAt>>=700&X-Plex-Container-Start=0&X-Plex-Container-Size=200");
    }
}

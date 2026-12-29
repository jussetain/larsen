//! Bibliothèque commune (repris de ui/multi.js du bureau) : la recherche et le mix aléatoire
//! puisent dans plusieurs bibliothèques (Plex, y compris des amis, et Subsonic), interrogées
//! en parallèle ; une bibliothèque lente ou hors ligne est ignorée.
//!
//! Dédoublonnage (`Merger`) : règle commune de larsen-index (`dedupe`), la même que le bureau :
//! même GUID Plex ou même MBID, puis même texte normalisé (titres : ± 2 s) sauf identifiants
//! contradictoires, et un serveur une seule fois par œuvre. Les groupes de doublons de titres
//! sont gardés en mémoire : `track_alternates` propose une autre copie quand un serveur ne
//! répond pas.

use crate::index::LocalFound;
use crate::CoreError;
use larsen_index::matching::{approx, Query};
use larsen_index::search::cap;
use crate::model::*;
use crate::util;
use larsen_index::dedupe;
use crate::{on_rt, parse_library, plex, rules, subsonic, Inner, LarsenCore, Lib, Res};
use futures::future::join_all;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

const SEARCH_TIMEOUT: Duration = Duration::from_secs(4);
/// Rang des réponses des serveurs : après celles de l'index.
const AFTER: usize = 100_000;
const RANDOM_TIMEOUT: Duration = Duration::from_secs(8);
const SIZE_TTL: Duration = Duration::from_secs(600);
/// Au-delà, la mémoire des doublons repart de zéro.
const MAX_ALTS: usize = 20_000;

/// Clés de dédoublonnage d'un élément (règle commune de larsen-index, comme le bureau).
pub type Keys = dedupe::Item;

pub trait Mergeable: Clone {
    fn keys(&self) -> Keys;
}

impl Mergeable for Track {
    fn keys(&self) -> Keys {
        Keys {
            server: self.source_id.clone(),
            id: self.id.clone(),
            guid: self.guid.as_deref().and_then(dedupe::plex_guid),
            mbid: self.mbid.clone().filter(|m| !m.is_empty()),
            tkey: dedupe::track_key(&self.artist, "", &self.album, &self.title),
            duration_ms: self.duration_ms as i64,
            track: true,
        }
    }
}

fn keys_of(src: &str, id: &str, guid: &Option<String>, mbid: &Option<String>, tkey: String) -> Keys {
    Keys {
        server: src.into(),
        id: id.into(),
        guid: guid.as_deref().and_then(dedupe::plex_guid),
        mbid: mbid.clone().filter(|m| !m.is_empty()),
        tkey,
        ..Default::default()
    }
}

impl Mergeable for Album {
    fn keys(&self) -> Keys {
        keys_of(&self.source_id, &self.id, &self.guid, &self.mbid, dedupe::album_key(&self.artist, &self.title))
    }
}

impl Mergeable for Artist {
    fn keys(&self) -> Keys {
        keys_of(&self.source_id, &self.id, &self.guid, &self.mbid, dedupe::artist_key(&self.name))
    }
}

struct Entry<T> {
    item: T,
    keys: Keys,
    /// Position dans sa liste, rang de la bibliothèque, ordre d'arrivée.
    rank: (usize, usize, usize),
}

/// Regroupe des éléments de plusieurs bibliothèques. Les groupes sont calculés d'un coup
/// (`dedupe::cluster`) : ils ne dépendent pas de l'ordre d'arrivée.
pub struct Merger<T> {
    entries: Vec<Entry<T>>,
    seen: HashSet<(String, String)>,
}

impl<T: Mergeable> Default for Merger<T> {
    fn default() -> Self {
        Self { entries: Vec::new(), seen: HashSet::new() }
    }
}

impl<T: Mergeable> Merger<T> {
    /// `rank` : position dans sa liste ; `order` : rang de la bibliothèque (départage).
    pub fn add(&mut self, item: T, rank: usize, order: usize) {
        let keys = item.keys();
        // Un même élément d'un même serveur ne compte qu'une fois.
        if !self.seen.insert((keys.server.clone(), keys.id.clone())) {
            return;
        }
        let seq = self.entries.len();
        self.entries.push(Entry { item, keys, rank: (rank, order, seq) });
    }

    /// Groupes (indices d'entrées), chaque groupe trié par pertinence, les groupes aussi.
    fn groups(&self) -> Vec<Vec<usize>> {
        let keys: Vec<Keys> = self.entries.iter().map(|e| e.keys.clone()).collect();
        let labels = dedupe::cluster(&keys);
        let mut by: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, l) in labels.into_iter().enumerate() {
            by.entry(l).or_default().push(i);
        }
        let mut gs: Vec<Vec<usize>> = by.into_values().collect();
        for g in gs.iter_mut() {
            g.sort_by_key(|&i| self.entries[i].rank);
        }
        gs.sort_by_key(|g| self.entries[g[0]].rank);
        gs
    }

    /// Un élément par groupe, dans l'ordre de pertinence : la copie du serveur préféré
    /// (`prefer` : rang d'une source, plus petit = meilleur), puis la plus pertinente.
    pub fn list<R: Ord>(&self, prefer: impl Fn(&str) -> R) -> Vec<T> {
        let best = |g: Vec<usize>| g.into_iter().min_by_key(|&i| (prefer(&self.entries[i].keys.server), self.entries[i].rank));
        self.groups().into_iter().filter_map(best).map(|i| self.entries[i].item.clone()).collect()
    }

    /// Groupes d'au moins deux copies.
    pub fn duplicates(&self) -> Vec<Vec<T>> {
        self.groups().into_iter().filter(|g| g.len() > 1).map(|g| g.into_iter().map(|i| self.entries[i].item.clone()).collect()).collect()
    }
}

pub fn dedupe<T: Mergeable>(list: Vec<T>) -> Merger<T> {
    let mut m = Merger::default();
    for (i, x) in list.into_iter().enumerate() {
        m.add(x, i, i);
    }
    m
}

/// Parts du mix au prorata des tailles ; taille inconnue = moyenne des tailles connues
/// (parts égales si aucune n'est connue).
pub fn shares(sizes: &[Option<u64>], n: u32) -> Vec<u32> {
    let known: Vec<u64> = sizes.iter().flatten().copied().collect();
    let mean = if known.is_empty() { 1 } else { (known.iter().sum::<u64>() / known.len() as u64).max(1) };
    let sizes: Vec<u64> = sizes.iter().map(|s| s.unwrap_or(mean)).collect();
    let total: u64 = sizes.iter().sum();
    if total == 0 {
        return vec![0; sizes.len()];
    }
    sizes.iter().map(|&s| if s == 0 { 0 } else { ((n as f64 * s as f64 / total as f64).round() as u32).max(1) }).collect()
}

#[uniffi::export]
impl LarsenCore {
    /// Recherche dans une ou plusieurs bibliothèques : l'index de l'iPhone (tolérant aux fautes),
    /// auquel s'ajoutent les réponses des serveurs (en parallèle, 4 s chacun au plus), fusionnées et
    /// dédoublonnées. Échoue seulement si aucun serveur ne répond et que l'index n'a rien.
    pub async fn search_multi(&self, library_ids: Vec<String>, query: String) -> Res<SearchResults> {
        let i = self.inner.clone();
        on_rt(async move {
            let q = query.trim().to_string();
            if q.is_empty() {
                return Ok(SearchResults::default());
            }
            let m = Query::new(&q);
            let jobs = library_ids.iter().map(|l| tokio::time::timeout(SEARCH_TIMEOUT, i.search(l, &q, Some(&m))));
            let found = i.find_local(&library_ids, &m, &AtomicBool::new(false));
            let answers = join_all(jobs).await;
            let (mut lists, mut failed) = (Vec::new(), None);
            for r in answers {
                match r {
                    Ok(Ok(r)) => lists.push(r),
                    Ok(Err(e)) => failed = Some(e),
                    Err(_) => failed = Some(CoreError::msg("Le serveur met trop de temps à répondre.")),
                }
            }
            let silent = lists.is_empty();
            let out = i.merge_search(&m, found, lists);
            match failed {
                Some(e) if silent && out == SearchResults::default() => Err(e),
                _ => Ok(out),
            }
        })
        .await
    }

    /// Autres copies connues d'un titre (recherches et mix multi-bibliothèques précédents),
    /// pour basculer quand son serveur est hors ligne.
    pub fn track_alternates(&self, track: Track) -> Vec<Track> {
        let alts = self.inner.alts.lock().unwrap().get(&track.uid).cloned();
        let mut out: Vec<Track> = alts.map(|g| g.iter().filter(|t| t.uid != track.uid).cloned().collect()).unwrap_or_default();
        let ranks = self.inner.ranks();
        out.sort_by_key(|t| rank_in(&ranks, &t.source_id));
        out
    }

    /// Autres copies d'un titre, la préférée d'abord : celles déjà connues, sinon une recherche
    /// sur les autres serveurs (4 s au plus), réunies par la règle commune des doublons.
    pub async fn track_copies(&self, track: Track) -> Vec<Track> {
        let known = self.track_alternates(track.clone());
        if !known.is_empty() {
            return known;
        }
        let (i, t) = (self.inner.clone(), track.clone());
        let _ = on_rt(async move {
            let libs: Vec<String> = i.libraries().into_iter().filter(|l| l.source_id != t.source_id).map(|l| l.id).collect();
            let jobs = libs.iter().map(|l| tokio::time::timeout(SEARCH_TIMEOUT, i.search(l, &t.title, None)));
            let mut m = Merger::default();
            m.add(t.clone(), 0, 0);
            for (o, r) in join_all(jobs).await.into_iter().enumerate() {
                let Ok(Ok(r)) = r else { continue };
                r.tracks.into_iter().enumerate().for_each(|(k, x)| m.add(x, k + 1, o));
            }
            i.remember(&m);
            Ok(())
        })
        .await;
        self.track_alternates(track)
    }

    /// Mix aléatoire de plusieurs bibliothèques, au prorata de leur taille, dédoublonné et mélangé.
    pub async fn random_multi(&self, library_ids: Vec<String>, count: u32) -> Res<Vec<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            let n = count.clamp(1, 500);
            let sizes = join_all(library_ids.iter().map(|l| i.library_size(l))).await;
            let parts = shares(&sizes, n);
            let jobs = library_ids.iter().zip(parts).map(|(l, k)| {
                let i = &i;
                async move {
                    if k == 0 {
                        return Vec::new();
                    }
                    tokio::time::timeout(RANDOM_TIMEOUT, i.random(l, k)).await.ok().and_then(Result::ok).unwrap_or_default()
                }
            });
            let all: Vec<Track> = join_all(jobs).await.into_iter().flatten().collect();
            let m = dedupe(all);
            i.remember(&m);
            let ranks = i.ranks();
            let mut out = m.list(|src| rank_in(&ranks, src));
            util::shuffle(&mut out);
            out.truncate(n as usize);
            Ok(out)
        })
        .await
    }
}

/// Rang d'une source : (préférence du serveur, latence par paliers de 50 ms).
pub(crate) type Rank = (u8, u32);

pub(crate) fn rank_in(ranks: &HashMap<String, Rank>, source: &str) -> Rank {
    ranks.get(source).copied().unwrap_or((u8::MAX, 0))
}

impl Inner {
    /// Rang de chaque source configurée, règle commune (rules.rs). Une source Subsonic est
    /// toujours à soi ; ajoutée à la main, ou locale si son adresse est privée.
    pub(crate) fn ranks(&self) -> HashMap<String, Rank> {
        let c = self.cfg();
        let lat = self.latency.lock().unwrap();
        let ms = |id: &str| lat.get(id).copied().unwrap_or(0) / 50;
        let plex = c.plex_servers.iter().map(|s| {
            let id = plex::source_id(&s.machine_id);
            let r = (rules::server_rank(s.owned, &s.kind), ms(&id));
            (id, r)
        });
        let ss = c.subsonic.iter().map(|s| (s.id.clone(), (rules::subsonic_rank(util::is_local_url(&s.url)), ms(&s.id))));
        plex.chain(ss).collect()
    }

    /// Temps de réponse d'une source, retenu pour départager deux copies équivalentes.
    pub(crate) fn note_latency(&self, source: &str, since: Instant) {
        let ms = since.elapsed().as_millis().min(60_000) as u32;
        let mut m = self.latency.lock().unwrap();
        let v = rules::smooth_latency(m.get(source).copied(), ms);
        m.insert(source.to_string(), v);
    }

    /// Garde les groupes de doublons (uid → toutes les copies).
    pub(crate) fn remember(&self, m: &Merger<Track>) {
        let mut map = self.alts.lock().unwrap();
        if map.len() > MAX_ALTS {
            map.clear();
        }
        for g in m.duplicates() {
            let g = Arc::new(g);
            for t in g.iter() {
                map.insert(t.uid.clone(), g.clone());
            }
        }
    }

    /// Copie d'un titre sur une source donnée (lui-même, ou un doublon connu).
    pub(crate) fn copy_on(&self, t: &Track, source: &str) -> Option<Track> {
        if t.source_id == source {
            return Some(t.clone());
        }
        self.alts.lock().unwrap().get(&t.uid).and_then(|g| g.iter().find(|x| x.source_id == source).cloned())
    }

    /// Résultats de l'index et des serveurs réunis : doublons fusionnés, classement commun. La
    /// meilleure réponse d'un serveur ne passe pas devant une meilleure d'un autre ; à égalité,
    /// l'index d'abord (déjà affiché). Approchés plafonnés s'il y a mieux.
    pub(crate) fn merge_search(&self, m: &Query, local: LocalFound, servers: Vec<SearchResults>) -> SearchResults {
        let ranks = self.ranks();
        let prefer = |src: &str| rank_in(&ranks, src);
        let (mut ar, mut al, mut tr) = (Merger::default(), Merger::default(), Merger::default());
        let mut known: HashMap<String, u32> = HashMap::new();
        // L'index suit d'autres champs (artiste de l'album…) : son score compte aussi.
        let mut keep = |uid: &str, s: u32| {
            known.insert(uid.to_string(), s);
        };
        local.artists.into_iter().enumerate().for_each(|(k, (s, x))| {
            keep(&x.uid, s);
            ar.add(x, k, 0);
        });
        local.albums.into_iter().enumerate().for_each(|(k, (s, x))| {
            keep(&x.uid, s);
            al.add(x, k, 0);
        });
        local.tracks.into_iter().enumerate().for_each(|(k, (s, x))| {
            keep(&x.uid, s);
            tr.add(x, k, 0);
        });
        for (o, r) in servers.into_iter().enumerate() {
            let o = o + 1;
            r.artists.into_iter().enumerate().for_each(|(k, x)| ar.add(x, AFTER + k, o));
            r.albums.into_iter().enumerate().for_each(|(k, x)| al.add(x, AFTER + k, o));
            r.tracks.into_iter().enumerate().for_each(|(k, x)| tr.add(x, AFTER + k, o));
        }
        self.remember(&tr);
        // Sans score (trouvé par son nom de tri) : à la fin.
        let best = |uid: &str, s: Option<u32>| s.into_iter().chain(known.get(uid).copied()).min().unwrap_or(u32::MAX);
        fn rank<T>(l: Vec<T>, score: impl Fn(&T) -> u32) -> Vec<(u32, T)> {
            let mut l: Vec<(u32, T)> = l.into_iter().map(|x| (score(&x), x)).collect();
            l.sort_by_key(|x| x.0);
            l
        }
        let mut artists = rank(ar.list(prefer), |x| best(&x.uid, m.score(&[&x.name])));
        let mut albums = rank(al.list(prefer), |x| best(&x.uid, m.score(&[&x.title, &x.artist])));
        let mut tracks = rank(tr.list(prefer), |x| best(&x.uid, m.score(&[&x.title, &x.artist, &x.album])));
        let clean = [artists.first().map(|x| x.0), albums.first().map(|x| x.0), tracks.first().map(|x| x.0)].into_iter().flatten().any(|s| !approx(s));
        cap(&mut artists, clean, |x| x.0);
        cap(&mut albums, clean, |x| x.0);
        cap(&mut tracks, clean, |x| x.0);
        SearchResults {
            artists: artists.into_iter().map(|x| x.1).collect(),
            albums: albums.into_iter().map(|x| x.1).collect(),
            tracks: tracks.into_iter().map(|x| x.1).collect(),
        }
    }

    /// Recherche dans une bibliothèque. Avec `keep`, seulement ce qui répond à la recherche tapée,
    /// les meilleurs d'abord ; sans, la réponse brute du serveur (rapprochements automatiques).
    pub(crate) async fn search(&self, library_id: &str, q: &str, keep: Option<&Query>) -> Res<SearchResults> {
        match parse_library(library_id)? {
            Lib::Plex { source, section } => {
                let path = format!("/hubs/search?query={}&limit=20&sectionId={section}&includeGuids=1", util::enc(q));
                Ok(plex::search_results(&self.plex_get(&source, &path).await?, &source, keep))
            }
            Lib::Subsonic { source } => {
                let p = [("query", q.to_string()), ("artistCount", "10".into()), ("albumCount", "20".into()), ("songCount", "30".into())];
                Ok(subsonic::search_results(&self.ss_call(&source, "search3", &p).await?, &source, keep))
            }
        }
    }

    pub(crate) async fn random(&self, library_id: &str, count: u32) -> Res<Vec<Track>> {
        match parse_library(library_id)? {
            Lib::Plex { source, section } => {
                let path = format!("/library/sections/{section}/all?type=10&sort=random&includeGuids=1&{}", plex::page(0, count));
                Ok(plex::tracks_of(&self.plex_get(&source, &path).await?, &source))
            }
            Lib::Subsonic { source } => {
                let r = self.ss_call(&source, "getRandomSongs", &[("size", count.to_string())]).await?;
                Ok(subsonic::songs(util::arr(&r["randomSongs"], "song"), &source))
            }
        }
    }

    /// Nombre de titres d'une bibliothèque (cache 10 min) ; None si inconnu.
    async fn library_size(&self, library_id: &str) -> Option<u64> {
        if let Some((n, t)) = self.sizes.lock().unwrap().get(library_id) {
            if t.elapsed() < SIZE_TTL {
                return Some(*n);
            }
        }
        let n = match parse_library(library_id).ok()? {
            Lib::Plex { source, section } => {
                let path = format!("/library/sections/{section}/all?type=10&X-Plex-Container-Start=0&X-Plex-Container-Size=0");
                let v = tokio::time::timeout(Duration::from_secs(5), self.plex_get(&source, &path)).await.ok()?.ok()?;
                plex::total_size(&v)
            }
            Lib::Subsonic { source } => {
                let r = tokio::time::timeout(Duration::from_secs(5), self.ss_call(&source, "getScanStatus", &[])).await.ok()?.ok()?;
                Some(util::n(&r["scanStatus"], "count")).filter(|c| *c > 0)? as u64
            }
        };
        self.sizes.lock().unwrap().insert(library_id.to_string(), (n, Instant::now()));
        Some(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(src: &str, id: &str, artist: &str, title: &str, dur: u64) -> Track {
        Track {
            uid: crate::model::uid(src, id), source_id: src.into(), id: id.into(), title: title.into(), artist: artist.into(), album: "Discovery".into(),
            album_id: None, artist_id: None, duration_ms: dur, track_number: 1, disc_number: 1, artwork: None, rating: 0, liked: false,
            part_key: None, codec: String::new(), bitrate: 0, guid: None, mbid: None, gain_db: None, album_gain_db: None, peak: None, album_peak: None, playlist_item_id: None,
        }
    }

    #[test]
    fn merge_rules() {
        let a = t("plex:a", "1", "Daft Punk", "One More Time", 320_000);
        // Même titre ailleurs, accents / casse / espaces différents, 1,5 s d'écart : fusionné.
        let b = t("ss-1", "x", "DAFT  punk", "One more time", 321_500);
        // Trop d'écart de durée : autre version.
        let c = t("ss-2", "y", "Daft Punk", "One More Time", 330_000);
        // GUID Plex identique, texte différent : fusionné par le GUID.
        let mut d = t("plex:b", "9", "Daft Punk", "One More Time (Radio Edit)", 200_000);
        let mut a2 = a.clone();
        a2.guid = Some("plex://track/abc".into());
        d.guid = Some("plex://track/abc".into());
        let mut m = Merger::default();
        for (k, x) in [a2.clone(), b.clone(), c.clone(), d.clone()].into_iter().enumerate() {
            m.add(x, k, 0);
        }
        let l = m.list(|_| 0);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].uid, a2.uid);
        assert_eq!(l[1].uid, c.uid);
        let dups = m.duplicates();
        assert_eq!(dups.len(), 1);
        assert_eq!(dups[0].len(), 3);

        // Deux GUID Plex différents : jamais fusionnés par le texte.
        let mut e = a.clone();
        e.guid = Some("plex://track/1".into());
        let mut f = t("plex:b", "2", "Daft Punk", "One More Time", 320_000);
        f.guid = Some("plex://track/2".into());
        assert_eq!(dedupe(vec![e, f]).list(|_| 0).len(), 2);
        // Deux MBID différents non plus ; un même MBID fusionne malgré des textes différents.
        let mut g = a.clone();
        g.mbid = Some("m1".into());
        let mut h = b.clone();
        h.mbid = Some("m2".into());
        assert_eq!(dedupe(vec![g.clone(), h]).list(|_| 0).len(), 2);
        let mut k = t("ss-3", "z", "Autre", "Nom", 1);
        k.mbid = Some("m1".into());
        assert_eq!(dedupe(vec![g, k]).list(|_| 0).len(), 1);
        // Le même élément du même serveur n'est compté qu'une fois.
        assert_eq!(dedupe(vec![a.clone(), a]).duplicates().len(), 0);
    }

    /// Cas d'essai de la règle commune (mêmes attendus que le bureau).
    #[test]
    fn regle_commune() {
        let with = |mut x: Track, guid: Option<&str>, mbid: Option<&str>| {
            x.guid = guid.map(Into::into);
            x.mbid = mbid.map(Into::into);
            x
        };
        let n = |v: Vec<Track>| dedupe(v).list(|_| 0).len();
        let base = |src: &str, id: &str| t(src, id, "Daft Punk", "One More Time", 320_000);
        // Même GUID sur trois serveurs : un groupe.
        let g = Some("plex://track/x");
        assert_eq!(n(vec![with(base("plex:a", "1"), g, None), with(base("plex:b", "2"), g, None), with(base("plex:c", "3"), g, None)]), 1);
        // Deux éditions (GUID différents) et une copie sans identifiant : jamais un seul groupe,
        // et le même résultat dans tous les ordres.
        let v = [with(base("plex:a", "1"), Some("plex://track/e1"), None), with(base("plex:b", "2"), Some("plex://track/e2"), None), base("ss-1", "x")];
        let orders = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
        let shape = |o: &[usize; 3]| {
            let mut d: Vec<Vec<String>> = dedupe(o.iter().map(|&i| v[i].clone()).collect()).duplicates().into_iter().map(|g| {
                let mut u: Vec<String> = g.into_iter().map(|x| x.uid).collect();
                u.sort();
                u
            }).collect();
            d.sort();
            (dedupe(o.iter().map(|&i| v[i].clone()).collect()).list(|_| 0).len(), d)
        };
        let first = shape(&orders[0]);
        assert_eq!(first.0, 2);
        for o in &orders {
            assert_eq!(shape(o), first);
        }
        // Pont GUID + MBID, quel que soit l'ordre.
        let a = with(t("plex:a", "1", "A", "Un", 200_000), Some("plex://track/x"), None);
        let b = with(t("ss-1", "2", "B", "Deux", 200_000), None, Some("m"));
        let c = with(t("plex:c", "3", "C", "Trois", 200_000), Some("plex://track/x"), Some("m"));
        assert_eq!(n(vec![a.clone(), b.clone(), c.clone()]), 1);
        assert_eq!(n(vec![b, c, a]), 1);
        // Durées : 1,5 s d'écart réunis, 112 s séparés, inconnue d'un seul côté séparés.
        assert_eq!(n(vec![t("plex:a", "1", "Air", "Kelly", 200_000), t("ss-1", "x", "Air", "Kelly", 201_500)]), 1);
        assert_eq!(n(vec![t("plex:a", "1", "Air", "Kelly", 200_000), t("ss-1", "x", "Air", "Kelly", 312_000)]), 2);
        assert_eq!(n(vec![t("plex:a", "1", "Air", "Kelly", 200_000), t("ss-1", "x", "Air", "Kelly", 0)]), 2);
        // Deux copies sur un même serveur : deux entrées.
        assert_eq!(n(vec![t("plex:a", "1", "Air", "Kelly", 200_000), t("plex:a", "2", "Air", "Kelly", 200_000)]), 2);
        // Accents et casse.
        assert_eq!(n(vec![t("plex:a", "1", "Beyoncé", "Halo", 200_000), t("ss-1", "x", "BEYONCE", "HALO", 200_000)]), 1);
        // Artistes homonymes : sans identifiant dans le modèle iOS, réunis par le nom.
        let ar = |src: &str, id: &str| Artist { uid: crate::model::uid(src, id), source_id: src.into(), id: id.into(), name: "Nirvana".into(), artwork: None, album_count: 0, liked: false, guid: None, mbid: None };
        assert_eq!(dedupe(vec![ar("plex:a", "1"), ar("ss-1", "2")]).list(|_| 0).len(), 1);
    }

    #[test]
    fn rank_order_and_albums() {
        let mut m: Merger<Album> = Merger::default();
        let al = |src: &str, title: &str| Album {
            uid: crate::model::uid(src, title), source_id: src.into(), id: title.into(), title: title.into(), artist: "Air".into(), artist_id: None,
            year: 0, track_count: 0, artwork: None, rating: 0, liked: false, kind: String::new(), guid: None, mbid: None,
        };
        m.add(al("ss-1", "Talkie Walkie"), 1, 0);
        m.add(al("ss-1", "Moon Safari"), 0, 0);
        m.add(al("plex:a", "Moon Safari"), 0, 1);
        let l = m.list(|_| 0);
        assert_eq!(l.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), ["Moon Safari", "Talkie Walkie"]);
        assert_eq!(l[0].source_id, "ss-1");
        // La copie montrée est celle du serveur préféré, sans changer l'ordre des œuvres.
        let l = m.list(|src| src != "plex:a");
        assert_eq!(l.iter().map(|a| (a.title.as_str(), a.source_id.as_str())).collect::<Vec<_>>(), [("Moon Safari", "plex:a"), ("Talkie Walkie", "ss-1")]);
        // Identifiants : même MBID malgré deux titres, GUID différents malgré le même titre.
        let with = |mut a: Album, g: Option<&str>, m: Option<&str>| {
            a.guid = g.map(Into::into);
            a.mbid = m.map(Into::into);
            a
        };
        assert_eq!(dedupe(vec![with(al("ss-1", "Moon Safari"), None, Some("m")), with(al("plex:a", "Moon Safari (Deluxe)"), None, Some("m"))]).list(|_| 0).len(), 1);
        assert_eq!(dedupe(vec![with(al("plex:b", "Moon Safari"), Some("plex://album/1"), None), with(al("plex:a", "Moon Safari"), Some("plex://album/2"), None)]).list(|_| 0).len(), 2);
    }

    #[test]
    fn proportional_shares() {
        assert_eq!(shares(&[Some(3000), Some(1000)], 100), vec![75, 25]);
        assert_eq!(shares(&[None, None], 10), vec![5, 5], "tailles inconnues : parts égales");
        assert_eq!(shares(&[Some(1000), None], 10), vec![5, 5], "inconnue = moyenne des connues");
        assert_eq!(shares(&[Some(100_000), Some(1)], 10), vec![10, 1], "au moins un titre par bibliothèque non vide");
        assert_eq!(shares(&[Some(0), Some(10)], 10), vec![0, 10]);
    }

    #[test]
    fn alternates_memory() {
        let dir = std::env::temp_dir().join(format!("larsen-core-test-alts-{}", uuid::Uuid::new_v4().simple()));
        let core = LarsenCore::new(dir.to_string_lossy().into(), Arc::new(crate::store::tests::MemStore::default()));
        let a = t("plex:a", "1", "Air", "Venus", 240_000);
        let b = t("ss-1", "x", "Air", "Venus", 240_000);
        core.inner.remember(&dedupe(vec![a.clone(), b.clone()]));
        assert_eq!(core.track_alternates(a.clone()), vec![b.clone()]);
        assert_eq!(core.inner.copy_on(&a, "ss-1"), Some(b));
        assert!(core.track_alternates(t("ss-9", "q", "X", "Y", 1)).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Ce que l'index a déjà fait afficher garde son ordre quand les serveurs répondent.
    #[test]
    fn recherche_reunie() {
        let dir = std::env::temp_dir().join(format!("larsen-core-test-search-{}", uuid::Uuid::new_v4().simple()));
        let core = LarsenCore::new(dir.to_string_lossy().into(), Arc::new(crate::store::tests::MemStore::default()));
        let q = Query::new("radiohead");
        let l = |id: &str, title: &str| {
            let x = t("plex:a", id, "Radiohead", title, 200_000);
            (q.score(&[&x.title, &x.artist, &x.album]).unwrap(), x)
        };
        let local = || LocalFound { tracks: vec![l("1", "Creep"), l("2", "Karma Police")], ..Default::default() };
        let titles = |r: SearchResults| r.tracks.into_iter().map(|t| t.title).collect::<Vec<_>>();
        assert_eq!(titles(core.inner.merge_search(&q, local(), vec![])), ["Creep", "Karma Police"]);
        let near: Vec<Track> = (0..6).map(|i| t("ss-1", &format!("n{i}"), "Radiohaed", &format!("Titre {i}"), 1000)).collect();
        let server = SearchResults { tracks: [vec![t("ss-1", "x", "Radiohead", "Creep", 200_500), t("ss-1", "y", "Radiohead", "Airbag", 1)], near].concat(), ..Default::default() };
        let all = titles(core.inner.merge_search(&q, local(), vec![server]));
        assert_eq!(all, ["Creep", "Karma Police", "Airbag", "Titre 0", "Titre 1", "Titre 2"], "doublon fondu, approchés à la fin et trois au plus");
        let _ = std::fs::remove_dir_all(dir);
    }
}

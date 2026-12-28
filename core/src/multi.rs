//! Bibliothèque commune (repris de ui/multi.js du bureau) : la recherche et le mix aléatoire
//! puisent dans plusieurs bibliothèques (Plex, y compris des amis, et Subsonic), interrogées
//! en parallèle ; une bibliothèque lente ou hors ligne est ignorée.
//!
//! Dédoublonnage (`Merger`, comme multi.js `merger`) : même GUID Plex, sinon même MBID, sinon
//! artiste / album / titre normalisés (+ durée à ±2 s pour un titre), sauf si deux identifiants
//! se contredisent. Les groupes de doublons de titres sont gardés en mémoire : `track_alternates`
//! propose une autre copie quand un serveur ne répond pas.

use crate::matching::Query;
use crate::model::*;
use crate::util::{self, norm};
use crate::{on_rt, parse_library, plex, subsonic, Inner, LarsenCore, Lib, Res};
use futures::future::join_all;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SEARCH_TIMEOUT: Duration = Duration::from_secs(4);
const RANDOM_TIMEOUT: Duration = Duration::from_secs(8);
const SIZE_TTL: Duration = Duration::from_secs(600);
/// Au-delà, la mémoire des doublons repart de zéro.
const MAX_ALTS: usize = 20_000;

/// Clés de dédoublonnage d'un élément.
pub struct Keys {
    src: String,
    id: String,
    guid: Option<String>,
    mbid: Option<String>,
    text: String,
    duration_ms: Option<u64>,
}

pub trait Mergeable: Clone {
    fn keys(&self) -> Keys;
}

impl Mergeable for Track {
    fn keys(&self) -> Keys {
        Keys {
            src: self.source_id.clone(),
            id: self.id.clone(),
            guid: self.guid.clone().filter(|g| g.starts_with("plex://")),
            mbid: self.mbid.clone().filter(|m| !m.is_empty()),
            text: format!("{}|{}|{}", norm(&self.artist), norm(&self.album), norm(&self.title)),
            duration_ms: Some(self.duration_ms),
        }
    }
}

impl Mergeable for Album {
    fn keys(&self) -> Keys {
        Keys { src: self.source_id.clone(), id: self.id.clone(), guid: None, mbid: None, text: format!("{}|{}", norm(&self.artist), norm(&self.title)), duration_ms: None }
    }
}

impl Mergeable for Artist {
    fn keys(&self) -> Keys {
        Keys { src: self.source_id.clone(), id: self.id.clone(), guid: None, mbid: None, text: norm(&self.name), duration_ms: None }
    }
}

struct Group<T> {
    alts: Vec<(T, Keys)>,
    rank: usize,
    order: usize,
}

pub struct Merger<T> {
    groups: Vec<Group<T>>,
    by_guid: HashMap<String, usize>,
    by_mb: HashMap<String, usize>,
    by_text: HashMap<String, Vec<usize>>,
}

impl<T: Mergeable> Default for Merger<T> {
    fn default() -> Self {
        Self { groups: Vec::new(), by_guid: HashMap::new(), by_mb: HashMap::new(), by_text: HashMap::new() }
    }
}

impl<T: Mergeable> Merger<T> {
    /// `rank` : position dans sa liste ; `order` : rang de la bibliothèque (départage).
    pub fn add(&mut self, item: T, rank: usize, order: usize) {
        let k = item.keys();
        let mut g = k.guid.as_ref().and_then(|x| self.by_guid.get(x)).or_else(|| k.mbid.as_ref().and_then(|x| self.by_mb.get(x))).copied();
        if g.is_none() {
            g = self.by_text.get(&k.text).and_then(|cands| {
                cands.iter().copied().find(|&c| {
                    let alts = &self.groups[c].alts;
                    let first = &alts[0].1;
                    // Repli texte seulement si les identifiants ne se contredisent pas.
                    (k.guid.is_none() || first.guid.is_none())
                        && !k.mbid.as_ref().is_some_and(|m| alts.iter().any(|(_, x)| x.mbid.as_ref().is_some_and(|y| y != m)))
                        && match (k.duration_ms, first.duration_ms) {
                            (Some(a), Some(b)) => a.abs_diff(b) <= 2000,
                            _ => true,
                        }
                })
            });
        }
        let g = match g {
            Some(g) => g,
            None => {
                self.groups.push(Group { alts: Vec::new(), rank, order });
                self.groups.len() - 1
            }
        };
        // Un même élément d'un même serveur ne compte qu'une fois.
        if self.groups[g].alts.iter().any(|(_, x)| x.src == k.src && x.id == k.id) {
            return;
        }
        self.groups[g].rank = self.groups[g].rank.min(rank);
        if let Some(x) = &k.guid {
            self.by_guid.insert(x.clone(), g);
        }
        if let Some(x) = &k.mbid {
            self.by_mb.insert(x.clone(), g);
        }
        let t = self.by_text.entry(k.text.clone()).or_default();
        if !t.contains(&g) {
            t.push(g);
        }
        self.groups[g].alts.push((item, k));
    }

    fn sorted(&self) -> Vec<&Group<T>> {
        let mut v: Vec<&Group<T>> = self.groups.iter().collect();
        v.sort_by_key(|g| (g.rank, g.order));
        v
    }

    /// Un élément par groupe (la première copie rencontrée), dans l'ordre de pertinence.
    pub fn list(&self) -> Vec<T> {
        self.sorted().into_iter().map(|g| g.alts[0].0.clone()).collect()
    }

    /// Groupes d'au moins deux copies.
    pub fn duplicates(&self) -> Vec<Vec<T>> {
        self.groups.iter().filter(|g| g.alts.len() > 1).map(|g| g.alts.iter().map(|(t, _)| t.clone()).collect()).collect()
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
    /// Recherche dans plusieurs bibliothèques en parallèle (4 s chacune au plus ; une bibliothèque
    /// en échec est ignorée), résultats fusionnés et dédoublonnés.
    pub async fn search_multi(&self, library_ids: Vec<String>, query: String) -> Res<SearchResults> {
        let i = self.inner.clone();
        on_rt(async move {
            let q = query.trim().to_string();
            if q.is_empty() {
                return Ok(SearchResults::default());
            }
            let m = Query::new(&q);
            let jobs = library_ids.iter().map(|l| tokio::time::timeout(SEARCH_TIMEOUT, i.search(l, &q, Some(&m))));
            let (mut ar, mut al, mut tr) = (Merger::default(), Merger::default(), Merger::default());
            for (o, r) in join_all(jobs).await.into_iter().enumerate() {
                let Ok(Ok(r)) = r else { continue };
                r.artists.into_iter().enumerate().for_each(|(k, x)| ar.add(x, k, o));
                r.albums.into_iter().enumerate().for_each(|(k, x)| al.add(x, k, o));
                r.tracks.into_iter().enumerate().for_each(|(k, x)| tr.add(x, k, o));
            }
            i.remember(&tr);
            // Classement commun : la meilleure réponse d'un serveur ne passe pas devant une meilleure
            // d'un autre. Sans score ici (trouvé par son nom de tri) : à la fin.
            Ok(SearchResults {
                artists: m.sort(ar.list(), |x| m.score(&[&x.name])),
                albums: m.sort(al.list(), |x| m.score(&[&x.title, &x.artist])),
                tracks: m.sort(tr.list(), |x| m.score(&[&x.title, &x.artist, &x.album])),
            })
        })
        .await
    }

    /// Autres copies connues d'un titre (recherches et mix multi-bibliothèques précédents),
    /// pour basculer quand son serveur est hors ligne.
    pub fn track_alternates(&self, track: Track) -> Vec<Track> {
        let alts = self.inner.alts.lock().unwrap().get(&track.uid).cloned();
        alts.map(|g| g.iter().filter(|t| t.uid != track.uid).cloned().collect()).unwrap_or_default()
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
            let mut out = m.list();
            util::shuffle(&mut out);
            out.truncate(n as usize);
            Ok(out)
        })
        .await
    }
}

impl Inner {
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
            part_key: None, codec: String::new(), bitrate: 0, guid: None, mbid: None, gain_db: None, album_gain_db: None, playlist_item_id: None,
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
        let l = m.list();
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
        assert_eq!(dedupe(vec![e, f]).list().len(), 2);
        // Deux MBID différents non plus ; un même MBID fusionne malgré des textes différents.
        let mut g = a.clone();
        g.mbid = Some("m1".into());
        let mut h = b.clone();
        h.mbid = Some("m2".into());
        assert_eq!(dedupe(vec![g.clone(), h]).list().len(), 2);
        let mut k = t("ss-3", "z", "Autre", "Nom", 1);
        k.mbid = Some("m1".into());
        assert_eq!(dedupe(vec![g, k]).list().len(), 1);
        // Le même élément du même serveur n'est compté qu'une fois.
        assert_eq!(dedupe(vec![a.clone(), a]).duplicates().len(), 0);
    }

    #[test]
    fn rank_order_and_albums() {
        let mut m: Merger<Album> = Merger::default();
        let al = |src: &str, title: &str| Album {
            uid: crate::model::uid(src, title), source_id: src.into(), id: title.into(), title: title.into(), artist: "Air".into(), artist_id: None,
            year: 0, track_count: 0, artwork: None, rating: 0, liked: false, kind: String::new(),
        };
        m.add(al("ss-1", "Talkie Walkie"), 1, 0);
        m.add(al("ss-1", "Moon Safari"), 0, 0);
        m.add(al("plex:a", "Moon Safari"), 0, 1);
        let l = m.list();
        assert_eq!(l.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), ["Moon Safari", "Talkie Walkie"]);
        assert_eq!(l[0].source_id, "ss-1");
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
}

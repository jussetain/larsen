//! Découverte (repris de ui/discover.js et ui/subsonic.js du bureau) : radios d'un titre, d'un
//! album ou d'un artiste, artistes similaires, genres, décennies, voyage dans le temps.
//!
//! Plex : voisins soniques (/nearest, analyse sonique du serveur) ; à défaut, les titres de
//! l'artiste mélangés. Subsonic : getSimilarSongs / getSimilarSongs2 / getArtistInfo2 ;
//! pas de décennies (liste vide), mais le voyage dans le temps passe par getRandomSongs.
//! Une radio renvoie une liste à jouer ; on la rallonge en rappelant la radio du dernier titre.

use crate::browse::decade_year;
use crate::model::*;
use crate::util::{self, arr, enc};
use crate::{check_id, is_plex, on_rt, parse_library, plex, subsonic, Inner, LarsenCore, Lib, Res};
use futures::future::join_all;
use std::collections::{HashMap, HashSet};

/// Taille d'une fournée de radio.
const RADIO: usize = 30;

/// Au plus `max` titres par artiste (variété de la radio).
pub fn cap_per_artist(list: Vec<Track>, max: usize) -> Vec<Track> {
    let mut n: HashMap<String, usize> = HashMap::new();
    list.into_iter()
        .filter(|t| {
            let c = n.entry(t.artist_id.clone().unwrap_or_else(|| t.artist.clone())).or_default();
            *c += 1;
            *c <= max
        })
        .collect()
}

/// Mélange, sans doublon ni titres exclus, au plus 3 par artiste.
fn radio_mix(list: Vec<Track>, exclude: &HashSet<String>) -> Vec<Track> {
    let mut seen = exclude.clone();
    let mut v: Vec<Track> = list.into_iter().filter(|t| seen.insert(t.uid.clone())).collect();
    util::shuffle(&mut v);
    let mut v = cap_per_artist(v, 3);
    v.truncate(RADIO);
    v
}

#[uniffi::export]
impl LarsenCore {
    /// Radio d'un titre (le titre lui-même n'y figure pas).
    pub async fn radio_for_track(&self, track: Track) -> Res<Vec<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&track.id)?;
            let src = &track.source_id;
            let skip = HashSet::from([track.uid.clone()]);
            if !is_plex(src) {
                let r = i.ss_call(src, "getSimilarSongs", &[("id", id.to_string()), ("count", "50".into())]).await?;
                return Ok(radio_mix(subsonic::songs(arr(&r["similarSongs"], "song"), src), &skip));
            }
            let mut near = i.nearest(src, id, 40).await;
            if near.is_empty() {
                near = i.artist_tracks(src, track.artist_id.as_deref()).await;
            }
            Ok(radio_mix(near, &skip))
        })
        .await
    }

    /// Radio d'un album : voisins soniques de quelques-uns de ses titres.
    pub async fn radio_for_album(&self, album: Album) -> Res<Vec<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&album.id)?;
            let src = &album.source_id;
            if !is_plex(src) {
                let r = i.ss_call(src, "getSimilarSongs", &[("id", id.to_string()), ("count", "50".into())]).await?;
                return Ok(radio_mix(subsonic::songs(arr(&r["similarSongs"], "song"), src), &HashSet::new()));
            }
            let mut own = plex::tracks_of(&i.plex_get(src, &format!("/library/metadata/{id}/children?includeGuids=1")).await?, src);
            util::shuffle(&mut own);
            let seeds: Vec<&Track> = own.iter().take(3).collect();
            let near: Vec<Track> = join_all(seeds.iter().map(|t| i.nearest(src, &t.id, 20))).await.into_iter().flatten().collect();
            if !near.is_empty() {
                return Ok(radio_mix(near, &HashSet::new()));
            }
            let mut pool = i.artist_tracks(src, album.artist_id.as_deref()).await;
            if pool.is_empty() {
                pool = own;
            }
            Ok(radio_mix(pool, &HashSet::new()))
        })
        .await
    }

    /// Radio d'un artiste : lui et quelques artistes soniquement proches (Plex), ou getSimilarSongs2.
    pub async fn radio_for_artist(&self, artist: Artist) -> Res<Vec<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&artist.id)?;
            let src = &artist.source_id;
            if !is_plex(src) {
                let r = i.ss_call(src, "getSimilarSongs2", &[("id", id.to_string()), ("count", "50".into())]).await?;
                return Ok(radio_mix(subsonic::songs(arr(&r["similarSongs2"], "song"), src), &HashSet::new()));
            }
            let mut pool: Vec<String> = match i.plex_get(src, &format!("/library/metadata/{id}/nearest?limit=15")).await {
                Ok(v) => plex::artists_of(&v, src).into_iter().map(|a| a.id).filter(|x| x != id).collect(),
                Err(_) => Vec::new(),
            };
            util::shuffle(&mut pool);
            let chosen: Vec<String> = std::iter::once(id.to_string()).chain(pool.into_iter().take(3)).collect();
            let got = join_all(chosen.iter().map(|a| i.artist_tracks(src, Some(a)))).await;
            let list: Vec<Track> = got
                .into_iter()
                .flat_map(|mut ts| {
                    util::shuffle(&mut ts);
                    ts.truncate(8);
                    ts
                })
                .collect();
            Ok(radio_mix(list, &HashSet::new()))
        })
        .await
    }

    /// Artistes similaires (Plex : voisins soniques, sinon /related ; Subsonic : getArtistInfo2).
    pub async fn similar_artists(&self, artist: Artist) -> Res<Vec<Artist>> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&artist.id)?;
            let src = &artist.source_id;
            if !is_plex(src) {
                let r = i.ss_call(src, "getArtistInfo2", &[("id", id.to_string()), ("count", "20".into())]).await?;
                return Ok(subsonic::similar_artists(&r, src));
            }
            let near = match i.plex_get(src, &format!("/library/metadata/{id}/nearest?limit=20")).await {
                Ok(v) => plex::artists_of(&v, src),
                Err(_) => Vec::new(),
            };
            let mut out: Vec<Artist> = near.into_iter().filter(|a| a.id != id).collect();
            if out.is_empty() {
                if let Ok(v) = i.plex_get(src, &format!("/library/metadata/{id}/related")).await {
                    out = plex::related_artists(&v, src).into_iter().filter(|a| a.id != id).collect();
                }
            }
            let mut seen = HashSet::new();
            out.retain(|a| seen.insert(a.id.clone()));
            Ok(out)
        })
        .await
    }

    /// Genres de la bibliothèque (`id` : filtre de `albums_filtered`).
    pub async fn genres(&self, library_id: String) -> Res<Vec<Tag>> {
        let i = self.inner.clone();
        on_rt(async move {
            match parse_library(&library_id)? {
                Lib::Plex { source, section } => Ok(plex::tags_of(&i.plex_get(&source, &format!("/library/sections/{section}/genre?type=9")).await?)),
                Lib::Subsonic { source } => Ok(subsonic::genres(&i.ss_call(&source, "getGenres", &[]).await?)),
            }
        })
        .await
    }

    /// Décennies de la bibliothèque, dans l'ordre (Plex seulement ; vide pour Subsonic).
    pub async fn decades(&self, library_id: String) -> Res<Vec<Tag>> {
        let i = self.inner.clone();
        on_rt(async move {
            match parse_library(&library_id)? {
                Lib::Plex { source, section } => {
                    let mut t = plex::tags_of(&i.plex_get(&source, &format!("/library/sections/{section}/decade?type=9")).await?);
                    t.sort_by(|a, b| a.id.cmp(&b.id));
                    Ok(t)
                }
                Lib::Subsonic { .. } => Ok(Vec::new()),
            }
        })
        .await
    }

    /// Titres au hasard d'une décennie (« 1990 », `id` d'un Tag de `decades`).
    pub async fn time_travel(&self, library_id: String, decade: String, count: u32) -> Res<Vec<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            let count = count.clamp(1, 200);
            match parse_library(&library_id)? {
                Lib::Plex { source, section } => {
                    // Comme le bureau : albums de la décennie tirés au hasard, deux titres de chacun.
                    let n_albums = (count / 2).clamp(5, 50);
                    let path = format!("/library/sections/{section}/all?type=9&decade={}&sort=random&{}", enc(decade.trim()), plex::page(0, n_albums));
                    let albums = plex::albums_of(&i.plex_get(&source, &path).await?, &source);
                    let got = join_all(albums.iter().filter(|a| check_id(&a.id).is_ok()).map(|a| {
                        let (i, source) = (&i, &source);
                        async move {
                            let mut ts = match i.plex_get(source, &format!("/library/metadata/{}/children?includeGuids=1", a.id)).await {
                                Ok(v) => plex::tracks_of(&v, source),
                                Err(_) => Vec::new(),
                            };
                            util::shuffle(&mut ts);
                            ts.truncate(2);
                            ts
                        }
                    }))
                    .await;
                    let mut out: Vec<Track> = got.into_iter().flatten().collect();
                    util::shuffle(&mut out);
                    out.truncate(count as usize);
                    Ok(out)
                }
                Lib::Subsonic { source } => {
                    let y = decade_year(&decade).ok_or("Décennie invalide.")?;
                    let p = [("size", count.to_string()), ("fromYear", y.to_string()), ("toYear", (y + 9).to_string())];
                    let r = i.ss_call(&source, "getRandomSongs", &p).await?;
                    Ok(subsonic::songs(arr(&r["randomSongs"], "song"), &source))
                }
            }
        })
        .await
    }
}

impl Inner {
    /// Voisins soniques d'un titre Plex ; vide sans analyse sonique.
    async fn nearest(&self, src: &str, id: &str, limit: u32) -> Vec<Track> {
        let path = format!("/library/metadata/{id}/nearest?limit={limit}&maxDistance=0.3&includeGuids=1");
        self.plex_get(src, &path).await.map(|v| plex::tracks_of(&v, src)).unwrap_or_default()
    }

    /// Tous les titres d'un artiste Plex (vide en cas d'échec).
    async fn artist_tracks(&self, src: &str, artist_id: Option<&str>) -> Vec<Track> {
        let Some(a) = artist_id.filter(|a| check_id(a).is_ok()) else { return Vec::new() };
        self.plex_get(src, &format!("/library/metadata/{a}/allLeaves?includeGuids=1")).await.map(|v| plex::tracks_of(&v, src)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radio_variety() {
        let t = |id: &str, artist: &str| Track {
            uid: format!("plex:a|{id}"), source_id: "plex:a".into(), id: id.into(), title: id.into(), artist: artist.into(), album: String::new(),
            album_id: None, artist_id: None, duration_ms: 0, track_number: 0, disc_number: 1, artwork: None, rating: 0, liked: false,
            part_key: None, codec: String::new(), bitrate: 0, guid: None, mbid: None, gain_db: None, album_gain_db: None, playlist_item_id: None,
        };
        let list = vec![t("1", "A"), t("2", "A"), t("3", "A"), t("4", "B"), t("1", "A")];
        assert_eq!(cap_per_artist(list.clone(), 2).len(), 3, "au plus deux de A (le doublon compte) + B");
        let r = radio_mix(list, &HashSet::from(["plex:a|4".to_string()]));
        assert_eq!(r.len(), 3, "doublon et titre exclu retirés");
        assert!(r.iter().all(|x| x.artist == "A"));
    }
}

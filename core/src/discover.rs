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

/// Mélange, sans doublon ni titres exclus, au plus 3 par artiste quand la radio réunit assez
/// d'artistes (sinon, sans voisins soniques, on n'aurait que 3 titres).
fn radio_mix(list: Vec<Track>, exclude: &HashSet<String>) -> Vec<Track> {
    let mut seen = exclude.clone();
    let mut v: Vec<Track> = list.into_iter().filter(|t| seen.insert(t.uid.clone())).collect();
    util::shuffle(&mut v);
    let artists: HashSet<String> = v.iter().map(|t| t.artist_id.clone().unwrap_or_else(|| t.artist.clone())).collect();
    let mut v = if artists.len() >= 4 { cap_per_artist(v, 3) } else { v };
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
                near = i.artist_pool(src, track.artist_id.as_deref()).await;
            }
            Ok(radio_mix(near, &skip))
        })
        .await
    }

    /// Titres proches d'un titre, le plus proche d'abord (vide si le serveur ne sait pas).
    pub async fn similar_tracks(&self, track: Track) -> Res<Vec<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&track.id)?;
            let src = &track.source_id;
            let mut l = if is_plex(src) {
                i.nearest(src, id, 50).await
            } else {
                subsonic::songs(arr(&i.ss_call(src, "getSimilarSongs", &[("id", id.to_string()), ("count", "50".into())]).await?["similarSongs"], "song"), src)
            };
            l.retain(|t| t.uid != track.uid);
            Ok(l)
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
            let mut pool = i.artist_pool(src, album.artist_id.as_deref()).await;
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
            let list = i.artist_pool(src, Some(id)).await;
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

    /// Étiquettes proposées en radio : genres ou ambiances de la bibliothèque (Subsonic :
    /// genres seulement).
    pub async fn radio_tags(&self, library_id: String, kind: RadioKind) -> Res<Vec<Tag>> {
        let i = self.inner.clone();
        on_rt(async move {
            match parse_library(&library_id)? {
                Lib::Plex { source, section } => Ok(plex::tags_of(&i.plex_get(&source, &format!("/library/sections/{section}/{}?type=9", field(kind))).await?)),
                Lib::Subsonic { source } if kind == RadioKind::Genre => Ok(subsonic::genres(&i.ss_call(&source, "getGenres", &[]).await?)),
                Lib::Subsonic { .. } => Ok(Vec::new()),
            }
        })
        .await
    }

    /// Radio d'un genre ou d'une ambiance (`tag` : `id` d'un Tag de `radio_tags`).
    pub async fn radio_for_tag(&self, library_id: String, kind: RadioKind, tag: String) -> Res<Vec<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            match parse_library(&library_id)? {
                Lib::Plex { source, section } => {
                    let list = i.from_albums(&source, &section, &format!("{}={}", field(kind), enc(tag.trim())), 15).await?;
                    Ok(radio_mix(list, &HashSet::new()))
                }
                Lib::Subsonic { source } => {
                    if kind != RadioKind::Genre {
                        return Ok(Vec::new());
                    }
                    let r = i.ss_call(&source, "getRandomSongs", &[("size", RADIO.to_string()), ("genre", tag)]).await?;
                    Ok(subsonic::songs(arr(&r["randomSongs"], "song"), &source))
                }
            }
        })
        .await
    }

    /// Albums proches d'un album (Plex : voisins soniques, sinon albums liés ; Subsonic : albums
    /// des titres similaires à l'artiste).
    pub async fn similar_albums(&self, album: Album) -> Res<Vec<Album>> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&album.id)?;
            let src = &album.source_id;
            let mut out: Vec<Album> = if is_plex(src) {
                let near = i.plex_get(src, &format!("/library/metadata/{id}/nearest?limit=20")).await.map(|v| plex::albums_of(&v, src)).unwrap_or_default();
                if near.iter().any(|a| a.id != id) {
                    near
                } else {
                    plex::related_albums(&i.plex_get(src, &format!("/library/metadata/{id}/related")).await?, src)
                }
            } else {
                let Some(artist) = album.artist_id.as_deref() else { return Ok(Vec::new()) };
                let r = i.ss_call(src, "getSimilarSongs2", &[("id", check_id(artist)?.to_string()), ("count", "60".into())]).await?;
                subsonic::albums_of_songs(arr(&r["similarSongs2"], "song"), src)
            };
            let mut seen = HashSet::from([id.to_string()]);
            out.retain(|a| seen.insert(a.id.clone()));
            out.truncate(20);
            Ok(out)
        })
        .await
    }

    /// Biographie d'un artiste, en texte simple (vide si le serveur n'en a pas).
    pub async fn artist_biography(&self, artist: Artist) -> Res<String> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&artist.id)?;
            let src = &artist.source_id;
            if is_plex(src) {
                let v = i.plex_get(src, &format!("/library/metadata/{id}")).await?;
                return Ok(plex::items(&v).first().map(|m| util::s(m, "summary").trim().to_string()).unwrap_or_default());
            }
            let r = i.ss_call(src, "getArtistInfo2", &[("id", id.to_string()), ("count", "0".into())]).await?;
            Ok(plain_text(&util::s(&r["artistInfo2"], "biography")))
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
                    let mut out = i.from_albums(&source, &section, &format!("decade={}", enc(decade.trim())), n_albums).await?;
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

/// Champ de filtre Plex d'une étiquette.
fn field(kind: RadioKind) -> &'static str {
    match kind {
        RadioKind::Genre => "genre",
        RadioKind::Mood => "mood",
    }
}

/// Texte d'une biographie Subsonic : sans balises ni le lien « Read more on Last.fm » de la fin.
fn plain_text(html: &str) -> String {
    let body = html.rfind("<a ").filter(|i| html[*i..].to_ascii_lowercase().contains("last.fm")).map_or(html, |i| &html[..i]);
    let mut out = String::new();
    let mut tag = false;
    for c in body.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    for (e, c) in [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&#34;", "\""), ("&nbsp;", " "), ("&amp;", "&")] {
        out = out.replace(e, c);
    }
    out.trim().to_string()
}

impl Inner {
    /// Deux titres de chacun des `n` albums tirés au hasard qui répondent au filtre (comme le bureau).
    async fn from_albums(&self, source: &str, section: &str, filter: &str, n: u32) -> Res<Vec<Track>> {
        let path = format!("/library/sections/{section}/all?type=9&{filter}&sort=random&{}", plex::page(0, n));
        let albums = plex::albums_of(&self.plex_get(source, &path).await?, source);
        let got = join_all(albums.iter().filter(|a| check_id(&a.id).is_ok()).map(|a| async move {
            let mut ts = match self.plex_get(source, &format!("/library/metadata/{}/children?includeGuids=1", a.id)).await {
                Ok(v) => plex::tracks_of(&v, source),
                Err(_) => Vec::new(),
            };
            util::shuffle(&mut ts);
            ts.truncate(2);
            ts
        }))
        .await;
        Ok(got.into_iter().flatten().collect())
    }

    /// Voisins soniques d'un titre Plex ; vide sans analyse sonique.
    async fn nearest(&self, src: &str, id: &str, limit: u32) -> Vec<Track> {
        let path = format!("/library/metadata/{id}/nearest?limit={limit}&maxDistance=0.3&includeGuids=1");
        self.plex_get(src, &path).await.map(|v| plex::tracks_of(&v, src)).unwrap_or_default()
    }

    /// Tous les titres d'un artiste Plex (vide en cas d'échec).
    /// Repli des radios sans voisins soniques : titres de l'artiste et de quelques artistes liés.
    async fn artist_pool(&self, src: &str, artist_id: Option<&str>) -> Vec<Track> {
        let Some(a) = artist_id.filter(|a| check_id(a).is_ok()) else { return Vec::new() };
        let mut related: Vec<String> = match self.plex_get(src, &format!("/library/metadata/{a}/nearest?limit=15")).await {
            Ok(v) => plex::artists_of(&v, src).into_iter().map(|x| x.id).filter(|x| x != a).collect(),
            Err(_) => Vec::new(),
        };
        if related.is_empty() {
            if let Ok(v) = self.plex_get(src, &format!("/library/metadata/{a}/related")).await {
                related = plex::related_artists(&v, src).into_iter().map(|x| x.id).filter(|x| x != a).collect();
            }
        }
        util::shuffle(&mut related);
        related.dedup();
        let chosen: Vec<String> = std::iter::once(a.to_string()).chain(related.into_iter().take(5)).collect();
        let per = if chosen.len() > 1 { 10 } else { RADIO };
        join_all(chosen.iter().map(|x| self.artist_tracks(src, Some(x))))
            .await
            .into_iter()
            .flat_map(|mut ts| {
                util::shuffle(&mut ts);
                ts.truncate(per);
                ts
            })
            .collect()
    }

    async fn artist_tracks(&self, src: &str, artist_id: Option<&str>) -> Vec<Track> {
        let Some(a) = artist_id.filter(|a| check_id(a).is_ok()) else { return Vec::new() };
        self.plex_get(src, &format!("/library/metadata/{a}/allLeaves?includeGuids=1")).await.map(|v| plex::tracks_of(&v, src)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn biographie() {
        assert_eq!(plain_text("Duo &amp; machines.\n<b>Paris</b>. <a target='_blank' href=\"https://www.last.fm/music/X\">Read more on Last.fm</a>"), "Duo & machines.\nParis.");
        assert_eq!(plain_text(""), "");
        assert_eq!(plain_text("Voir <a href='x'>le site</a>."), "Voir le site.");
    }

    #[test]
    fn radio_variety() {
        let t = |id: &str, artist: &str| Track {
            uid: format!("plex:a|{id}"), source_id: "plex:a".into(), id: id.into(), title: id.into(), artist: artist.into(), album: String::new(),
            album_id: None, artist_id: None, duration_ms: 0, track_number: 0, disc_number: 1, artwork: None, rating: 0, liked: false,
            part_key: None, codec: String::new(), bitrate: 0, guid: None, mbid: None, gain_db: None, album_gain_db: None, peak: None, album_peak: None, playlist_item_id: None,
        };
        let list = vec![t("1", "A"), t("2", "A"), t("3", "A"), t("4", "B"), t("1", "A")];
        assert_eq!(cap_per_artist(list.clone(), 2).len(), 3, "au plus deux de A (le doublon compte) + B");
        let r = radio_mix(list, &HashSet::from(["plex:a|4".to_string()]));
        assert_eq!(r.len(), 3, "doublon et titre exclu retirés");
        assert!(r.iter().all(|x| x.artist == "A"));
    }
}

//! Vues de la bibliothèque (repris de ui/library.js du bureau) : albums triés et filtrés, vue
//! Titres, et infos techniques d'un titre (ui/nowplaying.js).
//!
//! Subsonic n'a pas tous les tris ni tous les filtres : genre et décennie passent par
//! getAlbumList2 (byGenre / byYear), « non écoutés » et « notés » sont filtrés sur la page
//! reçue (une page peut donc compter moins d'albums que demandé).

use crate::model::*;
use crate::util::{arr, enc, n};
use crate::{check_id, is_plex, on_rt, parse_library, plex, subsonic, LarsenCore, Lib, Res};
use serde_json::Value;

pub fn plex_album_sort(sort: AlbumSort) -> &'static str {
    match sort {
        AlbumSort::Title => "titleSort",
        AlbumSort::Artist => "artist.titleSort,album.titleSort",
        AlbumSort::RecentlyAdded => "addedAt:desc",
        AlbumSort::Year => "year:desc",
        AlbumSort::RecentlyPlayed => "lastViewedAt:desc",
        AlbumSort::MostPlayed => "viewCount:desc",
        AlbumSort::Rating => "userRating:desc",
        AlbumSort::Random => "random",
    }
}

/// Filtres Plex (library.js `filterQuery`), chacun précédé de « & ».
pub fn plex_album_filter(f: &AlbumFilter) -> String {
    let mut q = String::new();
    if let Some(g) = f.genre.as_deref().filter(|g| !g.is_empty()) {
        q.push_str(&format!("&genre={}", enc(g)));
    }
    if let Some(d) = f.decade.as_deref().filter(|d| !d.is_empty()) {
        q.push_str(&format!("&decade={}", enc(d)));
    }
    if f.unplayed {
        q.push_str("&unwatchedLeaves=1");
    }
    if f.rated {
        q.push_str("&userRating%3E%3E=0");
    }
    q
}

/// « 1990 », « 1990s », « 90s » → 1990.
pub fn decade_year(d: &str) -> Option<u32> {
    let digits: String = d.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    let y: u32 = digits.parse().ok()?;
    let y = match digits.len() {
        2 => 1900 + y,
        4 => y,
        _ => return None,
    };
    Some(y - y % 10)
}

pub fn subsonic_album_params(sort: AlbumSort, f: &AlbumFilter) -> Vec<(&'static str, String)> {
    if let Some(g) = f.genre.as_deref().filter(|g| !g.is_empty()) {
        return vec![("type", "byGenre".into()), ("genre", g.into())];
    }
    if let Some(y) = f.decade.as_deref().and_then(decade_year) {
        return vec![("type", "byYear".into()), ("fromYear", y.to_string()), ("toYear", (y + 9).to_string())];
    }
    let ty = match sort {
        AlbumSort::Title => "alphabeticalByName",
        AlbumSort::Artist => "alphabeticalByArtist",
        AlbumSort::RecentlyAdded => "newest",
        AlbumSort::RecentlyPlayed => "recent",
        AlbumSort::MostPlayed => "frequent",
        AlbumSort::Rating => "highest",
        AlbumSort::Random => "random",
        AlbumSort::Year => return vec![("type", "byYear".into()), ("fromYear", "9999".into()), ("toYear", "0".into())],
    };
    vec![("type", ty.into())]
}

/// Albums d'une page getAlbumList2, avec les filtres que l'API ne sait pas appliquer.
pub fn subsonic_albums(r: &Value, src: &str, f: &AlbumFilter) -> Vec<Album> {
    let decade = f.decade.as_deref().and_then(decade_year).filter(|_| f.genre.as_deref().is_some_and(|g| !g.is_empty()));
    arr(&r["albumList2"], "album")
        .iter()
        .filter(|a| !f.unplayed || n(a, "playCount") == 0)
        .filter(|a| !f.rated || n(a, "userRating") > 0)
        .filter(|a| decade.is_none_or(|d| (d..d + 10).contains(&(n(a, "year") as u32))))
        .map(|a| subsonic::album(a, src))
        .collect()
}

pub fn plex_track_sort(sort: TrackSort) -> &'static str {
    match sort {
        TrackSort::Title => "titleSort",
        TrackSort::Artist => "artist.titleSort,album.titleSort,track.index",
        TrackSort::Album => "album.titleSort,track.index",
        TrackSort::RecentlyAdded => "addedAt:desc",
        TrackSort::RecentlyPlayed => "lastViewedAt:desc",
        TrackSort::MostPlayed => "viewCount:desc",
        TrackSort::Popularity => "ratingCount:desc",
        TrackSort::Rating => "userRating:desc",
        TrackSort::Random => "random",
    }
}

#[uniffi::export]
impl LarsenCore {
    /// Albums triés et filtrés (genre / décennie : `id` d'un Tag de `genres` / `decades`).
    pub async fn albums_filtered(&self, library_id: String, sort: AlbumSort, filter: AlbumFilter, offset: u32, limit: u32) -> Res<Vec<Album>> {
        let i = self.inner.clone();
        on_rt(async move { i.albums(&library_id, sort, &filter, offset, limit.clamp(1, 500)).await }).await
    }

    /// Demande au serveur de rechercher les fichiers ajoutés ou modifiés (réservé à son propriétaire
    /// chez Plex, à un administrateur chez Subsonic : le serveur refuse sinon).
    pub async fn scan_library(&self, library_id: String) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            match parse_library(&library_id)? {
                Lib::Plex { source, section } => i.plex_get(&source, &format!("/library/sections/{section}/refresh")).await?,
                Lib::Subsonic { source } => i.ss_call(&source, "startScan", &[]).await?,
            };
            Ok(())
        })
        .await
    }

    /// Vue Titres. Subsonic : A–Z (ordre du serveur, search3) et Aléatoire seulement, vide sinon.
    pub async fn tracks(&self, library_id: String, sort: TrackSort, offset: u32, limit: u32) -> Res<Vec<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            let limit = limit.clamp(1, 500);
            match parse_library(&library_id)? {
                Lib::Plex { source, section } => {
                    let path = format!("/library/sections/{section}/all?type=10&sort={}&includeGuids=1&{}", plex_track_sort(sort), plex::page(offset, limit));
                    Ok(plex::tracks_of(&i.plex_get(&source, &path).await?, &source))
                }
                Lib::Subsonic { source } => match sort {
                    TrackSort::Title => {
                        let p = [("query", String::new()), ("artistCount", "0".into()), ("albumCount", "0".into()), ("songCount", limit.to_string()), ("songOffset", offset.to_string())];
                        Ok(subsonic::search_results(&i.ss_call(&source, "search3", &p).await?, &source, None).tracks)
                    }
                    TrackSort::Random => i.random(&library_id, limit).await,
                    _ => Ok(Vec::new()),
                },
            }
        })
        .await
    }

    /// Infos techniques d'un titre (format, débit, échantillonnage, taille, ReplayGain…).
    pub async fn track_details(&self, track: Track) -> Res<TrackDetails> {
        let i = self.inner.clone();
        on_rt(async move {
            let id = check_id(&track.id)?;
            if is_plex(&track.source_id) {
                Ok(plex::details(&i.plex_get(&track.source_id, &format!("/library/metadata/{id}")).await?))
            } else {
                let r = i.ss_call(&track.source_id, "getSong", &[("id", id.to_string())]).await?;
                Ok(subsonic::details(&r["song"]))
            }
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn album_filters() {
        let f = AlbumFilter { genre: Some("12 3".into()), decade: Some("1990".into()), unplayed: true, rated: true };
        assert_eq!(plex_album_filter(&f), "&genre=12%203&decade=1990&unwatchedLeaves=1&userRating%3E%3E=0");
        assert_eq!(plex_album_filter(&AlbumFilter::default()), "");
        assert_eq!(decade_year("1990s"), Some(1990));
        assert_eq!(decade_year("1987"), Some(1980));
        assert_eq!(decade_year("90s"), Some(1990));
        assert_eq!(decade_year("x"), None);
        let p = subsonic_album_params(AlbumSort::Title, &AlbumFilter { decade: Some("1990".into()), ..Default::default() });
        assert_eq!(p, vec![("type", "byYear".into()), ("fromYear", "1990".into()), ("toYear", "1999".into())]);
        assert_eq!(subsonic_album_params(AlbumSort::MostPlayed, &AlbumFilter::default()), vec![("type", "frequent".into())]);
        assert_eq!(subsonic_album_params(AlbumSort::Random, &AlbumFilter { genre: Some("Jazz".into()), ..Default::default() })[0].1, "byGenre");

        let r = json!({ "albumList2": { "album": [
            { "id": "1", "name": "A", "year": 1995, "playCount": 0, "userRating": 3 },
            { "id": "2", "name": "B", "year": 2004, "playCount": 4 },
            { "id": "3", "name": "C", "year": 1991 }
        ] } });
        let ids = |f: &AlbumFilter| subsonic_albums(&r, "ss-1", f).into_iter().map(|a| a.id).collect::<Vec<_>>();
        assert_eq!(ids(&AlbumFilter { unplayed: true, ..Default::default() }), ["1", "3"]);
        assert_eq!(ids(&AlbumFilter { rated: true, ..Default::default() }), ["1"]);
        // Genre + décennie : le genre part au serveur, la décennie est filtrée ici.
        assert_eq!(ids(&AlbumFilter { genre: Some("Rock".into()), decade: Some("1990".into()), ..Default::default() }), ["1", "3"]);
    }

    #[test]
    fn plex_details_and_kinds() {
        let d = plex::details(&fixture("plex_track_details.json"));
        assert_eq!(d.codec.as_deref(), Some("FLAC"));
        assert_eq!(d.container.as_deref(), Some("FLAC"));
        assert_eq!(d.bitrate, Some(1012));
        assert_eq!(d.sample_rate, Some(44100));
        assert_eq!(d.bit_depth, Some(16));
        assert_eq!(d.channels, Some(2));
        assert_eq!(d.size_bytes, Some(40_000_000));
        assert_eq!(d.gain_db, Some(-8.5));
        assert_eq!(d.album_gain_db, Some(-7.25));
        assert_eq!(d.loudness_lufs, Some(-9.5));
        assert_eq!(d.play_count, Some(12));
        assert_eq!(d.lyrics.as_deref(), Some("LRC"));
        let t = plex::tracks_of(&fixture("plex_track_details.json"), "plex:abc");
        assert_eq!(t[0].guid.as_deref(), Some("plex://track/5d07cdb5403c640290f8d2a1"));
        assert_eq!(t[0].mbid.as_deref(), Some("2ba1c7f3-ea61-4d7c-9b3e-7a9f5d2f1a4e"));
        assert_eq!(t[0].gain_db, Some(-8.5));
        assert_eq!(t[0].playlist_item_id.as_deref(), Some("881"));

        let kind = |v: Value| plex::album_kind(&v);
        assert_eq!(kind(json!({ "title": "X", "Subformat": [{ "tag": "Live" }] })), "live");
        assert_eq!(kind(json!({ "title": "X", "Format": [{ "tag": "Single" }] })), "single");
        assert_eq!(kind(json!({ "title": "X", "Format": [{ "tag": "EP" }] })), "ep");
        assert_eq!(kind(json!({ "title": "X", "Subformat": [{ "tag": "Compilation" }] })), "compilation");
        assert_eq!(kind(json!({ "title": "Greatest Hits", "leafCount": 18 })), "compilation");
        assert_eq!(kind(json!({ "title": "Alive (Live)", "leafCount": 12 })), "live");
        assert_eq!(kind(json!({ "title": "Discovery", "leafCount": 14 })), "album");
        assert_eq!(kind(json!({ "title": "Around the World", "leafCount": 2 })), "single");
        let albums = plex::artist_albums(&fixture("plex_albums.json"), "plex:abc", "1000");
        assert_eq!(albums[0].kind, "album");
    }

    #[test]
    fn subsonic_details_and_tags() {
        let song = json!({ "id": "tr-1", "title": "T", "suffix": "flac", "contentType": "audio/flac", "bitRate": 980, "samplingRate": 96000,
            "bitDepth": 24, "channelCount": 2, "size": 51234567, "playCount": 3, "musicBrainzId": "mb-1",
            "replayGain": { "trackGain": -6.2, "albumGain": -5.0, "trackPeak": 0.98 } });
        let d = subsonic::details(&song);
        assert_eq!((d.codec.as_deref(), d.sample_rate, d.bit_depth, d.size_bytes), (Some("FLAC"), Some(96000), Some(24), Some(51_234_567)));
        assert_eq!((d.gain_db, d.album_gain_db, d.play_count), (Some(-6.2), Some(-5.0), Some(3)));
        let t = subsonic::track(&song, "ss-1");
        assert_eq!((t.mbid.as_deref(), t.gain_db, t.album_gain_db), (Some("mb-1"), Some(-6.2), Some(-5.0)));
        assert_eq!(subsonic::album_kind(&json!({ "releaseTypes": ["Album", "Live"] })), "live");
        assert_eq!(subsonic::album_kind(&json!({ "isCompilation": true })), "compilation");
        assert_eq!(subsonic::album_kind(&json!({})), "");
        let g = subsonic::genres(&json!({ "genres": { "genre": [{ "value": "Rock", "albumCount": 3 }, { "value": "Vide", "songCount": 0 }, { "value": "electro", "songCount": 2 }] } }));
        assert_eq!(g.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["electro", "Rock"]);
        let tags = plex::tags_of(&json!({ "MediaContainer": { "Directory": [{ "key": "1990", "title": "1990s" }, { "key": "", "title": "x" }] } }));
        assert_eq!(tags, vec![Tag { id: "1990".into(), title: "1990s".into() }]);
    }
}

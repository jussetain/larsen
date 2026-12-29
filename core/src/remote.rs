//! Musique absente de la bibliothèque : recherche chez un fournisseur (gregoarr pour l'instant,
//! d'autres plus tard), demande de téléchargement, suivi, puis lecture une fois le fichier
//! arrivé sur un serveur Plex.
//!
//! gregoarr (même URL et même clé que le journal d'écoute) :
//! - GET  /api/music/search?q=…        → {artists, albums, songs} (YouTube Music, ~20 de chaque) ;
//! - POST /api/music/albums            {browseId, videoIds?} → AlbumDetail (id = id de la demande) ;
//! - GET  /api/music/albums/{id}       → AlbumDetail (compteurs + trackList avec l'état de chaque piste) ;
//! - POST /api/music/albums/{id}/retry → 204.
//! Une piste « done » est importée ; elle apparaît sur Plex au scan suivant (quelques minutes) :
//! on la retrouve alors par titre et artiste.

use crate::greg::Service;
use crate::model::{Album, RemoteAlbum, RemoteRequest, RemoteResults, RemoteSong, RemoteTrack, SearchResults, Track};
use crate::util::{self, norm};
use reqwest::{Client, Method};
use serde_json::{json, Value};
use std::time::Duration;

/// Nom du fournisseur (affiché, et clé si d'autres s'ajoutent).
pub const GREGOARR: &str = "gregoarr";

/// Identifiant YouTube Music sûr dans un chemin ou un corps JSON.
fn safe_id(x: &str) -> bool {
    !x.is_empty() && x.len() <= 64 && x.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn https(v: &Value, k: &str) -> Option<String> {
    util::opt(v, k).filter(|c| c.starts_with("https://"))
}

fn artists(v: &Value) -> String {
    let names: Vec<String> = util::arr(v, "artists").iter().map(|a| util::s(a, "name")).filter(|n| !n.is_empty()).collect();
    if names.is_empty() {
        util::s(v, "artist")
    } else {
        names.join(", ")
    }
}

async fn call(http: &Client, s: &Service, method: Method, path: &str, body: Option<Value>, timeout: u64) -> Result<Option<Value>, String> {
    let base = crate::listens::norm_url(&s.url);
    let mut r = s.auth(http.request(method, format!("{base}{path}"))).timeout(Duration::from_secs(timeout));
    if let Some(b) = body {
        r = r.json(&b);
    }
    let r = r.send().await.map_err(|e| format!("Service injoignable : {}", e.without_url()))?;
    let status = r.status().as_u16();
    if (200..300).contains(&status) {
        if status == 204 {
            return Ok(None);
        }
        return r.json::<Value>().await.map(Some).map_err(|e| format!("Réponse illisible : {e}"));
    }
    // Le service renvoie ses erreurs en français : {"error": "…"}.
    let msg = r.json::<Value>().await.ok().and_then(|v| util::opt(&v, "error"));
    Err(match (status, msg) {
        (401 | 403, _) => if s.bearer { s.refused() } else { "Clé d'API refusée." }.into(),
        (_, Some(m)) => m,
        // Sans corps JSON : réponse d'un intermédiaire (Cloudflare, proxy), le service est hors d'atteinte.
        (502..=504, None) => "Le service musical est injoignable pour l'instant.".into(),
        (c, None) => format!("Le service a répondu {c}."),
    })
}

/// Même titre et même artiste (l'un peut contenir l'autre : « A feat. B »).
pub fn same(title_a: &str, artist_a: &str, title_b: &str, artist_b: &str) -> bool {
    let (a, b) = (norm(artist_a), norm(artist_b));
    norm(title_a) == norm(title_b) && !a.is_empty() && !b.is_empty() && (a == b || a.contains(&b) || b.contains(&a))
}

/// Résultats du fournisseur, sans ce que la bibliothèque a déjà (`local`).
pub fn parse_search(v: &Value, local: &SearchResults) -> RemoteResults {
    let owned_album = |title: &str, artist: &str| local.albums.iter().any(|a: &Album| same(&a.title, &a.artist, title, artist));
    let owned_song = |title: &str, artist: &str| local.tracks.iter().any(|t: &Track| same(&t.title, &t.artist, title, artist));
    let albums = util::arr(v, "albums")
        .iter()
        .filter_map(|a| {
            let browse_id = util::s(a, "browseId");
            let (title, artist) = (util::s(a, "title"), util::s(a, "artist"));
            (safe_id(&browse_id) && !title.is_empty() && !owned_album(&title, &artist)).then(|| RemoteAlbum {
                provider: GREGOARR.into(),
                browse_id,
                title,
                artist,
                kind: util::s(a, "kind"),
                year: util::u32_of(a, "year"),
                cover: https(a, "cover"),
                requested: a.get("albumId").is_some_and(|x| !x.is_null()),
            })
        })
        .collect();
    let songs = util::arr(v, "songs")
        .iter()
        .filter_map(|s| {
            let (video_id, album_browse_id) = (util::s(s, "videoId"), util::s(s, "albumBrowseId"));
            let (title, artist) = (util::s(s, "title"), artists(s));
            // Sans album, gregoarr ne sait pas le demander.
            (safe_id(&video_id) && safe_id(&album_browse_id) && !title.is_empty() && !owned_song(&title, &artist)).then(|| RemoteSong {
                provider: GREGOARR.into(),
                video_id,
                title,
                artist,
                album: util::s(s, "album"),
                album_browse_id,
                duration: util::u32_of(s, "duration"),
                cover: https(s, "cover"),
                requested: util::truthy(s, "inLibrary"),
            })
        })
        .collect();
    RemoteResults { albums, songs }
}

/// Demande (album gregoarr) : compteurs et pistes demandées (les « skipped » sont omises).
pub fn parse_request(v: &Value) -> Option<RemoteRequest> {
    let id = v["id"].as_i64()?;
    let album_artist = util::s(v, "artist");
    let tracks = util::arr(v, "trackList")
        .iter()
        .filter(|t| util::s(t, "state") != "skipped")
        .map(|t| {
            let a = artists(t);
            let (server, rating_key) = crate::daily::hint_of(&t["source"]).unzip();
            RemoteTrack {
                id: util::n(t, "id"),
                video_id: util::s(t, "videoId"),
                position: util::u32_of(t, "position"),
                title: util::s(t, "title"),
                artist: if a.is_empty() { album_artist.clone() } else { a },
                duration: util::u32_of(t, "duration"),
                state: util::s(t, "state"),
                error: util::opt(t, "error"),
                server,
                rating_key,
            }
        })
        .collect();
    Some(RemoteRequest {
        provider: GREGOARR.into(),
        id,
        browse_id: util::s(v, "browseId"),
        title: util::s(v, "title"),
        artist: album_artist,
        cover: https(v, "cover"),
        wanted: util::u32_of(v, "wanted"),
        done: util::u32_of(v, "done"),
        failed: util::u32_of(v, "failed"),
        pending: util::u32_of(v, "pending"),
        tracks,
    })
}

/* ───────── Côté cœur ───────── */

use crate::{on_rt, CoreError, LarsenCore, Res};

#[uniffi::export]
impl LarsenCore {
    /// Vrai si un service musical est branché (adresse et clé) avec la recherche activée.
    pub fn remote_enabled(&self) -> bool {
        self.inner.service_for("acquire").is_ok_and(|s| s.is_some())
    }

    /// Source gregoarr qui reçoit les demandes ; vide : le serveur de l'ancien réglage. Les numéros
    /// de demande n'ont de sens que chez elle.
    pub fn remote_source(&self) -> String {
        let c = self.inner.cfg();
        if c.side("acquire") != Some(crate::greg::Side::Source) || c.legacy() == crate::greg::Legacy::Same {
            return String::new();
        }
        c.source().map(|(s, _)| s.id.clone()).unwrap_or_default()
    }

    /// Recherche chez le fournisseur ; `local` (résultats de la bibliothèque pour la même requête)
    /// retire ce qu'on a déjà. À appeler après une pause de frappe : chaque recherche interroge
    /// YouTube Music, et trop de requêtes feraient bloquer le serveur.
    pub async fn remote_search(&self, query: String, local: SearchResults) -> Res<RemoteResults> {
        let i = self.inner.clone();
        on_rt(async move {
            let q = query.trim().to_string();
            if q.chars().count() < 2 {
                return Ok(RemoteResults::default());
            }
            let s = i.service_for("acquire")?.ok_or("Aucun service musical branché.")?;
            let path = format!("/api/music/search?q={}", util::enc(&q));
            let v = call(&i.http, &s, Method::GET, &path, None, 20).await?.unwrap_or(Value::Null);
            Ok(parse_search(&v, &local))
        })
        .await
    }

    /// Demande le téléchargement d'un album entier (`video_ids` vide) ou de certains titres.
    pub async fn remote_request(&self, browse_id: String, video_ids: Vec<String>) -> Res<RemoteRequest> {
        let i = self.inner.clone();
        on_rt(async move {
            if !safe_id(&browse_id) || !video_ids.iter().all(|v| safe_id(v)) {
                return Err(CoreError::msg("Identifiant invalide."));
            }
            let s = i.service_for("acquire")?.ok_or("Aucun service musical branché.")?;
            let mut body = json!({ "browseId": browse_id });
            if !video_ids.is_empty() {
                body["videoIds"] = json!(video_ids);
            }
            let v = call(&i.http, &s, Method::POST, "/api/music/albums", Some(body), 30).await?.unwrap_or(Value::Null);
            parse_request(&v).ok_or_else(|| CoreError::msg("Réponse du service illisible."))
        })
        .await
    }

    /// État d'une demande.
    pub async fn remote_status(&self, id: i64) -> Res<RemoteRequest> {
        let i = self.inner.clone();
        on_rt(async move {
            let s = i.service_for("acquire")?.ok_or("Aucun service musical branché.")?;
            let v = call(&i.http, &s, Method::GET, &format!("/api/music/albums/{id}"), None, 20).await?.unwrap_or(Value::Null);
            parse_request(&v).ok_or_else(|| CoreError::msg("Réponse du service illisible."))
        })
        .await
    }

    /// Relance les titres en échec d'une demande.
    pub async fn remote_retry(&self, id: i64) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            let s = i.service_for("acquire")?.ok_or("Aucun service musical branché.")?;
            call(&i.http, &s, Method::POST, &format!("/api/music/albums/{id}/retry"), None, 20).await?;
            Ok(())
        })
        .await
    }

    /// Titre importé, retrouvé sur les serveurs : d'abord à l'emplacement annoncé par le
    /// fournisseur (`server`, `rating_key`), sinon par titre et artiste. Absent tant que Plex
    /// n'a pas encore scanné le fichier.
    pub async fn remote_find(&self, title: String, artist: String, server: Option<String>, rating_key: Option<String>) -> Res<Option<Track>> {
        let i = self.inner.clone();
        on_rt(async move {
            let hint = server.zip(rating_key).and_then(|(s, k)| crate::daily::hint(&s, &k));
            let libs: Vec<String> = i.libraries().into_iter().map(|l| l.id).collect();
            Ok(i.resolve(&title, &artist, hint, &libs).await)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_filters_owned() {
        let v = json!({
            "artists": [{"id": "UCx", "name": "Air"}],
            "albums": [
                {"browseId": "MPREb_abc", "title": "Moon Safari", "artist": "Air", "kind": "Album", "year": 1998, "cover": "https://c/1.jpg", "albumId": 12},
                {"browseId": "MPREb_def", "title": "Talkie Walkie", "artist": "Air", "kind": "Album", "year": 2004, "cover": "http://c/2.jpg"},
                {"browseId": "../x", "title": "Piège", "artist": "Air"}
            ],
            "songs": [
                {"videoId": "AbC-123_xyz", "title": "La femme d'argent", "artists": [{"id": "UCx", "name": "Air"}], "album": "Moon Safari", "albumBrowseId": "MPREb_abc", "duration": 429, "cover": "https://c/1.jpg", "inLibrary": true},
                {"videoId": "ZZZ", "title": "Cherry Blossom Girl", "artists": [{"name": "Air"}], "album": "Talkie Walkie", "albumBrowseId": "MPREb_def", "duration": 220},
                {"videoId": "NOALBUM", "title": "Sans album", "artists": [{"name": "Air"}]}
            ]
        });
        let mut local = SearchResults::default();
        local.tracks.push(crate::plex::track(&json!({"ratingKey": "1", "type": "track", "title": "Cherry blossom girl", "grandparentTitle": "AIR"}), "plex:m"));
        let r = parse_search(&v, &local);
        assert_eq!(r.albums.len(), 2, "identifiant douteux écarté");
        assert!(r.albums[0].requested && !r.albums[1].requested);
        assert_eq!(r.albums[1].cover, None, "pochette en http refusée");
        assert_eq!(r.songs.len(), 1, "titre déjà sur un serveur et titre sans album écartés");
        assert_eq!(r.songs[0].artist, "Air");
        assert!(r.songs[0].requested);
        assert_eq!(r.songs[0].album_browse_id, "MPREb_abc");
    }

    #[test]
    fn request_detail() {
        let v = json!({
            "id": 42, "browseId": "MPREb_abc", "title": "Moon Safari", "artist": "Air", "cover": "https://c/1.jpg",
            "tracks": 10, "wanted": 2, "done": 1, "failed": 0, "pending": 1,
            "trackList": [
                {"id": 1, "videoId": "a", "position": 1, "title": "La femme d'argent", "artists": [{"name": "Air"}], "duration": 429, "state": "done"},
                {"id": 2, "videoId": "b", "position": 2, "title": "Sexy Boy", "artists": [], "duration": 298, "state": "downloading"},
                {"id": 3, "videoId": "c", "position": 3, "title": "All I Need", "state": "skipped"}
            ]
        });
        let r = parse_request(&v).unwrap();
        assert_eq!((r.id, r.wanted, r.done, r.pending), (42, 2, 1, 1));
        assert_eq!(r.browse_id, "MPREb_abc");
        assert_eq!(r.tracks.len(), 2, "pistes non demandées omises");
        assert_eq!(r.tracks[1].artist, "Air", "artiste de l'album par défaut");
        assert_eq!(r.tracks[1].state, "downloading");
        assert!(parse_request(&json!({"error": "x"})).is_none());
    }

    #[test]
    fn request_source() {
        let v = json!({
            "id": 7, "browseId": "MPREb_abc", "title": "Moon Safari", "artist": "Air",
            "trackList": [
                {"id": 1, "videoId": "a", "title": "Présente", "state": "done",
                 "source": {"server": "abc123def", "serverName": "Maison", "ratingKey": "18910", "owned": true}},
                {"id": 2, "videoId": "b", "title": "Absente", "state": "done"},
                {"id": 3, "videoId": "c", "title": "Nulle", "state": "downloading", "source": null},
                {"id": 4, "videoId": "d", "title": "Serveur douteux", "state": "done", "source": {"server": "a/b", "ratingKey": "1"}},
                {"id": 5, "videoId": "e", "title": "Clé douteuse", "state": "done", "source": {"server": "abc", "ratingKey": "1?x=2"}},
                {"id": 6, "videoId": "f", "title": "Clé manquante", "state": "done", "source": {"server": "abc"}}
            ]
        });
        let r = parse_request(&v).unwrap();
        assert_eq!(r.tracks[0].server.as_deref(), Some("abc123def"));
        assert_eq!(r.tracks[0].rating_key.as_deref(), Some("18910"));
        for t in &r.tracks[1..] {
            assert_eq!((t.server.as_deref(), t.rating_key.as_deref()), (None, None), "{}", t.title);
        }
        assert_eq!(crate::daily::hint("abc", "42"), Some(("abc".into(), "42".into())));
        assert_eq!(crate::daily::hint("abc", ""), None);
        assert_eq!(crate::daily::hint("../x", "42"), None);
    }

    /// Forme exacte d'une réponse de gregoarr v0.55.0 (valeurs fictives).
    #[test]
    fn request_gregoarr_v055() {
        let v: Value = serde_json::from_str(r#"{
            "id": 42, "browseId": "MPREb_FAKEALBUM0001", "playlistId": "OLAK5uy_FAKEPLAYLIST0001",
            "title": "Album Fictif", "artist": "Artiste Fictif", "artistId": "UCFAKEARTIST000000000001",
            "kind": "Single", "year": 2024, "cover": "https://example.com/cover.jpg",
            "folder": "Artiste Fictif/Album Fictif (2024)", "addedAt": "2026-12-01T10:00:00+01:00",
            "tracks": 2, "wanted": 1, "done": 1, "failed": 0, "pending": 0, "size": 2201383,
            "lastChange": "2026-12-01T10:05:00+01:00", "origin": "reco",
            "trackList": [
                {"id": 1000, "videoId": "FAKEVIDEO00", "position": 1, "title": "Titre Un",
                 "artists": [{"id": "UCFAKEARTIST000000000001", "name": "Artiste Fictif"}],
                 "duration": 343, "state": "skipped", "attempts": 0, "size": 0},
                {"id": 1001, "videoId": "FAKEVIDEO01", "position": 2, "title": "Titre Deux",
                 "artists": [{"id": "UCFAKEARTIST000000000001", "name": "Artiste Fictif"}],
                 "duration": 83, "state": "done", "attempts": 0,
                 "path": "Artiste Fictif/Album Fictif (2024)/02 - Titre Deux.opus", "size": 2201383,
                 "downloadedAt": "2026-12-01T10:05:00+01:00",
                 "source": {"server": "0123456789abcdef0123456789abcdef01234567", "serverName": "ServeurFictif",
                            "ratingKey": "123456", "owned": true}}
            ]
        }"#).unwrap();
        let r = parse_request(&v).unwrap();
        assert_eq!((r.id, r.done, r.pending), (42, 1, 0));
        assert_eq!(r.tracks.len(), 1, "titre « skipped » omis");
        let t = &r.tracks[0];
        assert_eq!((t.video_id.as_str(), t.state.as_str(), t.duration), ("FAKEVIDEO01", "done", 83));
        assert_eq!(t.server.as_deref(), Some("0123456789abcdef0123456789abcdef01234567"));
        assert_eq!(t.rating_key.as_deref(), Some("123456"));
        assert_eq!(t.error, None);
    }
}

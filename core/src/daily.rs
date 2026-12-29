//! Playlists recommandées (du jour, de la semaine) d'un service compatible avec l'API de gregoarr.
//! - `GET {url}/api/music/daily` : 204 tant qu'il n'y en a pas, 200 avec la playlist sinon ;
//! - `GET {url}/api/music/playlists?kind=discovery` : celles de la semaine, la plus récente d'abord ;
//! - `PUT {url}/api/music/playlists/{id}/tracks/{position}` `{"kept": bool}` : garder un titre.
//!
//! Même adresse et même clé d'API que l'historique d'écoute (listens.rs) : sans elles, la
//! fonction est absente. Chaque titre indique le serveur Plex qui l'a (machineIdentifier) et son
//! ratingKey ; s'il manque ou ne répond pas, Larsen le cherche par titre et artiste ailleurs.

use crate::greg::Service;
use crate::model::{DailyPlaylist, DailyTrack, Track};
use crate::util;
use reqwest::Client;
use serde_json::{json, Value};
use std::time::Duration;

/// Emplacement annoncé d'un titre : (machineIdentifier, ratingKey).
pub type Hint = Option<(String, String)>;
/// Emplacement sur Plex, et identifiant du titre dans gregoarr (« tr-123 »).
type Place = (Hint, Option<String>);

/// Emplacement lu dans un objet `source` (`server`, `ratingKey`) : rien s'il manque ou s'il
/// contient autre chose que des lettres, des chiffres et des tirets (il finit dans une URL).
pub fn hint_of(src: &Value) -> Hint {
    hint(&util::s(src, "server"), &util::s(src, "ratingKey"))
}

/// Même contrôle, sur les deux valeurs déjà extraites.
pub fn hint(server: &str, rating_key: &str) -> Hint {
    let ok = |x: &str| !x.is_empty() && x.len() <= 128 && x.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    (ok(server) && ok(rating_key)).then(|| (server.to_string(), rating_key.to_string()))
}

async fn get(http: &Client, s: &Service, path: &str) -> Result<Option<Value>, String> {
    let r = s
        .auth(http.get(format!("{}{path}", s.url)))
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Service injoignable : {}", e.without_url()))?;
    match r.status().as_u16() {
        204 => Ok(None),
        404 => Err("Ce service ne propose pas cette playlist.".into()),
        200..=299 => r.json::<Value>().await.map(Some).map_err(|e| format!("Réponse illisible : {}", e.without_url())),
        401 | 403 => Err(s.refused().into()),
        c => Err(format!("Le service a répondu {c}.")),
    }
}

/// Playlist du jour ou de la semaine, par les routes d'avant la v0.65 (ancien réglage).
pub async fn read(http: &Client, s: &Service, weekly: bool) -> Result<Option<Value>, String> {
    let v = get(http, s, if weekly { "/api/music/playlists?kind=discovery" } else { "/api/music/daily" }).await?;
    Ok(if weekly { v.as_ref().and_then(latest).cloned() } else { v })
}

pub async fn keep(http: &Client, s: &Service, id: i64, position: u32, kept: bool) -> Result<(), String> {
    put_kept(s, http.put(format!("{}/api/music/playlists/{id}/tracks/{position}", s.url)), kept).await
}

pub async fn put_kept(s: &Service, r: reqwest::RequestBuilder, kept: bool) -> Result<(), String> {
    let r = s
        .auth(r)
        .json(&json!({ "kept": kept }))
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Service injoignable : {}", e.without_url()))?;
    match r.status().as_u16() {
        200..=299 => Ok(()),
        401 | 403 => Err(s.refused().into()),
        404 => Err("Titre introuvable dans la playlist.".into()),
        c => Err(format!("Le service a répondu {c}.")),
    }
}

/// Playlist (titres pas encore résolus) et emplacement annoncé de chaque titre.
pub fn parse(v: &Value) -> Option<(DailyPlaylist, Vec<Place>)> {
    let id = v["id"].as_i64()?;
    let mut tracks = Vec::new();
    let mut hints = Vec::new();
    for t in v["tracks"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let title = util::s(t, "title");
        if title.trim().is_empty() {
            continue;
        }
        // Fichier disparu du service : plus rien à lire.
        if util::s(t, "state") == "gone" {
            continue;
        }
        // Emplacement : dans `source` (du jour), ou à plat (de la semaine).
        let src = if t["server"].is_string() { t } else { &t["source"] };
        hints.push((hint_of(src), util::opt(t, "subsonicId").filter(|x| crate::check_id(x).is_ok())));
        tracks.push(DailyTrack {
            position: util::u32_of(t, "position"),
            title,
            artist: util::s(t, "artist"),
            album: util::s(t, "album"),
            duration: util::u32_of(t, "duration"),
            cover: util::opt(t, "cover").filter(|c| c.starts_with("https://")),
            because: util::s(t, "because"),
            kept: util::truthy(t, "kept"),
            server_name: util::s(src, "serverName"),
            owned: util::truthy(src, "owned"),
            track: None,
        });
    }
    let seeds = v["seeds"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    let title = util::opt(&v, "title").unwrap_or_else(|| "Découvertes du jour".into());
    Some((DailyPlaylist { id, title, available_at: util::s(v, "availableAt"), seeds, tracks }, hints))
}

/// Playlist de la semaine à montrer : la plus récente qui n'est pas en cours de préparation.
pub fn latest(v: &Value) -> Option<&Value> {
    v.as_array()?.iter().find(|p| util::s(p, "state") != "downloading" && p["tracks"].as_array().is_some_and(|t| !t.is_empty()))
}

/* ───────── Côté cœur ───────── */

use crate::{on_rt, plex, CoreError, Inner, LarsenCore, Res};
use futures::stream::{self, StreamExt};

/// Résolutions menées en parallèle.
const PARALLEL: usize = 8;
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(6);
pub const SEARCH_TIMEOUT: Duration = Duration::from_secs(5);

#[uniffi::export]
impl LarsenCore {
    /// Playlist du jour, titres résolus dans les sources de Larsen ; `None` s'il n'y en a pas
    /// (ou si le service n'est pas configuré) ; erreur si la clé manque ou si le service échoue.
    pub async fn daily_playlist(&self) -> Res<Option<DailyPlaylist>> {
        let i = self.inner.clone();
        on_rt(async move {
            match i.recommended(false).await? {
                Some(v) => i.resolved(&v).await.map(Some),
                None => Ok(None),
            }
        })
        .await
    }

    /// Playlist de la semaine, mêmes règles.
    pub async fn weekly_playlist(&self) -> Res<Option<DailyPlaylist>> {
        let i = self.inner.clone();
        on_rt(async move {
            match i.recommended(true).await? {
                Some(v) => i.resolved(&v).await.map(Some),
                None => Ok(None),
            }
        })
        .await
    }

    /// Garde (ou non) un titre de la playlist : le service l'ajoute à la bibliothèque.
    pub async fn daily_keep(&self, weekly: bool, playlist_id: i64, position: u32, kept: bool) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            let s = i.service_for(if weekly { "weekly" } else { "daily" })?.ok_or("Aucun service musical branché.")?;
            keep(&i.http, &s, playlist_id, position, kept).await.map_err(CoreError::from)
        })
        .await
    }
}

impl Inner {
    /// Réponse du service ; `None` : rien pour l'instant, service non branché ou option coupée.
    async fn recommended(&self, weekly: bool) -> Res<Option<Value>> {
        // Option coupée : aucun appel, et pas d'erreur de clé non plus.
        let Some(s) = self.service_for(if weekly { "weekly" } else { "daily" })? else { return Ok(None) };
        if s.bearer {
            let mut v = self.recommendations(&s).await?[if weekly { "weekly" } else { "daily" }].take();
            if v.is_null() {
                return Ok(None);
            }
            if weekly && util::opt(&v, "title").is_none() {
                v["title"] = "Découvertes de la semaine".into();
            }
            return Ok(Some(v));
        }
        Ok(read(&self.http, &s, weekly).await?)
    }

    /// Titres cherchés dans les sources de Larsen ; un titre introuvable reste, sans copie à lire.
    async fn resolved(self: &std::sync::Arc<Self>, v: &Value) -> Res<DailyPlaylist> {
        let (mut p, hints) = parse(v).ok_or("Playlist recommandée illisible.")?;
        let libs: std::sync::Arc<Vec<String>> = std::sync::Arc::new(self.libraries().into_iter().map(|l| l.id).collect());
        let jobs = p.tracks.clone().into_iter().zip(hints).map(|(d, h)| {
            let (i, libs) = (self.clone(), libs.clone());
            async move { i.resolve_reco(&d, h, &libs).await }
        });
        let found: Vec<Option<Track>> = stream::iter(jobs).buffered(PARALLEL).collect().await;
        for (d, t) in p.tracks.iter_mut().zip(found) {
            d.track = t;
        }
        Ok(p)
    }

    /// Titre d'une recommandation : à l'emplacement annoncé, sinon par recherche, sinon dans la
    /// bibliothèque de gregoarr lui-même (`subsonicId`), lisible sans Plex.
    async fn resolve_reco(&self, d: &DailyTrack, (hint, own): Place, libs: &[String]) -> Option<Track> {
        if let Some(t) = self.resolve(&d.title, &d.artist, hint, libs).await {
            return Some(t);
        }
        let c = self.cfg();
        let (s, _) = c.linked().filter(|(s, _)| c.allows(s, "library"))?;
        let r = tokio::time::timeout(LOOKUP_TIMEOUT, self.ss_call(&s.id, "getSong", &[("id", own?)])).await.ok()?.ok()?;
        crate::subsonic::songs(std::slice::from_ref(&r["song"]), &s.id).into_iter().next()
    }

    /// Titre jouable : d'abord sur le serveur annoncé, sinon par recherche dans toutes les
    /// bibliothèques. Sert aux Découvertes du jour et aux titres téléchargés (remote.rs).
    pub(crate) async fn resolve(&self, title: &str, artist: &str, hint: Hint, libs: &[String]) -> Option<Track> {
        if let Some((server, rk)) = hint {
            let src = plex::source_id(&server);
            let path = format!("/library/metadata/{rk}?includeGuids=1");
            if let Ok(Ok(v)) = tokio::time::timeout(LOOKUP_TIMEOUT, self.plex_get(&src, &path)).await {
                if let Some(t) = plex::tracks_of(&v, &src).into_iter().next() {
                    return Some(t);
                }
            }
        }
        let jobs = libs.iter().map(|l| tokio::time::timeout(SEARCH_TIMEOUT, self.search(l, title, None)));
        // Une copie par bibliothèque ; on garde celle du serveur préféré (règle commune).
        let found: Vec<Track> = futures::future::join_all(jobs)
            .await
            .into_iter()
            .filter_map(|r| r.ok()?.ok()?.tracks.into_iter().find(|t| crate::remote::same(&t.title, &t.artist, title, artist)))
            .collect();
        let ranks = self.ranks();
        found.into_iter().min_by_key(|t| crate::multi::rank_in(&ranks, &t.source_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::KEY_LISTENS;

    #[test]
    fn parse_daily() {
        let v = json!({
            "id": 5, "title": "Découvertes du jour", "availableAt": "2026-12-17T09:00:00+01:00",
            "seeds": ["Gotye – Hearts A Mess"],
            "tracks": [
                {"position": 4, "title": "Daydream in Blue", "artist": "I Monster", "album": "Neveroddoreven",
                 "duration": 220, "subsonicId": "tr-12", "cover": "https://example.org/c.jpg", "because": "Gotye – Hearts A Mess", "kept": false,
                 "source": {"server": "abc123def", "serverName": "ServeurAmi", "ratingKey": "18910", "owned": false}},
                {"position": 7, "title": "Sans source", "artist": "X", "cover": "", "source": null},
                {"position": 9, "title": "Clé bizarre", "artist": "Y", "source": {"server": "a/b", "ratingKey": "1"}}
            ]
        });
        let (p, h) = parse(&v).unwrap();
        assert_eq!(p.id, 5);
        assert_eq!(p.seeds.len(), 1);
        assert_eq!(p.tracks.len(), 3);
        assert_eq!(p.tracks[0].position, 4);
        assert_eq!(p.tracks[0].server_name, "ServeurAmi");
        assert_eq!(p.tracks[0].cover.as_deref(), Some("https://example.org/c.jpg"));
        assert_eq!(h[0], (Some(("abc123def".into(), "18910".into())), Some("tr-12".into())));
        assert_eq!(p.tracks[1].cover, None);
        assert_eq!(h[1], (None, None));
        assert_eq!(h[2].0, None, "identifiant refusé dans un chemin d'URL");
    }

    #[test]
    fn same_track() {
        let (p, _) = parse(&json!({"id": 1, "tracks": [{"title": "Été", "artist": "Angèle"}]})).unwrap();
        let mut t = crate::plex::track(&json!({"ratingKey": "1", "type": "track", "title": "ete", "grandparentTitle": "Angele feat. X"}), "plex:m");
        assert!(crate::remote::same(&t.title, &t.artist, &p.tracks[0].title, &p.tracks[0].artist));
        t.title = "Autre".into();
        assert!(!crate::remote::same(&t.title, &t.artist, &p.tracks[0].title, &p.tracks[0].artist));
    }

    /// Faux service : toujours la même réponse, et 401 sans la clé d'API, comme gregoarr.
    fn service(status: &'static str, body: &'static str) -> String {
        use std::io::{Read, Write};
        let s = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", s.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in s.incoming() {
                let mut c = c.unwrap();
                let mut b = [0u8; 4096];
                let n = c.read(&mut b).unwrap_or(0);
                let ok = String::from_utf8_lossy(&b[..n]).to_lowercase().contains("x-api-key: k3y\r\n");
                let (status, body) = if ok { (status, body) } else { ("401 Unauthorized", "") };
                let _ = write!(c, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        url
    }

    /// Une panne se dit : seule une journée sans playlist, ou l'option coupée, ne renvoie rien.
    #[test]
    fn jamais_absente_sans_raison() {
        let dir = std::env::temp_dir().join(format!("larsen-core-test-daily-{}", uuid::Uuid::new_v4().simple()));
        let core = LarsenCore::new(dir.to_string_lossy().into(), std::sync::Arc::new(crate::store::tests::MemStore::default()));
        let get = |url: String| {
            core.inner.update(|c| c.listens.url = url);
            crate::runtime().block_on(core.daily_playlist())
        };
        assert_eq!(get(String::new()).unwrap(), None);

        assert!(get(service("200 OK", "{}")).is_err(), "clé absente du trousseau");

        // Un gregoarr lié par code a sa propre clé d'appareil, refusée ici : elle ne doit pas servir.
        core.inner.secrets.set(&crate::store::key_subsonic("ss-g"), "cle-appareil").unwrap();
        core.inner.update(|c| c.subsonic.push(crate::subsonic::SubCfg { id: "ss-g".into(), name: "g".into(), url: "http://127.0.0.1:9".into(), username: "alice".into(), auth: "apikey".into(), ..Default::default() }));
        assert!(get(service("200 OK", "{}")).unwrap_err().to_string().contains("absente"));
        core.inner.secrets.set(KEY_LISTENS, "k3y").unwrap();
        assert_eq!(get(service("204 No Content", "")).unwrap(), None);
        for s in ["401 Unauthorized", "404 Not Found", "502 Bad Gateway"] {
            assert!(get(service(s, "")).is_err(), "{s}");
        }
        let p = get(service("200 OK", r#"{"id":5,"tracks":[{"position":1,"title":"Un","artist":"A"}]}"#)).unwrap().unwrap();
        assert_eq!((p.tracks.len(), p.tracks[0].track.is_none()), (1, true), "titre introuvable gardé, sans copie à lire");

        core.inner.update(|c| c.listens.url = service("200 OK", r#"[{"id":8,"state":"ready","tracks":[{"position":0,"title":"Un","artist":"A"}]}]"#));
        assert_eq!(crate::runtime().block_on(core.weekly_playlist()).unwrap().unwrap().id, 8);
        core.inner.update(|c| c.listens.url = service("401 Unauthorized", ""));
        assert!(crate::runtime().block_on(core.weekly_playlist()).is_err());

        core.inner.update(|c| c.listens.daily = false);
        assert_eq!(get("http://127.0.0.1:9".into()).unwrap(), None, "option coupée : aucun appel");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Format de `/api/music/playlists` : emplacement à plat, titres disparus écartés.
    #[test]
    fn de_la_semaine() {
        let v = json!([
            {"id": 9, "state": "downloading", "tracks": [{"position": 0, "title": "Pas prêt"}]},
            {"id": 8, "title": "Découvertes de la semaine", "state": "ready", "seeds": ["Artiste A"], "tracks": [
                {"position": 0, "title": "Un", "artist": "A", "state": "done", "server": "abc123def", "serverName": "Serveur", "ratingKey": "12", "kept": true},
                {"position": 1, "title": "Disparu", "artist": "B", "state": "gone"},
                {"position": 2, "title": "Sans emplacement", "artist": "C", "state": "done"}]},
            {"id": 7, "state": "past", "tracks": [{"position": 0, "title": "Ancien"}]}
        ]);
        let (p, h) = parse(latest(&v).unwrap()).unwrap();
        assert_eq!((p.id, p.tracks.len()), (8, 2));
        assert_eq!(h, vec![(Some(("abc123def".into(), "12".into())), None), (None, None)]);
        assert!(p.tracks[0].kept && p.tracks[0].server_name == "Serveur");
        assert_eq!(latest(&json!([])), None);
        assert_eq!(latest(&json!({"error": "x"})), None);
    }
}

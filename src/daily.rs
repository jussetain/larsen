//! « Découvertes du jour » : playlist quotidienne proposée par gregoarr
//! (`GET {url}/api/music/daily`, en-tête `X-Api-Key`, même adresse et même clé que l'historique
//! d'écoute de listens.rs). Rien n'est appelé si cette intégration est désactivée.
//!
//! - 204 : pas encore de playlist aujourd'hui → `null` pour l'interface.
//! - 200 : la playlist ; chaque titre peut indiquer où il se trouve (`source` : machineIdentifier
//!   Plex + ratingKey). Larsen le retrouve ici, côté Rust, sur le serveur de même identifiant
//!   (maison ou ami, avec le jeton de CE serveur, voir multi.rs), en parallèle borné, et joint
//!   ses métadonnées Plex (`meta`) au titre : l'interface en fait un titre ordinaire (champ `_srv`),
//!   lu, noté et envoyé à l'historique comme les autres.
//! - Source absente, serveur inconnu ou hors ligne, titre disparu (404) : `meta` reste vide et
//!   `miss` dit pourquoi ; l'interface cherche alors artiste + titre dans toutes ses sources
//!   (Plex, amis, Subsonic : voir ui/daily.js).
//! - Les résolutions réussies sont gardées en mémoire pour la playlist du jour (même id).
//! - « Garder » un titre : `PUT {url}/api/music/playlists/{id}/tracks/{position}`, `{"kept": bool}`.

use crate::listens::{norm_url, Listens};
use crate::{multi, App};
use futures::future::join_all;
use futures::stream::{self, StreamExt};
use reqwest::Method;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;
use std::time::Duration;
use tauri::State;

/// Requêtes Plex simultanées pour résoudre les titres.
const PARALLEL: usize = 6;
const SERVER_TIMEOUT: Duration = Duration::from_secs(10);
const TRACK_TIMEOUT: Duration = Duration::from_secs(8);

/* ───────────── Format de l'API (tolérant : null, nombres en texte…) ───────────── */

fn de_str<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    })
}
fn de_u64<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f.round() as u64)).unwrap_or(0),
        Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    })
}
fn de_bool<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(matches!(Value::deserialize(d)?, Value::Bool(true)))
}
fn de_strs<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Array(a) => a.into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    })
}

#[derive(Clone, Default, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Source {
    /// machineIdentifier du serveur Plex.
    #[serde(deserialize_with = "de_str")]
    pub server: String,
    #[serde(deserialize_with = "de_str")]
    pub server_name: String,
    #[serde(deserialize_with = "de_str")]
    pub rating_key: String,
    /// Serveur de l'utilisateur (sinon : serveur d'un ami).
    #[serde(deserialize_with = "de_bool")]
    pub owned: bool,
}

#[derive(Clone, Default, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Track {
    #[serde(deserialize_with = "de_u64")]
    pub position: u64,
    #[serde(deserialize_with = "de_str")]
    pub title: String,
    #[serde(deserialize_with = "de_str")]
    pub artist: String,
    #[serde(deserialize_with = "de_str")]
    pub album: String,
    /// Secondes.
    #[serde(deserialize_with = "de_u64")]
    pub duration: u64,
    #[serde(deserialize_with = "de_str")]
    pub cover: String,
    /// Titre d'origine de la recommandation (« Artiste – Titre »).
    #[serde(deserialize_with = "de_str")]
    pub because: String,
    #[serde(deserialize_with = "de_bool")]
    pub kept: bool,
    pub source: Option<Source>,
    /* Ajouté par Larsen (jamais lu depuis l'API) */
    /// Métadonnées Plex du titre retrouvé (Metadata[0] de /library/metadata/{ratingKey}).
    #[serde(skip_deserializing)]
    pub meta: Option<Value>,
    /// machineIdentifier du serveur où il a été retrouvé.
    #[serde(skip_deserializing)]
    pub srv: String,
    /// Raison de l'échec de la résolution directe (l'interface tente alors une recherche).
    #[serde(skip_deserializing)]
    pub miss: String,
}

#[derive(Clone, Default, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Playlist {
    #[serde(deserialize_with = "de_u64")]
    pub id: u64,
    #[serde(deserialize_with = "de_str")]
    pub title: String,
    /// Date ISO 8601 : rien n'est affiché avant (filtré par l'interface).
    #[serde(deserialize_with = "de_str")]
    pub available_at: String,
    #[serde(deserialize_with = "de_strs")]
    pub seeds: Vec<String>,
    pub tracks: Vec<Track>,
}

pub(crate) fn daily_url(base: &str) -> String {
    format!("{}/api/music/daily", norm_url(base))
}
pub(crate) fn keep_url(base: &str, id: u64, position: u64) -> String {
    format!("{}/api/music/playlists/{id}/tracks/{position}", norm_url(base))
}

/// Réponse de GET /api/music/daily → playlist, `None` (204 : pas encore de playlist), ou erreur lisible.
pub(crate) fn parse(status: u16, body: &[u8]) -> Result<Option<Playlist>, String> {
    match status {
        204 => Ok(None),
        200..=299 if body.iter().all(u8::is_ascii_whitespace) => Ok(None),
        200..=299 => {
            let mut p: Playlist = serde_json::from_slice(body).map_err(|e| format!("Réponse de gregoarr illisible : {e}"))?;
            p.tracks.sort_by_key(|t| t.position);
            Ok(Some(p))
        }
        401 | 403 => Err("Clé d'API refusée par gregoarr".into()),
        404 => Err("Ce gregoarr ne propose pas (encore) les Découvertes du jour".into()),
        s => Err(format!("gregoarr a répondu {s}")),
    }
}

/// Identifiants reçus de gregoarr, placés dans un chemin Plex : on n'accepte que des formes sûres.
fn safe_machine_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}
fn safe_rating_key(s: &str) -> bool {
    !s.is_empty() && s.len() <= 20 && s.chars().all(|c| c.is_ascii_digit())
}

/* ───────────── Résolution des titres ───────────── */

type Key = (u64, String, String); // (position, serveur, ratingKey)

#[derive(Default)]
pub struct Daily {
    /// Résolutions réussies de la playlist du jour : (id, (position, serveur, ratingKey) → métadonnées).
    cache: Mutex<(u64, HashMap<Key, Value>)>,
}

fn key_of(t: &Track) -> Option<Key> {
    t.source.as_ref().map(|s| (t.position, s.server.clone(), s.rating_key.clone()))
}

/// Joint à chaque titre ses métadonnées Plex quand son serveur est connu de Larsen.
pub(crate) async fn resolve_all(app: &App, daily: &Daily, pl: &mut Playlist) {
    // 1) Cache de la playlist du jour.
    {
        let mut c = daily.cache.lock().unwrap();
        if c.0 != pl.id {
            *c = (pl.id, HashMap::new());
        }
        for t in pl.tracks.iter_mut() {
            if let Some(m) = key_of(t).and_then(|k| c.1.get(&k).cloned()) {
                t.srv = t.source.as_ref().map(|s| s.server.clone()).unwrap_or_default();
                t.meta = Some(m);
            }
        }
    }
    let cfg = app.snapshot();
    let plex_on = !cfg.plex_off && cfg.server.is_some();
    for t in pl.tracks.iter_mut().filter(|t| t.meta.is_none()) {
        t.miss = match &t.source {
            None => "Pas de source indiquée".into(),
            Some(_) if !plex_on => "Plex n'est pas connecté".into(),
            Some(s) if !safe_machine_id(&s.server) || !safe_rating_key(&s.rating_key) => "Source invalide".into(),
            Some(_) => String::new(),
        };
    }
    let todo = |t: &Track| t.meta.is_none() && t.miss.is_empty();
    if !pl.tracks.iter().any(todo) {
        return;
    }
    // 2) Chaque serveur cité une seule fois (le registre de multi.rs le reconnecte si besoin).
    let servers: BTreeSet<String> = pl.tracks.iter().filter(|t| todo(t)).filter_map(|t| t.source.as_ref().map(|s| s.server.clone())).collect();
    let checks = servers.iter().map(|id| async move {
        let r = match tokio::time::timeout(SERVER_TIMEOUT, multi::resolve(app, id)).await {
            Ok(r) => r.map(|_| ()),
            Err(_) => Err("Serveur trop lent à répondre".to_string()),
        };
        (id.clone(), r)
    });
    let up: HashMap<String, Result<(), String>> = join_all(checks).await.into_iter().collect();
    for t in pl.tracks.iter_mut().filter(|t| t.meta.is_none() && t.miss.is_empty()) {
        if let Some(Err(e)) = t.source.as_ref().and_then(|s| up.get(&s.server)) {
            t.miss = e.clone();
        }
    }
    // 3) Les titres, en parallèle borné.
    let jobs: Vec<(usize, String, String)> = pl
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| todo(t))
        .filter_map(|(i, t)| t.source.as_ref().map(|s| (i, s.server.clone(), format!("/library/metadata/{}", s.rating_key))))
        .collect();
    let results: Vec<(usize, Result<Value, String>)> = stream::iter(jobs)
        .map(|(i, srv, path)| async move {
            let r = match tokio::time::timeout(TRACK_TIMEOUT, multi::send_on(app, &srv, Method::GET, &path)).await {
                Ok(r) => r,
                Err(_) => Err("Serveur trop lent à répondre".to_string()),
            };
            (i, r)
        })
        .buffer_unordered(PARALLEL)
        .collect()
        .await;
    let mut c = daily.cache.lock().unwrap();
    for (i, r) in results {
        let t = &mut pl.tracks[i];
        match r.map(|v| v["MediaContainer"]["Metadata"][0].clone()) {
            Ok(m) if m.is_object() && m["type"].as_str().is_none_or(|ty| ty == "track") => {
                t.srv = t.source.as_ref().map(|s| s.server.clone()).unwrap_or_default();
                if c.0 == pl.id {
                    if let Some(k) = key_of(t) {
                        c.1.insert(k, m.clone());
                    }
                }
                t.meta = Some(m);
            }
            Ok(_) => t.miss = "Titre introuvable sur ce serveur".into(),
            Err(e) => t.miss = e,
        }
    }
}

/* ───────────── Commandes ───────────── */

/// Playlist du jour (titres résolus quand c'est possible), ou `null` : intégration désactivée,
/// ou pas encore de playlist aujourd'hui (204).
#[tauri::command]
pub async fn daily_get(app: State<'_, App>, gl: State<'_, Listens>, daily: State<'_, Daily>) -> Result<Option<Playlist>, String> {
    let Some((url, key)) = gl.endpoint().await else { return Ok(None) };
    let r = gl
        .http()
        .get(daily_url(&url))
        .header("X-Api-Key", key)
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("gregoarr injoignable : {e}"))?;
    let status = r.status().as_u16();
    let body = r.bytes().await.map_err(|e| format!("Réponse de gregoarr interrompue : {e}"))?;
    let Some(mut pl) = parse(status, &body)? else { return Ok(None) };
    resolve_all(&app, &daily, &mut pl).await;
    Ok(Some(pl))
}

/// « Garder » (ou ne plus garder) un titre : sans cela, gregoarr le retire au bout de 7 jours.
#[tauri::command]
pub async fn daily_keep(id: u64, position: u64, kept: bool, gl: State<'_, Listens>) -> Result<(), String> {
    let Some((url, key)) = gl.endpoint().await else { return Err("L'intégration gregoarr est désactivée".into()) };
    let r = gl
        .http()
        .put(keep_url(&url, id, position))
        .header("X-Api-Key", key)
        .json(&json!({ "kept": kept }))
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("gregoarr injoignable : {e}"))?;
    match r.status().as_u16() {
        200..=299 => Ok(()),
        401 | 403 => Err("Clé d'API refusée par gregoarr".into()),
        404 => Err("Ce titre n'est plus dans la playlist".into()),
        s => Err(format!("gregoarr a répondu {s}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plex::{Config, ServerInfo};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const SAMPLE: &str = r#"{"id":123,"title":"Découvertes du jour","availableAt":"2026-12-18T09:00:00+01:00",
      "seeds":["Artiste A – Titre A"],
      "tracks":[
        {"position":2,"title":"Deux","artist":"B","album":"Alb","duration":200,"cover":null,"because":"Artiste A – Titre A","kept":true,
         "source":{"server":"friend-1","serverName":"Chez Léa","ratingKey":777,"owned":false}},
        {"position":1,"title":"Un","artist":"A","album":"Alb","duration":214.4,"cover":"https://gregoarr.example/c.jpg","because":"Artiste A – Titre A","kept":false,
         "source":{"server":"home-1","serverName":"Maison","ratingKey":"48213","owned":true}},
        {"position":3,"title":"Trois","artist":"C","album":"","duration":180,"cover":"","because":"","kept":false,"source":null}
      ]}"#;

    /// Format réel de gregoarr (v0.52.0) : positions avec des trous (titres non téléchargés ou retirés),
    /// moins de titres que la cible, pochette publique sans jeton.
    #[test]
    fn parse_format_reel_avec_trous() {
        let body = r#"{"id":5,"title":"Découvertes du jour","availableAt":"2026-12-17T09:00:00+01:00","seeds":["Gotye – Hearts A Mess"],
          "tracks":[
            {"position":7,"title":"Sept","artist":"G","album":"","duration":200,"cover":"","because":"Gotye – Hearts A Mess","kept":false,
             "source":{"server":"0123456789abcdef0123456789abcdef01234567","serverName":"Ami","ratingKey":"20001","owned":false}},
            {"position":4,"title":"Daydream in Blue","artist":"I Monster","album":"Neveroddoreven","duration":220,
             "cover":"https://images.example/cover=w226-h226","because":"Gotye – Hearts A Mess","kept":false,
             "source":{"server":"fedcba9876543210fedcba9876543210fedcba98","serverName":"Ami","ratingKey":"18910","owned":false}}
          ]}"#;
        let p = parse(200, body.as_bytes()).unwrap().unwrap();
        assert_eq!(p.id, 5);
        assert_eq!(p.tracks.iter().map(|t| t.position).collect::<Vec<_>>(), vec![4, 7]);
        assert_eq!(p.tracks[0].cover, "https://images.example/cover=w226-h226");
        assert_eq!(p.tracks[0].source.as_ref().unwrap().rating_key, "18910");
        assert_eq!(keep_url("https://gregoarr.example/", 5, 7), "https://gregoarr.example/api/music/playlists/5/tracks/7");
    }

    #[test]
    fn parse_204_et_vide() {
        assert!(parse(204, b"").unwrap().is_none());
        assert!(parse(200, b"  \n").unwrap().is_none());
    }

    #[test]
    fn parse_200() {
        let p = parse(200, SAMPLE.as_bytes()).unwrap().unwrap();
        assert_eq!(p.id, 123);
        assert_eq!(p.available_at, "2026-12-18T09:00:00+01:00");
        assert_eq!(p.seeds, vec!["Artiste A – Titre A".to_string()]);
        // Triés par position.
        assert_eq!(p.tracks.iter().map(|t| t.position).collect::<Vec<_>>(), vec![1, 2, 3]);
        let one = &p.tracks[0];
        assert_eq!(one.duration, 214);
        assert_eq!(one.source.as_ref().unwrap().rating_key, "48213");
        assert!(one.source.as_ref().unwrap().owned);
        let two = &p.tracks[1];
        assert!(two.kept);
        assert_eq!(two.cover, ""); // null → ""
        assert_eq!(two.source.as_ref().unwrap().rating_key, "777"); // nombre → texte
        assert_eq!(two.source.as_ref().unwrap().server_name, "Chez Léa");
    }

    #[test]
    fn parse_source_null() {
        let p = parse(200, SAMPLE.as_bytes()).unwrap().unwrap();
        assert!(p.tracks[2].source.is_none());
        // Et sortie au format attendu par l'interface (camelCase, champs ajoutés par Larsen).
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["availableAt"], "2026-12-18T09:00:00+01:00");
        assert_eq!(v["tracks"][0]["source"]["serverName"], "Maison");
        assert_eq!(v["tracks"][0]["source"]["ratingKey"], "48213");
        assert!(v["tracks"][2]["source"].is_null());
        assert!(v["tracks"][2]["meta"].is_null());
    }

    #[test]
    fn parse_erreurs() {
        assert!(parse(401, b"").unwrap_err().contains("Clé"));
        assert!(parse(500, b"").unwrap_err().contains("500"));
        assert!(parse(200, b"<html>").unwrap_err().contains("illisible"));
    }

    #[test]
    fn urls() {
        assert_eq!(daily_url("gregoarr.example:9797/"), "http://gregoarr.example:9797/api/music/daily");
        assert_eq!(daily_url("https://gregoarr.example/api/music/plays"), "https://gregoarr.example/api/music/daily");
        assert_eq!(keep_url("https://gregoarr.example", 123, 4), "https://gregoarr.example/api/music/playlists/123/tracks/4");
    }

    #[test]
    fn identifiants_surs() {
        assert!(safe_machine_id("a1b2c3-d4"));
        assert!(!safe_machine_id("../x"));
        assert!(!safe_machine_id(""));
        assert!(safe_rating_key("48213"));
        assert!(!safe_rating_key("48213/children"));
        assert!(!safe_rating_key("1?x=1"));
    }

    /// Mini serveur Plex : /library/metadata/48213 et /777 existent, le reste répond 404.
    fn fake_plex(hits: std::sync::Arc<std::sync::atomic::AtomicUsize>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut buf = Vec::new();
                let mut b = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut b) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&b[..n]),
                    }
                }
                let req = String::from_utf8_lossy(&buf);
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let body = match path.as_str() {
                    "/library/metadata/48213" => r#"{"MediaContainer":{"Metadata":[{"ratingKey":"48213","type":"track","title":"Un","grandparentTitle":"A"}]}}"#,
                    "/library/metadata/777" => r#"{"MediaContainer":{"Metadata":[{"ratingKey":"777","type":"track","title":"Deux","grandparentTitle":"B"}]}}"#,
                    "/library/metadata/555" => r#"{"MediaContainer":{"Metadata":[{"ratingKey":"555","type":"album","title":"Pas un titre"}]}}"#,
                    _ => "",
                };
                let head = if body.is_empty() { "HTTP/1.1 404 Not Found" } else { "HTTP/1.1 200 OK" };
                let _ = write!(s, "{head}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        format!("http://{addr}")
    }

    fn app_with(uri: &str) -> App {
        let cfg = Config {
            client_id: "test".into(),
            server: Some(ServerInfo { name: "Maison".into(), machine_id: "home-1".into(), uri: uri.into(), token: "tok-home".into(), kind: "local".into() }),
            ..Default::default()
        };
        App { cfg: Mutex::new(cfg), path: std::env::temp_dir().join("larsen-daily-test.json"), http: reqwest::Client::new(), reg: Default::default() }
    }

    #[test]
    fn resolution_maison_ami_repli_et_cache() {
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let uri = fake_plex(hits.clone());
        let app = app_with(&uri);
        multi::test_insert(&app, "friend-1", "Chez Léa", &uri, "tok-lea");
        let daily = Daily::default();
        let mut p = parse(200, SAMPLE.as_bytes()).unwrap().unwrap();
        // Titres en plus : serveur inconnu (sans compte plex.tv → échec), ratingKey absent (404), mauvais type, clé invalide.
        let extra = |pos: u64, server: &str, rk: &str| Track {
            position: pos,
            title: format!("T{pos}"),
            source: Some(Source { server: server.into(), rating_key: rk.into(), ..Default::default() }),
            ..Default::default()
        };
        p.tracks.extend([extra(4, "inconnu", "1"), extra(5, "home-1", "999"), extra(6, "home-1", "555"), extra(7, "home-1", "../x")]);
        tauri::async_runtime::block_on(resolve_all(&app, &daily, &mut p));
        let by = |pos: u64| p.tracks.iter().find(|t| t.position == pos).unwrap();
        assert_eq!(by(1).meta.as_ref().unwrap()["title"], "Un");
        assert_eq!(by(1).srv, "home-1");
        assert_eq!(by(2).meta.as_ref().unwrap()["title"], "Deux");
        assert_eq!(by(2).srv, "friend-1");
        assert!(by(3).meta.is_none() && by(3).miss.contains("source"));
        assert!(by(4).meta.is_none() && !by(4).miss.is_empty());
        assert!(by(5).meta.is_none() && by(5).miss.contains("404"));
        assert!(by(6).meta.is_none() && by(6).miss.contains("introuvable"));
        assert!(by(7).meta.is_none() && by(7).miss.contains("invalide"));
        // Deuxième appel, même playlist : les titres trouvés viennent du cache (aucune requête pour eux).
        let before = hits.load(std::sync::atomic::Ordering::SeqCst);
        let mut again = parse(200, SAMPLE.as_bytes()).unwrap().unwrap();
        tauri::async_runtime::block_on(resolve_all(&app, &daily, &mut again));
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), before);
        assert_eq!(again.tracks[0].meta.as_ref().unwrap()["title"], "Un");
        assert_eq!(again.tracks[1].srv, "friend-1");
    }

    #[test]
    fn plex_desactive_rien_n_est_appele() {
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let uri = fake_plex(hits.clone());
        let app = app_with(&uri);
        app.cfg.lock().unwrap().plex_off = true;
        let mut p = parse(200, SAMPLE.as_bytes()).unwrap().unwrap();
        tauri::async_runtime::block_on(resolve_all(&app, &Daily::default(), &mut p));
        assert!(p.tracks.iter().all(|t| t.meta.is_none() && !t.miss.is_empty()));
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
}

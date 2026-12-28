//! Résolution côté Rust des titres dont la source indique l'emplacement Plex (machineIdentifier +
//! ratingKey) : Larsen retrouve le titre sur le serveur de même identifiant (maison ou ami, avec le
//! jeton de CE serveur, voir multi.rs), en parallèle borné, et joint ses métadonnées (`meta`).
//! Sinon `miss` dit pourquoi, et l'interface cherche artiste + titre dans toutes ses sources.
//! Les résolutions réussies sont gardées en mémoire par playlist (uid).

use super::model::*;
use crate::{multi, App};
use futures::future::join_all;
use futures::stream::{self, StreamExt};
use reqwest::Method;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

/// Requêtes Plex simultanées pour résoudre les titres.
const PARALLEL: usize = 6;
const SERVER_TIMEOUT: Duration = Duration::from_secs(10);
const TRACK_TIMEOUT: Duration = Duration::from_secs(8);

type Key = (u64, String, String); // (position, serveur, ratingKey)

/// Cache des résolutions réussies : uid de playlist → (position, serveur, ratingKey) → métadonnées.
#[derive(Default)]
pub struct Cache(Mutex<HashMap<String, HashMap<Key, Value>>>);

impl Cache {
    /// Oublie les playlists qui ne sont plus proposées (les imports restent jusqu'à la fermeture).
    pub fn retain(&self, uids: &HashSet<String>) {
        self.0.lock().unwrap().retain(|k, _| uids.contains(k) || k.starts_with("import:"));
    }
}

fn key_of(t: &RecoTrack) -> Option<Key> {
    t.source.as_ref().map(|s| (t.position, s.server.clone(), s.rating_key.clone()))
}

/// Joint à chaque titre ses métadonnées Plex quand son serveur est connu de Larsen.
pub(crate) async fn resolve_all(app: &App, cache: &Cache, pl: &mut RecoPlaylist) {
    // 1) Cache de la playlist.
    {
        let c = cache.0.lock().unwrap();
        if let Some(m) = c.get(&pl.uid) {
            for t in pl.tracks.iter_mut() {
                if let Some(v) = key_of(t).and_then(|k| m.get(&k).cloned()) {
                    t.srv = t.source.as_ref().map(|s| s.server.clone()).unwrap_or_default();
                    t.meta = Some(v);
                }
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
    let todo = |t: &RecoTrack| t.meta.is_none() && t.miss.is_empty();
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
    let mut c = cache.0.lock().unwrap();
    let m = c.entry(pl.uid.clone()).or_default();
    for (i, r) in results {
        let t = &mut pl.tracks[i];
        match r.map(|v| v["MediaContainer"]["Metadata"][0].clone()) {
            Ok(v) if v.is_object() && v["type"].as_str().is_none_or(|ty| ty == "track") => {
                t.srv = t.source.as_ref().map(|s| s.server.clone()).unwrap_or_default();
                if let Some(k) = key_of(t) {
                    m.insert(k, v.clone());
                }
                t.meta = Some(v);
            }
            Ok(_) => t.miss = "Titre introuvable sur ce serveur".into(),
            Err(e) => t.miss = e,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plex::{Config, ServerInfo};
    use crate::reco::formats;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    const SAMPLE: &str = r#"{"id":123,"title":"Découvertes du jour","availableAt":"2026-12-18T09:00:00+01:00",
      "seeds":["Artiste A – Titre A"],
      "tracks":[
        {"position":2,"title":"Deux","artist":"B","album":"Alb","duration":200,"cover":null,"because":"Artiste A – Titre A","kept":true,
         "source":{"server":"friend-1","serverName":"Chez Léa","ratingKey":777,"owned":false}},
        {"position":1,"title":"Un","artist":"A","album":"Alb","duration":214.4,"cover":"https://gregoarr.example/c.jpg","because":"Artiste A – Titre A","kept":false,
         "source":{"server":"home-1","serverName":"Maison","ratingKey":"48213","owned":true}},
        {"position":3,"title":"Trois","artist":"C","album":"","duration":180,"cover":"","because":"","kept":false,"source":null}
      ]}"#;

    fn sample() -> RecoPlaylist {
        formats::from_gregoarr(serde_json::from_str(SAMPLE).unwrap(), None).unwrap().finish("gregoarr", "gregoarr", "gregoarr")
    }

    /// Mini serveur Plex : /library/metadata/48213 et /777 existent, le reste répond 404.
    fn fake_plex(hits: Arc<AtomicUsize>) -> String {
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
                hits.fetch_add(1, Ordering::SeqCst);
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
        App { cfg: Mutex::new(cfg), path: std::env::temp_dir().join("larsen-reco-test.json"), http: reqwest::Client::new(), reg: Default::default(), secrets: std::sync::Arc::new(crate::secrets::Mem::default()), plain: Default::default() }
    }

    #[test]
    fn resolution_maison_ami_repli_et_cache() {
        let hits = Arc::new(AtomicUsize::new(0));
        let uri = fake_plex(hits.clone());
        let app = app_with(&uri);
        multi::test_insert(&app, "friend-1", "Chez Léa", &uri, "tok-lea");
        let cache = Cache::default();
        let mut p = sample();
        // Titres en plus : serveur inconnu (sans compte plex.tv → échec), ratingKey absent (404), mauvais type, clé invalide.
        let extra = |pos: u64, server: &str, rk: &str| RecoTrack {
            position: pos,
            title: format!("T{pos}"),
            source: Some(PlexRef { server: server.into(), rating_key: rk.into(), ..Default::default() }),
            ..Default::default()
        };
        p.tracks.extend([extra(4, "inconnu", "1"), extra(5, "home-1", "999"), extra(6, "home-1", "555"), extra(7, "home-1", "../x")]);
        tauri::async_runtime::block_on(resolve_all(&app, &cache, &mut p));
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
        let before = hits.load(Ordering::SeqCst);
        let mut again = sample();
        tauri::async_runtime::block_on(resolve_all(&app, &cache, &mut again));
        assert_eq!(hits.load(Ordering::SeqCst), before);
        assert_eq!(again.tracks[0].meta.as_ref().unwrap()["title"], "Un");
        assert_eq!(again.tracks[1].srv, "friend-1");
        // Playlist disparue : son cache est oublié.
        cache.retain(&HashSet::new());
        assert!(cache.0.lock().unwrap().is_empty());
    }

    #[test]
    fn plex_desactive_rien_n_est_appele() {
        let hits = Arc::new(AtomicUsize::new(0));
        let uri = fake_plex(hits.clone());
        let app = app_with(&uri);
        app.cfg.lock().unwrap().plex_off = true;
        let mut p = sample();
        tauri::async_runtime::block_on(resolve_all(&app, &Cache::default(), &mut p));
        assert!(p.tracks.iter().all(|t| t.meta.is_none() && !t.miss.is_empty()));
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }
}

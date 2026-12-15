//! Mises à jour en temps réel : écoute des notifications des serveurs Plex
//! (`/:/websockets/notifications`) et relais à l'interface via l'événement `onde://plex-change`.
//!
//! Un serveur est écouté s'il est utilisé : le serveur Plex d'accueil, plus les serveurs des
//! amis dont une bibliothèque est cochée dans la bibliothèque commune. Le jeton reste côté Rust
//! (en-tête X-Plex-Token), jamais dans la page. Reconnexion automatique avec attente croissante.
//! Subsonic n'a pas d'équivalent : rien à écouter.

use crate::App;
use futures::StreamExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

/// Types Plex : 8 artiste, 9 album, 10 titre, 15 playlist.
const TYPES: [i64; 4] = [8, 9, 10, 15];

fn sleep(secs: u64) -> impl std::future::Future<Output = ()> {
    tokio::time::sleep(Duration::from_secs(secs))
}

/// Serveurs Plex à écouter, d'après la configuration actuelle.
fn wanted(app: &App) -> Vec<String> {
    let c = app.snapshot();
    let mut ids: Vec<String> = Vec::new();
    if let Some(h) = &c.server {
        if !h.machine_id.is_empty() {
            ids.push(h.machine_id.clone());
        }
    }
    if c.multi.enabled {
        for lib in &c.multi.libraries {
            if let Some((mid, _)) = lib.split_once('/') {
                if !mid.starts_with("ss-") && !ids.iter().any(|x| x == mid) {
                    ids.push(mid.to_string());
                }
            }
        }
    }
    ids
}

/// Extrait d'un message Plex les changements utiles (bibliothèque musicale).
fn changes(v: &Value) -> Vec<Value> {
    let nc = &v["NotificationContainer"];
    if nc["type"].as_str() != Some("timeline") {
        return vec![];
    }
    nc["TimelineEntry"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|e| TYPES.contains(&e["type"].as_i64().unwrap_or(0)))
                // 5 = traitement terminé (ajout / modification), 9 = supprimé
                .filter(|e| matches!(e["state"].as_i64(), Some(5) | Some(9)))
                .map(|e| json!({
                    "id": e["itemID"].as_str().map(str::to_string).or_else(|| e["itemID"].as_i64().map(|n| n.to_string())),
                    "type": e["type"],
                    "state": e["state"],
                    "section": e["sectionID"],
                }))
                .collect()
        })
        .unwrap_or_default()
}

async fn listen(h: AppHandle, mid: String, alive: Arc<Mutex<HashMap<String, bool>>>) {
    let mut wait = 5;
    loop {
        if !alive.lock().unwrap().get(&mid).copied().unwrap_or(false) {
            return; // plus utilisé
        }
        let info = crate::multi::resolve(&h.state::<App>(), &mid).await;
        if let Ok(s) = info {
            let url = format!("{}/:/websockets/notifications", s.uri.replacen("http", "ws", 1));
            if let Ok(mut req) = url.into_client_request() {
                if let Ok(v) = s.token.parse() {
                    req.headers_mut().insert("X-Plex-Token", v);
                }
                if let Ok((mut ws, _)) = tokio_tungstenite::connect_async(req).await {
                    wait = 5;
                    while let Some(Ok(msg)) = ws.next().await {
                        if !alive.lock().unwrap().get(&mid).copied().unwrap_or(false) {
                            return;
                        }
                        if let Message::Text(t) = msg {
                            if let Ok(v) = serde_json::from_str::<Value>(&t) {
                                let items = changes(&v);
                                if !items.is_empty() {
                                    let _ = h.emit("onde://plex-change", json!({ "srv": mid, "items": items }));
                                }
                            }
                        }
                    }
                }
            }
        }
        sleep(wait).await;
        wait = (wait * 2).min(60);
    }
}

/// Surveille la configuration toutes les 30 s et ouvre / ferme les écoutes en conséquence.
pub fn spawn(app: &AppHandle) {
    let h = app.clone();
    tauri::async_runtime::spawn(async move {
        let alive: Arc<Mutex<HashMap<String, bool>>> = Default::default();
        loop {
            let want = wanted(&h.state::<App>());
            {
                let mut a = alive.lock().unwrap();
                for v in a.values_mut() {
                    *v = false;
                }
                for id in &want {
                    let started = a.contains_key(id);
                    a.insert(id.clone(), true);
                    if !started {
                        tauri::async_runtime::spawn(listen(h.clone(), id.clone(), alive.clone()));
                    }
                }
                a.retain(|_, v| *v);
            }
            sleep(30).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::changes;
    #[test]
    fn parse() {
        let v: serde_json::Value = serde_json::from_str(r#"{"NotificationContainer":{"type":"timeline","TimelineEntry":[
            {"identifier":"com.plexapp.plugins.library","sectionID":"3","itemID":"42","type":15,"state":5},
            {"identifier":"com.plexapp.plugins.library","sectionID":"3","itemID":"7","type":1,"state":5},
            {"identifier":"com.plexapp.plugins.library","sectionID":"3","itemID":"9","type":9,"state":2}]}}"#).unwrap();
        let c = changes(&v);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["id"], "42");
    }
}

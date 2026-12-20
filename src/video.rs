//! Vidéo (films, séries, animés) — bureau seulement.
//!
//! Le serveur est un gregoarr déjà ajouté comme source Subsonic : son API lecteur
//! (`/api/player/v1/…`, crate `larsen-video`) accepte le même secret (mot de passe
//! d'application), envoyé en « Bearer ». Pour ne jamais envoyer ce secret à un autre serveur,
//! seules les sources actives dont le ping Subsonic a annoncé le type « gregoarr » sont
//! sondées (`subsonic::access`).
//!
//! La page n'a ni le secret ni les URL de flux : elle appelle `video_get` (liste blanche,
//! lecture seule) ; les URL d'images, rendues absolues ici, portent leur propre jeton et sont
//! chargées directement par la webview.

use crate::{subsonic, App};
use larsen_video::api::{self, ApiError, Client};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::State;

/// Type de serveur annoncé par le ping Subsonic de gregoarr.
const SERVER_TYPE: &str = "gregoarr";
/// Durée de validité d'une détection (les changements de sources la refont).
const DETECT_TTL: Duration = Duration::from_secs(300);

/// Source gregoarr sondée : sert-elle la vidéo à ce compte ?
#[derive(Clone, Serialize)]
pub struct Detected {
    /// Identifiant de la source Subsonic (« ss-… »).
    pub source: String,
    pub name: String,
    /// L'API lecteur répond et le compte a la permission vidéo.
    pub available: bool,
    /// 403 : compte sans permission vidéo.
    pub forbidden: bool,
    pub error: String,
    pub version: String,
    pub username: String,
}

#[derive(Default)]
pub struct Video {
    servers: Mutex<Vec<Detected>>,
    checked: Mutex<Option<Instant>>,
}

impl Video {
    pub fn new() -> Self {
        Self::default()
    }
}

/// Sonde `/server` sur chaque source gregoarr active.
async fn detect(app: &App) -> Vec<Detected> {
    let jobs = subsonic::of_type(app, SERVER_TYPE).into_iter().map(|(id, name)| async move {
        let mut d = Detected { source: id.clone(), name, available: false, forbidden: false, error: String::new(), version: String::new(), username: String::new() };
        let res = match client_of(app, &id).await {
            Ok(c) => c.server().await.map_err(|e| (matches!(e, ApiError::Forbidden), e.to_string())),
            Err(e) => Err((false, e)),
        };
        match res {
            Ok(s) => {
                d.available = true;
                d.version = s.version;
                d.username = s.user.username;
            }
            Err((forbidden, e)) => {
                d.forbidden = forbidden;
                d.error = e;
            }
        }
        d
    });
    futures::future::join_all(jobs).await
}

async fn client_of(app: &App, source: &str) -> Result<Client, String> {
    let (url, secret) = subsonic::access(app, source, SERVER_TYPE).await?;
    Client::new(app.http.clone(), &url, &secret).map_err(String::from)
}

/// Serveur vidéo actif : celui des Réglages s'il répond, sinon le premier qui répond.
fn active(app: &App, servers: &[Detected]) -> Option<String> {
    let cfg = app.snapshot().video;
    if cfg.off {
        return None;
    }
    let ok = |d: &&Detected| d.available;
    servers.iter().filter(ok).find(|d| d.source == cfg.source).or_else(|| servers.iter().find(ok)).map(|d| d.source.clone())
}

async fn servers(app: &App, v: &Video, refresh: bool) -> Vec<Detected> {
    // Une source ajoutée, retirée ou désactivée depuis la dernière détection la périme.
    let known = subsonic::of_type(app, SERVER_TYPE);
    let fresh = {
        let cached = v.servers.lock().unwrap();
        !refresh
            && v.checked.lock().unwrap().is_some_and(|t| t.elapsed() < DETECT_TTL)
            && cached.len() == known.len()
            && cached.iter().all(|d| known.iter().any(|(id, _)| *id == d.source))
    };
    if !fresh {
        let found = detect(app).await;
        *v.servers.lock().unwrap() = found;
        *v.checked.lock().unwrap() = Some(Instant::now());
    }
    v.servers.lock().unwrap().clone()
}

/// Serveurs détectés, serveur actif, réglages. `refresh` : sonder à nouveau.
#[tauri::command]
pub async fn video_status(refresh: Option<bool>, app: State<'_, App>, v: State<'_, Video>) -> Result<Value, String> {
    let list = servers(&app, &v, refresh.unwrap_or(false)).await;
    let cfg = app.snapshot().video;
    Ok(json!({
        "servers": list,
        "active": active(&app, &list),
        "off": cfg.off,
        "settings": cfg,
    }))
}

/// Lecture de la bibliothèque vidéo : `server`, `movies`, `movies/{id}`, `shows`, `shows/{id}`,
/// `episodes/{id}`, `search` ; paramètres `sort`, `limit`, `offset`, `kind`, `q`.
/// Rend la réponse du serveur, URL d'images (poster, backdrop, still) rendues absolues.
#[tauri::command]
pub async fn video_get(endpoint: String, params: Option<Vec<(String, String)>>, app: State<'_, App>, v: State<'_, Video>) -> Result<Value, String> {
    if !api::allowed_get(&endpoint) {
        return Err(format!("Appel vidéo non pris en charge : {endpoint}"));
    }
    let params = params.unwrap_or_default();
    if let Some((k, _)) = params.iter().find(|(k, _)| !api::allowed_param(k)) {
        return Err(format!("Paramètre non pris en charge : {k}"));
    }
    let list = servers(&app, &v, false).await;
    let source = active(&app, &list).ok_or("Aucun serveur vidéo.")?;
    let c = client_of(&app, &source).await?;
    c.get_value(&endpoint, &params).await.map_err(String::from)
}

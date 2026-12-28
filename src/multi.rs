//! « Bibliothèque commune » : registre des serveurs Plex accessibles au compte
//! (le sien + ceux partagés par des amis).
//!
//! Plex n'a pas d'API d'agrégation : chaque serveur est interrogé séparément,
//! avec SON jeton d'accès (`accessToken` de plex.tv/api/v2/resources). Le jeton
//! du compte plex.tv n'est jamais envoyé aux serveurs des amis, et le jeton d'un
//! serveur ne part que vers ce serveur.
//!
//! Le serveur « courant » (Config::server) reste le serveur maison : il n'est
//! pas reconnecté ici. Les autres sont joints en parallèle (meilleure connexion :
//! locale > distante directe > relais), puis reconnectés à la demande si leur
//! adresse a changé ou s'ils étaient hors ligne.

use crate::plex::{self, ServerInfo};
use crate::App;
use futures::future::join_all;
use reqwest::{Client, Method};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::State;

/// Réglages persistés (config.json → « multi »).
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MultiCfg {
    /// Interrupteur général (désactivé par défaut : l'app se comporte comme avant).
    pub enabled: bool,
    /// Bibliothèques choisies, au format « machineId/clé de section ».
    pub libraries: Vec<String>,
    /// Signaler « en cours » (/:/timeline) et les écoutes (/:/scrobble) aux serveurs des amis.
    pub report: bool,
    /// Index local (SQLite, métadonnées seulement) : voir index.rs. Désactivé par défaut.
    pub index: bool,
    /// Mettre l'index à jour au démarrage (désactivé par défaut).
    pub index_auto: bool,
}

impl Default for MultiCfg {
    fn default() -> Self {
        Self { enabled: false, libraries: Vec::new(), report: true, index: false, index_auto: false }
    }
}

#[derive(Clone, Serialize, Default)]
pub struct Lib {
    pub key: String,
    pub title: String,
}

#[derive(Clone, Serialize, Default)]
pub struct Remote {
    pub machine_id: String,
    pub name: String,
    pub owned: bool,
    /// Serveur maison (celui choisi à la connexion).
    pub home: bool,
    /// « online » | « relay » | « offline »
    pub status: String,
    /// « local » | « remote » | « relay » | « manual » | ""
    pub kind: String,
    pub uri: String,
    #[serde(skip_serializing)]
    pub token: String,
    pub latency_ms: u64,
    pub error: String,
    pub libraries: Vec<Lib>,
    #[serde(skip)]
    checked: Option<Instant>,
}

impl Remote {
    fn info(&self) -> ServerInfo {
        ServerInfo {
            name: self.name.clone(),
            machine_id: self.machine_id.clone(),
            uri: self.uri.clone(),
            token: self.token.clone(),
            kind: self.kind.clone(),
        }
    }
}

#[derive(Default)]
pub struct Registry {
    map: Mutex<HashMap<String, Remote>>,
    discovered: Mutex<Option<Instant>>,
}

/// Délai pendant lequel un serveur hors ligne n'est pas retenté (requêtes rapides en échec).
const OFFLINE_RETRY: Duration = Duration::from_secs(20);
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

async fn probe_timed(http: &Client, cid: &str, uri: &str, token: &str) -> Option<u64> {
    let t0 = Instant::now();
    let r = plex::req(http, Method::GET, &format!("{uri}/identity"), cid, Some(token))
        .timeout(PROBE_TIMEOUT)
        .send()
        .await
        .ok()?;
    r.status().is_success().then(|| t0.elapsed().as_millis() as u64)
}

/// Teste toutes les connexions d'un serveur en parallèle et garde la meilleure.
async fn connect_res(http: &Client, cid: &str, res: &plex::Resource) -> Remote {
    let mut out = Remote {
        machine_id: res.client_identifier.clone(),
        name: res.name.clone(),
        owned: res.owned,
        status: "offline".into(),
        checked: Some(Instant::now()),
        ..Default::default()
    };
    // Jamais le jeton du compte plex.tv : sans jeton propre au serveur, on n'y va pas.
    let Some(token) = res.access_token.clone().filter(|t| !t.is_empty()) else {
        out.error = "Pas de jeton d'accès pour ce serveur.".into();
        return out;
    };
    let mut conns = res.connections.clone();
    conns.sort_by_key(|c| (c.relay, !c.local, !c.uri.starts_with("https")));
    let checks = conns.iter().map(|c| {
        let token = token.as_str();
        async move { probe_timed(http, cid, &c.uri, token).await.map(|ms| (c.clone(), ms)) }
    });
    match join_all(checks).await.into_iter().flatten().next() {
        Some((c, ms)) => {
            out.kind = if c.relay { "relay" } else if c.local { "local" } else { "remote" }.into();
            out.status = if c.relay { "relay" } else { "online" }.into();
            out.uri = c.uri;
            out.latency_ms = ms;
        }
        None => out.error = "Aucune connexion ne répond (serveur éteint ou accès distant désactivé).".into(),
    }
    out.token = token;
    out
}

async fn music_sections(http: &Client, cid: &str, s: &ServerInfo) -> Result<Vec<Lib>, String> {
    let r = plex::req(http, Method::GET, &format!("{}/library/sections", s.uri), cid, Some(&s.token))
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("Plex a répondu {}", r.status()));
    }
    let v: Value = r.json().await.map_err(|e| e.to_string())?;
    let dirs = v["MediaContainer"]["Directory"].as_array().cloned().unwrap_or_default();
    Ok(dirs
        .iter()
        .filter(|d| d["type"].as_str() == Some("artist"))
        .map(|d| Lib {
            key: match &d["key"] {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            },
            title: d["title"].as_str().unwrap_or("Musique").to_string(),
        })
        .collect())
}

fn home_remote(home: &ServerInfo) -> Remote {
    Remote {
        machine_id: home.machine_id.clone(),
        name: home.name.clone(),
        owned: true,
        home: true,
        status: if home.kind == "relay" { "relay" } else { "online" }.into(),
        kind: home.kind.clone(),
        uri: home.uri.clone(),
        token: home.token.clone(),
        checked: Some(Instant::now()),
        ..Default::default()
    }
}

fn sorted(mut v: Vec<Remote>) -> Vec<Remote> {
    v.sort_by_key(|r| (!r.home, !r.owned, r.status == "offline", r.name.to_lowercase()));
    v
}

/// Découvre tous les serveurs du compte, s'y connecte en parallèle et liste leurs bibliothèques musicales.
async fn discover(app: &App) -> Result<Vec<Remote>, String> {
    let c = app.snapshot();
    let tok = c.user_token.clone().ok_or("La bibliothèque commune demande une connexion avec un compte Plex.")?;
    let home = c.server.clone().ok_or("Aucun serveur sélectionné.")?;
    let http = &app.http;
    let cid = c.client_id.as_str();
    let res = plex::resources(http, cid, &tok).await?;
    let jobs = res.iter().map(|r| {
        let home = &home;
        async move {
            let mut s = if r.client_identifier == home.machine_id {
                let mut h = home_remote(home);
                h.latency_ms = probe_timed(http, cid, &home.uri, &home.token).await.unwrap_or(0);
                h
            } else {
                connect_res(http, cid, r).await
            };
            if s.status != "offline" {
                match music_sections(http, cid, &s.info()).await {
                    Ok(l) => s.libraries = l,
                    Err(e) => s.error = format!("Bibliothèques illisibles : {e}"),
                }
            }
            s
        }
    });
    let mut all: Vec<Remote> = join_all(jobs).await;
    // Serveurs sans musique : inutiles ici (on garde le maison et ceux qu'on n'a pas pu joindre).
    all.retain(|s| s.home || s.status == "offline" || !s.libraries.is_empty());
    if !all.iter().any(|s| s.home) {
        all.push(home_remote(&home)); // connexion manuelle, ou serveur absent de plex.tv
    }
    {
        let mut m = app.reg.map.lock().unwrap();
        m.clear();
        for s in &all {
            m.insert(s.machine_id.clone(), s.clone());
        }
    }
    *app.reg.discovered.lock().unwrap() = Some(Instant::now());
    Ok(sorted(all))
}

/// Reconnexion d'un serveur (adresse changée, retour en ligne…) via plex.tv.
async fn reconnect(app: &App, id: &str) -> Result<Remote, String> {
    let c = app.snapshot();
    let tok = c.user_token.clone().ok_or("Compte Plex requis.")?;
    let res = plex::resources(&app.http, &c.client_id, &tok)
        .await?
        .into_iter()
        .find(|r| r.client_identifier == id)
        .ok_or("Ce serveur n'est plus partagé avec votre compte.")?;
    let mut s = connect_res(&app.http, &c.client_id, &res).await;
    let mut m = app.reg.map.lock().unwrap();
    if let Some(old) = m.get(id) {
        s.libraries = old.libraries.clone();
    }
    m.insert(id.to_string(), s.clone());
    Ok(s)
}

fn mark_offline(app: &App, id: &str, e: &str) {
    if let Some(s) = app.reg.map.lock().unwrap().get_mut(id) {
        s.status = "offline".into();
        s.error = e.to_string();
        s.checked = Some(Instant::now());
    }
}

/// Serveur à utiliser pour `id` : le serveur maison, ou un serveur du registre
/// (reconnecté à la demande).
pub async fn resolve(app: &App, id: &str) -> Result<ServerInfo, String> {
    let c = app.snapshot();
    if let Some(h) = c.server.as_ref().filter(|h| h.machine_id == id) {
        return Ok(h.clone());
    }
    let known = app.reg.map.lock().unwrap().get(id).cloned();
    if let Some(s) = &known {
        if s.status != "offline" {
            return Ok(s.info());
        }
        if s.checked.is_some_and(|t| t.elapsed() < OFFLINE_RETRY) {
            return Err(format!("Le serveur « {} » est hors ligne.", s.name));
        }
    }
    let s = reconnect(app, id).await?;
    if s.status == "offline" {
        return Err(format!("Le serveur « {} » est hors ligne.", s.name));
    }
    Ok(s.info())
}

pub(crate) async fn send_on(app: &App, id: &str, method: Method, path: &str) -> Result<Value, String> {
    if !path.starts_with('/') {
        return Err("Chemin invalide.".into());
    }
    let cid = app.snapshot().client_id;
    let s = resolve(app, id).await?;
    match plex::send_json_net(&app.http, &cid, &s, method.clone(), path).await {
        Ok(v) => Ok(v),
        Err((false, e)) => Err(e),
        Err((true, e)) => {
            // Serveur injoignable à cette adresse : on redécouvre la meilleure connexion, une fois.
            let is_home = app.snapshot().server.is_some_and(|h| h.machine_id == id);
            if is_home {
                return Err(e);
            }
            match reconnect(app, id).await {
                Ok(r) if r.status != "offline" => plex::send_json(&app.http, &cid, &r.info(), method, path).await,
                _ => {
                    mark_offline(app, id, &e);
                    Err(e)
                }
            }
        }
    }
}

/// Tests (reco/resolve.rs) : inscrit un serveur d'ami « en ligne » dans le registre, sans plex.tv.
#[cfg(test)]
pub(crate) fn test_insert(app: &App, machine_id: &str, name: &str, uri: &str, token: &str) {
    let r = Remote {
        machine_id: machine_id.into(),
        name: name.into(),
        status: "online".into(),
        kind: "remote".into(),
        uri: uri.into(),
        token: token.into(),
        checked: Some(Instant::now()),
        ..Default::default()
    };
    app.reg.map.lock().unwrap().insert(machine_id.into(), r);
}

fn method(m: &str) -> Result<Method, String> {
    Ok(match m.to_ascii_uppercase().as_str() {
        "PUT" => Method::PUT,
        "POST" => Method::POST,
        "DELETE" => Method::DELETE,
        "GET" => Method::GET,
        other => return Err(format!("Méthode non prise en charge : {other}")),
    })
}

/* ───────────────────────── Commandes ───────────────────────── */

#[tauri::command]
pub fn multi_get(app: State<App>) -> MultiCfg {
    app.snapshot().multi
}

/// Patch partiel : { enabled?, libraries?, report? }
#[tauri::command]
pub fn multi_set(patch: Value, app: State<App>) -> Result<MultiCfg, String> {
    app.update(|c| {
        if let Some(b) = patch["enabled"].as_bool() {
            c.multi.enabled = b;
        }
        if let Some(b) = patch["report"].as_bool() {
            c.multi.report = b;
        }
        if let Some(b) = patch["index"].as_bool() {
            c.multi.index = b;
        }
        if let Some(b) = patch["index_auto"].as_bool() {
            c.multi.index_auto = b;
        }
        if let Some(l) = patch["libraries"].as_array() {
            c.multi.libraries = l.iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
        }
    })?;
    Ok(app.snapshot().multi)
}

/// Serveurs + bibliothèques musicales + état. `refresh` force une nouvelle découverte.
#[tauri::command]
pub async fn multi_servers(refresh: bool, app: State<'_, App>) -> Result<Vec<Remote>, String> {
    let fresh = app.reg.discovered.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(600));
    if !refresh && fresh {
        let list: Vec<Remote> = app.reg.map.lock().unwrap().values().cloned().collect();
        if !list.is_empty() {
            return Ok(sorted(list));
        }
    }
    discover(&app).await
}

/// « Tester » : reconnecte un serveur et mesure son temps de réponse.
#[tauri::command]
pub async fn multi_test(machine_id: String, app: State<'_, App>) -> Result<Remote, String> {
    let c = app.snapshot();
    if let Some(h) = c.server.as_ref().filter(|h| h.machine_id == machine_id) {
        let mut r = app.reg.map.lock().unwrap().get(&machine_id).cloned().unwrap_or_else(|| home_remote(h));
        match probe_timed(&app.http, &c.client_id, &h.uri, &h.token).await {
            Some(ms) => {
                r.latency_ms = ms;
                r.status = if h.kind == "relay" { "relay" } else { "online" }.into();
                r.error.clear();
            }
            None => {
                r.status = "offline".into();
                r.error = "Le serveur ne répond pas.".into();
            }
        }
        app.reg.map.lock().unwrap().insert(machine_id, r.clone());
        return Ok(r);
    }
    let mut r = reconnect(&app, &machine_id).await?;
    if r.status != "offline" && r.libraries.is_empty() {
        if let Ok(l) = music_sections(&app.http, &c.client_id, &r.info()).await {
            r.libraries = l;
            app.reg.map.lock().unwrap().insert(machine_id, r.clone());
        }
    }
    Ok(r)
}

#[tauri::command]
pub async fn plex_get_on(machine_id: String, path: String, app: State<'_, App>) -> Result<Value, String> {
    send_on(&app, &machine_id, Method::GET, &path).await
}

#[tauri::command]
pub async fn plex_send_on(machine_id: String, method: String, path: String, app: State<'_, App>) -> Result<Value, String> {
    send_on(&app, &machine_id, self::method(&method)?, &path).await
}

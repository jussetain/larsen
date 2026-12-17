//! Historique d'écoute : envoi des écoutes à un service compatible avec l'API de gregoarr
//! (`POST {url}/api/music/plays`, en-tête `X-Api-Key`). Optionnel, désactivé par défaut.
//!
//! - L'adresse et l'état sont dans `listens.json` (dossier de config de l'app) ; la clé d'API
//!   n'est jamais écrite sur disque : elle va dans le trousseau du système (`keyring`).
//! - Les écoutes sont d'abord mises en file (`listens-queue.json`), puis envoyées par lots de
//!   1000 au plus. Si le serveur est injoignable, la file est conservée et renvoyée plus tard
//!   (toutes les minutes) : le service dédoublonne, renvoyer une écoute est sans risque.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager, State};

const KEYRING_SERVICE: &str = "app.onde.player";
const KEYRING_USER: &str = "listens:gregoarr";
const PLAYER: &str = "Larsen";
const BATCH: usize = 1000;
/// Au-delà, les plus anciennes écoutes en attente sont abandonnées (cas d'un serveur coupé des mois).
const MAX_QUEUE: usize = 20_000;

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Cfg {
    pub enabled: bool,
    pub url: String,
    pub last_ok: u64,
    pub last_error: String,
    pub sent_total: u64,
    pub rejected: Vec<String>,
}

pub struct Listens {
    dir: PathBuf,
    http: reqwest::Client,
    cfg: Mutex<Cfg>,
    queue: Mutex<Vec<Value>>,
    key: Mutex<Option<String>>,
    flushing: tokio_lock::Flag,
}

/// Petit verrou « un seul envoi à la fois », sans dépendance supplémentaire.
mod tokio_lock {
    use std::sync::atomic::{AtomicBool, Ordering};
    #[derive(Default)]
    pub struct Flag(AtomicBool);
    impl Flag {
        pub fn try_take(&self) -> bool { !self.0.swap(true, Ordering::SeqCst) }
        pub fn release(&self) { self.0.store(false, Ordering::SeqCst) }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub(crate) fn norm_url(u: &str) -> String {
    let u = u.trim().trim_end_matches('/');
    let u = u.strip_suffix("/api/music/plays").unwrap_or(u);
    if u.is_empty() || u.contains("://") { u.to_string() } else { format!("http://{u}") }
}

impl Listens {
    pub fn new(dir: PathBuf, http: reqwest::Client) -> Self {
        let cfg = std::fs::read(dir.join("listens.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let queue = std::fs::read(dir.join("listens-queue.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { dir, http, cfg: Mutex::new(cfg), queue: Mutex::new(queue), key: Mutex::new(None), flushing: Default::default() }
    }
    fn save_cfg(&self) {
        let data = serde_json::to_vec_pretty(&*self.cfg.lock().unwrap()).unwrap_or_default();
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = std::fs::write(self.dir.join("listens.json"), data);
    }
    fn save_queue(&self) {
        let data = serde_json::to_vec(&*self.queue.lock().unwrap()).unwrap_or_default();
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = std::fs::write(self.dir.join("listens-queue.json"), data);
    }
    /// Adresse (normalisée) et clé du service, seulement si l'intégration est activée et complète :
    /// sans cela, les autres fonctions de gregoarr (playlist du jour, daily.rs) n'appellent rien.
    pub(crate) async fn endpoint(&self) -> Option<(String, String)> {
        let (enabled, url) = {
            let c = self.cfg.lock().unwrap();
            (c.enabled, norm_url(&c.url))
        };
        if !enabled || url.is_empty() {
            return None;
        }
        let key = self.key().await?;
        Some((url, key))
    }
    pub(crate) fn http(&self) -> reqwest::Client {
        self.http.clone()
    }
    async fn key(&self) -> Option<String> {
        if let Some(k) = self.key.lock().unwrap().clone() {
            return Some(k);
        }
        let k = tauri::async_runtime::spawn_blocking(|| keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).and_then(|e| e.get_password()).ok())
            .await
            .ok()
            .flatten();
        *self.key.lock().unwrap() = k.clone();
        k
    }
    async fn set_key(&self, k: Option<String>) -> Result<(), String> {
        let v = k.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let e = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).map_err(|e| e.to_string())?;
            match v {
                Some(v) => e.set_password(&v).map_err(|e| e.to_string()),
                None => {
                    let _ = e.delete_credential();
                    Ok(())
                }
            }
        })
        .await
        .map_err(|e| e.to_string())??;
        *self.key.lock().unwrap() = k;
        Ok(())
    }

    async fn post(&self, url: &str, key: &str, plays: &[Value]) -> Result<Value, String> {
        let r = self
            .http
            .post(format!("{}/api/music/plays", norm_url(url)))
            .header("X-Api-Key", key)
            .json(&json!({ "player": PLAYER, "plays": plays }))
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| format!("Service injoignable : {e}"))?;
        match r.status().as_u16() {
            200..=299 => r.json::<Value>().await.or(Ok(json!({}))),
            401 | 403 => Err("Clé d'API refusée".into()),
            400 => Err(format!("Requête refusée : {}", r.text().await.unwrap_or_default())),
            s => Err(format!("Le service a répondu {s}")),
        }
    }

    /// Envoie la file par lots. Ne fait rien si l'option est coupée, sans clé, ou si un envoi est déjà en cours.
    pub async fn flush(&self) {
        let (enabled, url) = { let c = self.cfg.lock().unwrap(); (c.enabled, c.url.clone()) };
        if !enabled || url.is_empty() || self.queue.lock().unwrap().is_empty() || !self.flushing.try_take() {
            return;
        }
        let Some(key) = self.key().await else {
            self.cfg.lock().unwrap().last_error = "Clé d'API manquante".into();
            self.save_cfg();
            self.flushing.release();
            return;
        };
        loop {
            let batch: Vec<Value> = { self.queue.lock().unwrap().iter().take(BATCH).cloned().collect() };
            if batch.is_empty() {
                break;
            }
            match self.post(&url, &key, &batch).await {
                Ok(v) => {
                    {
                        let mut q = self.queue.lock().unwrap();
                        let n = batch.len().min(q.len());
                        q.drain(..n);
                    }
                    self.save_queue();
                    let mut c = self.cfg.lock().unwrap();
                    c.last_ok = now();
                    c.last_error.clear();
                    c.sent_total += v["added"].as_u64().unwrap_or(0);
                    c.rejected = v["rejected"]
                        .as_array()
                        .map(|a| a.iter().take(10).map(|r| {
                            let i = r["index"].as_u64().unwrap_or(0) as usize;
                            let what = batch.get(i).map(|p| format!("{} — {}", p["artist"].as_str().unwrap_or("?"), p["title"].as_str().unwrap_or("?"))).unwrap_or_default();
                            format!("{what} : {}", r["reason"].as_str().unwrap_or("refusée"))
                        }).collect())
                        .unwrap_or_default();
                    drop(c);
                    self.save_cfg();
                }
                Err(e) => {
                    self.cfg.lock().unwrap().last_error = e;
                    self.save_cfg();
                    break;
                }
            }
        }
        self.flushing.release();
    }
}

/// Envoi périodique (toutes les minutes) des écoutes restées en file.
pub fn spawn_flusher(app: &AppHandle) {
    let h = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio_sleep(60).await;
            h.state::<Listens>().flush().await;
        }
    });
}
async fn tokio_sleep(secs: u64) {
    let _ = tauri::async_runtime::spawn_blocking(move || std::thread::sleep(Duration::from_secs(secs))).await;
}

#[derive(Serialize)]
pub struct Status {
    enabled: bool,
    url: String,
    has_key: bool,
    pending: usize,
    last_ok: u64,
    last_error: String,
    sent_total: u64,
    rejected: Vec<String>,
}

#[tauri::command]
pub async fn listens_status(st: State<'_, Listens>) -> Result<Status, String> {
    let has_key = st.key().await.is_some();
    let c = st.cfg.lock().unwrap().clone();
    let pending = st.queue.lock().unwrap().len();
    Ok(Status { enabled: c.enabled, url: c.url, has_key, pending, last_ok: c.last_ok, last_error: c.last_error, sent_total: c.sent_total, rejected: c.rejected })
}

/// Enregistre l'adresse, l'état et (si fournie et non vide) une nouvelle clé. `key = ""` la supprime.
#[tauri::command]
pub async fn listens_configure(enabled: bool, url: String, key: Option<String>, st: State<'_, Listens>) -> Result<(), String> {
    if let Some(k) = key {
        st.set_key(if k.trim().is_empty() { None } else { Some(k.trim().to_string()) }).await?;
    }
    {
        let mut c = st.cfg.lock().unwrap();
        c.enabled = enabled;
        c.url = norm_url(&url);
        if !enabled {
            c.last_error.clear();
        }
    }
    st.save_cfg();
    st.flush().await;
    Ok(())
}

/// Vérifie l'adresse et la clé avec un envoi vide (aucune écoute ajoutée).
#[tauri::command]
pub async fn listens_test(url: String, key: Option<String>, st: State<'_, Listens>) -> Result<(), String> {
    let key = match key.filter(|k| !k.trim().is_empty()) {
        Some(k) => k.trim().to_string(),
        None => st.key().await.ok_or("Saisis la clé d'API")?,
    };
    if norm_url(&url).is_empty() {
        return Err("Saisis l'adresse du service".into());
    }
    st.post(&url, &key, &[]).await.map(|_| ())
}

/// Ajoute une écoute à la file (format de l'API) et tente l'envoi.
#[tauri::command]
pub async fn listens_add(play: Value, st: State<'_, Listens>) -> Result<(), String> {
    if !st.cfg.lock().unwrap().enabled {
        return Ok(());
    }
    if play["artist"].as_str().unwrap_or("").is_empty() || play["title"].as_str().unwrap_or("").is_empty() {
        return Err("Écoute incomplète".into());
    }
    {
        let mut q = st.queue.lock().unwrap();
        q.push(play);
        let over = q.len().saturating_sub(MAX_QUEUE);
        q.drain(..over);
    }
    st.save_queue();
    st.flush().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::norm_url;
    #[test]
    fn urls() {
        assert_eq!(norm_url("192.168.1.2:9797/"), "http://192.168.1.2:9797");
        assert_eq!(norm_url("https://music.example.org/api/music/plays"), "https://music.example.org");
        assert_eq!(norm_url("  "), "");
    }
}

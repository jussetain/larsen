//! Recherche hors bibliothèque : trouver des albums et des titres absents des serveurs de
//! l'utilisateur, et demander à un fournisseur de les télécharger (puis de les importer dans Plex).
//!
//! - Option « Recherche hors bibliothèque » (Réglages), désactivée par défaut, gardée dans
//!   `acquire.json` (dossier de config). Désactivée ou sans fournisseur configuré : toutes les
//!   commandes, sauf `acquire_status` / `acquire_set`, répondent « indisponible » sans rien contacter.
//! - Fournisseurs : [`Provider`] (une variante par service). Pour l'instant gregoarr seul, avec
//!   l'adresse et la clé de l'historique d'écoute (listens.rs : clé au trousseau du système).
//! - La clé ne quitte jamais Rust : l'interface ne voit que les modèles neutres de model.rs.
//! - Recherches : une seule à la fois, et 400 ms au moins entre deux (le fournisseur interroge
//!   YouTube Music, qui bloque les adresses trop insistantes) ; l'interface attend déjà la fin de
//!   la frappe.

mod gregoarr;
mod model;

use crate::listens::Listens;
use model::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::State;

/// Délai maximal d'une commande (en plus du délai de chaque requête HTTP).
const CMD_TIMEOUT: Duration = Duration::from_secs(30);
const SEARCH_GAP: Duration = Duration::from_millis(400);
const UNAVAILABLE_OFF: &str = "La recherche hors bibliothèque est désactivée (Réglages › Recommandations)";
const UNAVAILABLE_CFG: &str = "Aucun service de téléchargement configuré : renseigne l'adresse et la clé de gregoarr dans Réglages › Intégrations › Historique d'écoute";

#[derive(Default, Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct Cfg {
    pub enabled: bool,
}

pub struct Acquire {
    dir: PathBuf,
    http: reqwest::Client,
    cfg: Mutex<Cfg>,
    /// Une seule recherche en vol ; heure de la fin de la précédente.
    search_lock: futures::lock::Mutex<Option<Instant>>,
}

/// Fournisseurs de téléchargement. Une variante par service ; chacun convertit ses réponses vers
/// les modèles neutres et renvoie ses messages d'erreur tels quels.
pub enum Provider {
    Gregoarr(gregoarr::Gregoarr),
}

impl Provider {
    pub fn id(&self) -> &'static str {
        match self {
            Provider::Gregoarr(_) => "gregoarr",
        }
    }
    pub fn name(&self) -> &'static str {
        match self {
            Provider::Gregoarr(_) => "gregoarr",
        }
    }
    pub async fn search(&self, q: &str) -> Result<SearchResults, String> {
        match self {
            Provider::Gregoarr(g) => g.search(q).await,
        }
    }
    pub async fn preview(&self, album_id: &str) -> Result<AlbumPreview, String> {
        match self {
            Provider::Gregoarr(g) => g.preview(album_id).await,
        }
    }
    pub async fn request(&self, album_id: &str, track_ids: Option<Vec<String>>) -> Result<Request, String> {
        match self {
            Provider::Gregoarr(g) => g.request(album_id, track_ids).await,
        }
    }
    pub async fn album(&self, id: &str) -> Result<Request, String> {
        match self {
            Provider::Gregoarr(g) => g.album(id).await,
        }
    }
    pub async fn list(&self) -> Result<Vec<Request>, String> {
        match self {
            Provider::Gregoarr(g) => g.list().await,
        }
    }
    pub async fn queue(&self) -> Result<Vec<QueueItem>, String> {
        match self {
            Provider::Gregoarr(g) => g.queue().await,
        }
    }
    pub async fn retry(&self, id: &str) -> Result<(), String> {
        match self {
            Provider::Gregoarr(g) => g.retry(id).await,
        }
    }
    pub async fn cancel_tracks(&self, id: &str, track_ids: &[String]) -> Result<(), String> {
        match self {
            Provider::Gregoarr(g) => g.cancel_tracks(id, track_ids).await,
        }
    }
    pub async fn delete(&self, id: &str) -> Result<(), String> {
        match self {
            Provider::Gregoarr(g) => g.delete(id).await,
        }
    }
}

impl Acquire {
    pub fn new(dir: PathBuf, http: reqwest::Client) -> Self {
        let cfg = std::fs::read(dir.join("acquire.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { dir, http, cfg: Mutex::new(cfg), search_lock: Default::default() }
    }
    fn save(&self) -> Result<(), String> {
        let data = serde_json::to_vec_pretty(&*self.cfg.lock().unwrap()).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        std::fs::write(self.dir.join("acquire.json"), data).map_err(|e| e.to_string())
    }
    fn enabled(&self) -> bool {
        self.cfg.lock().unwrap().enabled
    }

    /// Fournisseur configuré (adresse et clé de gregoarr), sans regarder l'option.
    async fn configured(&self, gl: &Listens) -> Option<Provider> {
        let (_, url) = gl.stored_url();
        if url.is_empty() {
            return None;
        }
        let key = gl.stored_key().await?;
        Some(Provider::Gregoarr(gregoarr::Gregoarr { base: url, key, http: self.http.clone() }))
    }
    /// Fournisseur utilisable : option active et service configuré ; sinon le message « indisponible ».
    async fn provider(&self, gl: &Listens) -> Result<Provider, String> {
        if !self.enabled() {
            return Err(UNAVAILABLE_OFF.into());
        }
        self.configured(gl).await.ok_or_else(|| UNAVAILABLE_CFG.to_string())
    }
    async fn status(&self, gl: &Listens) -> Status {
        let enabled = self.enabled();
        let p = self.configured(gl).await;
        Status {
            enabled,
            configured: p.is_some(),
            available: enabled && p.is_some(),
            provider: p.as_ref().map(|p| p.id().to_string()).unwrap_or_default(),
            provider_name: p.as_ref().map(|p| p.name().to_string()).unwrap_or_default(),
        }
    }
}

/// Exécute une action du fournisseur avec un délai global.
async fn timed<T>(f: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::time::timeout(CMD_TIMEOUT, f).await.map_err(|_| "Le service de téléchargement ne répond pas (délai dépassé)".to_string())?
}

/// Requête de recherche nettoyée : 2 à 200 caractères.
fn clean_query(q: &str) -> Result<String, String> {
    let q: String = q.split_whitespace().collect::<Vec<_>>().join(" ");
    match q.chars().count() {
        0..=1 => Err("Recherche trop courte".into()),
        n if n > 200 => Ok(q.chars().take(200).collect()),
        _ => Ok(q),
    }
}

/* ───────────── Commandes ───────────── */

#[tauri::command]
pub async fn acquire_status(gl: State<'_, Listens>, st: State<'_, Acquire>) -> Result<Status, String> {
    Ok(st.status(&gl).await)
}

/// Active ou coupe l'option « Recherche hors bibliothèque ».
#[tauri::command]
pub async fn acquire_set(enabled: bool, gl: State<'_, Listens>, st: State<'_, Acquire>) -> Result<Status, String> {
    st.cfg.lock().unwrap().enabled = enabled;
    st.save()?;
    Ok(st.status(&gl).await)
}

#[tauri::command]
pub async fn acquire_search(query: String, gl: State<'_, Listens>, st: State<'_, Acquire>) -> Result<SearchResults, String> {
    let q = clean_query(&query)?;
    let p = st.provider(&gl).await?;
    let mut last = st.search_lock.lock().await;
    if let Some(t) = *last {
        let since = t.elapsed();
        if since < SEARCH_GAP {
            tokio::time::sleep(SEARCH_GAP - since).await;
        }
    }
    let r = timed(p.search(&q)).await;
    *last = Some(Instant::now());
    r
}

#[tauri::command]
pub async fn acquire_preview(id: String, gl: State<'_, Listens>, st: State<'_, Acquire>) -> Result<AlbumPreview, String> {
    let p = st.provider(&gl).await?;
    timed(p.preview(&id)).await
}

/// Demande un album entier (`track_ids` absent) ou certains de ses titres.
#[tauri::command]
pub async fn acquire_request(album_id: String, track_ids: Option<Vec<String>>, gl: State<'_, Listens>, st: State<'_, Acquire>) -> Result<Request, String> {
    let p = st.provider(&gl).await?;
    timed(p.request(&album_id, track_ids)).await
}

#[tauri::command]
pub async fn acquire_album(id: String, gl: State<'_, Listens>, st: State<'_, Acquire>) -> Result<Request, String> {
    let p = st.provider(&gl).await?;
    timed(p.album(&id)).await
}

#[tauri::command]
pub async fn acquire_list(gl: State<'_, Listens>, st: State<'_, Acquire>) -> Result<Vec<Request>, String> {
    let p = st.provider(&gl).await?;
    timed(p.list()).await
}

#[tauri::command]
pub async fn acquire_queue(gl: State<'_, Listens>, st: State<'_, Acquire>) -> Result<Vec<QueueItem>, String> {
    let p = st.provider(&gl).await?;
    timed(p.queue()).await
}

#[tauri::command]
pub async fn acquire_retry(id: String, gl: State<'_, Listens>, st: State<'_, Acquire>) -> Result<(), String> {
    let p = st.provider(&gl).await?;
    timed(p.retry(&id)).await
}

/// Retire des titres d'une demande (ids de pistes de la demande, voir `RequestTrack::id`).
#[tauri::command]
pub async fn acquire_cancel_tracks(id: String, track_ids: Vec<String>, gl: State<'_, Listens>, st: State<'_, Acquire>) -> Result<(), String> {
    let p = st.provider(&gl).await?;
    timed(p.cancel_tracks(&id, &track_ids)).await
}

/// Supprime une demande (les fichiers déjà importés restent).
#[tauri::command]
pub async fn acquire_delete(id: String, gl: State<'_, Listens>, st: State<'_, Acquire>) -> Result<(), String> {
    let p = st.provider(&gl).await?;
    timed(p.delete(&id)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requetes() {
        assert!(clean_query(" a ").is_err());
        assert_eq!(clean_query("  daft   punk ").unwrap(), "daft punk");
        assert_eq!(clean_query(&"é".repeat(300)).unwrap().chars().count(), 200);
    }

    #[test]
    fn option_desactivee_par_defaut() {
        let dir = std::env::temp_dir().join(format!("larsen-acquire-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = Acquire::new(dir.clone(), reqwest::Client::new());
        assert!(!a.enabled());
        a.cfg.lock().unwrap().enabled = true;
        a.save().unwrap();
        assert!(Acquire::new(dir.clone(), reqwest::Client::new()).enabled());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

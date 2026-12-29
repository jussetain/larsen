//! Recherche hors bibliothèque : trouver des albums et des titres absents des serveurs de
//! l'utilisateur, et demander à un fournisseur de les télécharger (puis de les importer dans Plex).
//!
//! - Disponible quand le Service musical (listens.rs) est branché (adresse et clé) et que son
//!   interrupteur « Recherche et téléchargements » (`acquire`, activé par défaut) est ouvert.
//!   Sinon toutes les commandes, sauf `acquire_status`, répondent « indisponible » sans rien
//!   contacter. L'ancien fichier `acquire.json` (option séparée) est ignoré.
//! - Fournisseurs : [`Provider`] (une variante par logiciel du Service musical). Pour l'instant
//!   gregoarr seul, avec l'adresse et la clé du Service musical (clé au trousseau du système).
//! - La clé ne quitte jamais Rust : l'interface ne voit que les modèles neutres de model.rs.
//! - Recherches : une seule à la fois, et 400 ms au moins entre deux (le fournisseur interroge
//!   YouTube Music, qui bloque les adresses trop insistantes) ; l'interface attend déjà la fin de
//!   la frappe.

mod gregoarr;
mod model;

use crate::listens::{Listens, Service};
use model::*;
use std::time::{Duration, Instant};
use tauri::State;

/// Délai maximal d'une commande (en plus du délai de chaque requête HTTP).
const CMD_TIMEOUT: Duration = Duration::from_secs(30);
const SEARCH_GAP: Duration = Duration::from_millis(400);
const UNAVAILABLE_OFF: &str = "La recherche hors bibliothèque est coupée (Réglages › Intégrations › Service musical)";
const UNAVAILABLE_CFG: &str = "Aucun service musical branché : renseigne son adresse et sa clé dans Réglages › Intégrations › Service musical";

pub struct Acquire {
    http: reqwest::Client,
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

/// Fournisseur correspondant au logiciel du Service musical branché (None : logiciel sans
/// recherche hors bibliothèque).
fn provider_of(s: &Service, http: &reqwest::Client) -> Option<Provider> {
    match s.kind.as_str() {
        "gregoarr" => Some(Provider::Gregoarr(gregoarr::Gregoarr { base: s.url.clone(), key: s.key.clone(), bearer: s.bearer, http: http.clone() })),
        _ => None,
    }
}

/// État pour l'interface : `configured` = service branché avec un fournisseur, `enabled` =
/// interrupteur « Recherche et téléchargements », `available` = les deux.
fn status_of(p: Option<&Provider>, acquire: bool) -> Status {
    Status {
        enabled: acquire,
        configured: p.is_some(),
        available: acquire && p.is_some(),
        provider: p.map(|p| p.id().to_string()).unwrap_or_default(),
        provider_name: p.map(|p| p.name().to_string()).unwrap_or_default(),
    }
}

impl Acquire {
    pub fn new(http: reqwest::Client) -> Self {
        Self { http, search_lock: Default::default() }
    }

    /// Fournisseur utilisable : service branché et interrupteur ouvert ; sinon le message « indisponible ».
    async fn provider(&self, gl: &Listens) -> Result<Provider, String> {
        let mut s = gl.service().await.ok_or_else(|| UNAVAILABLE_CFG.to_string())?;
        // Recherche coupée sur la source liée : l'ancien réglage, s'il vise un autre serveur et la garde ouverte, la fournit.
        if !s.acquire {
            if let Some(o) = gl.other().await.filter(|o| o.acquire) {
                s = o;
            }
        }
        let p = provider_of(&s, &self.http).ok_or_else(|| UNAVAILABLE_CFG.to_string())?;
        if !s.acquire {
            return Err(UNAVAILABLE_OFF.into());
        }
        Ok(p)
    }
    async fn status(&self, gl: &Listens) -> Status {
        // Interrupteur lu dans la config : il compte aussi quand le service n'est pas branché.
        let s = gl.service().await;
        // Service d'une source gregoarr : son interrupteur ; sinon celui de l'ancien réglage.
        let on = s.as_ref().filter(|s| !s.source.is_empty()).map(|s| s.acquire).unwrap_or_else(|| gl.cfg().acquire);
        let p = s.and_then(|s| provider_of(&s, &self.http));
        status_of(p.as_ref(), on)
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
    fn disponibilite() {
        use crate::listens::{service_of, Cfg};
        let http = reqwest::Client::new();
        let avail = |url: &str, key: Option<&str>, acquire: bool| {
            let c = Cfg { url: url.into(), acquire, ..Default::default() };
            let p = service_of(&c, key.map(String::from)).and_then(|s| provider_of(&s, &http));
            status_of(p.as_ref(), c.acquire)
        };
        // Branché + interrupteur ouvert (par défaut) : disponible, même sans envoi des écoutes.
        let s = avail("https://g.example", Some("k"), true);
        assert!(s.configured && s.enabled && s.available);
        assert_eq!((s.provider.as_str(), s.provider_name.as_str()), ("gregoarr", "gregoarr"));
        // Branché, interrupteur coupé.
        let s = avail("https://g.example", Some("k"), false);
        assert!(s.configured && !s.enabled && !s.available);
        // Non branché (pas d'adresse, ou pas de clé).
        for s in [avail("", Some("k"), true), avail("https://g.example", None, true)] {
            assert!(!s.configured && s.enabled && !s.available);
            assert!(s.provider.is_empty());
        }
        // Logiciel sans recherche hors bibliothèque : non disponible.
        let c = Cfg { url: "https://g.example".into(), kind: "autre".into(), ..Default::default() };
        assert!(service_of(&c, Some("k".into())).and_then(|s| provider_of(&s, &http)).is_none());
        // Défaut d'une config ancienne : acquire = true.
        assert!(Cfg::default().acquire);
    }
}

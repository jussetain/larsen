//! Historique d'écoute : envoi des écoutes à un service compatible avec l'API de gregoarr
//! (`POST {url}/api/music/plays`, en-tête `X-Api-Key`). Optionnel, désactivé par défaut.
//!
//! Repris de src/listens.rs. L'adresse est dans config.json ; la clé d'API, jamais écrite sur
//! disque, est dans le trousseau (`SecretStore`). Les écoutes sont mises en file
//! (listens-queue.json) puis envoyées par lots ; si le service est injoignable, la file est
//! gardée et renvoyée plus tard (le service dédoublonne : renvoyer une écoute est sans risque).

use crate::greg::Service;
use crate::model::Listen;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

pub const PLAYER: &str = "Larsen";
pub const BATCH: usize = 1000;
/// Au-delà, les plus anciennes écoutes en attente sont abandonnées.
pub const MAX_QUEUE: usize = 20_000;

/// Service musical branché (gregoarr ou équivalent) : une adresse et une clé, puis des options
/// indépendantes (écoutes, Découvertes du jour, recherche et téléchargements).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Cfg {
    /// Logiciel du service (« gregoarr » ; d'autres pourront s'ajouter).
    pub kind: String,
    /// Envoyer les écoutes.
    pub enabled: bool,
    pub url: String,
    /// Afficher les Découvertes du jour.
    pub daily: bool,
    /// Chercher hors de la bibliothèque et demander des téléchargements.
    pub acquire: bool,
    pub last_ok: u64,
    pub last_error: String,
    pub sent_total: u64,
    /// Identifiant annoncé par ce serveur (greg.rs) ; vide : il n'en a pas ; absent : pas encore demandé.
    pub sid: Option<String>,
    /// Dernières écoutes de la file rangées aussi pour la source gregoarr, faute de savoir si c'est
    /// le même serveur.
    pub held: u32,
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg { kind: KINDS[0].into(), enabled: false, url: String::new(), daily: true, acquire: true, last_ok: 0, last_error: String::new(), sent_total: 0, sid: None, held: 0 }
    }
}

/// Logiciels de service musical pris en charge.
pub const KINDS: &[&str] = &["gregoarr"];

pub fn norm_url(u: &str) -> String {
    let u = u.trim().trim_end_matches('/');
    let u = u.strip_suffix("/api/music/plays").unwrap_or(u);
    if u.is_empty() || u.contains("://") {
        u.to_string()
    } else {
        format!("http://{u}")
    }
}

/// Ajoute une écoute à une file ; au-delà de la limite, les plus anciennes sont abandonnées.
pub fn push(q: &mut Vec<Listen>, l: Listen) {
    q.push(l);
    let over = q.len().saturating_sub(MAX_QUEUE);
    q.drain(..over);
}

/// Corps de la requête : { player, plays: [{ at, artist, title, album?, duration?, listened }] }.
pub fn body(plays: &[Listen]) -> Value {
    json!({ "player": PLAYER, "plays": plays })
}

/// Écoute à garder ? (un simple passage de moins de 3 s n'est pas une écoute)
pub fn worth(l: &Listen) -> bool {
    l.listened >= 3 && !l.artist.trim().is_empty() && !l.title.trim().is_empty()
}

pub async fn post(http: &Client, s: &Service, plays: &[Listen]) -> Result<Value, String> {
    let base = norm_url(&s.url);
    if base.is_empty() {
        return Err("Saisissez l'adresse du service.".into());
    }
    let r = s
        .auth(http.post(format!("{base}/api/music/plays")))
        .json(&body(plays))
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Service injoignable : {}", e.without_url()))?;
    match r.status().as_u16() {
        200..=299 => Ok(r.json::<Value>().await.unwrap_or_else(|_| json!({}))),
        401 | 403 => Err(if s.bearer { s.refused() } else { "Clé d'API refusée." }.into()),
        400 => Err(format!("Requête refusée : {}", r.text().await.unwrap_or_default())),
        c => Err(format!("Le service a répondu {c}.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_body() {
        assert_eq!(norm_url("192.168.1.2:9797/"), "http://192.168.1.2:9797");
        assert_eq!(norm_url("https://music.example.org/api/music/plays"), "https://music.example.org");
        assert_eq!(norm_url("  "), "");
        let l = Listen { at: "2026-12-16T10:00:00Z".into(), artist: "Air".into(), title: "La femme d'argent".into(), album: None, duration: Some(430), listened: 120 };
        let b = body(std::slice::from_ref(&l));
        assert_eq!(b["player"], "Larsen");
        assert_eq!(b["plays"][0]["listened"], 120);
        assert!(b["plays"][0].get("album").is_none(), "album absent : pas de null envoyé");
        assert!(worth(&l));
        assert!(!worth(&Listen { listened: 2, ..l }));
    }
}

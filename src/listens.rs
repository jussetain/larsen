//! Service musical (Réglages › Intégrations) : un logiciel auto-hébergé (pour l'instant gregoarr),
//! son adresse et sa clé d'API, et trois usages indépendants :
//! - `enabled` : envoi des écoutes (`POST {url}/api/music/plays`, en-tête `X-Api-Key`), désactivé
//!   par défaut ;
//! - `daily` : Découvertes du jour, source de recommandations dérivée (reco/mod.rs), activé par défaut ;
//! - `acquire` : recherche hors bibliothèque et téléchargements (acquire/mod.rs), activé par défaut.
//!
//! Le service est « branché » dès qu'il a une adresse et une clé ([`Listens::service`]).
//!
//! - L'adresse, le logiciel et les interrupteurs sont dans `listens.json` (dossier de config de
//!   l'app) ; la clé d'API n'est jamais écrite sur disque : elle va dans le trousseau du système
//!   (`keyring`), et ne va jamais à la page.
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

/// Logiciels reconnus (un seul pour l'instant).
pub(crate) const KINDS: [&str; 1] = ["gregoarr"];

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct Cfg {
    /// Envoyer mes écoutes.
    pub enabled: bool,
    pub url: String,
    /// Logiciel du service (gregoarr).
    pub kind: String,
    /// Découvertes du jour.
    pub daily: bool,
    /// Recherche hors bibliothèque et téléchargements.
    pub acquire: bool,
    pub last_ok: u64,
    pub last_error: String,
    pub sent_total: u64,
    pub rejected: Vec<String>,
    /// Ce qu'on sait du serveur visé (greg::peer), et pour quelle adresse on l'a appris. Jamais la clé.
    pub peer: String,
    pub peer_url: String,
}

impl Default for Cfg {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            kind: KINDS[0].into(),
            daily: true,
            acquire: true,
            last_ok: 0,
            last_error: String::new(),
            sent_total: 0,
            rejected: Vec::new(),
            peer: String::new(),
            peer_url: String::new(),
        }
    }
}

/// Service branché (adresse et clé présentes). Contient la clé : jamais sérialisé ni envoyé à la page.
#[derive(Clone)]
pub(crate) struct Service {
    pub kind: String,
    /// Adresse normalisée.
    pub url: String,
    pub key: String,
    pub daily: bool,
    pub acquire: bool,
    /// Clé d'appareil d'une source gregoarr (« Authorization: Bearer ») ; sinon clé d'API globale (« X-Api-Key »).
    pub bearer: bool,
    /// Envoyer mes écoutes.
    pub plays: bool,
    /// Découvertes de la semaine (gregoarr « une seule connexion » seulement).
    pub weekly: bool,
    /// « Garder » un titre des découvertes.
    pub keep: bool,
    /// Source dont le service découle ; vide : l'ancien réglage « Service musical ».
    pub source: String,
}

impl Service {
    /// Pose l'authentification qui convient à la clé.
    pub(crate) fn auth(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if self.bearer { rb.bearer_auth(&self.key) } else { rb.header("X-Api-Key", &self.key) }
    }
}

/// Service branché d'après la config et la clé, ou None (adresse ou clé manquante).
pub(crate) fn service_of(c: &Cfg, key: Option<String>) -> Option<Service> {
    let url = norm_url(&c.url);
    let key = key.filter(|k| !k.trim().is_empty())?;
    if url.is_empty() {
        return None;
    }
    let kind = if c.kind.trim().is_empty() { KINDS[0].to_string() } else { c.kind.trim().to_string() };
    Some(Service { kind, url, key, daily: c.daily, acquire: c.acquire, bearer: false, plays: c.enabled, weekly: false, keep: true, source: String::new() })
}

fn read_cfg(dir: &std::path::Path) -> Cfg {
    std::fs::read(dir.join("listens.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub struct Listens {
    dir: PathBuf,
    http: reqwest::Client,
    cfg: Mutex<Cfg>,
    queue: Mutex<Vec<Value>>,
    /// Écoutes en attente pour l'ancien réglage quand il vise un autre serveur que la source liée.
    queue2: Mutex<Vec<Value>>,
    /// Dernière interrogation de l'ancienne adresse (greg::probe).
    probed: Mutex<Option<std::time::Instant>>,
    key: Mutex<Option<String>>,
    flushing: tokio_lock::Flag,
    /// Pour retrouver les sources (service unique d'une source gregoarr : greg.rs).
    handle: std::sync::OnceLock<AppHandle>,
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
        let cfg = read_cfg(&dir);
        let queue = std::fs::read(dir.join("listens-queue.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let queue2 = std::fs::read(dir.join("listens-queue-2.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { dir, http, cfg: Mutex::new(cfg), queue: Mutex::new(queue), queue2: Mutex::new(queue2), probed: Default::default(), key: Mutex::new(None), flushing: Default::default(), handle: Default::default() }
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
        let q2 = self.queue2.lock().unwrap();
        if q2.is_empty() {
            let _ = std::fs::remove_file(self.dir.join("listens-queue-2.json"));
        } else {
            let _ = std::fs::write(self.dir.join("listens-queue-2.json"), serde_json::to_vec(&*q2).unwrap_or_default());
        }
    }
    /// Copie de la config (sans la clé).
    pub(crate) fn cfg(&self) -> Cfg {
        self.cfg.lock().unwrap().clone()
    }
    /// Modifie la config et l'enregistre (migrations : reco/mod.rs).
    pub(crate) fn update(&self, f: impl FnOnce(&mut Cfg)) {
        f(&mut self.cfg.lock().unwrap());
        self.save_cfg();
    }
    pub fn attach(&self, handle: &AppHandle) {
        let _ = self.handle.set(handle.clone());
    }
    /// L'ancien réglage est-il branché (adresse et clé) ?
    pub(crate) async fn plugged(&self) -> bool {
        let key = self.key().await;
        service_of(&self.cfg.lock().unwrap(), key).is_some()
    }
    /// Débranche l'ancien réglage s'il visait ce serveur (la source gregoarr qui le remplaçait est retirée).
    pub(crate) async fn unplug_if_same(&self, url: &str, sid: &str) {
        let c = self.cfg();
        let known = if c.peer_url == c.url { c.peer.as_str() } else { "" };
        // Autre serveur, ou pas encore su : l'ancien réglage reste.
        if crate::greg::peer(url, sid, &c.url, known) != crate::greg::Peer::Same {
            return;
        }
        let _ = self.set_key(None).await;
        self.update(|c| {
            c.url.clear();
            c.last_error.clear();
        });
    }
    /// Service branché, quels que soient les interrupteurs ; None sinon. Une source gregoarr qui
    /// annonce ses fonctions (greg.rs) passe devant l'ancien réglage : il n'y a qu'un service.
    pub(crate) async fn service(&self) -> Option<Service> {
        if let Some(h) = self.handle.get() {
            if let Some(s) = crate::greg::linked(&h.state::<crate::App>(), &h.state::<crate::greg::Greg>()).await {
                return Some(s);
            }
        }
        let key = self.key().await;
        service_of(&self.cfg.lock().unwrap(), key)
    }
    /// L'ancien réglage quand une source gregoarr est liée et qu'il vise un AUTRE serveur : il reste
    /// alors un service à part entière (écoutes, découvertes, réglage visible) à côté de la source.
    /// Même serveur : None, la source le remplace.
    pub(crate) async fn other(&self) -> Option<Service> {
        self.peer().await.filter(|(_, p)| *p == crate::greg::Peer::Other).map(|(s, _)| s)
    }
    /// L'ancien réglage face à la source liée : même serveur, autre serveur, ou pas encore su.
    /// None : pas de source liée, ou ancien réglage pas branché.
    pub(crate) async fn peer(&self) -> Option<(Service, crate::greg::Peer)> {
        use crate::greg::{peer, Peer};
        let main = self.service().await.filter(|s| !s.source.is_empty())?;
        let key = self.key().await;
        let leg = service_of(&self.cfg.lock().unwrap(), key)?;
        let sid = self.handle.get().and_then(|h| h.state::<crate::greg::Greg>().feats(&main.source)).map(|f| f.sid).unwrap_or_default();
        let known = || { let c = self.cfg.lock().unwrap(); if c.peer_url == leg.url { c.peer.clone() } else { String::new() } };
        let mut v = peer(&main.url, &sid, &leg.url, &known());
        // Pas encore su : on interroge l'ancienne adresse, une fois par minute au plus.
        if v == Peer::Unknown && known().is_empty() && self.probed.lock().unwrap().is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
            *self.probed.lock().unwrap() = Some(std::time::Instant::now());
            if let Some(found) = crate::greg::probe(&self.http, &leg.url, &leg.key).await {
                self.update(|c| { c.peer = found; c.peer_url = leg.url.clone(); });
                v = peer(&main.url, &sid, &leg.url, &known());
            }
        }
        Some((leg, v))
    }
    /// Reprend une clé d'API si aucune n'est enregistrée (migration au lancement d'une ancienne
    /// source gregoarr des recommandations : reco/mod.rs). Appel bloquant, une seule fois.
    pub(crate) fn adopt_key_blocking(&self, k: &str) {
        let Ok(e) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER) else { return };
        if k.trim().is_empty() || e.get_password().is_ok() {
            return;
        }
        if e.set_password(k.trim()).is_ok() {
            *self.key.lock().unwrap() = Some(k.trim().to_string());
        }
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

    async fn post(&self, url: &str, key: &str, bearer: bool, plays: &[Value]) -> Result<Value, String> {
        let rb = self.http.post(format!("{}/api/music/plays", norm_url(url)));
        let r = if bearer { rb.bearer_auth(key) } else { rb.header("X-Api-Key", key) }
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

    /// Envoie les files par lots. Ne fait rien si l'option est coupée, sans clé, ou si un envoi est déjà en cours.
    pub async fn flush(&self) {
        let (main, peer) = (self.service().await, self.peer().await);
        if !self.flushing.try_take() {
            return;
        }
        let waiting = peer.as_ref().is_some_and(|(_, p)| *p == crate::greg::Peer::Unknown);
        let other = peer.filter(|(_, p)| *p == crate::greg::Peer::Other).map(|(s, _)| s);
        // Ni autre serveur ni doute : ses écoutes en attente n'ont pas de destinataire (même serveur :
        // la source les a déjà reçues ; source retirée avant de savoir : on ne risque pas un doublon).
        if other.is_none() && !waiting && !self.queue2.lock().unwrap().is_empty() {
            self.queue2.lock().unwrap().clear();
            self.save_queue();
        }
        match &main {
            Some(s) if s.plays => self.send(&self.queue, s, other.is_none()).await,
            Some(_) => {}
            None => {
                let wanted = { let c = self.cfg.lock().unwrap(); c.enabled && !c.url.is_empty() };
                if wanted && !self.queue.lock().unwrap().is_empty() {
                    self.cfg.lock().unwrap().last_error = "Clé d'API manquante".into();
                    self.save_cfg();
                }
            }
        }
        if let Some(s) = other.filter(|s| s.plays) {
            self.send(&self.queue2, &s, true).await;
        }
        self.flushing.release();
    }

    /// Vide une file vers un service. `stats` : l'état affiché dans l'ancien réglage (dernier envoi,
    /// erreur, refus) est celui de ce service.
    async fn send(&self, queue: &Mutex<Vec<Value>>, svc: &Service, stats: bool) {
        loop {
            let batch: Vec<Value> = { queue.lock().unwrap().iter().take(BATCH).cloned().collect() };
            if batch.is_empty() {
                break;
            }
            match self.post(&svc.url, &svc.key, svc.bearer, &batch).await {
                Ok(v) => {
                    {
                        let mut q = queue.lock().unwrap();
                        let n = batch.len().min(q.len());
                        q.drain(..n);
                    }
                    self.save_queue();
                    if !stats {
                        continue;
                    }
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
                    if stats {
                        self.cfg.lock().unwrap().last_error = e;
                        self.save_cfg();
                    }
                    break;
                }
            }
        }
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

/// État du service musical pour la page (jamais la clé).
#[derive(Serialize)]
pub struct Status {
    /// Logiciel (gregoarr).
    kind: String,
    url: String,
    has_key: bool,
    /// Adresse et clé présentes.
    plugged: bool,
    /// Envoyer mes écoutes.
    enabled: bool,
    /// Découvertes du jour.
    daily: bool,
    /// Recherche et téléchargements.
    acquire: bool,
    pending: usize,
    last_ok: u64,
    last_error: String,
    sent_total: u64,
    rejected: Vec<String>,
    /// Le service découle d'une source gregoarr : l'ancien réglage ne sert plus et se masque.
    linked: bool,
    /// Découvertes de la semaine (source gregoarr seulement).
    weekly: bool,
    /// Source gregoarr dont le service découle (ses titres sont déjà comptés par le serveur).
    source: String,
    /// Le serveur ne propose pas de découvertes à ce compte : rien à expliquer ni à régler.
    reco_unavailable: bool,
    /// L'ancien réglage, quand il vise un autre serveur que la source liée : il reste actif et visible.
    #[serde(skip_serializing_if = "Option::is_none")]
    legacy: Option<Box<Status>>,
}

#[tauri::command]
pub async fn listens_status(st: State<'_, Listens>) -> Result<Status, String> {
    let pending = st.queue.lock().unwrap().len();
    let c = st.cfg();
    let other = st.other().await;
    let legacy = other.as_ref().map(|o| {
        Box::new(Status {
            kind: o.kind.clone(), url: c.url.clone(), has_key: true, plugged: true, enabled: c.enabled, daily: c.daily, acquire: c.acquire,
            pending: st.queue2.lock().unwrap().len(), last_ok: c.last_ok, last_error: c.last_error.clone(), sent_total: c.sent_total, rejected: c.rejected.clone(),
            linked: false, weekly: false, source: String::new(), reco_unavailable: false, legacy: None,
        })
    });
    // Service d'une source gregoarr : ses interrupteurs font foi (aucune adresse ni clé à saisir).
    if let Some(s) = st.service().await.filter(|s| !s.source.is_empty()) {
        let reco_unavailable = st.handle.get().is_some_and(|h| h.state::<crate::greg::Greg>().feats(&s.source).is_some_and(|f| !f.has("daily") && !f.has("weekly")));
        return Ok(Status {
            source: s.source.clone(),
            reco_unavailable,
            legacy,
            kind: s.kind, url: s.url, has_key: true, plugged: true, enabled: s.plays, daily: s.daily, acquire: s.acquire,
            pending, last_ok: c.last_ok, last_error: c.last_error, sent_total: c.sent_total, rejected: c.rejected, linked: true, weekly: s.weekly,
        });
    }
    let key = st.key().await;
    let has_key = key.is_some();
    let plugged = service_of(&c, key).is_some();
    let kind = if c.kind.is_empty() { KINDS[0].to_string() } else { c.kind };
    Ok(Status {
        legacy: None,
        linked: false,
        weekly: false,
        source: String::new(),
        reco_unavailable: false,
        kind,
        url: c.url,
        has_key,
        plugged,
        enabled: c.enabled,
        daily: c.daily,
        acquire: c.acquire,
        pending,
        last_ok: c.last_ok,
        last_error: c.last_error,
        sent_total: c.sent_total,
        rejected: c.rejected,
    })
}

/// Modifie le service musical. Chaque argument absent laisse la valeur inchangée.
/// `url = ""` débranche le service ; `key` : nouvelle clé, `""` la supprime.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn listens_configure(
    kind: Option<String>,
    url: Option<String>,
    key: Option<String>,
    enabled: Option<bool>,
    daily: Option<bool>,
    acquire: Option<bool>,
    st: State<'_, Listens>,
) -> Result<Status, String> {
    if let Some(k) = &kind {
        if !KINDS.contains(&k.trim()) {
            return Err("Logiciel inconnu".into());
        }
    }
    let key_changed = key.is_some();
    if let Some(k) = key {
        st.set_key(if k.trim().is_empty() { None } else { Some(k.trim().to_string()) }).await?;
    }
    st.update(|c| {
        if let Some(k) = kind {
            c.kind = k.trim().to_string();
        }
        if let Some(u) = url {
            c.url = norm_url(&u);
        }
        // Adresse ou clé changée : ce qu'on savait de ce serveur ne vaut plus.
        if c.peer_url != c.url || key_changed {
            c.peer.clear();
            c.peer_url.clear();
        }
        if let Some(v) = enabled {
            c.enabled = v;
            if !v {
                c.last_error.clear();
            }
        }
        if let Some(v) = daily {
            c.daily = v;
        }
        if let Some(v) = acquire {
            c.acquire = v;
        }
    });
    st.flush().await;
    listens_status(st).await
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
    st.post(&url, &key, false, &[]).await.map(|_| ())
}

/// Ajoute une écoute à la file (format de l'API) et tente l'envoi.
#[tauri::command]
pub async fn listens_add(play: Value, from_source: Option<String>, st: State<'_, Listens>) -> Result<(), String> {
    let main = st.service().await;
    // Autre serveur, ou pas encore su : l'écoute est rangée pour lui (elle attend dans le doute).
    let other = st.peer().await.is_some_and(|(o, p)| o.plays && p != crate::greg::Peer::Same);
    // Titre lu depuis la source gregoarr liée : son serveur le compte déjà (scrobble Subsonic), on ne le lui renvoie pas.
    let counted = main.as_ref().is_some_and(|s| !s.source.is_empty() && from_source.as_deref() == Some(s.source.as_str()));
    let on = !counted && match &main {
        Some(s) => s.plays,
        None => st.cfg().enabled,
    };
    if !on && !other {
        return Ok(());
    }
    if play["artist"].as_str().unwrap_or("").is_empty() || play["title"].as_str().unwrap_or("").is_empty() {
        return Err("Écoute incomplète".into());
    }
    for (q, wanted) in [(&st.queue, on), (&st.queue2, other)] {
        if wanted {
            let mut q = q.lock().unwrap();
            q.push(play.clone());
            let over = q.len().saturating_sub(MAX_QUEUE);
            q.drain(..over);
        }
    }
    st.save_queue();
    st.flush().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn urls() {
        assert_eq!(norm_url("192.168.1.2:9797/"), "http://192.168.1.2:9797");
        assert_eq!(norm_url("https://music.example.org/api/music/plays"), "https://music.example.org");
        assert_eq!(norm_url("  "), "");
    }

    #[test]
    fn config_ancienne() {
        // listens.json d'avant le Service musical : ni kind, ni daily, ni acquire.
        let old = r#"{"enabled":true,"url":"https://g.example","last_ok":12,"last_error":"","sent_total":3,"rejected":[]}"#;
        let c: Cfg = serde_json::from_str(old).unwrap();
        assert!(c.enabled);
        assert_eq!(c.url, "https://g.example");
        assert_eq!(c.kind, "gregoarr");
        assert!(c.daily && c.acquire);
        assert_eq!(c.sent_total, 3);
        // Envoi coupé : les deux autres usages restent actifs par défaut.
        let c: Cfg = serde_json::from_str(r#"{"enabled":false,"url":"https://g.example"}"#).unwrap();
        assert!(!c.enabled && c.daily && c.acquire);
        // Fichier vide ou absent : valeurs par défaut.
        let c: Cfg = serde_json::from_str("{}").unwrap();
        assert_eq!(c, Cfg::default());
        // Lecture depuis le disque (dossier sans listens.json).
        let dir = std::env::temp_dir().join(format!("larsen-listens-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read_cfg(&dir), Cfg::default());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("listens.json"), old).unwrap();
        let c = read_cfg(&dir);
        assert!(c.enabled && c.daily && c.acquire);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn service_branche() {
        let c = Cfg { url: "g.example:9797".into(), ..Default::default() };
        let s = service_of(&c, Some("k".into())).unwrap();
        assert_eq!((s.kind.as_str(), s.url.as_str(), s.key.as_str()), ("gregoarr", "http://g.example:9797", "k"));
        // Branché sans dépendre de l'envoi des écoutes.
        assert!(!c.enabled);
        assert!(service_of(&c, None).is_none());
        assert!(service_of(&c, Some("  ".into())).is_none());
        assert!(service_of(&Cfg::default(), Some("k".into())).is_none());
        let c = Cfg { url: "https://g.example".into(), kind: String::new(), daily: false, acquire: false, ..Default::default() };
        let s = service_of(&c, Some("k".into())).unwrap();
        assert_eq!(s.kind, "gregoarr");
        assert!(!s.daily && !s.acquire);
    }
}

//! Sources de recommandations branchables (« Pour toi » à l'accueil).
//!
//! Une source fournit zéro, une ou plusieurs playlists ; trois types :
//! - `gregoarr` : `GET {url}/api/music/daily` (en-tête `X-Api-Key`), 204 = pas encore de playlist.
//!   « Garder » : `PUT {url}/api/music/playlists/{id}/tracks/{position}` `{"kept": bool}`.
//!   Cette source n'est pas enregistrée ici : elle découle du Service musical (listens.rs), avec
//!   son adresse et sa clé, quand il est branché, de type gregoarr, interrupteur « Découvertes du
//!   jour » (`daily`) ouvert. Id fixe [`SERVICE_ID`] ; ni modifiable ni retirable d'ici.
//! - `listenbrainz` : playlists « created for » de l'utilisateur (Weekly Jams, Weekly Exploration…),
//!   `GET /1/user/{user}/playlists/createdfor` (sans les titres) puis `GET /1/playlist/{mbid}` (JSPF).
//!   Jeton facultatif (`Authorization: Token …`). Une requête par seconde au plus, et le contenu
//!   d'une playlist (immuable) est gardé en mémoire : un rafraîchissement ne coûte qu'un appel.
//! - `url` : adresse renvoyant du JSPF (une playlist ou une liste), avec un en-tête
//!   d'authentification facultatif (nom libre, valeur au trousseau). Format : docs/recommandations.md.
//!
//! La liste des sources est dans `reco.json` (dossier de config) ; les secrets (clé, jeton, valeur
//! d'en-tête) vont dans le trousseau du système, une entrée par source, jamais sur disque ni dans
//! la page.
//!
//! Migration (voir [`migrate`]) : les anciennes sources gregoarr de `reco.json` sont retirées une
//! fois pour toutes. Si aucune n'était active, `daily` passe à false ; si le Service musical n'avait
//! pas d'adresse, il reprend celle de la source (et sa clé, si elle en avait une à elle).
//!
//! Les titres qui indiquent leur emplacement Plex sont retrouvés ici (resolve.rs) ; les autres sont
//! cherchés par l'interface (artiste + titre + MBID, toutes sources : voir ui/reco.js).

mod formats;
mod model;
mod resolve;

use crate::listens::{norm_url, Listens, Service};
use crate::App;
use futures::future::join_all;
use model::RecoPlaylist;
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::State;

const KEYRING_SERVICE: &str = "app.onde.player";
const LB_API: &str = "https://api.listenbrainz.org";
/// Playlists ListenBrainz retenues (la plus récente de chaque famille).
const LB_MAX: usize = 4;
/// ListenBrainz demande au plus une requête par seconde et un User-Agent identifiable.
const LB_GAP: Duration = Duration::from_millis(1100);
const USER_AGENT: &str = concat!("Larsen/", env!("CARGO_PKG_VERSION"), " ( https://github.com/jussetain/larsen )");
/// Types de sources que l'utilisateur ajoute ici (gregoarr vient du Service musical).
const KINDS: [&str; 2] = ["listenbrainz", "url"];
/// Id de la source gregoarr dérivée du Service musical.
pub(crate) const SERVICE_ID: &str = "gregoarr";
/// Source dérivée de l'ancien réglage quand il vise un autre serveur que la source gregoarr liée.
pub(crate) const OTHER_ID: &str = "gregoarr-autre";
fn is_service(id: &str) -> bool {
    id == SERVICE_ID || id == OTHER_ID
}
/// Les services branchés : celui dont tout découle, et l'ancien réglage s'il vise un autre serveur.
#[derive(Default)]
struct Svcs {
    main: Option<Service>,
    other: Option<Service>,
}
impl Svcs {
    /// Le service dont découle cette source de recommandations.
    fn of(&self, id: &str) -> Option<&Service> {
        if id == OTHER_ID { self.other.as_ref() } else { self.main.as_ref() }
    }
}
/// Fichier importé : au-delà, on refuse (une playlist de 5 Mo, c'est déjà des dizaines de milliers de titres).
const MAX_IMPORT: usize = 5 * 1024 * 1024;

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Une source, telle qu'enregistrée dans reco.json (sans secret).
#[derive(Clone, Default, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SourceCfg {
    pub id: String,
    /// gregoarr, listenbrainz, url.
    pub kind: String,
    pub name: String,
    pub enabled: bool,
    /// Adresse (gregoarr, url).
    pub url: String,
    /// Nom d'utilisateur (listenbrainz).
    pub user: String,
    /// Nom de l'en-tête d'authentification (url) : X-Api-Key, Authorization…
    pub header: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    sources: Vec<SourceCfg>,
}

#[derive(Default, Clone)]
struct Status {
    last_ok: u64,
    last_error: String,
    playlists: usize,
}

/// Ce que l'interface voit d'une source (jamais le secret lui-même).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceView {
    #[serde(flatten)]
    cfg: SourceCfg,
    has_secret: bool,
    /// Source dérivée du Service musical : en lecture seule ici (Intégrations › Service musical).
    managed: bool,
    last_ok: u64,
    last_error: String,
    playlists: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceError {
    source_id: String,
    name: String,
    error: String,
}

#[derive(Serialize)]
pub struct RecoAll {
    playlists: Vec<RecoPlaylist>,
    errors: Vec<SourceError>,
}

pub struct Reco {
    dir: PathBuf,
    http: reqwest::Client,
    lb_base: String,
    sources: Mutex<Vec<SourceCfg>>,
    /// Secrets lus dans le trousseau (cache mémoire) : id → valeur.
    secrets: Mutex<HashMap<String, Option<String>>>,
    status: Mutex<HashMap<String, Status>>,
    /// Dernières playlists reçues (uid → playlist), pour « Garder ».
    last: Mutex<HashMap<String, RecoPlaylist>>,
    /// Contenu des playlists ListenBrainz déjà lues (mbid → playlist).
    lb_cache: Mutex<HashMap<String, RecoPlaylist>>,
    cache: resolve::Cache,
    imports: AtomicU64,
}

impl Reco {
    fn with(dir: PathBuf, http: reqwest::Client, sources: Vec<SourceCfg>) -> Self {
        Self {
            dir,
            http,
            lb_base: LB_API.into(),
            sources: Mutex::new(sources),
            secrets: Default::default(),
            status: Default::default(),
            last: Default::default(),
            lb_cache: Default::default(),
            cache: Default::default(),
            imports: AtomicU64::new(0),
        }
    }

    /// Lit reco.json et y retire les anciennes sources gregoarr (reportées sur le Service musical).
    pub fn new(dir: PathBuf, http: reqwest::Client, listens: &Listens) -> Self {
        let stored: Option<Stored> = std::fs::read(dir.join("reco.json")).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let m = migrate(stored, &listens.cfg().url);
        if m.daily_off || m.adopt_url.is_some() {
            listens.update(|c| {
                if m.daily_off {
                    c.daily = false;
                }
                if let Some(u) = &m.adopt_url {
                    c.url = u.clone();
                    // Service repris d'une ancienne source de recommandations : l'utilisateur n'avait
                    // pas branché de service, la recherche hors bibliothèque reste donc à activer.
                    c.acquire = false;
                }
            });
        }
        // Clé propre de l'ancienne source : reprise par le Service musical s'il n'en a pas, puis effacée.
        for id in &m.old_ids {
            if let Ok(e) = keyring::Entry::new(KEYRING_SERVICE, &format!("reco:{id}")) {
                if let Ok(k) = e.get_password() {
                    listens.adopt_key_blocking(&k);
                    let _ = e.delete_credential();
                }
            }
        }
        let r = Self::with(dir, http, m.sources);
        if m.changed {
            r.save();
        }
        r
    }

    fn save(&self) {
        let data = serde_json::to_vec_pretty(&Stored { sources: self.sources.lock().unwrap().clone() }).unwrap_or_default();
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = std::fs::write(self.dir.join("reco.json"), data);
    }

    fn source(&self, id: &str) -> Option<SourceCfg> {
        self.sources.lock().unwrap().iter().find(|s| s.id == id).cloned()
    }

    /// Toutes les sources : celle du Service musical (en premier) puis celles de reco.json, avec le
    /// service branché (pour sa clé).
    async fn all(&self, gl: &Listens) -> (Vec<SourceCfg>, Svcs) {
        let svcs = Svcs { main: gl.service().await, other: gl.other().await };
        let mut list: Vec<SourceCfg> = derived(svcs.main.as_ref()).into_iter().collect();
        if let Some(o) = svcs.other.as_ref().filter(|o| o.kind == "gregoarr") {
            list.push(SourceCfg { id: OTHER_ID.into(), kind: "gregoarr".into(), name: "gregoarr (autre serveur)".into(), enabled: o.daily, url: o.url.clone(), ..Default::default() });
        }
        list.extend(self.sources.lock().unwrap().iter().cloned());
        (list, svcs)
    }

    /* ── Trousseau ── */

    async fn secret(&self, id: &str) -> Option<String> {
        if let Some(v) = self.secrets.lock().unwrap().get(id) {
            return v.clone();
        }
        let user = format!("reco:{id}");
        let v = tauri::async_runtime::spawn_blocking(move || keyring::Entry::new(KEYRING_SERVICE, &user).and_then(|e| e.get_password()).ok())
            .await
            .ok()
            .flatten();
        self.secrets.lock().unwrap().insert(id.to_string(), v.clone());
        v
    }
    async fn set_secret(&self, id: &str, v: Option<String>) -> Result<(), String> {
        let user = format!("reco:{id}");
        let val = v.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let e = keyring::Entry::new(KEYRING_SERVICE, &user).map_err(|e| e.to_string())?;
            match val {
                Some(v) => e.set_password(&v).map_err(|e| e.to_string()),
                None => {
                    let _ = e.delete_credential();
                    Ok(())
                }
            }
        })
        .await
        .map_err(|e| e.to_string())??;
        self.secrets.lock().unwrap().insert(id.to_string(), v);
        Ok(())
    }
    /// Secret à utiliser pour une source : la clé du Service musical pour la source qui en découle,
    /// sinon le sien.
    async fn secret_for(&self, s: &SourceCfg, svc: Option<&Service>) -> Option<String> {
        if is_service(&s.id) {
            return svc.map(|v| v.key.clone());
        }
        self.secret(&s.id).await
    }

    /* ── Lecture d'une source ── */

    async fn get(&self, rb: reqwest::RequestBuilder, who: &str) -> Result<Option<Value>, String> {
        let r = rb.timeout(Duration::from_secs(20)).send().await.map_err(|e| format!("{who} injoignable : {e}"))?;
        let status = r.status();
        let body = r.bytes().await.map_err(|e| format!("Réponse de {who} interrompue : {e}"))?;
        if status == StatusCode::NO_CONTENT || status.is_success() && body.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(http_error(who, status.as_u16()));
        }
        serde_json::from_slice(&body).map(Some).map_err(|e| format!("Réponse de {who} illisible (JSON attendu) : {e}"))
    }

    /// Découvertes du jour et de la semaine d'un gregoarr « une seule connexion » : un seul appel,
    /// avec l'ETag gardé (304 : le corps gardé ressert). None : rien à proposer.
    async fn recommendations(&self, base: &str, key: &str) -> Result<Option<Value>, String> {
        let cached = reco_cache().lock().unwrap().clone().filter(|c| c.0 == base);
        let mut rb = self.http.get(format!("{base}/api/music/recommendations")).bearer_auth(key).header("Accept", "application/json").timeout(Duration::from_secs(20));
        if let Some(c) = &cached {
            rb = rb.header("If-None-Match", &c.1);
        }
        let r = rb.send().await.map_err(|e| format!("gregoarr injoignable : {e}"))?;
        let status = r.status();
        if status == StatusCode::NOT_MODIFIED {
            return Ok(cached.map(|c| c.2));
        }
        if status == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(http_error("gregoarr", status.as_u16()));
        }
        let etag = r.headers().get("etag").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let v: Value = r.json().await.map_err(|e| format!("Réponse de gregoarr illisible (JSON attendu) : {e}"))?;
        if !etag.is_empty() {
            *reco_cache().lock().unwrap() = Some((base.to_string(), etag, v.clone()));
        }
        Ok(Some(v))
    }

    /// Playlists d'une source (sans résolution), `uid` et ordre fixés.
    async fn fetch(&self, s: &SourceCfg, secret: Option<String>) -> Result<Vec<RecoPlaylist>, String> {
        self.fetch_with(s, secret, None).await
    }

    /// Comme `fetch`, avec le service branché : pour la source qui en découle, il dit comment
    /// s'authentifier et quelles playlists lire.
    async fn fetch_with(&self, s: &SourceCfg, secret: Option<String>, svc: Option<&Service>) -> Result<Vec<RecoPlaylist>, String> {
        let name = if s.name.is_empty() { s.kind.as_str() } else { s.name.as_str() };
        let list = match s.kind.as_str() {
            "gregoarr" if svc.is_some_and(|v| v.bearer && s.id == SERVICE_ID) && s.id != OTHER_ID => {
                let (v, base) = (svc.unwrap(), norm_url(&s.url));
                let keep = |id: &str, pos: u64| format!("{base}/api/music/playlists/{id}/tracks/{pos}");
                let mut out = Vec::new();
                if let Some(doc) = self.recommendations(&base, &v.key).await? {
                    for (k, wanted) in [("daily", v.daily), ("weekly", v.weekly)] {
                        if wanted && doc[k].is_object() {
                            let keep: Option<&dyn Fn(&str, u64) -> String> = if v.keep { Some(&keep) } else { None };
                            let mut p = formats::from_gregoarr(doc[k].clone(), keep).map_err(|e| format!("Réponse de gregoarr illisible : {e}"))?;
                            p.period = k.to_string();
                            out.push(p);
                        }
                    }
                }
                out
            }
            "gregoarr" => {
                let base = norm_url(&s.url);
                let key = secret.ok_or("Clé d'API manquante")?;
                let rb = self.http.get(format!("{base}/api/music/daily")).header("X-Api-Key", key).header("Accept", "application/json");
                match self.get(rb, "gregoarr").await {
                    Err(e) if e.contains("(404)") => return Err("Ce gregoarr ne propose pas (encore) les Découvertes du jour".into()),
                    Err(e) => return Err(e),
                    Ok(None) => Vec::new(),
                    Ok(Some(v)) => {
                        let keep = |id: &str, pos: u64| format!("{base}/api/music/playlists/{id}/tracks/{pos}");
                        vec![formats::from_gregoarr(v, Some(&keep)).map_err(|e| format!("Réponse de gregoarr illisible : {e}"))?]
                    }
                }
            }
            "listenbrainz" => self.fetch_lb(&s.user, secret).await?,
            "url" => {
                let mut rb = self.http.get(&s.url).header("Accept", "application/json, application/jspf+json");
                if let (false, Some(v)) = (s.header.trim().is_empty(), secret) {
                    rb = rb.header(s.header.trim(), v);
                }
                match self.get(rb, name).await? {
                    None => Vec::new(),
                    Some(v) if formats::looks_gregoarr(&v) => vec![formats::from_gregoarr(v, None)?],
                    Some(v) => formats::jspf_doc(&v).map_err(|e| format!("Réponse de {name} : {e}"))?,
                }
            }
            k => return Err(format!("Type de source inconnu : {k}")),
        };
        Ok(list
            .into_iter()
            .map(|mut p| {
                // « Garder » de l'extension Larsen : même origine que la source seulement (on y envoie le secret).
                if s.kind == "url" {
                    for t in &mut p.tracks {
                        t.keep_url = keep_target(&s.url, &t.keep_url).unwrap_or_default();
                    }
                }
                p.finish(&s.id, name, &s.kind)
            })
            .filter(|p| !p.tracks.is_empty())
            .collect())
    }

    async fn fetch_lb(&self, user: &str, token: Option<String>) -> Result<Vec<RecoPlaylist>, String> {
        let user = user.trim();
        if user.is_empty() {
            return Err("Nom d'utilisateur ListenBrainz manquant".into());
        }
        let url = |segs: &[&str], query: Option<&str>| -> Result<Url, String> {
            let mut u = Url::parse(&self.lb_base).map_err(|e| e.to_string())?;
            u.path_segments_mut().map_err(|_| "adresse invalide")?.pop_if_empty().extend(segs);
            u.set_query(query);
            Ok(u)
        };
        let req = |u: Url| {
            let rb = self.http.get(u).header("User-Agent", USER_AGENT).header("Accept", "application/json");
            match &token {
                Some(t) => rb.header("Authorization", format!("Token {t}")),
                None => rb,
            }
        };
        let listing = match self.get(req(url(&["1", "user", user, "playlists", "createdfor"], Some("count=25"))?), "ListenBrainz").await {
            Err(e) if e.contains("(404)") => return Err(format!("Utilisateur ListenBrainz « {user} » introuvable")),
            r => r?.unwrap_or(Value::Null),
        };
        let mut out = Vec::new();
        let mut last_err = None;
        for (mbid, _) in formats::lb_pick(&listing, LB_MAX) {
            let cached = self.lb_cache.lock().unwrap().get(&mbid).cloned();
            if let Some(p) = cached {
                out.push(p);
                continue;
            }
            tokio::time::sleep(LB_GAP).await;
            match self.get(req(url(&["1", "playlist", mbid.as_str()], None)?), "ListenBrainz").await {
                Ok(Some(v)) => {
                    if let Some(mut p) = formats::jspf_doc(&v).ok().and_then(|l| l.into_iter().next()) {
                        p.id = mbid.clone();
                        self.lb_cache.lock().unwrap().insert(mbid, p.clone());
                        out.push(p);
                    }
                }
                Ok(None) => {}
                // Trop de requêtes : on s'arrête là, le reste viendra au prochain rafraîchissement.
                Err(e) if e.contains("Trop de requêtes") => {
                    last_err = Some(e);
                    break;
                }
                Err(e) => last_err = Some(e),
            }
        }
        match (out.is_empty(), last_err) {
            (true, Some(e)) => Err(e),
            _ => Ok(out),
        }
    }

    fn set_status(&self, id: &str, r: Result<usize, &str>) {
        let mut st = self.status.lock().unwrap();
        let s = st.entry(id.to_string()).or_default();
        match r {
            Ok(n) => {
                s.last_ok = now();
                s.last_error.clear();
                s.playlists = n;
            }
            Err(e) => s.last_error = e.to_string(),
        }
    }

    async fn view(&self, s: &SourceCfg) -> SourceView {
        let managed = is_service(&s.id);
        // Source du Service musical : présente seulement s'il est branché, donc avec une clé.
        let has_secret = managed || self.secret(&s.id).await.is_some();
        let st = self.status.lock().unwrap().get(&s.id).cloned().unwrap_or_default();
        SourceView { cfg: s.clone(), has_secret, managed, last_ok: st.last_ok, last_error: st.last_error, playlists: st.playlists }
    }
}

/// Dernière réponse de `/api/music/recommendations` : (adresse, ETag, corps).
fn reco_cache() -> &'static Mutex<Option<(String, String, Value)>> {
    static C: std::sync::OnceLock<Mutex<Option<(String, String, Value)>>> = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

/// Source gregoarr dérivée du Service musical : présente s'il est branché et de type gregoarr ;
/// active si l'interrupteur « Découvertes du jour » est ouvert (seules les actives sont lues).
fn derived(svc: Option<&Service>) -> Option<SourceCfg> {
    let s = svc.filter(|s| s.kind == "gregoarr")?;
    Some(SourceCfg { id: SERVICE_ID.into(), kind: "gregoarr".into(), name: "gregoarr".into(), enabled: s.daily || s.weekly, url: s.url.clone(), ..Default::default() })
}

/// Résultat de la migration de reco.json.
#[derive(Debug, Default, PartialEq)]
struct Migration {
    /// Sources gardées (sans gregoarr).
    sources: Vec<SourceCfg>,
    /// reco.json à réécrire.
    changed: bool,
    /// Des sources gregoarr existaient, toutes désactivées : couper les Découvertes du jour.
    daily_off: bool,
    /// Adresse à reprendre dans le Service musical (qui n'en avait pas).
    adopt_url: Option<String>,
    /// Ids des sources retirées (leur clé éventuelle est au trousseau sous « reco:{id} »).
    old_ids: Vec<String>,
}

/// Retire de reco.json les sources gregoarr, désormais dérivées du Service musical. Une seule fois :
/// une fois retirées, la migration suivante ne trouve plus rien. Sans reco.json : rien à reprendre.
fn migrate(stored: Option<Stored>, service_url: &str) -> Migration {
    let Some(stored) = stored else {
        return Migration { changed: true, ..Default::default() };
    };
    let (greg, sources): (Vec<SourceCfg>, Vec<SourceCfg>) = stored.sources.into_iter().partition(|s| s.kind == "gregoarr");
    if greg.is_empty() {
        return Migration { sources, ..Default::default() };
    }
    let adopt_url = if norm_url(service_url).is_empty() {
        // L'active d'abord, sinon la première qui a une adresse.
        greg.iter().filter(|s| s.enabled).chain(greg.iter()).map(|s| norm_url(&s.url)).find(|u| !u.is_empty())
    } else {
        None
    };
    Migration { sources, changed: true, daily_off: !greg.iter().any(|s| s.enabled), adopt_url, old_ids: greg.into_iter().map(|s| s.id).collect() }
}

fn http_error(who: &str, status: u16) -> String {
    match status {
        401 | 403 => format!("Accès refusé par {who} : clé ou jeton invalide ({status})"),
        404 => format!("Adresse introuvable chez {who} (404)"),
        429 => format!("Trop de requêtes vers {who} : nouvel essai plus tard (429)"),
        s => format!("{who} a répondu {s}"),
    }
}

/// Adresse de « Garder » de l'extension Larsen (absolue ou relative à la source), même origine exigée.
fn keep_target(base: &str, raw: &str) -> Option<String> {
    if raw.trim().is_empty() {
        return None;
    }
    let b = Url::parse(base).ok()?;
    let u = b.join(raw.trim()).ok()?;
    (u.scheme() == b.scheme() && u.host_str() == b.host_str() && u.port_or_known_default() == b.port_or_known_default()).then(|| u.to_string())
}

const MANAGED: &str = "Les Découvertes du jour de gregoarr se règlent dans Intégrations › Service musical";

/// Ce que l'interface envoie pour créer ou modifier une source.
#[derive(Deserialize, Default, Clone)]
#[serde(rename_all = "camelCase", default)]
pub struct SourceIn {
    id: Option<String>,
    kind: String,
    name: String,
    enabled: bool,
    url: String,
    user: String,
    header: String,
}

/// Vérifie et normalise une source saisie.
fn validate(s: SourceIn) -> Result<SourceCfg, String> {
    let kind = s.kind.trim().to_string();
    if kind == "gregoarr" || s.id.as_deref().is_some_and(is_service) {
        return Err(MANAGED.into());
    }
    if !KINDS.contains(&kind.as_str()) {
        return Err("Type de source inconnu".into());
    }
    let mut c = SourceCfg { id: s.id.unwrap_or_default(), kind, name: s.name.trim().chars().take(60).collect(), enabled: s.enabled, ..Default::default() };
    match c.kind.as_str() {
        "listenbrainz" => {
            c.user = s.user.trim().trim_start_matches('@').to_string();
            if c.user.is_empty() || c.user.len() > 64 || c.user.contains('/') {
                return Err("Saisissez votre nom d'utilisateur ListenBrainz".into());
            }
            if c.name.is_empty() {
                c.name = "ListenBrainz".into();
            }
        }
        _ => {
            let u = Url::parse(s.url.trim()).map_err(|_| "Adresse invalide (http:// ou https://)".to_string())?;
            if !matches!(u.scheme(), "http" | "https") {
                return Err("Adresse invalide (http:// ou https://)".into());
            }
            c.header = s.header.trim().to_string();
            if !c.header.is_empty() && reqwest::header::HeaderName::from_bytes(c.header.as_bytes()).is_err() {
                return Err("Nom d'en-tête invalide".into());
            }
            if c.name.is_empty() {
                c.name = u.host_str().unwrap_or("Recommandations").to_string();
            }
            c.url = u.to_string();
        }
    }
    Ok(c)
}

/* ───────────── Commandes ───────────── */

#[tauri::command]
pub async fn reco_sources(gl: State<'_, Listens>, st: State<'_, Reco>) -> Result<Vec<SourceView>, String> {
    let (list, _) = st.all(&gl).await;
    let mut out = Vec::new();
    for s in &list {
        out.push(st.view(s).await);
    }
    Ok(out)
}

/// Crée ou modifie une source (pas celle du Service musical). `secret` : None = inchangé, "" =
/// supprimé, sinon nouvelle valeur.
#[tauri::command]
pub async fn reco_save(source: SourceIn, secret: Option<String>, st: State<'_, Reco>) -> Result<SourceView, String> {
    let mut c = validate(source)?;
    let exists = !c.id.is_empty() && st.source(&c.id).is_some();
    if !exists {
        c.id = format!("{}-{}", c.kind, &uuid::Uuid::new_v4().simple().to_string()[..8]);
    }
    if let Some(v) = secret {
        st.set_secret(&c.id, Some(v.trim().to_string()).filter(|v| !v.is_empty())).await?;
    }
    {
        let mut l = st.sources.lock().unwrap();
        match l.iter_mut().find(|s| s.id == c.id) {
            Some(s) => {
                if s.kind != c.kind {
                    return Err("Le type d'une source ne change pas : retire-la et ajoute-en une autre".into());
                }
                *s = c.clone();
            }
            None => l.push(c.clone()),
        }
    }
    st.save();
    st.status.lock().unwrap().remove(&c.id);
    st.lb_cache.lock().unwrap().clear();
    Ok(st.view(&c).await)
}

#[tauri::command]
pub async fn reco_remove(id: String, st: State<'_, Reco>) -> Result<(), String> {
    if is_service(&id) {
        return Err(MANAGED.into());
    }
    st.sources.lock().unwrap().retain(|s| s.id != id);
    st.save();
    st.status.lock().unwrap().remove(&id);
    st.set_secret(&id, None).await
}

/// Essaie une source (enregistrée ou non) : résumé lisible, ou l'erreur.
#[tauri::command]
pub async fn reco_test(source: SourceIn, secret: Option<String>, st: State<'_, Reco>) -> Result<String, String> {
    let c = validate(source)?;
    let secret = match secret.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        Some(v) => Some(v),
        None => st.secret_for(&c, None).await,
    };
    let list = tokio::time::timeout(Duration::from_secs(60), st.fetch(&c, secret)).await.map_err(|_| "Délai dépassé".to_string())??;
    let n: usize = list.iter().map(|p| p.tracks.len()).sum();
    Ok(match list.len() {
        0 => "Connexion réussie : aucune playlist proposée pour l'instant".into(),
        1 => format!("Connexion réussie : « {} », {n} titre{}", list[0].title, if n > 1 { "s" } else { "" }),
        k => format!("Connexion réussie : {k} playlists, {n} titres"),
    })
}

/// Playlists de toutes les sources actives (la playlist gregoarr du jour en premier), titres
/// résolus quand c'est possible, et les erreurs par source (une source en panne n'empêche pas les autres).
#[tauri::command]
pub async fn reco_get(app: State<'_, App>, gl: State<'_, Listens>, st: State<'_, Reco>) -> Result<RecoAll, String> {
    let (mut list, svcs) = st.all(&gl).await;
    list.retain(|s| s.enabled);
    let jobs = list.iter().map(|s| {
        let (st, svc) = (&*st, svcs.of(&s.id));
        async move {
            let secret = st.secret_for(s, svc).await;
            let r = tokio::time::timeout(Duration::from_secs(60), st.fetch_with(s, secret, svc)).await.unwrap_or_else(|_| Err("Délai dépassé".into()));
            (s, r)
        }
    });
    let mut playlists = Vec::new();
    let mut errors = Vec::new();
    for (s, r) in join_all(jobs).await {
        match r {
            Ok(v) => {
                st.set_status(&s.id, Ok(v.len()));
                playlists.extend(v);
            }
            Err(e) => {
                st.set_status(&s.id, Err(&e));
                errors.push(SourceError { source_id: s.id.clone(), name: s.name.clone(), error: e });
            }
        }
    }
    playlists.sort_by_key(|p| p.source_kind != "gregoarr");
    for p in playlists.iter_mut() {
        resolve::resolve_all(&app, &st.cache, p).await;
    }
    let uids: HashSet<String> = playlists.iter().map(|p| p.uid.clone()).collect();
    st.cache.retain(&uids);
    {
        let mut last = st.last.lock().unwrap();
        last.retain(|k, _| k.starts_with("import:"));
        for p in &playlists {
            let mut light = p.clone();
            light.tracks.iter_mut().for_each(|t| t.meta = None);
            last.insert(p.uid.clone(), light);
        }
    }
    Ok(RecoAll { playlists, errors })
}

/// « Garder » (ou ne plus garder) un titre, si la source le permet.
#[tauri::command]
pub async fn reco_keep(uid: String, position: u64, kept: bool, gl: State<'_, Listens>, st: State<'_, Reco>) -> Result<(), String> {
    let (src, url) = {
        let last = st.last.lock().unwrap();
        let p = last.get(&uid).ok_or("Cette playlist n'est plus proposée")?;
        let t = p.tracks.iter().find(|t| t.position == position).ok_or("Ce titre n'est plus dans la playlist")?;
        (p.source_id.clone(), t.keep_url.clone())
    };
    if url.is_empty() {
        return Err("Cette source ne permet pas de garder des titres".into());
    }
    let (all, svcs) = st.all(&gl).await;
    let s = all.into_iter().find(|s| s.id == src && s.enabled).ok_or("Cette source est désactivée")?;
    let svc = svcs.of(&s.id);
    let secret = st.secret_for(&s, svc).await;
    let mut rb = st.http.put(&url).json(&json!({ "kept": kept })).timeout(Duration::from_secs(15));
    match (s.kind.as_str(), secret) {
        ("gregoarr", Some(k)) if s.id == SERVICE_ID && svc.is_some_and(|v| v.bearer) => rb = rb.bearer_auth(k),
        ("gregoarr", Some(k)) => rb = rb.header("X-Api-Key", k),
        ("url", Some(v)) if !s.header.trim().is_empty() => rb = rb.header(s.header.trim(), v),
        _ => {}
    }
    let r = rb.send().await.map_err(|e| format!("{} injoignable : {e}", s.name))?;
    match r.status().as_u16() {
        200..=299 => {
            if let Some(t) = st.last.lock().unwrap().get_mut(&uid).and_then(|p| p.tracks.iter_mut().find(|t| t.position == position)) {
                t.kept = kept;
            }
            Ok(())
        }
        404 => Err("Ce titre n'est plus dans la playlist".into()),
        s2 => Err(http_error(&s.name, s2)),
    }
}

/// Import ponctuel d'un fichier (JSPF, XSPF, M3U/M3U8, CSV) : playlist résolue comme les autres.
#[tauri::command]
pub async fn reco_import(name: String, content: String, app: State<'_, App>, st: State<'_, Reco>) -> Result<RecoPlaylist, String> {
    if content.len() > MAX_IMPORT {
        return Err("Fichier trop volumineux (5 Mo au plus)".into());
    }
    let mut p = formats::parse_file(&name, &content)?;
    p.id = (st.imports.fetch_add(1, Ordering::SeqCst) + 1).to_string();
    let mut p = p.finish("import", "Import", "import");
    resolve::resolve_all(&app, &st.cache, &mut p).await;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

    type Handler = dyn Fn(&str, &str, &str) -> (u16, String) + Send + Sync;

    /// Mini serveur HTTP : handler(méthode, chemin, en-têtes en minuscules) → (statut, corps).
    fn serve(h: Arc<Handler>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut buf = Vec::new();
                let mut b = [0u8; 4096];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut b) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&b[..n]),
                    }
                }
                let req = String::from_utf8_lossy(&buf).to_string();
                let mut first = req.lines().next().unwrap_or("").split_whitespace();
                let (m, p) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
                let (code, body) = h(&m, &p, &req.to_lowercase());
                let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        format!("http://{addr}")
    }

    fn reco() -> Reco {
        Reco::with(std::env::temp_dir().join("larsen-reco-tests"), reqwest::Client::new(), Vec::new())
    }
    fn src(kind: &str, url: &str) -> SourceCfg {
        SourceCfg { id: format!("{kind}-1"), kind: kind.into(), name: "Test".into(), enabled: true, url: url.into(), ..Default::default() }
    }
    fn run<F: std::future::Future>(f: F) -> F::Output {
        tauri::async_runtime::block_on(f)
    }

    fn stored(list: &[(&str, &str, bool, &str)]) -> Option<Stored> {
        Some(Stored { sources: list.iter().map(|(id, kind, enabled, url)| SourceCfg { id: (*id).into(), kind: (*kind).into(), name: (*kind).into(), enabled: *enabled, url: (*url).into(), ..Default::default() }).collect() })
    }

    #[test]
    fn migration_sans_reco_json() {
        let m = migrate(None, "https://g.example");
        assert!(m.sources.is_empty() && !m.daily_off && m.adopt_url.is_none() && m.old_ids.is_empty());
        assert!(m.changed);
        // Service non branché non plus : rien à reprendre.
        assert!(!migrate(None, "").daily_off);
    }

    #[test]
    fn migration_sans_gregoarr() {
        let m = migrate(stored(&[("listenbrainz-1", "listenbrainz", true, ""), ("url-1", "url", false, "https://reco.example/x")]), "");
        assert_eq!(m.sources.len(), 2);
        assert!(!m.changed && !m.daily_off && m.adopt_url.is_none() && m.old_ids.is_empty());
    }

    #[test]
    fn migration_gregoarr_active() {
        let m = migrate(stored(&[("gregoarr", "gregoarr", true, "https://g.example"), ("url-1", "url", true, "https://reco.example/x")]), "https://g.example");
        assert_eq!(m.sources.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["url-1"]);
        assert!(m.changed && !m.daily_off);
        assert!(m.adopt_url.is_none());
        assert_eq!(m.old_ids, vec!["gregoarr"]);
        // Une deuxième migration (reco.json réécrit) ne trouve plus rien.
        let again = migrate(Some(Stored { sources: m.sources.clone() }), "https://g.example");
        assert!(!again.changed && !again.daily_off);
    }

    #[test]
    fn migration_gregoarr_desactivee() {
        let m = migrate(stored(&[("gregoarr-ab12cd34", "gregoarr", false, "https://g.example")]), "https://g.example");
        assert!(m.sources.is_empty());
        assert!(m.changed && m.daily_off);
        assert_eq!(m.old_ids, vec!["gregoarr-ab12cd34"]);
        // Une active parmi plusieurs : les Découvertes restent.
        let m = migrate(stored(&[("gregoarr", "gregoarr", false, "https://g.example"), ("gregoarr-2", "gregoarr", true, "https://h.example")]), "https://g.example");
        assert!(!m.daily_off && m.old_ids.len() == 2);
    }

    #[test]
    fn migration_reprend_l_adresse() {
        // Service musical sans adresse : il reprend celle de la source gregoarr (l'active d'abord).
        let m = migrate(stored(&[("gregoarr-1", "gregoarr", false, "https://h.example/"), ("gregoarr-2", "gregoarr", true, "g.example:9797")]), "");
        assert_eq!(m.adopt_url.as_deref(), Some("http://g.example:9797"));
        let m = migrate(stored(&[("gregoarr-1", "gregoarr", false, "https://h.example/")]), " ");
        assert_eq!(m.adopt_url.as_deref(), Some("https://h.example"));
        assert!(m.daily_off);
    }

    #[test]
    fn source_derivee_suit_daily() {
        use crate::listens::{service_of, Cfg};
        let svc = |daily: bool| service_of(&Cfg { url: "https://g.example".into(), daily, ..Default::default() }, Some("k".into()));
        let s = derived(svc(true).as_ref()).unwrap();
        assert_eq!((s.id.as_str(), s.kind.as_str(), s.url.as_str(), s.enabled), (SERVICE_ID, "gregoarr", "https://g.example", true));
        // daily = false : affichée (lecture seule) mais désactivée, donc jamais lue par reco_get.
        assert!(!derived(svc(false).as_ref()).unwrap().enabled);
        // Non branché, ou autre logiciel : pas de source.
        assert!(derived(None).is_none());
        let other = service_of(&Cfg { url: "https://g.example".into(), kind: "autre".into(), ..Default::default() }, Some("k".into()));
        assert!(derived(other.as_ref()).is_none());
        // Sa clé est celle du service ; les autres sources n'en héritent pas.
        let r = reco();
        let svc = svc(true);
        assert_eq!(run(r.secret_for(&s, svc.as_ref())).as_deref(), Some("k"));
        assert_eq!(run(r.secret_for(&s, None)), None);
    }

    #[test]
    fn validation() {
        let s = |kind: &str, url: &str, user: &str, header: &str| SourceIn { kind: kind.into(), url: url.into(), user: user.into(), header: header.into(), ..Default::default() };
        assert!(validate(s("autre", "", "", "")).is_err());
        // gregoarr ne s'ajoute plus ici : il découle du Service musical.
        assert!(validate(s("gregoarr", "https://g.example", "", "")).unwrap_err().contains("Service musical"));
        assert!(validate(SourceIn { id: Some(SERVICE_ID.into()), ..s("url", "https://reco.example/x", "", "") }).is_err());
        let lb = validate(s("listenbrainz", "", " @alice ", "")).unwrap();
        assert_eq!((lb.user.as_str(), lb.name.as_str()), ("alice", "ListenBrainz"));
        assert!(validate(s("listenbrainz", "", "a/b", "")).is_err());
        let u = validate(s("url", "https://reco.example/jspf", "", "X-Api-Key")).unwrap();
        assert_eq!((u.name.as_str(), u.header.as_str()), ("reco.example", "X-Api-Key"));
        assert!(validate(s("url", "ftp://reco.example/x", "", "")).is_err());
        assert!(validate(s("url", "pas une adresse", "", "")).is_err());
        assert!(validate(s("url", "https://reco.example", "", "Mauvais en-tête")).is_err());
    }

    #[test]
    fn garder_meme_origine() {
        assert_eq!(keep_target("https://reco.example/a/list.json", "/keep/1").as_deref(), Some("https://reco.example/keep/1"));
        assert_eq!(keep_target("https://reco.example/a/list.json", "keep/1").as_deref(), Some("https://reco.example/a/keep/1"));
        assert!(keep_target("https://reco.example/x", "https://ailleurs.example/keep").is_none());
        assert!(keep_target("https://reco.example/x", "http://reco.example/keep").is_none());
        assert!(keep_target("https://reco.example/x", "").is_none());
    }

    #[test]
    fn source_url_avec_et_sans_auth() {
        let doc = r#"{"playlist":{"title":"Mix","identifier":"https://reco.example/playlist/7","track":[
            {"title":"Un","creator":"A","extension":{"https://github.com/jussetain/larsen/jspf":{"keepUrl":"/keep/7/1"}}},
            {"title":"Deux","creator":"B","extension":{"https://github.com/jussetain/larsen/jspf":{"keepUrl":"https://ailleurs.example/k"}}}]}}"#;
        let base = serve(Arc::new(move |_, p, h| match p {
            "/open.jspf" => (200, doc.to_string()),
            "/secure.jspf" if h.contains("authorization: bearer s3cret") => (200, doc.to_string()),
            "/secure.jspf" => (401, String::new()),
            "/boom" => (500, String::new()),
            "/html" => (200, "<html>".into()),
            "/empty" => (204, String::new()),
            _ => (404, String::new()),
        }));
        let r = reco();
        let open = run(r.fetch(&src("url", &format!("{base}/open.jspf")), None)).unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].uid, "url-1:7");
        assert_eq!(open[0].source_name, "Test");
        // keepUrl relatif accepté (même origine), l'autre écarté.
        assert!(open[0].tracks[0].keepable && open[0].tracks[0].keep_url.ends_with("/keep/7/1"));
        assert!(!open[0].tracks[1].keepable);
        let mut sec = src("url", &format!("{base}/secure.jspf"));
        sec.header = "Authorization".into();
        assert!(run(r.fetch(&sec, None)).unwrap_err().contains("401"));
        assert!(run(r.fetch(&sec, Some("Bearer nope".into()))).unwrap_err().contains("refusé"));
        assert_eq!(run(r.fetch(&sec, Some("Bearer s3cret".into()))).unwrap()[0].tracks.len(), 2);
        assert!(run(r.fetch(&src("url", &format!("{base}/boom")), None)).unwrap_err().contains("500"));
        assert!(run(r.fetch(&src("url", &format!("{base}/html")), None)).unwrap_err().contains("illisible"));
        assert!(run(r.fetch(&src("url", &format!("{base}/empty")), None)).unwrap().is_empty());
        assert!(run(r.fetch(&src("url", &format!("{base}/nope")), None)).unwrap_err().contains("404"));
    }

    #[test]
    fn source_gregoarr_une_seule_connexion() {
        let pl = |id: u32, title: &str| format!(r#"{{"id":{id},"title":"{title}","availableAt":"","seeds":[],"tracks":[{{"position":1,"title":"T","artist":"A","source":null,"subsonicId":"tr-12"}}]}}"#);
        let (d, w) = (pl(9, "Découvertes du jour"), pl(12, "Découvertes de la semaine"));
        let base = serve(Arc::new(move |_, p, h| match p {
            "/api/music/recommendations" if !h.contains("authorization: bearer cle-appareil") => (401, String::new()),
            "/api/music/recommendations" => (200, format!(r#"{{"daily":{d},"weekly":{w}}}"#)),
            _ => (404, String::new()),
        }));
        let r = reco();
        let mut s = src("gregoarr", &base);
        s.id = SERVICE_ID.into();
        let svc = |daily, weekly, keep| Service { kind: "gregoarr".into(), url: base.clone(), key: "cle-appareil".into(), daily, acquire: true, bearer: true, plays: true, weekly, keep, source: "ss-1".into() };
        let both = run(r.fetch_with(&s, None, Some(&svc(true, true, true)))).unwrap();
        assert_eq!(both.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["Découvertes du jour", "Découvertes de la semaine"]);
        assert_eq!((both[0].period.as_str(), both[1].period.as_str()), ("daily", "weekly"));
        assert!(both[0].can_keep && both[0].uid != both[1].uid);
        assert_eq!(both[1].tracks[0].keep_url, format!("{base}/api/music/playlists/12/tracks/1"));
        // Chaque playlist se coupe seule ; sans « Garder », pas de bouton.
        let week = run(r.fetch_with(&s, None, Some(&svc(false, true, false)))).unwrap();
        assert_eq!(week.len(), 1);
        assert!(week[0].title.contains("semaine") && !week[0].can_keep);
        // Clé refusée : l'erreur remonte.
        let mut bad = svc(true, true, true);
        bad.key = "autre".into();
        assert!(run(r.fetch_with(&s, None, Some(&bad))).is_err());
    }

    #[test]
    fn source_gregoarr() {
        let base = serve(Arc::new(|_, p, h| match p {
            "/api/music/daily" if !h.contains("x-api-key: k3y") => (401, String::new()),
            "/api/music/daily" => (200, r#"{"id":9,"title":"Découvertes du jour","availableAt":"","seeds":[],"tracks":[{"position":3,"title":"T","artist":"A","source":null}]}"#.into()),
            _ => (404, String::new()),
        }));
        let r = reco();
        let s = src("gregoarr", &base);
        assert!(run(r.fetch(&s, None)).unwrap_err().contains("manquante"));
        assert!(run(r.fetch(&s, Some("bad".into()))).unwrap_err().contains("refusé"));
        let p = run(r.fetch(&s, Some("k3y".into()))).unwrap().remove(0);
        assert_eq!(p.uid, "gregoarr-1:9");
        assert!(p.can_keep);
        assert_eq!(p.tracks[0].keep_url, format!("{base}/api/music/playlists/9/tracks/3"));
        let none = serve(Arc::new(|_, _, _| (404, String::new())));
        assert!(run(r.fetch(&src("gregoarr", &none), Some("k".into()))).unwrap_err().contains("Découvertes"));
    }

    #[test]
    fn source_listenbrainz() {
        let hits = Arc::new(Mutex::new(Vec::<String>::new()));
        let h2 = hits.clone();
        let pl = |id: &str, title: &str, patch: &str| {
            format!(r#"{{"playlist":{{"identifier":"https://listenbrainz.org/playlist/{id}","title":"{title}","extension":{{"https://musicbrainz.org/doc/jspf#playlist":{{"created_for":"alice","additional_metadata":{{"algorithm_metadata":{{"source_patch":"{patch}"}}}}}}}}}}}}"#)
        };
        let listing = format!(r#"{{"playlist_count":3,"count":25,"offset":0,"playlists":[{},{},{}]}}"#, pl("aaa", "Weekly Jams", "weekly-jams"), pl("bbb", "Weekly Exploration", "weekly-exploration"), pl("ccc", "Old Jams", "weekly-jams"));
        let base = serve(Arc::new(move |_, p, h| {
            h2.lock().unwrap().push(p.to_string());
            assert!(h.contains("user-agent: larsen/"));
            match p {
                "/1/user/alice/playlists/createdfor?count=25" => (200, listing.clone()),
                "/1/playlist/aaa" => (200, r#"{"playlist":{"title":"Weekly Jams","identifier":"https://listenbrainz.org/playlist/aaa","track":[{"title":"Un","creator":"A","identifier":["https://musicbrainz.org/recording/8f3471b5-7e6a-48da-86a9-c1c07a0f47ae"],"duration":200000}]}}"#.into()),
                "/1/playlist/bbb" => (200, r#"{"playlist":{"title":"Weekly Exploration","track":[{"title":"Deux","creator":"B"}]}}"#.into()),
                "/1/user/bob/playlists/createdfor?count=25" => (429, String::new()),
                _ => (404, String::new()),
            }
        }));
        let mut r = reco();
        r.lb_base = base;
        let mut s = src("listenbrainz", "");
        s.user = "alice".into();
        let list = run(r.fetch(&s, None)).unwrap();
        assert_eq!(list.iter().map(|p| p.uid.as_str()).collect::<Vec<_>>(), vec!["listenbrainz-1:aaa", "listenbrainz-1:bbb"]);
        assert_eq!(list[0].tracks[0].mbid, "8f3471b5-7e6a-48da-86a9-c1c07a0f47ae");
        assert_eq!(list[0].tracks[0].duration, 200);
        assert_eq!(hits.lock().unwrap().len(), 3);
        // Deuxième lecture : seule la liste est redemandée (contenu en cache).
        run(r.fetch(&s, None)).unwrap();
        assert_eq!(hits.lock().unwrap().len(), 4);
        s.user = "bob".into();
        assert!(run(r.fetch(&s, None)).unwrap_err().contains("429"));
        s.user = "carol".into();
        assert!(run(r.fetch(&s, None)).unwrap_err().contains("introuvable"));
    }
}

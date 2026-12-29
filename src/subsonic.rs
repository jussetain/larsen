//! Sources Subsonic / OpenSubsonic (Navidrome, Gonic, Airsonic, Ampache…).
//!
//! - Configuration (config.json → « sources ») : identifiant de la source, nom affiché,
//!   adresse, nom d'utilisateur, mode d'authentification. JAMAIS le mot de passe ni la
//!   clé d'API : ils vont dans le trousseau du système (Gestionnaire d'identification
//!   Windows, Secret Service sous Linux) via la crate `keyring`, et restent en mémoire
//!   le temps de la session.
//! - Authentification : jeton salé de l'API Subsonic (t = md5(mot de passe + sel), s = sel),
//!   ou clé d'API quand le serveur annonce l'extension OpenSubsonic `apiKeyAuthentication`.
//!   Repli `p=enc:…` (hexadécimal) seulement si le serveur refuse le jeton (erreur 41, comptes LDAP).
//! - La page n'a jamais d'identifiants : elle appelle `subsonic_get` (JSON), et lit flux et
//!   pochettes par le proxy `plexstream://…/ss/{id}/…` (voir stream.rs), qui ajoute
//!   l'authentification côté Rust.

use crate::App;
use futures::future::join_all;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::State;

pub const API_VERSION: &str = "1.16.1";
pub const CLIENT: &str = "Larsen";
/// Service du trousseau (identifiant de l'application, conservé depuis « Onde »).
const KEYRING_SERVICE: &str = "app.onde.player";
const TIMEOUT: Duration = Duration::from_secs(20);
const PROBE_TIMEOUT: Duration = Duration::from_secs(6);
const GREGOARR: &str = "gregoarr";
const NO_SECRET: &str = "Mot de passe introuvable dans le trousseau : modifie la source pour le saisir à nouveau.";
const REVOKED: &str = "Cet appareil n'est plus autorisé dans gregoarr.";

/* ───────────────────────── Configuration ───────────────────────── */

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SubCfg {
    /// « ss-xxxxxxxx » : préfixe reconnu par l'interface et le proxy.
    pub id: String,
    pub name: String,
    pub url: String,
    pub username: String,
    /// "password" (jeton salé) | "apikey"
    pub auth: String,
    pub enabled: bool,
    /// Serveur gregoarr joint par une clé d'appareil : si la clé est refusée (retirée dans
    /// gregoarr), elle est effacée du trousseau et l'interface propose « Se reconnecter ».
    pub gregoarr: bool,
    /// Identifiant d'instance annoncé par gregoarr (`sid` de `/api/player/v1/server`), retenu à
    /// chaque sonde réussie ; vide tant que le serveur ne l'annonce pas. Sert à reconnaître la
    /// source d'un lien « Lire dans Larsen » quand l'adresse diffère (src/open.rs).
    pub sid: String,
    /// Fonctions coupées une à une sur une source gregoarr (clés de `greg::SWITCHES`).
    pub off: Vec<String>,
    /// Les choix de l'ancien réglage « Service musical » ont été repris (une seule fois : greg.rs).
    pub adopted: bool,
}

impl Default for SubCfg {
    fn default() -> Self {
        Self { id: String::new(), name: String::new(), url: String::new(), username: String::new(), auth: "password".into(), enabled: true, gregoarr: false, sid: String::new(), off: Vec::new(), adopted: false }
    }
}

/* ───────────────────────── Trousseau ───────────────────────── */

fn secrets() -> &'static Mutex<HashMap<String, String>> {
    static S: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    S.get_or_init(Default::default)
}
fn keyring_user(id: &str) -> String {
    format!("subsonic:{id}")
}
fn kr_err(e: impl std::fmt::Display) -> String {
    format!("Trousseau du système indisponible : {e}")
}
/// Les appels au trousseau sont bloquants (D-Bus sous Linux) : hors des fils asynchrones.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}
pub async fn secret_get(id: &str) -> Result<String, String> {
    if let Some(s) = secrets().lock().unwrap().get(id) {
        return Ok(s.clone());
    }
    let user = keyring_user(id);
    let s = blocking(move || {
        let e = keyring::Entry::new(KEYRING_SERVICE, &user).map_err(kr_err)?;
        e.get_password().map_err(|e| match e {
            keyring::Error::NoEntry => NO_SECRET.to_string(),
            other => kr_err(other),
        })
    })
    .await?;
    secrets().lock().unwrap().insert(id.to_string(), s.clone());
    Ok(s)
}
async fn secret_set(id: &str, value: &str) -> Result<(), String> {
    let (user, v) = (keyring_user(id), value.to_string());
    blocking(move || keyring::Entry::new(KEYRING_SERVICE, &user).and_then(|e| e.set_password(&v)).map_err(kr_err)).await?;
    secrets().lock().unwrap().insert(id.to_string(), value.to_string());
    Ok(())
}
async fn secret_del(id: &str) {
    secrets().lock().unwrap().remove(id);
    let user = keyring_user(id);
    let _ = blocking(move || {
        let _ = keyring::Entry::new(KEYRING_SERVICE, &user).and_then(|e| e.delete_credential());
        Ok(())
    })
    .await;
}

/* ───────────────────────── Client ───────────────────────── */

/// Connexion prête à l'emploi (identifiants compris) : ne quitte jamais le côté Rust.
#[derive(Clone)]
pub struct Conn {
    pub id: String,
    pub base: String,
    user: String,
    secret: String,
    apikey: bool,
}

/// Serveurs qui refusent le jeton salé (erreur 41) : mot de passe hexadécimal à la place.
fn legacy() -> &'static Mutex<HashSet<String>> {
    static L: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// t = md5(mot de passe + sel), en hexadécimal minuscule (API Subsonic ≥ 1.13).
pub fn token(password: &str, salt: &str) -> String {
    format!("{:x}", md5::compute(format!("{password}{salt}")))
}
fn new_salt() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

impl Conn {
    pub fn new(id: &str, base: &str, user: &str, secret: &str, apikey: bool) -> Self {
        Self { id: id.into(), base: base.trim_end_matches('/').into(), user: user.into(), secret: secret.into(), apikey }
    }
    /// Paramètres communs : version, client, format et authentification.
    pub fn auth_params(&self, salt: &str) -> Vec<(String, String)> {
        let mut p: Vec<(String, String)> = vec![("v".into(), API_VERSION.into()), ("c".into(), CLIENT.into()), ("f".into(), "json".into())];
        if self.apikey {
            p.push(("apiKey".into(), self.secret.clone()));
        } else if legacy().lock().unwrap().contains(&self.base) {
            let hex: String = self.secret.bytes().map(|b| format!("{b:02x}")).collect();
            p.push(("u".into(), self.user.clone()));
            p.push(("p".into(), format!("enc:{hex}")));
        } else {
            p.push(("u".into(), self.user.clone()));
            p.push(("t".into(), token(&self.secret, salt)));
            p.push(("s".into(), salt.into()));
        }
        p
    }
    pub fn url(&self, endpoint: &str, extra: &[(String, String)]) -> Result<reqwest::Url, String> {
        let mut u = reqwest::Url::parse(&format!("{}/rest/{endpoint}.view", self.base)).map_err(|e| format!("Adresse invalide : {e}"))?;
        u.query_pairs_mut().extend_pairs(self.auth_params(&new_salt())).extend_pairs(extra.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        Ok(u)
    }
}

/// Erreur d'appel : `net` = serveur injoignable (pas une réponse Subsonic en erreur).
#[derive(Debug)]
pub struct Fail {
    pub code: i64,
    pub net: bool,
    pub msg: String,
}
impl From<Fail> for String {
    fn from(f: Fail) -> String {
        f.msg
    }
}
fn net(msg: String) -> Fail {
    Fail { code: -1, net: true, msg }
}

fn fr_error(code: i64, msg: &str) -> String {
    let m = match code {
        10 => "paramètre manquant",
        20 | 30 => "version de l'API incompatible avec ce serveur",
        40 => "nom d'utilisateur ou mot de passe incorrect",
        41 => "authentification par jeton non prise en charge pour ce compte",
        42 => "mode d'authentification non pris en charge par ce serveur",
        43 => "ne pas fournir à la fois une clé d'API et un nom d'utilisateur",
        44 => "clé d'API refusée",
        50 => "action non autorisée pour ce compte",
        60 => "période d'essai du serveur terminée",
        70 => "élément introuvable",
        _ => "",
    };
    match (m.is_empty(), msg.is_empty()) {
        (true, _) => format!("Le serveur Subsonic a répondu : {msg} (code {code})"),
        (false, true) => format!("Serveur Subsonic : {m}."),
        (false, false) => format!("Serveur Subsonic : {m} ({msg})."),
    }
}

/// Lit une réponse JSON Subsonic : renvoie l'objet « subsonic-response » si status = ok.
pub fn parse_response(bytes: &[u8]) -> Result<Value, Fail> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| Fail {
        code: -2,
        net: false,
        msg: "Réponse inattendue : ce n'est pas un serveur Subsonic (vérifie l'adresse).".into(),
    })?;
    let r = v.get("subsonic-response").cloned().ok_or(Fail { code: -2, net: false, msg: "Réponse inattendue : ce n'est pas un serveur Subsonic (vérifie l'adresse).".into() })?;
    if r["status"].as_str() == Some("ok") {
        return Ok(r);
    }
    let code = r["error"]["code"].as_i64().unwrap_or(0);
    let msg = r["error"]["message"].as_str().unwrap_or("").to_string();
    Err(Fail { code, net: false, msg: fr_error(code, &msg) })
}

pub async fn call_t(http: &Client, c: &Conn, endpoint: &str, extra: &[(String, String)], timeout: Duration) -> Result<Value, Fail> {
    let url = c.url(endpoint, extra).map_err(|m| Fail { code: -1, net: false, msg: m })?;
    let r = http.get(url).timeout(timeout).send().await.map_err(|e| net(format!("Serveur Subsonic injoignable : {e}")))?;
    let st = r.status();
    let bytes = r.bytes().await.map_err(|e| net(e.to_string()))?;
    match parse_response(&bytes) {
        Ok(v) => Ok(v),
        Err(f) if f.code == 41 && !c.apikey && !legacy().lock().unwrap().contains(&c.base) => {
            legacy().lock().unwrap().insert(c.base.clone());
            Box::pin(call_t(http, c, endpoint, extra, timeout)).await
        }
        Err(f) if f.code == -2 && !st.is_success() => Err(Fail { code: -2, net: st.is_server_error(), msg: format!("Le serveur a répondu {st}") }),
        Err(f) => Err(f),
    }
}
pub async fn call(http: &Client, c: &Conn, endpoint: &str, extra: &[(String, String)]) -> Result<Value, Fail> {
    call_t(http, c, endpoint, extra, TIMEOUT).await
}

/// Adresse saisie → base normalisée (schéma par défaut https, sans « /rest » ni « / » final).
pub fn normalize_url(u: &str) -> Result<String, String> {
    let mut s = u.trim().trim_end_matches('/').to_string();
    if s.is_empty() {
        return Err("Indique l'adresse du serveur.".into());
    }
    if !s.contains("://") {
        s = format!("https://{s}");
    }
    for suffix in ["/rest", "/app"] {
        if s.to_ascii_lowercase().ends_with(suffix) {
            s.truncate(s.len() - suffix.len());
        }
    }
    let p = reqwest::Url::parse(&s).map_err(|e| format!("Adresse invalide : {e}"))?;
    if !matches!(p.scheme(), "http" | "https") || p.host_str().is_none() {
        return Err("L'adresse doit commencer par http:// ou https://".into());
    }
    Ok(s.trim_end_matches('/').to_string())
}

/// Réseau local ? (qualité « locale » ou « distante » des flux)
pub fn is_local(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else { return false };
    let h = u.host_str().unwrap_or("").trim_matches(['[', ']']).to_ascii_lowercase();
    if h == "localhost" || h.ends_with(".local") || h.ends_with(".lan") || h.ends_with(".home.arpa") || h == "::1" {
        return true;
    }
    if let Ok(ip) = h.parse::<std::net::Ipv4Addr>() {
        return ip.is_private() || ip.is_loopback() || ip.is_link_local();
    }
    if let Ok(ip) = h.parse::<std::net::Ipv6Addr>() {
        let s0 = ip.segments()[0];
        return ip.is_loopback() || (s0 & 0xfe00) == 0xfc00 || (s0 & 0xffc0) == 0xfe80;
    }
    false
}

/* ───────────────────────── État des sources ───────────────────────── */

#[derive(Clone, Serialize, Default)]
pub struct Folder {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Serialize, Default)]
pub struct Status {
    /// « online » | « offline »
    pub status: String,
    pub latency_ms: u64,
    pub error: String,
    pub server_type: String,
    pub server_version: String,
    pub api_version: String,
    pub open_subsonic: bool,
    pub extensions: Vec<String>,
    pub folders: Vec<Folder>,
    pub local: bool,
    /// Clé d'API refusée par le serveur (erreur 44), ou effacée du trousseau après un refus.
    pub revoked: bool,
    #[serde(skip)]
    checked: Option<Instant>,
}

fn statuses() -> &'static Mutex<HashMap<String, Status>> {
    static S: OnceLock<Mutex<HashMap<String, Status>>> = OnceLock::new();
    S.get_or_init(Default::default)
}
fn mark_offline(id: &str, e: &str) {
    let mut m = statuses().lock().unwrap();
    let s = m.entry(id.to_string()).or_default();
    s.status = "offline".into();
    s.error = e.to_string();
    s.checked = Some(Instant::now());
}

fn sv(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// ping (mesure du temps de réponse) + extensions OpenSubsonic + dossiers de musique.
pub async fn probe(http: &Client, c: &Conn) -> Status {
    let mut st = Status { local: is_local(&c.base), checked: Some(Instant::now()), ..Default::default() };
    let t0 = Instant::now();
    match call_t(http, c, "ping", &[], PROBE_TIMEOUT).await {
        Err(f) => {
            st.status = "offline".into();
            st.revoked = c.apikey && f.code == 44;
            st.error = f.msg;
            return st;
        }
        Ok(r) => {
            st.latency_ms = t0.elapsed().as_millis() as u64;
            st.status = "online".into();
            st.api_version = sv(&r["version"]);
            st.server_type = sv(&r["type"]);
            st.server_version = sv(&r["serverVersion"]);
            st.open_subsonic = r["openSubsonic"].as_bool().unwrap_or(false);
        }
    }
    let (ext, folders) = futures::join!(
        call_t(http, c, "getOpenSubsonicExtensions", &[], PROBE_TIMEOUT),
        call_t(http, c, "getMusicFolders", &[], PROBE_TIMEOUT)
    );
    if let Ok(r) = ext {
        st.open_subsonic = true;
        st.extensions = r["openSubsonicExtensions"].as_array().map(|a| a.iter().filter_map(|x| x["name"].as_str().map(str::to_string)).collect()).unwrap_or_default();
    }
    if let Ok(r) = folders {
        st.folders = r["musicFolders"]["musicFolder"]
            .as_array()
            .map(|a| a.iter().map(|f| Folder { id: sv(&f["id"]), name: f["name"].as_str().unwrap_or("Musique").to_string() }).collect())
            .unwrap_or_default();
    }
    st
}

/// Extensions annoncées sans authentification (OpenSubsonic l'exige pour getOpenSubsonicExtensions).
async fn extensions_anon(http: &Client, base: &str) -> Vec<String> {
    let Ok(mut u) = reqwest::Url::parse(&format!("{base}/rest/getOpenSubsonicExtensions.view")) else { return vec![] };
    u.query_pairs_mut().append_pair("v", API_VERSION).append_pair("c", CLIENT).append_pair("f", "json");
    let Ok(r) = http.get(u).timeout(PROBE_TIMEOUT).send().await else { return vec![] };
    let Ok(b) = r.bytes().await else { return vec![] };
    parse_response(&b)
        .ok()
        .and_then(|r| r["openSubsonicExtensions"].as_array().map(|a| a.iter().filter_map(|x| x["name"].as_str().map(str::to_string)).collect()))
        .unwrap_or_default()
}

/* ───────────────────────── Accès depuis le reste de l'app ───────────────────────── */

fn find(app: &App, id: &str) -> Option<SubCfg> {
    app.snapshot().sources.into_iter().find(|s| s.id == id)
}

/// Connexion d'une source active (identifiants lus dans le trousseau au premier usage).
pub async fn conn(app: &App, id: &str) -> Result<Conn, String> {
    let s = find(app, id).ok_or("Source Subsonic inconnue.")?;
    if !s.enabled {
        return Err(format!("La source « {} » est désactivée.", s.name));
    }
    let secret = secret_get(&s.id).await?;
    Ok(Conn::new(&s.id, &s.url, &s.username, &secret, s.auth == "apikey"))
}

/// Adresse d'une source configurée.
pub(crate) fn source_url(app: &App, id: &str) -> Option<String> {
    find(app, id).map(|s| s.url)
}

/// La clé d'appareil d'une source gregoarr est refusée (erreur 44 côté Subsonic, 401 côté vidéo) :
/// elle est effacée du trousseau, et l'état de la source invite à se reconnecter.
pub(crate) async fn revoke(app: &App, id: &str) {
    if !find(app, id).is_some_and(|s| s.gregoarr && s.auth == "apikey") {
        return;
    }
    secret_del(id).await;
    let mut m = statuses().lock().unwrap();
    let s = m.entry(id.to_string()).or_default();
    s.status = "offline".into();
    s.error = REVOKED.into();
    s.revoked = true;
    s.checked = Some(Instant::now());
}

/// Fin de « Se connecter avec gregoarr » (link.rs) : la clé de l'appareil va d'abord dans le
/// trousseau, puis la source est créée, ou reconnectée si elle existe déjà (`id`, ou même adresse).
pub(crate) async fn link_save(app: &App, id: Option<String>, base: &str, key: &str) -> Result<SourceView, String> {
    let old = id.and_then(|i| find(app, &i)).or_else(|| app.snapshot().sources.into_iter().find(|s| s.gregoarr && s.url == base));
    let id = old.as_ref().map(|s| s.id.clone()).unwrap_or_else(|| format!("ss-{}", &uuid::Uuid::new_v4().simple().to_string()[..10]));
    secret_set(&id, key).await?;
    let mut st = probe(&app.http, &Conn::new(&id, base, "", key, true)).await;
    if st.server_type.is_empty() {
        st.server_type = GREGOARR.into(); // vérifié par le ping anonyme, au début de la connexion
    }
    let created = old.is_none();
    let cfg = match old {
        Some(s) => SubCfg { url: base.to_string(), username: String::new(), auth: "apikey".into(), enabled: true, gregoarr: true, ..s },
        None => {
            let input = SourceInput { name: String::new(), url: base.to_string(), username: String::new(), secret: String::new(), apikey: true };
            SubCfg { id: id.clone(), name: display_name(&input, base, &st), url: base.to_string(), username: String::new(), auth: "apikey".into(), enabled: true, gregoarr: true, ..Default::default() }
        }
    };
    statuses().lock().unwrap().insert(id.clone(), st);
    let saved = cfg.clone();
    let res = app.update(move |c| match c.sources.iter_mut().find(|s| s.id == saved.id) {
        Some(s) => *s = saved,
        None => c.sources.push(saved),
    });
    if let Err(e) = res {
        if created {
            secret_del(&id).await;
        }
        return Err(e);
    }
    Ok(view(&cfg))
}

/// Sources actives dont le ping a annoncé ce type de serveur (« gregoarr »…) : (identifiant, nom).
#[cfg_attr(mobile, allow(dead_code))]
pub(crate) fn of_type(app: &App, server_type: &str) -> Vec<(String, String)> {
    let st = statuses().lock().unwrap();
    app.snapshot()
        .sources
        .into_iter()
        .filter(|s| s.enabled && st.get(&s.id).is_some_and(|x| x.server_type.eq_ignore_ascii_case(server_type)))
        // Vidéo coupée sur cette source gregoarr (Réglages › Sources).
        .filter(|s| !server_type.eq_ignore_ascii_case(GREGOARR) || crate::greg::allows(s, "video"))
        .map(|s| (s.id, s.name))
        .collect()
}

/// (adresse, secret) d'une source active, seulement si son type de serveur, connu par le ping,
/// est `server_type`. C'est le garde-fou de la vidéo (video.rs) : le secret part en clair dans
/// un en-tête « Bearer », il ne doit donc jamais être rendu pour un autre serveur que celui attendu.
#[cfg_attr(mobile, allow(dead_code))]
pub(crate) async fn access(app: &App, id: &str, server_type: &str) -> Result<(String, String), String> {
    let s = find(app, id).ok_or("Source Subsonic inconnue.")?;
    if !s.enabled {
        return Err(format!("La source « {} » est désactivée.", s.name));
    }
    let known = statuses().lock().unwrap().get(id).is_some_and(|x| x.server_type.eq_ignore_ascii_case(server_type));
    if server_type.eq_ignore_ascii_case(GREGOARR) && !crate::greg::allows(&s, "video") {
        return Err(format!("Les films et séries sont coupés pour la source « {} ».", s.name));
    }
    if !known {
        return Err(format!("La source « {} » n'est pas un serveur {server_type}.", s.name));
    }
    Ok((s.url.clone(), secret_get(&s.id).await?))
}

/// Requête JSON vers une source (avec suivi de l'état en ligne / hors ligne).
pub async fn get(app: &App, id: &str, endpoint: &str, params: &[(String, String)]) -> Result<Value, String> {
    let c = conn(app, id).await?;
    match call(&app.http, &c, endpoint, params).await {
        Ok(v) => {
            if let Some(s) = statuses().lock().unwrap().get_mut(id) {
                if s.status == "offline" {
                    s.status = "online".into();
                    s.error.clear();
                }
            }
            Ok(v)
        }
        Err(f) => {
            if f.net {
                mark_offline(id, &f.msg);
            } else if f.code == 44 {
                revoke(app, id).await;
            }
            Err(f.msg)
        }
    }
}

/// URL de flux (`stream`) : fichier original, ou MP3 au débit plafonné (qualité choisie).
pub fn stream_url(c: &Conn, song: &str, br: Option<u32>) -> Result<reqwest::Url, String> {
    let mut p = vec![("id".to_string(), song.to_string())];
    match br {
        Some(b) => {
            p.push(("maxBitRate".into(), b.to_string()));
            p.push(("format".into(), "mp3".into()));
        }
        None => p.push(("format".into(), "raw".into())),
    }
    c.url("stream", &p)
}
pub fn cover_url(c: &Conn, id: &str, size: Option<u32>) -> Result<reqwest::Url, String> {
    let mut p = vec![("id".to_string(), id.to_string())];
    if let Some(s) = size {
        p.push(("size".into(), s.to_string()));
    }
    c.url("getCoverArt", &p)
}
/// Pochette (octets + type) — pour le proxy et l'extraction des couleurs.
pub async fn cover_bytes(http: &Client, c: &Conn, id: &str, size: Option<u32>) -> Result<(Vec<u8>, String), String> {
    let r = http.get(cover_url(c, id, size)?).timeout(TIMEOUT).send().await.map_err(|e| format!("Serveur Subsonic injoignable : {e}"))?;
    if !r.status().is_success() {
        return Err(format!("Le serveur a répondu {}", r.status()));
    }
    let ct = r.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if ct.contains("json") || ct.contains("xml") {
        return Err("Pochette introuvable.".into());
    }
    let b = r.bytes().await.map_err(|e| e.to_string())?.to_vec();
    Ok((b, if ct.is_empty() { "image/jpeg".into() } else { ct }))
}

/// Identifiant transmis par la page (titre, pochette) : non vide et raisonnable.
pub fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && !s.chars().any(|c| c.is_control())
}

/* ───────────────────────── Commandes ───────────────────────── */

#[derive(Deserialize)]
pub struct SourceInput {
    #[serde(default)]
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub username: String,
    /// Mot de passe ou clé d'API ; vide en modification = inchangé.
    #[serde(default)]
    pub secret: String,
    #[serde(default)]
    pub apikey: bool,
}

#[derive(Serialize)]
pub struct SourceView {
    pub id: String,
    pub kind: &'static str,
    pub name: String,
    pub url: String,
    pub username: String,
    pub auth: String,
    pub enabled: bool,
    /// Source gregoarr jointe par une clé d'appareil (« Se reconnecter » possible).
    pub gregoarr: bool,
    /// Bibliothèque musicale coupée sur cette source (elle sert encore au reste).
    pub no_music: bool,
    pub status: Option<Status>,
}

fn view(s: &SubCfg) -> SourceView {
    SourceView {
        id: s.id.clone(),
        kind: "subsonic",
        name: s.name.clone(),
        url: s.url.clone(),
        username: s.username.clone(),
        auth: s.auth.clone(),
        enabled: s.enabled,
        gregoarr: s.gregoarr,
        no_music: !crate::greg::allows(s, "library"),
        status: statuses().lock().unwrap().get(&s.id).cloned(),
    }
}

#[derive(Serialize)]
pub struct PlexView {
    pub configured: bool,
    pub enabled: bool,
    pub has_account: bool,
    pub name: String,
    pub machine_id: String,
    pub uri: String,
    pub kind: String,
}

#[derive(Serialize)]
pub struct Sources {
    pub plex: PlexView,
    pub subsonic: Vec<SourceView>,
    pub default_source: String,
}

/// Sources configurées et leur état. `refresh` : nouveau test de chaque source active
/// (sinon seulement celles jamais testées ou testées il y a plus de 5 minutes).
#[tauri::command]
pub async fn sources_list(refresh: bool, handle: tauri::AppHandle, app: State<'_, App>, greg: State<'_, crate::greg::Greg>, gl: State<'_, crate::listens::Listens>) -> Result<Sources, String> {
    let c = app.snapshot();
    let stale = |id: &str| {
        refresh || statuses().lock().unwrap().get(id).and_then(|s| s.checked).is_none_or(|t| t.elapsed() > Duration::from_secs(300))
    };
    let jobs = c.sources.iter().filter(|s| s.enabled && stale(&s.id)).map(|s| {
        let app = &app;
        async move {
            let linked = s.gregoarr && s.auth == "apikey";
            let mut st = match conn(app, &s.id).await {
                Ok(cn) => probe(&app.http, &cn).await,
                Err(e) => Status { status: "offline".into(), revoked: e == NO_SECRET, error: e, local: is_local(&s.url), checked: Some(Instant::now()), ..Default::default() },
            };
            // Clé d'appareil refusée, ou déjà effacée après un refus : « Se reconnecter ».
            st.revoked &= linked;
            if st.revoked {
                secret_del(&s.id).await;
                st.error = REVOKED.into();
            }
            let mut all = statuses().lock().unwrap();
            // Un ping raté ne fait pas oublier le type de serveur déjà connu (la vidéo en dépend) :
            // il reste jusqu'à ce que la source soit modifiée ou retirée.
            if st.status != "online" && st.server_type.is_empty() {
                if let Some(old) = all.get(&s.id) {
                    st.server_type = old.server_type.clone();
                }
            }
            all.insert(s.id.clone(), st);
        }
    });
    join_all(jobs).await;
    // gregoarr « une seule connexion » : ce que la clé de chaque source ouvre (une fois par lancement, ou à la demande).
    if crate::greg::refresh(&app, &greg, &gl, refresh).await {
        use tauri::Emitter;
        let _ = handle.emit("onde://greg", ());
    }
    let c = app.snapshot();
    let srv = c.server.clone().unwrap_or_default();
    Ok(Sources {
        plex: PlexView {
            configured: c.server.is_some(),
            enabled: !c.plex_off,
            has_account: c.user_token.is_some(),
            name: srv.name,
            machine_id: srv.machine_id,
            uri: srv.uri,
            kind: srv.kind,
        },
        subsonic: c.sources.iter().map(view).collect(),
        default_source: c.default_source,
    })
}

async fn test_input(http: &Client, input: &SourceInput, id: &str, secret: &str) -> Result<(String, Status), String> {
    let base = normalize_url(&input.url)?;
    if secret.is_empty() {
        return Err(if input.apikey { "Indique la clé d'API." } else { "Indique le mot de passe." }.into());
    }
    if !input.apikey && input.username.trim().is_empty() {
        return Err("Indique le nom d'utilisateur.".into());
    }
    if input.apikey && !extensions_anon(http, &base).await.iter().any(|e| e == "apiKeyAuthentication") {
        return Err("Ce serveur n'annonce pas l'extension OpenSubsonic « apiKeyAuthentication » : utilisez votre mot de passe.".into());
    }
    let user = if input.apikey { "" } else { input.username.trim() };
    let st = probe(http, &Conn::new(id, &base, user, secret, input.apikey)).await;
    if st.status != "online" {
        return Err(st.error);
    }
    Ok((base, st))
}

/// Teste une adresse + des identifiants sans rien enregistrer (ping + extensions OpenSubsonic).
#[tauri::command]
pub async fn sources_test(input: SourceInput, id: Option<String>, app: State<'_, App>) -> Result<Status, String> {
    let secret = match (&id, input.secret.is_empty()) {
        (Some(id), true) => secret_get(id).await?,
        _ => input.secret.clone(),
    };
    test_input(&app.http, &input, id.as_deref().unwrap_or("test"), &secret).await.map(|(_, s)| s)
}

fn display_name(input: &SourceInput, base: &str, st: &Status) -> String {
    let n = input.name.trim();
    if !n.is_empty() {
        return n.chars().take(80).collect();
    }
    let host = reqwest::Url::parse(base).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
    match st.server_type.as_str() {
        "" => host,
        t => {
            let mut c = t.chars();
            let t = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
            format!("{t} · {host}")
        }
    }
}

/// Ajoute une source Subsonic : test, puis secret dans le trousseau, puis config.json (sans secret).
#[tauri::command]
pub async fn sources_add(input: SourceInput, app: State<'_, App>) -> Result<SourceView, String> {
    let id = format!("ss-{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
    let (base, st) = test_input(&app.http, &input, &id, &input.secret).await?;
    secret_set(&id, &input.secret).await?;
    let cfg = SubCfg {
        id: id.clone(),
        name: display_name(&input, &base, &st),
        url: base,
        username: if input.apikey { String::new() } else { input.username.trim().to_string() },
        auth: if input.apikey { "apikey" } else { "password" }.into(),
        enabled: true,
        gregoarr: input.apikey && st.server_type.eq_ignore_ascii_case(GREGOARR),
        sid: String::new(),
        off: Vec::new(),
        adopted: false,
    };
    statuses().lock().unwrap().insert(id.clone(), st);
    let saved = cfg.clone();
    if let Err(e) = app.update(move |c| c.sources.push(saved)) {
        secret_del(&id).await;
        return Err(e);
    }
    Ok(view(&cfg))
}

/// Modifie une source (adresse, identifiants, nom). Secret vide : inchangé.
#[tauri::command]
pub async fn sources_edit(id: String, input: SourceInput, app: State<'_, App>) -> Result<SourceView, String> {
    let old = find(&app, &id).ok_or("Source inconnue.")?;
    let secret = if input.secret.is_empty() { secret_get(&id).await? } else { input.secret.clone() };
    if input.apikey != (old.auth == "apikey") && input.secret.is_empty() {
        return Err(if input.apikey { "Indique la clé d'API." } else { "Indique le mot de passe." }.into());
    }
    let (base, st) = test_input(&app.http, &input, &id, &secret).await?;
    if !input.secret.is_empty() {
        secret_set(&id, &secret).await?;
    }
    let name = display_name(&input, &base, &st);
    let user = if input.apikey { String::new() } else { input.username.trim().to_string() };
    let auth = if input.apikey { "apikey" } else { "password" }.to_string();
    let greg = input.apikey && st.server_type.eq_ignore_ascii_case(GREGOARR);
    statuses().lock().unwrap().insert(id.clone(), st);
    legacy().lock().unwrap().remove(&old.url);
    app.update(|c| {
        if let Some(s) = c.sources.iter_mut().find(|s| s.id == id) {
            s.name = name;
            s.url = base;
            s.username = user;
            s.auth = auth;
            s.gregoarr = greg;
        }
    })?;
    Ok(view(&find(&app, &id).ok_or("Source inconnue.")?))
}

/// Retire une source : config + trousseau. (L'index local garde ses lignes jusqu'à la prochaine synchro.)
#[tauri::command]
pub async fn sources_remove(id: String, app: State<'_, App>, greg: State<'_, crate::greg::Greg>, gl: State<'_, crate::listens::Listens>) -> Result<(), String> {
    let old = find(&app, &id).ok_or("Source inconnue.")?;
    // Source gregoarr « une seule connexion » : la retirer retire tout, l'ancien réglage du même serveur compris.
    if let Some(f) = greg.feats(&id) {
        gl.unplug_if_same(&old.url, &f.sid).await;
    }
    greg.forget(&id);
    app.update(|c| {
        c.sources.retain(|s| s.id != id);
        if c.default_source == id {
            c.default_source.clear();
        }
        let pre = format!("{id}/");
        c.multi.libraries.retain(|l| !l.starts_with(&pre));
    })?;
    statuses().lock().unwrap().remove(&id);
    secret_del(&id).await;
    Ok(())
}

/// Réglages des sources : { id, enabled } (id « plex » pour le compte Plex), { default_source }.
#[tauri::command]
pub fn sources_set(patch: Value, app: State<App>) -> Result<(), String> {
    app.update(|c| {
        if let (Some(id), Some(on)) = (patch["id"].as_str(), patch["enabled"].as_bool()) {
            if id == "plex" {
                c.plex_off = !on;
            } else if let Some(s) = c.sources.iter_mut().find(|s| s.id == id) {
                s.enabled = on;
            }
        }
        if let Some(d) = patch["default_source"].as_str() {
            c.default_source = d.to_string();
        }
    })
}

/// Points d'entrée Subsonic accessibles à la page (lecture de la bibliothèque, playlists,
/// favoris, notes, écoutes, paroles). Le flux et les pochettes passent par le proxy.
const ALLOWED: &[&str] = &[
    "ping", "getLicense", "getOpenSubsonicExtensions", "getMusicFolders", "getIndexes", "getMusicDirectory", "getArtists",
    "getArtist", "getArtistInfo2", "getAlbum", "getAlbumInfo2", "getSong", "getAlbumList2", "getRandomSongs", "getSongsByGenre",
    "getGenres", "getSimilarSongs", "getSimilarSongs2", "getTopSongs", "getStarred2", "search3", "getPlaylists", "getPlaylist",
    "createPlaylist", "updatePlaylist", "deletePlaylist", "star", "unstar", "setRating", "scrobble", "getLyrics",
    "getLyricsBySongId", "getScanStatus", "getNowPlaying",
];

/// Requête générique : renvoie l'objet « subsonic-response » (JSON).
/// `params` : paires clé / valeur (les clés répétées sont permises : songIdToAdd, songId…).
#[tauri::command]
pub async fn subsonic_get(source_id: String, endpoint: String, params: Option<Vec<(String, String)>>, app: State<'_, App>) -> Result<Value, String> {
    if !ALLOWED.contains(&endpoint.as_str()) {
        return Err(format!("Appel Subsonic non pris en charge : {endpoint}"));
    }
    let params = params.unwrap_or_default();
    if params.iter().any(|(k, _)| matches!(k.as_str(), "u" | "p" | "t" | "s" | "apiKey" | "v" | "c" | "f")) {
        return Err("Paramètre réservé.".into());
    }
    get(&app, &source_id, &endpoint, &params).await
}

/* ───────────────────────── Adaptateurs (index local) ─────────────────────────
   Objets Subsonic (OpenSubsonic « Child », « AlbumID3 », « ArtistID3 ») → objets façon Plex,
   tels que l'index local (index.rs) les attend. L'interface fait la même conversion en JS
   (ui/subsonic.js). */

fn n(v: &Value, k: &str) -> i64 {
    match &v[k] {
        Value::Number(x) => x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)).unwrap_or(0),
        Value::String(x) => x.parse().unwrap_or(0),
        _ => 0,
    }
}
fn s(v: &Value, k: &str) -> String {
    sv(&v[k])
}

/// « 2023-01-02T03:04:05.123Z » (ou « +01:00 ») → secondes depuis 1970 (UTC).
pub fn iso_secs(t: &str) -> i64 {
    let b = t.as_bytes();
    let num = |a: usize, l: usize| -> Option<i64> { t.get(a..a + l)?.parse().ok() };
    let (Some(y), Some(mo), Some(d)) = (num(0, 4), num(5, 2), num(8, 2)) else { return 0 };
    let (h, mi, se) = if b.len() >= 19 { (num(11, 2).unwrap_or(0), num(14, 2).unwrap_or(0), num(17, 2).unwrap_or(0)) } else { (0, 0, 0) };
    // jours depuis l'époque (algorithme de H. Hinnant)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let mut secs = days * 86400 + h * 3600 + mi * 60 + se;
    // décalage horaire éventuel
    if let Some(p) = t.get(19..).and_then(|r| r.rfind(['+', '-']).map(|i| (i, r))) {
        let (i, r) = p;
        let z = &r[i..];
        if z.len() >= 6 {
            if let (Ok(zh), Ok(zm)) = (z[1..3].parse::<i64>(), z[4..6].parse::<i64>()) {
                let off = zh * 3600 + zm * 60;
                secs -= if z.starts_with('+') { off } else { -off };
            }
        }
    }
    secs
}

pub fn mbid_guid(v: &Value) -> Option<String> {
    v["musicBrainzId"].as_str().map(str::trim).filter(|m| !m.is_empty()).map(|m| format!("mbid://{m}"))
}
fn guid(v: &Value, kind: &str, src: &str) -> String {
    mbid_guid(v).unwrap_or_else(|| format!("subsonic://{src}/{kind}/{}", s(v, "id")))
}

/// Codec à partir de l'extension / du type MIME (lecture directe ou transcodage).
pub fn codec(suffix: &str, content_type: &str) -> String {
    let sfx = suffix.to_ascii_lowercase();
    let ct = content_type.to_ascii_lowercase();
    match sfx.as_str() {
        "mp3" => "mp3",
        "flac" => "flac",
        "ogg" | "oga" => "vorbis",
        "opus" => "opus",
        "m4a" | "mp4" | "aac" | "m4b" => {
            if ct.contains("alac") {
                "alac"
            } else {
                "aac"
            }
        }
        "wav" => "wav",
        "" if ct.contains("mpeg") => "mp3",
        "" if ct.contains("flac") => "flac",
        other => return other.to_string(),
    }
    .to_string()
}

pub fn artist_to_plex(a: &Value, src: &str) -> Value {
    let title = s(a, "name");
    let sort = a["sortName"].as_str().filter(|x| !x.is_empty()).map(str::to_string).unwrap_or_else(|| title.clone());
    json!({
        "ratingKey": s(a, "id"), "type": "artist", "title": title, "titleSort": sort,
        "thumb": s(a, "coverArt"), "guid": guid(a, "artist", src), "childCount": n(a, "albumCount"),
        "addedAt": 0, "updatedAt": 0,
    })
}

pub fn album_to_plex(a: &Value, src: &str) -> Value {
    let title = if a["name"].is_string() { s(a, "name") } else { s(a, "title") };
    let sort = a["sortName"].as_str().filter(|x| !x.is_empty()).map(str::to_string).unwrap_or_else(|| title.clone());
    let created = a["created"].as_str().map(iso_secs).unwrap_or(0);
    json!({
        "ratingKey": s(a, "id"), "type": "album", "title": title, "titleSort": sort,
        "parentTitle": s(a, "artist"), "parentRatingKey": s(a, "artistId"), "year": n(a, "year"),
        "leafCount": n(a, "songCount"), "thumb": s(a, "coverArt"), "addedAt": created, "updatedAt": created,
        "duration": n(a, "duration") * 1000, "guid": guid(a, "album", src),
    })
}

pub fn song_to_plex(t: &Value, src: &str) -> Value {
    // Artiste de l'album (OpenSubsonic) pour le regroupement, sinon l'artiste du titre.
    let aa = t["albumArtists"].as_array().and_then(|a| a.first()).cloned().unwrap_or(Value::Null);
    let (gp_title, gp_rk) = match (t["displayAlbumArtist"].as_str().filter(|x| !x.is_empty()), aa["name"].as_str()) {
        (Some(d), _) => (d.to_string(), if aa.is_null() { s(t, "artistId") } else { s(&aa, "id") }),
        (None, Some(n)) => (n.to_string(), s(&aa, "id")),
        _ => (s(t, "artist"), s(t, "artistId")),
    };
    let created = t["created"].as_str().map(iso_secs).unwrap_or(0);
    json!({
        "ratingKey": s(t, "id"), "type": "track", "title": s(t, "title"),
        "parentRatingKey": s(t, "albumId"), "parentTitle": s(t, "album"),
        "grandparentRatingKey": gp_rk, "grandparentTitle": gp_title,
        "duration": n(t, "duration") * 1000, "index": n(t, "track"), "parentIndex": n(t, "discNumber").max(1),
        "parentThumb": s(t, "coverArt"), "thumb": s(t, "coverArt"), "addedAt": created, "updatedAt": created,
        "guid": guid(t, "track", src),
        "Media": [{ "audioCodec": codec(&s(t, "suffix"), &s(t, "contentType")), "bitrate": n(t, "bitRate"), "container": s(t, "suffix"),
            "Part": [{ "key": s(t, "id"), "size": n(t, "size") }] }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn salted_token() {
        // Exemple de la documentation de l'API Subsonic.
        assert_eq!(token("sesame", "c19b2d"), "26719a1196d2a940705a59634eb18eab");
        let c = Conn::new("ss-1", "https://music.example.org/", "alice", "sesame", false);
        let p = c.auth_params("c19b2d");
        let get = |k: &str| p.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("u").as_deref(), Some("alice"));
        assert_eq!(get("t").as_deref(), Some("26719a1196d2a940705a59634eb18eab"));
        assert_eq!(get("s").as_deref(), Some("c19b2d"));
        assert_eq!(get("v").as_deref(), Some(API_VERSION));
        assert_eq!(get("c").as_deref(), Some("Larsen"));
        assert_eq!(get("f").as_deref(), Some("json"));
        assert!(get("p").is_none(), "le mot de passe ne part jamais en clair");
        let u = c.url("ping", &[]).unwrap();
        assert!(u.as_str().starts_with("https://music.example.org/rest/ping.view?"));
        assert!(!u.as_str().contains("sesame"));
    }

    #[test]
    fn api_key_auth() {
        let c = Conn::new("ss-2", "http://nas:4533", "", "k3y", true);
        let p = c.auth_params("abc");
        assert!(p.iter().any(|(k, v)| k == "apiKey" && v == "k3y"));
        assert!(!p.iter().any(|(k, _)| k == "u" || k == "t" || k == "s"), "pas de nom d'utilisateur avec une clé d'API");
    }

    #[test]
    fn responses_and_urls() {
        let ok = br#"{"subsonic-response":{"status":"ok","version":"1.16.1","type":"navidrome","serverVersion":"0.53","openSubsonic":true}}"#;
        assert_eq!(parse_response(ok).unwrap()["type"], "navidrome");
        let bad = br#"{"subsonic-response":{"status":"failed","version":"1.16.1","error":{"code":40,"message":"Wrong username or password"}}}"#;
        let e = parse_response(bad).unwrap_err();
        assert_eq!(e.code, 40);
        assert!(e.msg.contains("mot de passe incorrect"));
        assert!(parse_response(b"<html></html>").is_err());
        assert_eq!(normalize_url("music.example.org/rest/").unwrap(), "https://music.example.org");
        assert_eq!(normalize_url("http://192.168.1.5:4533/").unwrap(), "http://192.168.1.5:4533");
        assert!(normalize_url("ftp://x").is_err());
        assert!(is_local("http://192.168.1.5:4533") && is_local("http://nas.local") && !is_local("https://music.example.org"));
        assert_eq!(iso_secs("1970-01-02T00:00:00Z"), 86400);
        assert_eq!(iso_secs("2026-12-15T10:00:00.000Z"), 1_797_328_800);
        assert_eq!(iso_secs("2026-12-15T11:00:00+01:00"), 1_797_328_800);
    }

    #[test]
    fn adapters() {
        let song = json!({ "id": "tr-12", "title": "Intro", "album": "Discovery", "albumId": "al-3", "artist": "Daft Punk", "artistId": "ar-1",
            "track": 1, "discNumber": 1, "duration": 215, "bitRate": 950, "suffix": "flac", "contentType": "audio/flac", "coverArt": "al-3",
            "created": "2024-03-01T12:00:00Z", "musicBrainzId": "0f0e-mb", "size": 25000000 });
        let t = song_to_plex(&song, "ss-1");
        assert_eq!(t["ratingKey"], "tr-12");
        assert_eq!(t["duration"], 215000);
        assert_eq!(t["parentRatingKey"], "al-3");
        assert_eq!(t["grandparentTitle"], "Daft Punk");
        assert_eq!(t["guid"], "mbid://0f0e-mb");
        assert_eq!(t["Media"][0]["audioCodec"], "flac");
        assert_eq!(t["Media"][0]["Part"][0]["key"], "tr-12");
        assert_eq!(t["parentThumb"], "al-3");
        // OpenSubsonic : artiste de l'album pour le regroupement (compilations)
        let comp = json!({ "id": "9", "title": "x", "artist": "Guest", "artistId": "ar-9", "displayAlbumArtist": "Various", "albumArtists": [{ "id": "ar-va", "name": "Various" }] });
        let c = song_to_plex(&comp, "ss-1");
        assert_eq!(c["grandparentTitle"], "Various");
        assert_eq!(c["grandparentRatingKey"], "ar-va");
        let album = json!({ "id": "al-3", "name": "Discovery", "artist": "Daft Punk", "artistId": "ar-1", "songCount": 14, "year": 2001, "coverArt": "al-3", "duration": 3660 });
        let a = album_to_plex(&album, "ss-1");
        assert_eq!(a["title"], "Discovery");
        assert_eq!(a["leafCount"], 14);
        assert_eq!(a["guid"], "subsonic://ss-1/album/al-3");
        let ar = artist_to_plex(&json!({ "id": 7, "name": "Air", "albumCount": 4 }), "ss-1");
        assert_eq!(ar["ratingKey"], "7");
        assert_eq!(ar["childCount"], 4);
        assert_eq!(codec("m4a", "audio/mp4"), "aac");
        assert_eq!(codec("ogg", ""), "vorbis");
    }
}

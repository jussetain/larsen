//! Client Plex minimal : connexion via PIN plex.tv, découverte du serveur,
//! requêtes JSON vers le serveur et extraction de couleurs des pochettes.

use futures::future::join_all;
use reqwest::{Client, Method, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

pub const PRODUCT: &str = "Larsen";

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub client_id: String,
    /// Jeton du compte : au trousseau (secrets.rs), jamais écrit ici ni envoyé à la page.
    #[serde(skip_serializing)]
    pub user_token: Option<String>,
    pub server: Option<ServerInfo>,
    /// « Bibliothèque commune » : bibliothèques des autres serveurs (voir multi.rs).
    pub multi: crate::multi::MultiCfg,
    /// Sources Subsonic / OpenSubsonic (sans secret : voir subsonic.rs).
    pub sources: Vec<crate::subsonic::SubCfg>,
    /// Compte Plex désactivé dans Réglages › Sources (la session est gardée).
    pub plex_off: bool,
    /// Source ouverte au démarrage : "" (Plex, ou la première source), ou un identifiant « ss-… ».
    pub default_source: String,
    /// Vidéo (films, séries, animés) : serveur gregoarr et lecture par mpv (voir video.rs).
    pub video: VideoCfg,
}

/// Réglages de la vidéo. Défini ici, avec la configuration, car celle-ci est commune au bureau
/// et au mobile alors que video.rs n'existe que sur le bureau.
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoCfg {
    /// Source Subsonic (« ss-… ») dont le serveur gregoarr sert la vidéo ; vide : la première qui répond.
    pub source: String,
    /// Films et séries masqués.
    pub off: bool,
    /// Films et séries du serveur Plex masqués (ceux de gregoarr restent).
    pub plex_off: bool,
    /// Films et séries des serveurs Plex partagés par des amis. Coupé par défaut : aucun appel
    /// vers ces serveurs pour la vidéo tant que l'utilisateur ne l'a pas demandé.
    pub friends: bool,
    /// Chemin de mpv ; vide : `mpv` du PATH.
    pub mpv_path: String,
    /// Passthrough audio (S/PDIF, HDMI) : le son part tel quel vers l'ampli.
    pub passthrough: bool,
    /// Qualité vidéo sur le réseau local : vide = fichier d'origine, sinon plafond en kbit/s.
    pub quality_local: String,
    /// Qualité vidéo à distance : vide = fichier d'origine, sinon plafond en kbit/s.
    pub quality_remote: String,
    /// Langues audio préférées (« fr,en »).
    pub alang: String,
    /// Langues de sous-titres préférées.
    pub slang: String,
    /// Apparence des sous-titres.
    pub sub: SubCfg,
}

/// Apparence des sous-titres (appliquée par mpv, pendant la lecture aussi).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubCfg {
    /// Taille : 1 = taille d'origine.
    pub scale: f64,
    /// Position verticale : 100 = en bas, moins = plus haut.
    pub pos: i64,
    /// Police ; vide : celle de mpv.
    pub font: String,
    /// Couleur du texte, « #RRGGBB ».
    pub color: String,
    /// Fond sombre derrière le texte (sinon contour).
    pub boxed: bool,
    /// Ce style remplace aussi celui des sous-titres stylés (ASS).
    pub force: bool,
}
impl Default for SubCfg {
    fn default() -> Self {
        Self { scale: 1.0, pos: 100, font: String::new(), color: "#FFFFFF".into(), boxed: false, force: false }
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerInfo {
    pub name: String,
    pub machine_id: String,
    pub uri: String,
    /// Jeton du serveur : au trousseau (secrets.rs), jamais écrit dans un fichier ni envoyé à la page.
    #[serde(skip_serializing)]
    pub token: String,
    /// Type de connexion retenue : "local", "remote", "relay" ou "manual" (vide : ancienne config).
    pub kind: String,
}

#[derive(Serialize, Deserialize)]
pub struct Pin {
    pub id: u64,
    pub code: String,
}

#[derive(Serialize)]
pub struct ServerChoice {
    pub name: String,
    pub machine_id: String,
    pub owned: bool,
    pub online: bool,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Resource {
    pub name: String,
    pub client_identifier: String,
    #[serde(default)]
    provides: String,
    pub access_token: Option<String>,
    #[serde(default)]
    pub owned: bool,
    #[serde(default)]
    presence: bool,
    #[serde(default)]
    pub connections: Vec<Conn>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct Conn {
    pub uri: String,
    #[serde(default)]
    pub local: bool,
    #[serde(default)]
    pub relay: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PinStatus {
    auth_token: Option<String>,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub(crate) fn req(http: &Client, method: Method, url: &str, cid: &str, token: Option<&str>) -> RequestBuilder {
    let mut r = http
        .request(method, url)
        .header("Accept", "application/json")
        .header("X-Plex-Product", PRODUCT)
        .header("X-Plex-Version", env!("CARGO_PKG_VERSION"))
        .header("X-Plex-Client-Identifier", cid)
        .header("X-Plex-Platform", "Windows")
        .header("X-Plex-Device", "Windows")
        .header("X-Plex-Device-Name", "Larsen")
        .header("X-Plex-Model", "Desktop")
        .header("X-Plex-Language", "fr");
    if let Some(t) = token {
        r = r.header("X-Plex-Token", t);
    }
    r
}

pub async fn create_pin(http: &Client, cid: &str) -> Result<Pin, String> {
    let r = req(http, Method::POST, "https://plex.tv/api/v2/pins?strong=true", cid, None)
        .send()
        .await
        .map_err(|e| format!("Impossible de joindre plex.tv : {e}"))?;
    if !r.status().is_success() {
        return Err(format!("plex.tv a répondu {}", r.status()));
    }
    r.json::<Pin>().await.map_err(err)
}

pub fn auth_url(cid: &str, code: &str) -> String {
    format!(
        "https://app.plex.tv/auth#?clientID={cid}&code={code}&context%5Bdevice%5D%5Bproduct%5D={PRODUCT}"
    )
}

pub async fn check_pin(http: &Client, cid: &str, id: u64) -> Result<Option<String>, String> {
    let url = format!("https://plex.tv/api/v2/pins/{id}");
    let r = req(http, Method::GET, &url, cid, None).send().await.map_err(err)?;
    if !r.status().is_success() {
        return Err(format!("plex.tv a répondu {}", r.status()));
    }
    let st: PinStatus = r.json().await.map_err(err)?;
    Ok(st.auth_token.filter(|t| !t.is_empty()))
}

pub(crate) async fn resources(http: &Client, cid: &str, tok: &str) -> Result<Vec<Resource>, String> {
    let r = req(
        http,
        Method::GET,
        "https://plex.tv/api/v2/resources?includeHttps=1&includeRelay=1&includeIPv6=1",
        cid,
        Some(tok),
    )
    .send()
    .await
    .map_err(|e| format!("Impossible de joindre plex.tv : {e}"))?;
    if r.status().as_u16() == 401 {
        return Err("Session Plex expirée. Reconnectez-vous.".into());
    }
    if !r.status().is_success() {
        return Err(format!("plex.tv a répondu {}", r.status()));
    }
    let all: Vec<Resource> = r.json().await.map_err(err)?;
    Ok(all
        .into_iter()
        .filter(|r| r.provides.split(',').any(|p| p.trim() == "server"))
        .collect())
}

pub async fn list_servers(http: &Client, cid: &str, tok: &str) -> Result<Vec<ServerChoice>, String> {
    let mut out: Vec<ServerChoice> = resources(http, cid, tok)
        .await?
        .into_iter()
        .map(|r| ServerChoice {
            name: r.name,
            machine_id: r.client_identifier,
            owned: r.owned,
            online: r.presence,
        })
        .collect();
    out.sort_by_key(|s| (!s.owned, !s.online));
    Ok(out)
}

async fn probe(http: &Client, cid: &str, uri: &str, token: &str) -> bool {
    let url = format!("{uri}/identity");
    match req(http, Method::GET, &url, cid, Some(token))
        .timeout(Duration::from_secs(4))
        .send()
        .await
    {
        Ok(r) => r.status().is_success(),
        Err(_) => false,
    }
}

/// Teste toutes les connexions du serveur en parallèle et garde la meilleure
/// qui répond : locale directe > distante directe > relais.
pub async fn connect_server(
    http: &Client,
    cid: &str,
    tok: &str,
    machine_id: &str,
) -> Result<ServerInfo, String> {
    let res = resources(http, cid, tok)
        .await?
        .into_iter()
        .find(|r| r.client_identifier == machine_id)
        .ok_or("Serveur introuvable sur ce compte Plex.")?;
    let token = res.access_token.clone().unwrap_or_else(|| tok.to_string());
    let mut conns = res.connections.clone();
    conns.sort_by_key(|c| (c.relay, !c.local, !c.uri.starts_with("https")));

    let checks = conns.iter().map(|c| {
        let token = token.as_str();
        async move { probe(http, cid, &c.uri, token).await.then(|| c.clone()) }
    });
    let conn = join_all(checks)
        .await
        .into_iter()
        .flatten()
        .next()
        .ok_or("Aucune connexion au serveur ne répond (serveur éteint ou accès distant désactivé ?).")?;

    let kind = if conn.relay { "relay" } else if conn.local { "local" } else { "remote" };
    Ok(ServerInfo {
        name: res.name,
        machine_id: machine_id.to_string(),
        uri: conn.uri,
        token,
        kind: kind.into(),
    })
}

/// Connexion manuelle : URL + token saisis par l'utilisateur.
pub async fn identify(http: &Client, cid: &str, uri: &str, token: &str) -> Result<ServerInfo, String> {
    let r = req(http, Method::GET, &format!("{uri}/"), cid, Some(token))
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| format!("Serveur injoignable : {e}"))?;
    if r.status().as_u16() == 401 {
        return Err("Token refusé par le serveur.".into());
    }
    if !r.status().is_success() {
        return Err(format!("Le serveur a répondu {}", r.status()));
    }
    let v: Value = r.json().await.map_err(err)?;
    let mc = &v["MediaContainer"];
    Ok(ServerInfo {
        name: mc["friendlyName"].as_str().unwrap_or("Plex").to_string(),
        machine_id: mc["machineIdentifier"].as_str().unwrap_or_default().to_string(),
        uri: uri.to_string(),
        token: token.to_string(),
        kind: "manual".into(),
    })
}

pub async fn get_json(http: &Client, cid: &str, s: &ServerInfo, path: &str) -> Result<Value, String> {
    send_json(http, cid, s, Method::GET, path).await
}

/// Requête vers le serveur avec une méthode quelconque (PUT pour /:/rate,
/// POST pour /playQueues…) ; renvoie le JSON (ou null si corps vide).
pub async fn send_json(http: &Client, cid: &str, s: &ServerInfo, method: Method, path: &str) -> Result<Value, String> {
    send_json_net(http, cid, s, method, path).await.map_err(|(_, e)| e)
}

/// Comme send_json, mais distingue les erreurs réseau (`true` : serveur
/// injoignable, l'adresse a peut-être changé) des réponses HTTP en erreur.
pub async fn send_json_net(
    http: &Client,
    cid: &str,
    s: &ServerInfo,
    method: Method,
    path: &str,
) -> Result<Value, (bool, String)> {
    let url = format!("{}{}", s.uri, path);
    let r = req(http, method, &url, cid, Some(&s.token))
        .send()
        .await
        .map_err(|e| (true, format!("Connexion au serveur impossible : {e}")))?;
    let st = r.status();
    if !st.is_success() {
        return Err((false, format!("Plex a répondu {st}")));
    }
    let bytes = r.bytes().await.map_err(|e| (true, err(e)))?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn hsl(r: f32, g: f32, b: f32) -> (f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let s = if max == min { 0.0 } else { (max - min) / (1.0 - (2.0 * l - 1.0).abs()).max(1e-4) };
    (s.min(1.0), l)
}

/// Renvoie deux couleurs dominantes (et « vivantes ») d'une image, en hex.
pub async fn palette(http: &Client, url: &str) -> Result<Vec<String>, String> {
    let bytes = http
        .get(url)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(err)?
        .error_for_status()
        .map_err(err)?
        .bytes()
        .await
        .map_err(err)?;
    palette_of(&bytes)
}

/// Couleurs dominantes d'une image déjà téléchargée (pochettes Subsonic, lues par le proxy).
pub fn palette_of(bytes: &[u8]) -> Result<Vec<String>, String> {
    let img = image::load_from_memory(bytes).map_err(err)?.thumbnail(48, 48).to_rgb8();

    let mut bins: HashMap<u16, (u32, u32, u32, u32)> = HashMap::new();
    for p in img.pixels() {
        let [r, g, b] = p.0;
        let key = ((r as u16 >> 4) << 8) | ((g as u16 >> 4) << 4) | (b as u16 >> 4);
        let e = bins.entry(key).or_default();
        e.0 += r as u32;
        e.1 += g as u32;
        e.2 += b as u32;
        e.3 += 1;
    }
    let mut scored: Vec<([u8; 3], f32)> = bins
        .values()
        .map(|&(r, g, b, n)| {
            let c = [(r / n) as u8, (g / n) as u8, (b / n) as u8];
            let (s, l) = hsl(c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
            let lw = if !(0.1..=0.92).contains(&l) { 0.08 } else { 1.0 };
            (c, n as f32 * (0.12 + s) * lw)
        })
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    let first = scored.first().map(|x| x.0).unwrap_or([120, 100, 255]);
    let dist = |a: [u8; 3], b: [u8; 3]| {
        let d = |i: usize| (a[i] as f32 - b[i] as f32).powi(2);
        (d(0) + d(1) + d(2)).sqrt()
    };
    let second = scored
        .iter()
        .map(|x| x.0)
        .find(|c| dist(*c, first) > 70.0)
        .unwrap_or(first);
    let hex = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    Ok(vec![hex(first), hex(second)])
}

//! Préchargement des prochains titres et hors ligne : téléchargements vers le magasin sur disque
//! (disk.rs), servis ensuite par le protocole `plexstream` avant tout appel au réseau.
//!
//! - Préchargement : dossier de cache, plafonné, vidé de lui-même (les moins récemment lus d'abord).
//! - Hors ligne : dossier de données, plafond réglable, jamais vidé tout seul.
//! Les fichiers portent une empreinte pour nom ; aucun jeton n'est écrit sur disque, et les
//! erreurs rendues à la page ne contiennent pas d'adresse.

use crate::disk::{self, Entry, Store};
use crate::{multi, stream, subsonic, App};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

/// Préchargement : 1 Go au plus.
const PRELOAD_CAP: u64 = 1024 * 1024 * 1024;
/// Hors ligne : 20 Go par défaut.
const OFFLINE_CAP: u64 = 20 * 1024 * 1024 * 1024;
const GB: u64 = 1024 * 1024 * 1024;

/// Échec d'un téléchargement. `Space` : plafond atteint ou disque plein ; la file se met en
/// pause avec ce message, rien n'est effacé.
enum Fail {
    Space(String),
    Other(String),
}
impl From<String> for Fail {
    fn from(s: String) -> Self {
        Fail::Other(s)
    }
}
impl From<&str> for Fail {
    fn from(s: &str) -> Self {
        Fail::Other(s.to_string())
    }
}

/// Place pour `need` octets ? Sinon le message de pause : plafond du hors ligne, puis disque.
fn space_check(need: u64, room: u64, free: Option<u64>) -> Result<(), String> {
    use crate::rules::Full;
    crate::rules::space_check(need, room, free).map_err(|full| match full {
        Full::Cap => "Plafond du hors ligne atteint. Augmentez le plafond ou supprimez des téléchargements, puis reprenez.".into(),
        Full::Disk => "Disque presque plein. Libérez de l'espace, puis reprenez les téléchargements.".into(),
    })
}

pub struct Media {
    pub preload: Arc<Store>,
    pub offline: Arc<Store>,
    dir: PathBuf,
    queue: Mutex<VecDeque<Job>>,
    busy: AtomicBool,
    /// Élément en cours : (nom, octets reçus, taille annoncée).
    current: Mutex<Option<(String, u64, u64)>>,
    /// File en pause (plafond atteint, disque plein) : le message à montrer.
    paused: Mutex<Option<String>>,
}

/// Ce que la page demande : un fichier audio (`prefix` + `key`, comme dans l'adresse du flux) ou
/// une vidéo (`video` : type et référence).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Want {
    /// "" (serveur maison), "{machineId}/" ou "ss/{source}/".
    pub prefix: String,
    /// Clé du fichier (Plex : `/library/parts/…` ; Subsonic : identifiant du titre).
    pub key: String,
    /// "track", "movie" ou "episode".
    pub kind: String,
    pub title: String,
    pub sub: String,
    pub group: String,
    /// Vidéo : référence du titre (`p~…`, `g~…`).
    pub video: String,
    pub meta: Value,
    /// Préchargement en qualité plafonnée : identifiant du titre (`rk` de l'adresse du flux converti)…
    pub rk: String,
    /// … et débit demandé en kbit/s. 0 : fichier d'origine.
    pub br: u32,
}

/// Taille maximale d'un fichier de sous-titres téléchargé.
const SUB_MAX: usize = 8 * 1024 * 1024;

#[derive(Clone)]
struct Job {
    want: Want,
    pinned: bool,
    name: String,
}

/// (serveur, clé, variante) d'une adresse de flux : la même dérivation sert à écrire et à relire.
pub fn disk_key(path: &str, query: &[(String, String)], home: &str) -> Option<(String, String, String)> {
    let q = |k: &str| query.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).filter(|v| !v.is_empty());
    let path = path.trim_start_matches('/');
    let (server, route) = match path.strip_prefix("ss/") {
        Some(rest) => {
            let (id, route) = rest.split_once('/')?;
            (format!("ss:{id}"), route)
        }
        None => match path.split_once('/') {
            Some((id, route)) if !id.is_empty() => (id.to_string(), route),
            _ => (home.to_string(), path),
        },
    };
    if server.is_empty() || server == "ss:" {
        return None;
    }
    match route {
        "part" => Some((server, q("key")?, "raw".into())),
        "transcode" => Some((server, format!("rk:{}", q("rk")?), q("br").unwrap_or_else(|| "320".into()))),
        _ => None,
    }
}

/// Source d'une vidéo téléchargée, pour la retrouver quand cette source est retirée.
fn video_server(r: &str) -> String {
    match crate::vlib::Ref::parse(r) {
        Some(crate::vlib::Ref::Plex { machine, .. }) => machine,
        Some(crate::vlib::Ref::Greg { source, .. }) => format!("greg:{source}"),
        None => "video".into(),
    }
}

fn video_name(r: &str) -> String {
    disk::name("video", r, "raw")
}

impl Media {
    pub fn new(cache_dir: PathBuf, data_dir: PathBuf) -> Self {
        let dir = data_dir.join("offline");
        let cap = std::fs::read_to_string(dir.join("cap.txt")).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(OFFLINE_CAP);
        Self {
            preload: Arc::new(Store::open(&cache_dir.join("preload"), PRELOAD_CAP, true)),
            offline: Arc::new(Store::open(&dir, cap, false)),
            // Téléchargements demandés et pas finis : repris au lancement.
            queue: Mutex::new(std::fs::read(dir.join("queue.json")).ok().and_then(|b| serde_json::from_slice::<Vec<(String, Want)>>(&b).ok()).unwrap_or_default().into_iter().map(|(name, want)| Job { want, pinned: true, name }).collect()),
            dir,
            busy: AtomicBool::new(false),
            current: Mutex::new(None),
            paused: Mutex::new(None),
        }
    }

    /// Garde sur disque la file des téléchargements demandés (ni adresse ni jeton).
    fn save_queue(&self, running: Option<&Job>) {
        let q = self.queue.lock().unwrap();
        let all: Vec<(&String, &Want)> = running.into_iter().chain(q.iter()).filter(|j| j.pinned).map(|j| (&j.name, &j.want)).collect();
        let _ = std::fs::write(self.dir.join("queue.json"), serde_json::to_vec(&all).unwrap_or_default());
    }

    /// Fichier sur disque d'une adresse de flux, s'il y est (hors ligne d'abord).
    pub fn lookup(&self, path: &str, query: &[(String, String)], home: &str) -> Option<(PathBuf, Entry)> {
        let (server, key, variant) = disk_key(path, query, home)?;
        let name = disk::name(&server, &key, &variant);
        self.offline.find(&name).or_else(|| self.preload.find(&name))
    }

    /// Fichier hors ligne d'une vidéo, s'il y est.
    pub fn video(&self, r: &str) -> Option<(PathBuf, Entry)> {
        self.offline.find(&video_name(r))
    }

    /// Journal des états de lecture à envoyer au retour du réseau (aucun secret).
    fn journal_path(&self) -> PathBuf {
        self.dir.join("pending.json")
    }
    fn journal_read(&self) -> Vec<Value> {
        std::fs::read(self.journal_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn journal_len(&self) -> usize {
        self.journal_read().len()
    }
    /// Ajoute un état ; un état plus ancien du même titre est remplacé.
    pub fn journal_push(&self, item: Value) {
        let _g = self.current.lock().unwrap();
        let mut all = self.journal_read();
        all.retain(|x| x["ref"] != item["ref"] || x["kind"] != item["kind"]);
        all.push(item);
        let _ = std::fs::write(self.journal_path(), serde_json::to_vec(&all).unwrap_or_default());
    }
    /// Vide le journal et rend ce qu'il contenait.
    pub fn journal_take(&self) -> Vec<Value> {
        let _g = self.current.lock().unwrap();
        let all = self.journal_read();
        let _ = std::fs::remove_file(self.journal_path());
        all
    }

    fn status(&self) -> Value {
        let cur = self.current.lock().unwrap().clone();
        let queue: Vec<Value> = self.queue.lock().unwrap().iter().filter(|j| j.pinned).map(|j| json!({ "name": j.name, "title": j.want.title, "sub": j.want.sub, "kind": j.want.kind, "group": j.want.group })).collect();
        json!({
            "items": self.offline.list(),
            "used": self.offline.usage(),
            "cap": self.offline.cap(),
            "preload": self.preload.usage(),
            "queue": queue,
            "paused": *self.paused.lock().unwrap(),
            "current": cur.map(|(name, got, total)| json!({ "name": name, "got": got, "total": total })),
        })
    }
}

fn name_of(w: &Want, home: &str) -> Option<String> {
    if !w.video.is_empty() {
        return Some(video_name(&w.video));
    }
    let (server, key, variant) = want_key(w, home)?;
    Some(disk::name(&server, &key, &variant))
}

/// (serveur, clé, variante) d'un fichier audio demandé : le fichier d'origine, ou le flux converti au
/// débit demandé (même dérivation que l'adresse que la page lira, voir `disk_key`).
fn want_key(w: &Want, home: &str) -> Option<(String, String, String)> {
    if w.br > 0 && !w.rk.is_empty() {
        return disk_key(&format!("{}transcode", w.prefix), &[("rk".into(), w.rk.clone()), ("br".into(), w.br.to_string())], home);
    }
    disk_key(&format!("{}part", w.prefix), &[("key".into(), w.key.clone())], home)
}

fn enqueue(handle: &AppHandle, wants: Vec<Want>, pinned: bool) -> usize {
    let (app, media) = (handle.state::<App>(), handle.state::<Media>());
    let home = app.snapshot().server.map(|s| s.machine_id).unwrap_or_default();
    let mut added = 0;
    {
        let mut q = media.queue.lock().unwrap();
        for w in wants {
            let Some(name) = name_of(&w, &home) else { continue };
            // Déjà là (hors ligne, ou préchargé quand on ne fait que précharger), ou déjà demandé.
            if media.offline.has(&name) || (!pinned && media.preload.has(&name)) || q.iter().any(|j| j.name == name && (j.pinned || !pinned)) {
                continue;
            }
            let job = Job { want: w, pinned, name };
            // Un téléchargement demandé passe devant le préchargement.
            if pinned {
                let at = q.iter().position(|j| !j.pinned).unwrap_or(q.len());
                q.insert(at, job);
            } else {
                q.push_back(job);
            }
            added += 1;
        }
    }
    media.save_queue(None);
    pump(handle);
    added
}

/// Lance la file si elle ne tourne pas : un fichier à la fois.
pub fn pump(handle: &AppHandle) {
    let media = handle.state::<Media>();
    if media.busy.swap(true, Ordering::SeqCst) {
        return;
    }
    let handle = handle.clone();
    tauri::async_runtime::spawn(async move {
        let media = handle.state::<Media>();
        loop {
            // En pause : seuls les préchargements continuent.
            let job = {
                let mut q = media.queue.lock().unwrap();
                match media.paused.lock().unwrap().is_some() {
                    true => q.iter().position(|j| !j.pinned).and_then(|i| q.remove(i)),
                    false => q.pop_front(),
                }
            };
            let Some(job) = job else { break };
            *media.current.lock().unwrap() = Some((job.name.clone(), 0, 0));
            if job.pinned {
                media.save_queue(Some(&job));
            }
            let res = fetch(&handle, &job).await;
            *media.current.lock().unwrap() = None;
            if !job.pinned {
                continue;
            }
            match res {
                Err(Fail::Space(message)) => {
                    // Pas de place : l'élément reste en tête de file, rien n'est effacé.
                    media.queue.lock().unwrap().push_front(job);
                    *media.paused.lock().unwrap() = Some(message.clone());
                    media.save_queue(None);
                    let _ = handle.emit("onde://offline", json!({ "type": "paused", "message": message }));
                }
                res => {
                    media.save_queue(None);
                    let error = match res {
                        Err(Fail::Other(e)) => Some(e),
                        _ => None,
                    };
                    let _ = handle.emit("onde://offline", json!({ "type": if error.is_none() { "done" } else { "error" }, "name": job.name, "title": job.want.title, "error": error }));
                }
            }
        }
        media.busy.store(false, Ordering::SeqCst);
    });
}

/// Télécharge un élément vers son magasin. Les erreurs ne portent pas d'adresse.
async fn fetch(handle: &AppHandle, job: &Job) -> Result<(), Fail> {
    let (app, media) = (handle.state::<App>(), handle.state::<Media>());
    let store = if job.pinned { media.offline.clone() } else { media.preload.clone() };
    let w = &job.want;
    // Déjà préchargé : le fichier passe tel quel au hors ligne.
    if job.pinned {
        if let Some((path, e)) = media.preload.find(&job.name) {
            if std::fs::copy(&path, store.temp(&job.name)).is_ok() {
                store.commit(Entry { kind: w.kind.clone(), title: w.title.clone(), sub: w.sub.clone(), group: w.group.clone(), meta: w.meta.clone(), ..e })?;
                return Ok(());
            }
        }
    }
    // Préchargement en qualité plafonnée : le flux converti, rangé sous la variante que la page demandera.
    if !job.pinned && w.video.is_empty() && w.br > 0 && !w.rk.is_empty() {
        let br = w.br.clamp(64, 320);
        let home = app.snapshot().server.map(|s| s.machine_id).unwrap_or_default();
        let (server, key, variant) = want_key(w, &home).ok_or("Titre invalide.")?;
        let bytes = if let Some(rest) = w.prefix.strip_prefix("ss/") {
            let conn = subsonic::conn(&app, rest.trim_end_matches('/')).await?;
            stream::fetch_subsonic(app.http.clone(), conn, w.rk.clone(), br).await?
        } else {
            if !w.rk.chars().all(|c| c.is_ascii_digit()) {
                return Err("Titre invalide.".into());
            }
            let c = app.snapshot();
            let srv = match w.prefix.trim_end_matches('/') {
                "" => c.server.clone().ok_or_else(|| "Aucun serveur sélectionné.".to_string())?,
                id => multi::resolve(&app, id).await?,
            };
            stream::transcoded(app.http.clone(), c.client_id.clone(), srv, w.rk.clone(), br).await?
        };
        let tmp = store.temp(&job.name);
        std::fs::write(&tmp, bytes.as_slice()).map_err(|e| e.to_string())?;
        store.commit(Entry { name: job.name.clone(), server, key, variant, kind: w.kind.clone(), title: w.title.clone(), ctype: "audio/mpeg".into(), ..Default::default() })?;
        return Ok(());
    }
    let mut subs = Vec::new();
    let (rb, server, key, mut meta) = if !w.video.is_empty() {
        let (url, info, s) = crate::video::offline_source(handle, &w.kind, &w.video).await?;
        subs = s;
        (app.http.get(url), video_server(&w.video), w.video.clone(), info)
    } else if let Some(rest) = w.prefix.strip_prefix("ss/") {
        let id = rest.trim_end_matches('/');
        let conn = subsonic::conn(&app, id).await?;
        (app.http.get(subsonic::stream_url(&conn, &w.key, None)?), format!("ss:{id}"), w.key.clone(), w.meta.clone())
    } else {
        if !w.key.starts_with("/library/parts/") || w.key.contains("..") {
            return Err("Clé de fichier invalide.".into());
        }
        let c = app.snapshot();
        let server = match w.prefix.trim_end_matches('/') {
            "" => c.server.clone().ok_or_else(|| "Aucun serveur sélectionné.".to_string())?,
            id => multi::resolve(&app, id).await?,
        };
        (stream::upstream(&app.http, &c.client_id, &server, &format!("{}{}", server.uri, w.key)), server.machine_id.clone(), w.key.clone(), w.meta.clone())
    };
    let clean = |e: reqwest::Error| format!("Téléchargement impossible : {}", e.without_url());
    let mut r = rb.timeout(Duration::from_secs(6 * 3600)).send().await.map_err(clean)?;
    if !r.status().is_success() {
        return Err(format!("Le serveur a répondu {}.", r.status().as_u16()).into());
    }
    let ctype = r.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if ctype.contains("json") || ctype.contains("xml") {
        return Err("Le serveur a refusé le fichier.".into());
    }
    let total = r.content_length().unwrap_or(0);
    // Place vérifiée avant de commencer : plafond du hors ligne, puis espace libre du disque.
    let free = || fs4::available_space(&media.dir).ok();
    if job.pinned {
        space_check(total, store.room(), free()).map_err(Fail::Space)?;
    }
    // Fichier temporaire, taille vérifiée, puis renommage (disk.rs) : jamais de fichier à moitié écrit.
    let tmp = store.temp(&job.name);
    let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    let mut checked = 0u64;
    let (mut got, mut told) = (0u64, 0u64);
    loop {
        match r.chunk().await {
            Ok(Some(b)) => {
                if let Err(e) = f.write_all(&b) {
                    drop(f);
                    let _ = std::fs::remove_file(&tmp);
                    return Err(match e.kind() {
                        std::io::ErrorKind::StorageFull if job.pinned => Fail::Space("Disque plein. Libérez de l'espace, puis reprenez les téléchargements.".into()),
                        _ => Fail::Other(e.to_string()),
                    });
                }
                got += b.len() as u64;
                // Taille non annoncée par le serveur : la place est revérifiée en cours de route.
                if job.pinned && total == 0 && got - checked > 32 * 1024 * 1024 {
                    checked = got;
                    if let Err(m) = space_check(got, store.room(), free().map(|f| f.saturating_add(got))) {
                        drop(f);
                        let _ = std::fs::remove_file(&tmp);
                        return Err(Fail::Space(m));
                    }
                }
                *media.current.lock().unwrap() = Some((job.name.clone(), got, total));
                if job.pinned && got - told > 4 * 1024 * 1024 {
                    told = got;
                    let _ = handle.emit("onde://offline", json!({ "type": "progress", "name": job.name, "got": got, "total": total }));
                }
            }
            Ok(None) => break,
            Err(e) => {
                drop(f);
                let _ = std::fs::remove_file(&tmp);
                return Err(clean(e).into());
            }
        }
    }
    drop(f);
    if total > 0 && got != total {
        let _ = std::fs::remove_file(&tmp);
        return Err("Téléchargement incomplet.".into());
    }
    if let Some(o) = meta.as_object_mut() {
        o.remove("url");
    }
    // Sous-titres en fichiers séparés : téléchargés à côté de la vidéo (au mieux : un échec n'annule rien).
    // Leur adresse n'est pas gardée, seulement leur rang, leur titre et leur langue.
    if !subs.is_empty() && meta.is_object() {
        let mut kept = Vec::new();
        for (i, s) in subs.iter().take(disk::SIDE_MAX).enumerate() {
            let Ok(r) = app.http.get(&s.url).timeout(Duration::from_secs(60)).send().await else { continue };
            if !r.status().is_success() {
                continue;
            }
            let Ok(b) = r.bytes().await else { continue };
            if b.is_empty() || b.len() > SUB_MAX {
                continue;
            }
            if std::fs::write(store.side(&job.name, i), &b).is_ok() {
                kept.push(json!({ "i": i, "title": s.title, "lang": s.lang }));
            }
        }
        meta["subs"] = json!(kept);
    }
    store.commit(Entry { name: job.name.clone(), server, key, variant: "raw".into(), kind: w.kind.clone(), title: w.title.clone(), sub: w.sub.clone(), group: w.group.clone(), ctype, meta, ..Default::default() })?;
    Ok(())
}

/// Précharge sur disque les prochains titres de la file : le fichier d'origine, ou le flux converti
/// quand la qualité est plafonnée (`br`), pour que le fichier préchargé soit celui qui sera lu.
#[tauri::command]
pub fn media_preload(items: Vec<Want>, handle: AppHandle) -> usize {
    let items: Vec<Want> = items.into_iter().filter(|w| w.video.is_empty()).take(5).collect();
    enqueue(&handle, items, false)
}

/// Télécharge pour le hors ligne. Rend le nombre d'éléments ajoutés à la file.
#[tauri::command]
pub fn offline_add(items: Vec<Want>, handle: AppHandle) -> usize {
    // Le hors ligne garde toujours le fichier d'origine.
    let items = items.into_iter().map(|w| Want { rk: String::new(), br: 0, ..w }).collect();
    enqueue(&handle, items, true)
}

#[tauri::command]
pub fn offline_status(media: State<Media>) -> Value {
    media.status()
}

/// Supprime des éléments hors ligne : par nom, par groupe, par source (`servers` : identifiant
/// de serveur Plex, « ss:… », « greg:… ») ou tout (`all`). Vide aussi la file. De la place est
/// rendue : la file reprend.
#[tauri::command]
pub fn offline_remove(names: Option<Vec<String>>, group: Option<String>, servers: Option<Vec<String>>, all: Option<bool>, media: State<Media>, handle: AppHandle) -> Value {
    let (names, group, servers, all) = (names.unwrap_or_default(), group.unwrap_or_default(), servers.unwrap_or_default(), all.unwrap_or(false));
    let hit = |name: &str, g: &str, server: &str| all || names.iter().any(|n| n == name) || (!group.is_empty() && g == group) || servers.iter().any(|s| !s.is_empty() && s == server);
    let home = handle.state::<App>().snapshot().server.map(|s| s.machine_id).unwrap_or_default();
    media.queue.lock().unwrap().retain(|j| !(j.pinned && hit(&j.name, &j.want.group, &want_server(&j.want, &home))));
    media.offline.remove(|e| hit(&e.name, &e.group, &e.server));
    resume(&media, &handle);
    media.status()
}

/// Reprend une file en pause.
fn resume(media: &Media, handle: &AppHandle) {
    *media.paused.lock().unwrap() = None;
    media.save_queue(None);
    pump(handle);
}

#[tauri::command]
pub fn offline_resume(media: State<Media>, handle: AppHandle) -> Value {
    resume(&media, &handle);
    media.status()
}

/// Plafond du hors ligne, en Go (1 à 2000).
#[tauri::command]
pub fn offline_set_cap(gb: u64, media: State<Media>, handle: AppHandle) -> Value {
    let cap = gb.clamp(1, 2000) * GB;
    media.offline.set_cap(cap);
    let _ = std::fs::write(media.dir.join("cap.txt"), cap.to_string());
    resume(&media, &handle);
    media.status()
}

/// Source d'un élément demandé, comme elle sera écrite dans le magasin.
fn want_server(w: &Want, home: &str) -> String {
    if !w.video.is_empty() {
        return video_server(&w.video);
    }
    disk_key(&format!("{}part", w.prefix), &[("key".into(), w.key.clone())], home).map(|k| k.0).unwrap_or_default()
}

/// Vide le préchargement (réglages › « Vider les caches »).
pub fn clear_preload(media: &Media) {
    media.queue.lock().unwrap().retain(|j| j.pinned);
    media.preload.remove(|_| true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precharge_plafonne_range_sous_la_variante_que_la_page_lira() {
        // La page lira « {préfixe}transcode?rk=…&br=… » : le préchargement doit écrire sous le même nom.
        let w = Want { prefix: "srv-b/".into(), key: "/library/parts/7/file.flac".into(), rk: "1234".into(), br: 192, ..Default::default() };
        let lu = disk_key("srv-b/transcode", &[("rk".into(), "1234".into()), ("br".into(), "192".into())], "maison").unwrap();
        assert_eq!(want_key(&w, "maison").unwrap(), lu);
        assert_eq!(lu, ("srv-b".to_string(), "rk:1234".to_string(), "192".to_string()));
        // Sans plafond : le fichier d'origine, comme avant.
        let brut = Want { br: 0, ..w.clone() };
        assert_eq!(want_key(&brut, "maison").unwrap().2, "raw");
        assert_ne!(name_of(&w, "maison"), name_of(&brut, "maison"));
        // Source Subsonic.
        let s = Want { prefix: "ss/abc/".into(), key: "t9".into(), rk: "t9".into(), br: 128, ..Default::default() };
        assert_eq!(want_key(&s, "maison").unwrap(), ("ss:abc".to_string(), "rk:t9".to_string(), "128".to_string()));
    }

    fn q(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn pause_au_plafond_ou_disque_plein() {
        let go = 1024 * 1024 * 1024;
        assert!(space_check(go, 2 * go, Some(10 * go)).is_ok());
        assert!(space_check(go, 2 * go, None).is_ok());
        assert!(space_check(3 * go, 2 * go, Some(10 * go)).unwrap_err().contains("Plafond"));
        // Le disque garde une marge libre.
        assert!(space_check(go, 2 * go, Some(go + 1)).unwrap_err().contains("Disque"));
        assert_eq!(video_server("p~abc123~812"), "abc123");
        assert_eq!(want_server(&Want { prefix: "ss/src1/".into(), key: "tr-9".into(), ..Default::default() }, "maison"), "ss:src1");
        assert_eq!(want_server(&Want { key: "/library/parts/1/f.flac".into(), ..Default::default() }, "maison"), "maison");
    }

    #[test]
    fn cle_disque_d_une_adresse_de_flux() {
        let part = q(&[("key", "/library/parts/7/1/file.flac")]);
        assert_eq!(disk_key("/part", &part, "maison"), Some(("maison".into(), "/library/parts/7/1/file.flac".into(), "raw".into())));
        assert_eq!(disk_key("/abc123/part", &part, "maison").unwrap().0, "abc123");
        assert_eq!(disk_key("/ss/src1/part", &q(&[("key", "tr-9")]), "maison"), Some(("ss:src1".into(), "tr-9".into(), "raw".into())));
        assert_eq!(disk_key("/transcode", &q(&[("rk", "42"), ("br", "192")]), "maison"), Some(("maison".into(), "rk:42".into(), "192".into())));
        // Images, routes inconnues, clé absente, serveur inconnu : rien sur disque.
        assert_eq!(disk_key("/img", &q(&[("url", "/x")]), "maison"), None);
        assert_eq!(disk_key("/part", &[], "maison"), None);
        assert_eq!(disk_key("/part", &part, ""), None);
    }

    #[test]
    fn la_meme_cle_sert_a_ecrire_et_a_relire() {
        let w = Want { prefix: "abc123/".into(), key: "/library/parts/7/1/file.flac".into(), ..Default::default() };
        let (s, k, v) = disk_key("/abc123/part", &q(&[("key", &w.key)]), "maison").unwrap();
        assert_eq!(name_of(&w, "maison"), Some(disk::name(&s, &k, &v)));
        let home = Want { prefix: String::new(), ..w.clone() };
        assert_ne!(name_of(&home, "maison"), name_of(&w, "maison"));
        let video = Want { video: "p~abc123~812".into(), ..Default::default() };
        assert_eq!(name_of(&video, "maison"), Some(video_name("p~abc123~812")));
    }
}

//! Hors ligne : titres, films et épisodes gardés sur l'iPhone jusqu'à leur suppression. La liste
//! est dans offline.json ; chaque élément a son dossier `offline/<empreinte>/`, sans titre ni jeton
//! dans les noms.
//!
//! Trois moyens, dans cet ordre :
//! 1. un fichier qu'AVPlayer sait lire est pris tel quel ;
//! 2. sinon la file de téléchargement de Plex (`/downloadQueue`, PMS 1.41.9 et plus) le convertit
//!    en un seul MP4, image copiée si possible ; comme le premier, il est téléchargé par iOS, app
//!    fermée comprise ;
//! 3. si le serveur n'a pas cette file ou la refuse : flux HLS dont les segments sont téléchargés
//!    ici, app ouverte, et la liste de lecture réécrite avec des noms locaux.

use crate::model::*;
use crate::{is_plex, on_rt, plex, store, CoreError, Inner, LarsenCore, Res};
use crate::util::{arr, f, n, s};
use larsen_index::rules::{cap_for, room, space_check, Full};
use reqwest::{Client, Method};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

const PLAYLIST: &str = "index.m3u8";
/// Un segment réencodé peut se faire attendre.
const SEGMENT_TIMEOUT: Duration = Duration::from_secs(90);
const STOPPED: &str = "Téléchargement interrompu.";

/// Dossier d'un élément : empreinte de son identifiant.
fn key_of(uid: &str) -> String {
    format!("{:x}", md5::compute(uid))
}

/// Place pour `next` octets (0 : taille inconnue) ? Sinon, ce qui manque. `cap` 0 : aucun plafond.
#[uniffi::export]
pub fn offline_space(used: u64, next: u64, cap: u64, free: Option<u64>) -> Option<OfflineFull> {
    space_check(next, room(used, cap), free).err().map(|e| match e {
        Full::Cap => OfflineFull::Cap,
        Full::Disk => OfflineFull::Disk,
    })
}

/// État d'un élément de la file du serveur (GET /downloadQueue/{q}/items/{i}).
fn conversion(v: &Value) -> OfflineConversion {
    let Some(i) = arr(&v["MediaContainer"], "DownloadQueueItem").first() else { return OfflineConversion::Failed };
    match s(i, "status").as_str() {
        "available" => OfflineConversion::Ready,
        "deciding" | "waiting" | "processing" => OfflineConversion::Running { progress: (f(&i["TranscodeSession"], "progress") / 100.0).clamp(0.0, 1.0) },
        _ => OfflineConversion::Failed,
    }
}

/// Le fichier d'origine convient-il hors ligne ? Lisible par AVPlayer, sous le plafond de débit, et
/// sans sous-titres à incruster.
pub fn original_ok(v: &VideoVersion, t: &VideoTracks, max_kbps: u32) -> bool {
    v.native && !v.part_key.is_empty() && t.subtitle.unwrap_or(0) == 0 && cap_for(max_kbps, v.bitrate.into()).is_none()
}

/// Taille approchée du téléchargement, en octets (0 : inconnue).
fn estimate(v: &VideoVersion, max_kbps: u32) -> u64 {
    cap_for(max_kbps, v.bitrate.into()).map_or(v.size, |(kbps, _)| v.copy.duration_ms / 8 * kbps as u64)
}

/// Liste de lecture d'un flux, réécrite avec des noms locaux.
#[derive(Debug, PartialEq)]
struct Localized {
    text: String,
    /// (adresse du serveur, nom local)
    files: Vec<(String, String)>,
    complete: bool,
}

/// Première variante d'une liste principale ; None si c'est déjà la liste des segments.
pub(crate) fn variant(text: &str) -> Result<Option<&str>, String> {
    let mut lines = text.lines().map(str::trim);
    if text.contains("#EXT-X-MEDIA:") && text.lines().any(|l| l.starts_with("#EXT-X-MEDIA:") && l.contains("TYPE=AUDIO") && l.contains("URI=")) {
        return Err("Le son de cette vidéo est servi à part : impossible de la garder hors ligne.".into());
    }
    if !lines.any(|l| l.starts_with("#EXT-X-STREAM-INF")) {
        return Ok(None);
    }
    lines.find(|l| !l.is_empty() && !l.starts_with('#')).map(Some).ok_or_else(|| "Flux vide.".into())
}

fn localize(text: &str) -> Result<Localized, String> {
    if !text.trim_start().starts_with("#EXTM3U") {
        return Err("Réponse inattendue du serveur.".into());
    }
    let mut out = Localized { text: String::new(), files: Vec::new(), complete: false };
    let mut maps: HashMap<String, String> = HashMap::new();
    let ext = |uri: &str, default: &str| -> String {
        let path = uri.split(['?', '#']).next().unwrap_or("");
        let e = path.rsplit('/').next().and_then(|n| n.rsplit_once('.')).map_or("", |(_, e)| e);
        if matches!(e, "ts" | "m4s" | "mp4" | "aac") { e.into() } else { default.into() }
    };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with("#EXT-X-KEY") && !line.contains("METHOD=NONE") {
            return Err("Flux chiffré : impossible de le garder hors ligne.".into());
        }
        if line.starts_with("#EXT-X-BYTERANGE") {
            return Err("Format de flux non pris en charge hors ligne.".into());
        }
        if line == "#EXT-X-ENDLIST" {
            out.complete = true;
        } else if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            let uri = rest.split_once("URI=\"").and_then(|(_, r)| r.split_once('"')).map(|(u, _)| u).ok_or("Liste de lecture illisible.")?;
            let n = maps.len();
            let name = maps.entry(uri.to_string()).or_insert_with(|| {
                let name = format!("i{n}.{}", ext(uri, "mp4"));
                out.files.push((uri.to_string(), name.clone()));
                name
            });
            out.text.push_str(&format!("#EXT-X-MAP:URI=\"{name}\"\n"));
        } else if line.starts_with('#') {
            // EVENT deviendrait faux une fois le flux complet.
            if !line.starts_with("#EXT-X-PLAYLIST-TYPE") {
                out.text.push_str(line);
                out.text.push('\n');
            }
        } else {
            let name = format!("s{:05}.{}", out.files.len(), ext(line, if maps.is_empty() { "ts" } else { "m4s" }));
            out.text.push_str(&name);
            out.text.push('\n');
            out.files.push((line.to_string(), name));
        }
    }
    Ok(out)
}

pub(crate) async fn get(http: &Client, url: &reqwest::Url, headers: &HashMap<String, String>) -> Result<Vec<u8>, String> {
    let mut r = http.get(url.clone()).timeout(SEGMENT_TIMEOUT);
    for (k, v) in headers {
        r = r.header(k, v);
    }
    // Sans l'adresse dans le message : elle peut porter un jeton.
    let r = r.send().await.map_err(|e| format!("Serveur injoignable : {}", e.without_url()))?;
    if !r.status().is_success() {
        return Err(format!("Le serveur a répondu {}.", r.status().as_u16()));
    }
    r.bytes().await.map(|b| b.to_vec()).map_err(|e| format!("Téléchargement coupé : {}", e.without_url()))
}

fn text_of(b: Vec<u8>) -> Result<String, String> {
    String::from_utf8(b).map_err(|_| "Réponse inattendue du serveur.".into())
}

/// Télécharge un flux HLS complet dans `dir` ; rend la place prise. Les segments déjà là sont
/// gardés si la liste est la même qu'à l'essai précédent.
async fn fetch_hls(http: &Client, url: &str, headers: &HashMap<String, String>, dir: &Path, go: impl Fn() -> bool, progress: impl Fn(u64, u64, u64)) -> Result<u64, String> {
    let io = |e: std::io::Error| format!("Écriture impossible : {e}");
    let mut url = reqwest::Url::parse(url).map_err(|e| e.to_string())?;
    let mut text = text_of(get(http, &url, headers).await?)?;
    if let Some(v) = variant(&text)? {
        url = url.join(v).map_err(|e| e.to_string())?;
        text = text_of(get(http, &url, headers).await?)?;
    }
    let mut list = localize(&text)?;
    let plan = dir.join("plan.m3u8");
    let same = std::fs::read_to_string(&plan).is_ok_and(|old| !old.is_empty() && list.text.starts_with(&old));
    if !same {
        let _ = std::fs::remove_dir_all(dir);
    }
    std::fs::create_dir_all(dir).map_err(io)?;
    std::fs::write(&plan, &list.text).map_err(io)?;
    let (mut done, mut bytes) = (0usize, 0u64);
    loop {
        while done < list.files.len() {
            let (remote, name) = &list.files[done];
            let file = dir.join(name);
            let size = match std::fs::metadata(&file) {
                Ok(m) => m.len(),
                Err(_) => {
                    let u = url.join(remote).map_err(|e| e.to_string())?;
                    let mut tries = 0;
                    let data = loop {
                        if !go() {
                            return Err(STOPPED.into());
                        }
                        match get(http, &u, headers).await {
                            Ok(b) if !b.is_empty() => break b,
                            r => {
                                tries += 1;
                                if tries >= 5 {
                                    return Err(r.err().unwrap_or_else(|| "Segment vide.".into()));
                                }
                                tokio::time::sleep(Duration::from_millis(500 * tries)).await;
                            }
                        }
                    };
                    let part = dir.join("part");
                    std::fs::write(&part, &data).map_err(io)?;
                    std::fs::rename(&part, &file).map_err(io)?;
                    data.len() as u64
                }
            };
            done += 1;
            bytes += size;
            progress(done as u64, list.files.len() as u64, bytes);
        }
        if list.complete {
            break;
        }
        // Conversion en cours : la liste s'allonge.
        if !go() {
            return Err(STOPPED.into());
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let next = localize(&text_of(get(http, &url, headers).await?)?)?;
        if !next.text.starts_with(&list.text) {
            return Err("Le serveur a recommencé la conversion.".into());
        }
        list = next;
        std::fs::write(&plan, &list.text).map_err(io)?;
    }
    if list.files.is_empty() {
        return Err("Flux vide.".into());
    }
    std::fs::write(dir.join(PLAYLIST), format!("{}#EXT-X-ENDLIST\n", list.text)).map_err(io)?;
    let _ = std::fs::remove_file(&plan);
    Ok(bytes)
}

impl OfflineEntry {
    fn has(&self, uid: &str) -> bool {
        self.track.as_ref().is_some_and(|t| t.uid == uid) || self.video.as_ref().is_some_and(|v| v.copies.iter().any(|c| c.uid == uid))
    }
}

/// Ajoute un élément, ou le rattache à un groupe de plus s'il est déjà là. Vrai s'il est nouveau.
fn add(list: &mut Vec<OfflineEntry>, track: Option<Track>, video: Option<VideoEntry>, group: Option<OfflineGroup>) -> bool {
    let uids: Vec<String> = track.iter().map(|t| t.uid.clone()).chain(video.iter().flat_map(|v| v.copies.iter().map(|c| c.uid.clone()))).collect();
    let Some(first) = uids.first() else { return false };
    if let Some(e) = list.iter_mut().find(|e| uids.iter().any(|u| e.has(u))) {
        match group {
            Some(g) if !e.groups.iter().any(|x| x.id == g.id) => e.groups.push(g),
            Some(_) => {}
            None => e.solo = true,
        }
        e.error.clear();
        return false;
    }
    list.push(OfflineEntry {
        key: key_of(video.as_ref().map_or(first, |v| &v.item.uid)),
        solo: group.is_none(),
        groups: group.into_iter().collect(),
        track,
        video,
        version: None,
        audio: None,
        subtitle: None,
        file: String::new(),
        bytes: 0,
        error: String::new(),
        queue: None,
        by_app: false,
        h264_instead: false,
    });
    true
}

/// Retire un groupe ; rend les dossiers des éléments que plus rien ne retient.
fn drop_group(list: &mut Vec<OfflineEntry>, id: &str) -> Vec<String> {
    let mut gone = Vec::new();
    list.retain_mut(|e| {
        let had = e.groups.len();
        e.groups.retain(|g| g.id != id);
        let keep = had == e.groups.len() || e.solo || !e.groups.is_empty();
        if !keep {
            gone.push(e.key.clone());
        }
        keep
    });
    gone
}

impl Inner {
    fn offline_edit<T>(&self, f: impl FnOnce(&mut Vec<OfflineEntry>) -> T) -> T {
        let mut l = self.offline.lock().unwrap();
        let r = f(&mut l);
        store::write_json(&self.dir.join("offline.json"), &*l);
        r
    }

    fn offline_get(&self, key: &str) -> Res<OfflineEntry> {
        self.offline.lock().unwrap().iter().find(|e| e.key == key).cloned().ok_or_else(|| CoreError::msg("Élément retiré du hors ligne."))
    }

    /// Position et « vu » d'une vidéo gardée, tenus à jour même sans réseau.
    pub(crate) fn offline_mark(&self, copies: &[VideoItem], position_ms: u64, watched: Option<bool>) {
        let hit = |e: &OfflineEntry| copies.iter().any(|c| e.video.is_some() && e.has(&c.uid));
        if !self.offline.lock().unwrap().iter().any(hit) {
            return;
        }
        let now = crate::now() as i64;
        self.offline_edit(|l| {
            for e in l.iter_mut().filter(|e| hit(e)) {
                let Some(v) = &mut e.video else { continue };
                (v.resume_ms, v.watched) = (position_ms, watched.unwrap_or(v.watched));
                for c in v.copies.iter_mut().chain([&mut v.item]) {
                    (c.view_offset_ms, c.watched, c.last_viewed_at) = (position_ms, watched.unwrap_or(c.watched), now);
                }
            }
        });
    }

    /// Demande la conversion à la file du serveur, ou retrouve celle déjà demandée. None : le
    /// serveur ne sait pas ou refuse (trop ancien, téléchargements non permis à ce compte).
    async fn offline_queue(&self, e: &OfflineEntry, v: &VideoVersion, t: &VideoTracks, max_kbps: u32) -> Res<Option<StreamInfo>> {
        let src = &v.copy.source_id;
        let c = self.plex_live(plex::machine_of(src).ok_or("Source Plex invalide.")?).await?;
        let cid = self.cfg().client_id;
        let media = |q: OfflineQueue| Some(plex::queue_media(&c, &cid, q.queue, q.item));
        let ask = |m: Method, path: String| {
            let (c, cid) = (&c, &cid);
            async move { plex::send(&self.http, cid, c, m, &path).await }
        };
        if let Some(q) = e.queue.filter(|_| e.version.as_ref().is_some_and(|o| o.copy.uid == v.copy.uid)) {
            match ask(Method::GET, format!("/downloadQueue/{}/items/{}", q.queue, q.item)).await {
                Ok(x) if conversion(&x) != OfflineConversion::Failed => return Ok(media(q)),
                Err(f) if f.net => return Err(f.into()),
                _ => {}
            }
        }
        let burn = t.subtitle.unwrap_or(0) > 0;
        if v.part_id > 0 && (t.audio.is_some() || t.subtitle.is_some()) {
            self.plex_send(src, Method::PUT, &plex::part_select_path(v.part_id, t.audio, t.subtitle)).await?;
        }
        let r = async {
            let made = ask(Method::POST, "/downloadQueue".into()).await?;
            let queue = arr(&made["MediaContainer"], "DownloadQueue").first().map_or(0, |q| n(q, "id"));
            if queue <= 0 {
                return Ok(None);
            }
            let added = ask(Method::POST, plex::queue_add_path(queue, &v.copy.id, v.media_index, burn, cap_for(max_kbps, v.bitrate.into()))).await?;
            let item = arr(&added["MediaContainer"], "AddedQueueItems").first().map_or(0, |i| n(i, "id"));
            Ok((item > 0).then_some(OfflineQueue { queue, item }))
        }
        .await;
        let queue = match r {
            Ok(q) => q,
            Err(plex::Fail { net: true, msg }) => return Err(CoreError::msg(msg)),
            Err(_) => None,
        };
        self.offline_edit(|l| {
            if let Some(x) = l.iter_mut().find(|x| x.key == e.key) {
                (x.queue, x.by_app) = (queue, queue.is_none());
            }
        });
        Ok(queue.and_then(media))
    }

    /// Rend sa place au serveur : fichier converti reçu, ou élément retiré.
    fn offline_release(self: &std::sync::Arc<Self>, gone: Vec<OfflineEntry>) {
        let jobs: Vec<(String, OfflineQueue)> = gone.into_iter().filter_map(|e| Some((e.version?.copy.source_id, e.queue?))).collect();
        if jobs.is_empty() {
            return;
        }
        let i = self.clone();
        crate::runtime().spawn(async move {
            for (src, q) in jobs {
                let _ = i.plex_send(&src, Method::DELETE, &format!("/downloadQueue/{}/items/{}", q.queue, q.item)).await;
            }
        });
    }

    fn offline_files_delete(&self, keys: &[String]) {
        for k in keys {
            let _ = std::fs::remove_dir_all(self.dir.join("offline").join(k));
        }
    }
}

impl LarsenCore {
    fn offline_drop(&self, which: impl Fn(&OfflineEntry) -> bool) {
        let gone: Vec<OfflineEntry> = self.inner.offline_edit(|l| {
            let (gone, keep) = std::mem::take(l).into_iter().partition(|e| which(e));
            *l = keep;
            gone
        });
        self.inner.offline_files_delete(&gone.iter().map(|e| e.key.clone()).collect::<Vec<_>>());
        self.inner.offline_release(gone);
    }
}

#[uniffi::export]
impl LarsenCore {
    /// Dossier des fichiers gardés (`<dossier>/<key>/<file>`), créé au besoin.
    pub fn offline_dir(&self) -> String {
        let d = self.inner.dir.join("offline");
        let _ = std::fs::create_dir_all(&d);
        d.to_string_lossy().into_owned()
    }

    pub fn offline_entries(&self) -> Vec<OfflineEntry> {
        self.inner.offline.lock().unwrap().clone()
    }

    /// Demande à garder ces éléments ; `group` : l'album, la playlist, la saison ou la série
    /// demandée. Rend le nombre de nouveaux.
    pub fn offline_add(&self, tracks: Vec<Track>, videos: Vec<VideoEntry>, group: Option<OfflineGroup>) -> u32 {
        self.inner.offline_edit(|l| {
            let mut n = 0;
            for t in tracks {
                n += add(l, Some(t), None, group.clone()) as u32;
            }
            for v in videos {
                n += add(l, None, Some(v), group.clone()) as u32;
            }
            n
        })
    }

    /// Retire un élément et efface son fichier.
    pub fn offline_remove(&self, key: String) {
        self.offline_drop(|e| e.key == key);
    }

    /// Éléments gardés dont toutes les copies viennent de cette source (« plex » : le compte).
    pub fn offline_from(&self, source_id: String) -> Vec<String> {
        let manual: Vec<String> = self.inner.cfg().plex_servers.iter().filter(|s| s.kind == "manual").map(|s| format!("plex:{}", s.machine_id)).collect();
        let hit = |src: &String| *src == source_id || (source_id == "plex" && is_plex(src) && !manual.contains(src));
        self.offline_entries()
            .into_iter()
            .filter(|e| e.track.iter().map(|t| &t.source_id).chain(e.video.iter().flat_map(|v| v.copies.iter().map(|c| &c.source_id))).all(hit))
            .map(|e| e.key)
            .collect()
    }

    /// Retire un groupe, et les fichiers que rien d'autre ne retient.
    pub fn offline_remove_group(&self, id: String) {
        let before = self.offline_entries();
        let gone = self.inner.offline_edit(|l| drop_group(l, &id));
        self.inner.offline_files_delete(&gone);
        self.inner.offline_release(before.into_iter().filter(|e| gone.contains(&e.key)).collect());
    }

    pub fn offline_remove_all(&self) {
        self.offline_drop(|_| true);
        let _ = std::fs::remove_dir_all(self.inner.dir.join("offline"));
    }

    /// Fichier complet, posé par l'app dans le dossier de l'élément.
    pub fn offline_done(&self, key: String, file: String, bytes: u64) {
        let done = self.inner.offline_edit(|l| {
            let e = l.iter_mut().find(|e| e.key == key)?;
            let old = e.clone();
            (e.file, e.bytes, e.error, e.queue) = (file, bytes, String::new(), None);
            Some(old)
        });
        self.inner.offline_release(done.into_iter().collect());
    }

    /// Fichier reçu qu'AVPlayer ne lit pas. Vrai s'il reste un autre moyen (conversion suivie par
    /// l'app), que le prochain essai prendra.
    pub fn offline_unreadable(&self, key: String) -> bool {
        let old = self.inner.offline_edit(|l| {
            let e = l.iter_mut().find(|e| e.key == key)?;
            if e.by_app || !e.version.as_ref().is_some_and(|v| is_plex(&v.copy.source_id)) {
                return None;
            }
            let old = e.clone();
            (e.queue, e.by_app) = (None, true);
            Some(old)
        });
        let other = old.is_some();
        self.inner.offline_release(old.into_iter().collect());
        other
    }

    /// Où en est la conversion demandée au serveur ; None s'il ne répond pas ou n'en fait pas.
    pub async fn offline_conversion(&self, key: String) -> Option<OfflineConversion> {
        let e = self.inner.offline_get(&key).ok()?;
        let (q, src) = (e.queue?, e.version?.copy.source_id);
        let i = self.inner.clone();
        on_rt(async move {
            let r = conversion(&i.plex_get(&src, &format!("/downloadQueue/{}/items/{}", q.queue, q.item)).await?);
            if r == OfflineConversion::Failed {
                i.offline_edit(|l| {
                    if let Some(e) = l.iter_mut().find(|e| e.key == key) {
                        (e.queue, e.by_app) = (None, true);
                    }
                });
            }
            Ok(r)
        })
        .await
        .ok()
    }

    /// `error` vide : à réessayer.
    pub fn offline_failed(&self, key: String, error: String) {
        self.inner.offline_edit(|l| {
            if let Some(e) = l.iter_mut().find(|e| e.key == key) {
                e.error = error;
            }
        });
    }

    /// Vidéo : choisit la copie et les pistes (mêmes règles que la lecture) et dit s'il faut la
    /// convertir. `max_kbps` 0 : qualité d'origine.
    pub async fn offline_prepare(&self, key: String, max_kbps: u32) -> Res<OfflineSource> {
        let e = self.inner.offline_get(&key)?;
        let asked = e.clone();
        let video = e.video.ok_or("Ce n'est pas une vidéo.")?;
        let v = self.video_versions(video.copies).await?.into_iter().next().ok_or("Aucune version sur les serveurs joignables.")?;
        let t = self.video_tracks(v.clone());
        let i = self.inner.clone();
        on_rt(async move {
            let stream = if !is_plex(&v.copy.source_id) {
                let s = i.gregoarr_stream(&v.copy).await?;
                if let Some(id) = &s.session {
                    i.gregoarr_close(&v.copy.source_id, id).await; // `offline_convert` ouvrira la sienne
                }
                (!s.transcoded).then_some(s)
            } else if !asked.by_app && original_ok(&v, &t, max_kbps) {
                let m = plex::machine_of(&v.copy.source_id).ok_or("Source Plex invalide.")?;
                Some(plex::original_file(&i.plex_live(m).await?, &i.cfg().client_id, &v.part_key)?)
            } else if e.by_app {
                None
            } else {
                i.offline_queue(&asked, &v, &t, max_kbps).await?
            };
            let bytes = estimate(&v, max_kbps);
            i.offline_edit(|l| {
                if let Some(e) = l.iter_mut().find(|e| e.key == key) {
                    (e.version, e.audio, e.subtitle) = (Some(v), t.audio, t.subtitle);
                }
            });
            Ok(OfflineSource { stream, bytes })
        })
        .await
    }

    /// Télécharge la version convertie d'une vidéo (après `offline_prepare`) ; rend la main une
    /// fois tout reçu. Un essai interrompu reprend où il en était.
    pub async fn offline_convert(&self, key: String, max_kbps: u32) -> Res<()> {
        let e = self.inner.offline_get(&key)?;
        let v = e.version.ok_or("Version à choisir d'abord.")?;
        let turn = self.inner.offline_turn.load(Ordering::SeqCst);
        let s = self.video_stream(v.clone(), e.audio, e.subtitle, 0, max_kbps, false).await?;
        let i = self.inner.clone();
        let session = s.session.clone();
        let source = v.copy.source_id.clone();
        let r = on_rt(async move {
            let dir = i.dir.join("offline").join(&key);
            let go = || i.offline_turn.load(Ordering::SeqCst) == turn && i.offline_get(&key).is_ok();
            let note = |done, total, bytes| {
                i.offline_progress.lock().unwrap().insert(key.clone(), OfflineProgress { done, total, bytes });
            };
            let r = fetch_hls(&i.http, &s.url, &s.headers, &dir, go, note).await;
            i.offline_progress.lock().unwrap().remove(&key);
            if i.offline_get(&key).is_err() {
                i.offline_files_delete(std::slice::from_ref(&key)); // retiré pendant ce temps
            }
            let bytes = r?;
            i.offline_edit(|l| {
                if let Some(e) = l.iter_mut().find(|e| e.key == key) {
                    (e.file, e.bytes, e.error, e.h264_instead) = (PLAYLIST.into(), bytes, String::new(), s.h264_instead);
                }
            });
            Ok(())
        })
        .await;
        if let Some(id) = session {
            self.video_stop(source, id).await;
        }
        r
    }

    /// Arrête la conversion en cours (pause, plus de Wi-Fi) ; elle reprendra où elle en était.
    pub fn offline_stop(&self) {
        self.inner.offline_turn.fetch_add(1, Ordering::SeqCst);
    }

    pub fn offline_progress(&self, key: String) -> Option<OfflineProgress> {
        self.inner.offline_progress.lock().unwrap().get(&key).cloned()
    }

    /// Épisodes gardés de la même série, dans l'ordre (série, saison ou épisode de départ).
    pub fn offline_episodes(&self, copies: Vec<VideoItem>) -> Vec<VideoEntry> {
        let show = |c: &VideoItem| (c.source_id.clone(), if c.kind == VideoKind::Show { Some(c.id.clone()) } else { c.show_id.clone() });
        let want: Vec<_> = copies.iter().map(show).filter(|s| s.1.is_some()).collect();
        let mut out: Vec<VideoEntry> = self
            .offline_entries()
            .into_iter()
            .filter(|e| !e.file.is_empty())
            .filter_map(|e| e.video)
            .filter(|v| v.item.kind == VideoKind::Episode && v.copies.iter().any(|c| want.contains(&show(c))))
            .collect();
        out.sort_by_key(|e| (e.item.season, e.item.episode));
        out
    }

    /// Relit l'état (vu, position) des vidéos gardées, sauf ce qui attend encore d'être envoyé.
    pub async fn offline_refresh(&self) {
        for e in self.offline_entries() {
            let Some(v) = e.video else { continue };
            if v.copies.iter().any(|c| self.inner.has_pending(c)) {
                continue;
            }
            let Ok(fresh) = self.video_refresh(v.copies).await else { continue };
            self.inner.offline_edit(|l| {
                if let Some(x) = l.iter_mut().find(|x| x.key == e.key) {
                    x.video = Some(fresh);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    #[test]
    fn plafond() {
        assert_eq!(offline_space(9, 100, 0, None), None);
        assert_eq!(offline_space(50, 50, 100, Some(1 << 40)), None);
        assert_eq!((offline_space(50, 51, 100, None), offline_space(1, 1, 0, Some(9))), (Some(OfflineFull::Cap), Some(OfflineFull::Disk)));
    }

    #[test]
    fn file_du_serveur() {
        let v = |x: Value| conversion(&serde_json::json!({ "MediaContainer": { "DownloadQueueItem": [x] } }));
        assert_eq!(v(serde_json::json!({ "status": "available" })), OfflineConversion::Ready);
        assert_eq!(v(serde_json::json!({ "status": "waiting" })), OfflineConversion::Running { progress: 0.0 });
        assert_eq!(v(serde_json::json!({ "status": "processing", "TranscodeSession": { "progress": 42.0 } })), OfflineConversion::Running { progress: 0.42 });
        assert_eq!(v(serde_json::json!({ "status": "expired" })), OfflineConversion::Failed);
        assert_eq!(conversion(&Value::Null), OfflineConversion::Failed);
        let p = plex::queue_add_path(3, "12", 1, false, Some((8000, "1920x1080")));
        assert!(p.starts_with("/downloadQueue/3/add?keys=%2Flibrary%2Fmetadata%2F12&mediaIndex=1&") && p.contains("protocol=http") && p.contains("subtitles=none") && p.contains("videoBitrate=8000&videoResolution=1920x1080") && p.contains("container%3Dmp4"));
        assert!(!p.contains("Token"));
        let c = plex::Conn { machine_id: "m".into(), uri: "http://a.example".into(), token: "jeton".into() };
        let m = plex::queue_media(&c, "cid", 3, 7);
        assert_eq!(m.url, "http://a.example/downloadQueue/3/item/7/media");
        assert_eq!(m.headers["X-Plex-Token"], "jeton");
    }

    #[test]
    fn listes_hls() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nsession/x/index.m3u8\n";
        assert_eq!(variant(master).unwrap(), Some("session/x/index.m3u8"));
        assert_eq!(variant("#EXTM3U\n#EXTINF:1,\na.ts\n").unwrap(), None);
        assert!(variant("#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",URI=\"a.m3u8\"\n#EXT-X-STREAM-INF:X\nv.m3u8").is_err());

        let l = localize("#EXTM3U\n#EXT-X-PLAYLIST-TYPE:EVENT\n#EXT-X-MAP:URI=\"init.mp4?X-Plex-Token=secret\"\n#EXTINF:4,\n00000.m4s?t=secret\n#EXTINF:4,\n../b/00001\n#EXT-X-ENDLIST\n").unwrap();
        assert!(l.complete);
        assert_eq!(l.text, "#EXTM3U\n#EXT-X-MAP:URI=\"i0.mp4\"\n#EXTINF:4,\ns00001.m4s\n#EXTINF:4,\ns00002.m4s\n");
        assert_eq!(l.files[2], ("../b/00001".into(), "s00002.m4s".into()));
        assert!(localize("#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n").is_err());
        assert!(localize("<html>").is_err());
    }

    fn track(id: &str) -> Track {
        Track { uid: format!("ss-1|{id}"), id: id.into(), ..crate::rules::tests::t("ss-1", "Un", 1, 1) }
    }

    #[test]
    fn groupes() {
        let g = |id: &str| Some(OfflineGroup { id: id.into(), kind: OfflineGroupKind::Album, title: id.into() });
        let mut l = Vec::new();
        assert!(add(&mut l, Some(track("1")), None, g("a")));
        assert!(add(&mut l, Some(track("2")), None, g("a")));
        assert!(!add(&mut l, Some(track("2")), None, g("b")), "déjà là : un groupe de plus");
        assert!(!add(&mut l, Some(track("1")), None, None));
        assert!(add(&mut l, Some(track("3")), None, g("a")));
        assert_eq!(drop_group(&mut l, "a"), vec![key_of("ss-1|3")], "1 demandé seul et 2 pris par b restent");
        assert_eq!(l.len(), 2);
        assert!(!l[0].key.contains("ss-1"));
    }

    /// Petit serveur : liste principale, liste qui s'allonge, segments. Rend les chemins demandés.
    fn serve() -> (String, Arc<Mutex<Vec<String>>>) {
        let s = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", s.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        std::thread::spawn(move || {
            for c in s.incoming() {
                let mut c = c.unwrap();
                let mut b = [0u8; 4096];
                let n = c.read(&mut b).unwrap_or(0);
                let path = String::from_utf8_lossy(&b[..n]).split(' ').nth(1).unwrap_or("").to_string();
                let lists = l.lock().unwrap().iter().filter(|p: &&String| p.ends_with("index.m3u8")).count();
                l.lock().unwrap().push(path.clone());
                let body = match path.as_str() {
                    "/start.m3u8" => "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\ns/index.m3u8\n".to_string(),
                    "/s/index.m3u8" if lists == 0 => "#EXTM3U\n#EXTINF:1,\n0.ts\n#EXTINF:1,\n1.ts\n".into(),
                    "/s/index.m3u8" => "#EXTM3U\n#EXTINF:1,\n0.ts\n#EXTINF:1,\n1.ts\n#EXTINF:1,\n2.ts\n#EXT-X-ENDLIST\n".into(),
                    p => format!("seg{p}"),
                };
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        (base, log)
    }

    #[test]
    fn flux_complet_et_reprise() {
        let (base, log) = serve();
        let dir = std::env::temp_dir().join(format!("larsen-hls-{}", uuid::Uuid::new_v4()));
        let http = Client::new();
        let url = format!("{base}/start.m3u8");
        crate::runtime().block_on(async {
            // Interrompu après un segment.
            let left = std::cell::Cell::new(1);
            let r = fetch_hls(&http, &url, &HashMap::new(), &dir, || left.replace(left.get() - 1) > 0, |_, _, _| {}).await;
            assert_eq!(r.unwrap_err(), STOPPED);
            assert!(dir.join("s00000.ts").exists() && !dir.join(PLAYLIST).exists());
            // Reprise : le premier segment n'est pas redemandé.
            let last = std::cell::Cell::new((0, 0, 0));
            let bytes = fetch_hls(&http, &url, &HashMap::new(), &dir, || true, |a, b, c| last.set((a, b, c))).await.unwrap();
            assert_eq!(last.get(), (3, 3, bytes));
        });
        assert_eq!(log.lock().unwrap().iter().filter(|p| *p == "/s/0.ts").count(), 1);
        assert_eq!(std::fs::read_to_string(dir.join(PLAYLIST)).unwrap(), "#EXTM3U\n#EXTINF:1,\ns00000.ts\n#EXTINF:1,\ns00001.ts\n#EXTINF:1,\ns00002.ts\n#EXT-X-ENDLIST\n");
        let _ = std::fs::remove_dir_all(dir);
    }
}

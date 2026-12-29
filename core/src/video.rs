//! Vidéo : films et séries de Plex (les siens et ceux des amis) et de gregoarr.
//!
//! Plex : bibliothèques « movie » et « show », réunies en une seule liste où chaque œuvre
//! n'apparaît qu'une fois (`group`, règle commune avec le bureau) :
//! - même identifiant TMDB, sinon IMDB, sinon TVDB ;
//! - sinon même titre normalisé, même nature et année à ± 1 (épisode : série, saison et numéro),
//!   refusé si deux identifiants du même type se contredisent.
//! La copie lue par défaut est celle du serveur maison, sinon celle de la meilleure connexion.
//!
//! gregoarr (`/api/player/v1`) : quelles sources peuvent servir des films sur l'iPhone.
//!
//! Le serveur annonce ses méthodes de lecture dans `features` (GET /api/player/v1/server).
//! Le bureau lit le fichier d'origine (« direct ») avec mpv ; AVPlayer, lui, ne lit ni le MKV
//! ni les sous-titres PGS ou ASS. Sur l'iPhone, seule la méthode « hls » convient : sans elle,
//! la source reste masquée pour la vidéo.
//!
//! Authentification : `Authorization: Bearer <clé d'appareil>` (la clé obtenue par
//! « Se connecter avec gregoarr », rangée comme clé d'API de la source).

use crate::model::{PlaybackState, StreamInfo, VideoEntry, VideoItem, VideoKind, VideoLibrary, VideoListing, VideoMethod, VideoSource, VideoVersion};
use crate::CoreError;
use reqwest::Method;
use crate::store::Config;
use crate::plex::VideoTarget;
use crate::{offline, parse_library, plex, Lib, Res};
use crate::pending::What;
use crate::util::norm;
use std::collections::{BTreeMap, HashMap};
use crate::multi::{rank_in, Rank};
use crate::{on_rt, rules, subsonic, LarsenCore};
use futures::future::join_all;
use serde_json::Value;
use std::time::Duration;

pub const PREFIX: &str = "/api/player/v1/";
/// Version de l'API lecteur comprise par ce client.
const API: u64 = 1;
const TIMEOUT: Duration = Duration::from_secs(4);

/// Méthode de lecture retenue sur l'iPhone d'après `features`.
pub fn ios_method(features: &[String]) -> Option<VideoMethod> {
    features.iter().any(|f| f == "hls").then_some(VideoMethod::Hls)
}

/// `sid` valide : 1 à 64 caractères parmi [A-Za-z0-9-_].
fn sid_ok(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Réponse de GET server → source vidéo, ou rien si l'iPhone ne peut pas la lire.
pub fn parse_server(source_id: &str, name: &str, v: &Value) -> Option<VideoSource> {
    if v["api"].as_u64() != Some(API) {
        return None;
    }
    let features: Vec<String> = v["features"].as_array()?.iter().filter_map(|f| f.as_str().map(str::to_string)).collect();
    let method = ios_method(&features)?;
    let sid = v["sid"].as_str().filter(|s| sid_ok(s)).map(str::to_string);
    Some(VideoSource { source_id: source_id.to_string(), name: name.to_string(), sid, method })
}

/* ───────── HEVC ───────── */

/// Codec annoncé par un segment d'initialisation MP4 : AVPlayer lit « hvc1 » et « avc1 », pas « hev1 ».
fn playable_init(init: &[u8]) -> bool {
    let has = |tag: &[u8]| init.windows(tag.len()).any(|w| w == tag);
    (has(b"hvc1") || has(b"dvh1") || has(b"avc1")) && !has(b"hev1") && !has(b"dvhe")
}

/// Vérifie ce que le serveur envoie pour une vidéo HEVC : du MP4 fragmenté au bon format (ou du
/// H.264). Rend alors l'adresse de la liste des segments, déjà ouverte. None : autre format, ou
/// pas de réponse en 25 s.
async fn hevc_stream(http: &reqwest::Client, s: &StreamInfo) -> Option<String> {
    let check = async {
        let mut url = reqwest::Url::parse(&s.url).ok()?;
        let read = |b: Vec<u8>| String::from_utf8(b).ok();
        let mut text = read(offline::get(http, &url, &s.headers).await.ok()?)?;
        let codecs = text.lines().find(|l| l.starts_with("#EXT-X-STREAM-INF")).unwrap_or("").to_string();
        if let Some(v) = offline::variant(&text).ok()? {
            url = url.join(v).ok()?;
            text = read(offline::get(http, &url, &s.headers).await.ok()?)?;
        }
        // La conversion démarre : la liste peut être vide un instant.
        while !text.contains("#EXTINF") {
            if !text.starts_with("#EXTM3U") {
                return None;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            text = read(offline::get(http, &url, &s.headers).await.ok()?)?;
        }
        let ok = match text.lines().find_map(|l| l.trim().strip_prefix("#EXT-X-MAP:")) {
            Some(map) => {
                let uri = map.split_once("URI=\"")?.1.split_once('"')?.0;
                playable_init(&offline::get(http, &url.join(uri).ok()?, &s.headers).await.ok()?)
            }
            // MPEG-TS : lisible seulement si le serveur a choisi le H.264.
            None => codecs.contains("avc1") && !codecs.contains("hvc1") && !codecs.contains("hev1"),
        };
        ok.then(|| url.to_string())
    };
    tokio::time::timeout(Duration::from_secs(25), check).await.ok().flatten()
}

/* ───────── Plex : regroupement des copies ───────── */

pub(crate) const LIST_TIMEOUT: Duration = Duration::from_secs(20);

/// ratingKey Plex (chiffres seulement) : sûr dans un chemin d'URL.
pub(crate) fn is_key(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.chars().all(|c| c.is_ascii_digit())
}

fn check_key(id: &str) -> Res<&str> {
    if is_key(id) {
        Ok(id)
    } else {
        Err(CoreError::msg("Vidéo Plex invalide."))
    }
}

/// Nom affiché du serveur d'une copie.
fn server_name(cfg: &Config, source_id: &str) -> String {
    plex::machine_of(source_id).and_then(|m| cfg.plex_servers.iter().find(|s| s.machine_id == m)).map(|s| s.name.clone())
        .or_else(|| cfg.subsonic.iter().find(|s| s.id == source_id).map(|s| s.name.clone()))
        .unwrap_or_else(|| "Plex".into())
}

/// Rang d'une copie vidéo : règle commune, puis Plex avant gregoarr (qui n'a ni sous-titres
/// incrustés ni conversion).
pub(crate) fn video_rank(ranks: &HashMap<String, Rank>, source: &str) -> (u8, bool, u8, u32) {
    let (r, ms) = rank_in(ranks, source);
    (r / 10, !crate::is_plex(source), r, ms)
}

/// Copies réunies, la préférée d'abord.
pub(crate) fn ranked_group(list: Vec<VideoItem>, ranks: &HashMap<String, Rank>) -> Vec<VideoEntry> {
    group(list, |v| video_rank(ranks, &v.source_id))
}

const UNREACHABLE: &str = "Aucun serveur ne répond. Vérifiez le réseau, puis réessayez.";

/// Réponses obtenues ; une erreur si des serveurs étaient interrogés et qu'aucun n'a répondu.
pub(crate) fn reached<T>(answers: Vec<Option<T>>) -> Res<Vec<T>> {
    if !answers.is_empty() && answers.iter().all(Option::is_none) {
        return Err(CoreError::msg(UNREACHABLE));
    }
    Ok(answers.into_iter().flatten().collect())
}

#[derive(Default, Clone)]
struct Ids {
    tmdb: Vec<String>,
    imdb: Vec<String>,
    tvdb: Vec<String>,
    /// Année de référence (premier élément du groupe qui en a une).
    year: Option<u32>,
}

impl Ids {
    fn of(v: &VideoItem) -> Ids {
        Ids { tmdb: v.tmdb.iter().cloned().collect(), imdb: v.imdb.iter().cloned().collect(), tvdb: v.tvdb.iter().cloned().collect(), year: (v.year > 0).then_some(v.year) }
    }
    fn has_id(&self) -> bool {
        !(self.tmdb.is_empty() && self.imdb.is_empty() && self.tvdb.is_empty())
    }
    fn absorb(&mut self, o: &Ids) {
        for (a, b) in [(&mut self.tmdb, &o.tmdb), (&mut self.imdb, &o.imdb), (&mut self.tvdb, &o.tvdb)] {
            for x in b {
                if !a.contains(x) {
                    a.push(x.clone());
                }
            }
        }
        self.year = self.year.or(o.year);
    }
    /// Deux identifiants du même type qui se contredisent.
    fn conflict(&self, o: &Ids) -> bool {
        let clash = |a: &[String], b: &[String]| !a.is_empty() && !b.is_empty() && !a.iter().any(|x| b.contains(x));
        clash(&self.tmdb, &o.tmdb) || clash(&self.imdb, &o.imdb) || clash(&self.tvdb, &o.tvdb)
    }
}

/// Clé de repli par le texte : nature + titre normalisé (épisode : série, saison, numéro).
fn text_key(v: &VideoItem) -> String {
    match v.kind {
        VideoKind::Episode => format!("e|{}|{}|{}", norm(&v.show_title), v.season, v.episode),
        VideoKind::Season => format!("s|{}|{}", norm(&v.show_title), v.season),
        VideoKind::Show => format!("t|{}", norm(&v.title)),
        VideoKind::Movie => format!("m|{}", norm(&v.title)),
    }
}

/// Réunit les groupes de `a` et `b`, sauf si `check` et que leurs identifiants se contredisent.
fn join(parent: &mut [usize], ids: &mut HashMap<usize, Ids>, a: usize, b: usize, check: bool) -> bool {
    let (ra, rb) = (find(parent, a), find(parent, b));
    if ra == rb {
        return true;
    }
    if check && ids[&ra].conflict(&ids[&rb]) {
        return false;
    }
    let (keep, gone) = if ra < rb { (ra, rb) } else { (rb, ra) };
    parent[gone] = keep;
    let g = ids.remove(&gone).unwrap_or_default();
    ids.get_mut(&keep).expect("groupe").absorb(&g);
    true
}

fn find(p: &mut [usize], x: usize) -> usize {
    let mut r = x;
    while p[r] != r {
        r = p[r];
    }
    let mut y = x;
    while p[y] != r {
        let next = p[y];
        p[y] = r;
        y = next;
    }
    r
}

/// Œuvre faite de ces copies, la préférée d'abord ; reprise = position de la dernière lecture.
pub(crate) fn entry_of<R: Ord>(mut copies: Vec<VideoItem>, rank: impl Fn(&VideoItem) -> R) -> VideoEntry {
    copies.sort_by(|a, b| (rank(a), &a.source_id, &a.id).cmp(&(rank(b), &b.source_id, &b.id)));
    let last = copies.iter().filter(|c| c.last_viewed_at > 0).max_by_key(|c| (c.last_viewed_at, std::cmp::Reverse(rank(c))));
    let resume_ms = last.filter(|c| !c.watched).map_or(0, |c| c.view_offset_ms);
    let watched = copies.iter().any(|c| c.watched);
    // Ce que la copie préférée ne dit pas (résumé, affiche…), une autre le complète.
    let mut item = copies[0].clone();
    for c in &copies[1..] {
        for (a, b) in [(&mut item.summary, &c.summary), (&mut item.original_title, &c.original_title)] {
            if a.is_empty() {
                *a = b.clone();
            }
        }
        item.poster = item.poster.take().or_else(|| c.poster.clone());
        item.backdrop = item.backdrop.take().or_else(|| c.backdrop.clone());
        if item.genres.is_empty() {
            item.genres = c.genres.clone();
        }
    }
    VideoEntry { item, copies, resume_ms, watched }
}

/// Réunit les copies d'une même œuvre. `rank` : préférence de la copie (voir rules.rs).
/// Le résultat ne dépend pas de l'ordre des éléments.
pub fn group<R: Ord>(mut list: Vec<VideoItem>, rank: impl Fn(&VideoItem) -> R) -> Vec<VideoEntry> {
    list.sort_by(|a, b| (&a.source_id, &a.id).cmp(&(&b.source_id, &b.id)));
    list.dedup_by(|a, b| a.source_id == b.source_id && a.id == b.id);
    let n = list.len();
    let mut parent: Vec<usize> = (0..n).collect();
    let mut ids: HashMap<usize, Ids> = (0..n).map(|i| (i, Ids::of(&list[i]))).collect();
    // 1. Identifiants, par ordre de priorité : TMDB décide, puis IMDB, puis TVDB.
    for (scheme, get) in [
        (0, (|v: &VideoItem| v.tmdb.clone()) as fn(&VideoItem) -> Option<String>),
        (1, |v: &VideoItem| v.imdb.clone()),
        (2, |v: &VideoItem| v.tvdb.clone()),
    ] {
        let mut seen: BTreeMap<(VideoKind, String), usize> = BTreeMap::new();
        for i in 0..n {
            let Some(x) = get(&list[i]) else { continue };
            match seen.get(&(list[i].kind, x.clone())) {
                Some(&j) => {
                    join(&mut parent, &mut ids, j, i, scheme > 0);
                }
                None => {
                    seen.insert((list[i].kind, x), i);
                }
            }
        }
    }
    // 2. Repli par le texte, clé par clé ; chaque groupe rejoint le groupe compatible à l'année
    // la plus proche (± 1 an, ou inconnue des deux côtés).
    let mut by_key: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        by_key.entry(text_key(&list[i])).or_default().push(i);
    }
    let episode_like = |i: usize| matches!(list[i].kind, VideoKind::Episode | VideoKind::Season);
    for (_, members) in by_key {
        let mut roots: Vec<usize> = members.iter().map(|&i| find(&mut parent, i)).collect();
        roots.sort_unstable();
        roots.dedup();
        if roots.len() < 2 {
            continue;
        }
        roots.sort_by_key(|r| (!ids[r].has_id(), *r));
        let mut kept: Vec<usize> = Vec::new();
        for r in roots {
            let mut best: Option<(u32, usize)> = None;
            for (k, &g) in kept.iter().enumerate() {
                let (a, b) = (&ids[&g], &ids[&r]);
                if a.conflict(b) {
                    continue;
                }
                let gap = match (a.year, b.year) {
                    _ if episode_like(r) => 0,
                    (Some(x), Some(y)) if x.abs_diff(y) <= 1 => x.abs_diff(y),
                    (None, None) => 0,
                    _ => continue,
                };
                if best.map_or(true, |(g, _)| gap < g) {
                    best = Some((gap, k));
                }
            }
            match best {
                Some((_, k)) => {
                    let target = kept[k];
                    join(&mut parent, &mut ids, target, r, true);
                    kept[k] = find(&mut parent, target);
                }
                None => kept.push(r),
            }
        }
    }
    // 3. Entrées : copies triées par préférence ; reprise = position de la dernière lecture.
    let mut groups: BTreeMap<usize, Vec<VideoItem>> = BTreeMap::new();
    for (i, v) in list.into_iter().enumerate() {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(v);
    }
    groups
        .into_values()
        .map(|copies| entry_of(copies, &rank))
        .collect()
}

#[uniffi::export]
impl LarsenCore {
    /// Saisons d'une série, ou épisodes d'une saison : les enfants de toutes ses copies,
    /// réunis. Une copie injoignable est ignorée.
    pub async fn video_children(&self, copies: Vec<VideoItem>) -> Res<Vec<VideoEntry>> {
        let i = self.inner.clone();
        on_rt(async move {
            let ranks = i.ranks();
            let jobs = copies.iter().filter(|c| !crate::is_plex(&c.source_id) || is_key(&c.id)).map(|c| {
                let i = &i;
                async move {
                    if !crate::is_plex(&c.source_id) {
                        return i.gregoarr_children(c).await.ok();
                    }
                    let path = format!("/library/metadata/{}/children?includeGuids=1", c.id);
                    match tokio::time::timeout(LIST_TIMEOUT, i.plex_get(&c.source_id, &path)).await {
                        Ok(Ok(v)) => Some(plex::video_items(&v, &c.source_id, c.owned)),
                        _ => None,
                    }
                }
            });
            let all: Vec<VideoItem> = reached(join_all(jobs).await)?.into_iter().flatten().collect();
            let mut out = group(all, |v| video_rank(&ranks, &v.source_id));
            out.sort_by_key(|e| (e.item.season, e.item.episode, norm(&e.item.title)));
            Ok(out)
        })
        .await
    }

    /// Versions lisibles d'une œuvre (« Version ») : chaque fichier de chaque copie, avec ses
    /// pistes audio et ses sous-titres, la version conseillée d'abord.
    pub async fn video_versions(&self, copies: Vec<VideoItem>) -> Res<Vec<VideoVersion>> {
        let i = self.inner.clone();
        on_rt(async move {
            let cfg = i.cfg();
            let ranks = i.ranks();
            let jobs = copies.iter().filter(|c| is_key(&c.id)).map(|c| {
                let i = &i;
                let name = server_name(&cfg, &c.source_id);
                async move {
                    if !crate::is_plex(&c.source_id) {
                        return i.gregoarr_versions(c, &name).await.ok();
                    }
                    match tokio::time::timeout(LIST_TIMEOUT, i.plex_get(&c.source_id, &format!("/library/metadata/{}?includeMarkers=1&includeChapters=1", c.id))).await {
                        Ok(Ok(v)) => Some(plex::parse_versions(&v, c, &name)),
                        _ => None,
                    }
                }
            });
            let mut all: Vec<VideoVersion> = reached(join_all(jobs).await)?.into_iter().flatten().collect();
            all.sort_by_key(|v| (video_rank(&ranks, &v.copy.source_id), v.media_index, std::cmp::Reverse(v.height)));
            Ok(all)
        })
        .await
    }

    /// État à jour d'une œuvre après une lecture (vu, position), relu sur toutes ses copies ; une
    /// copie injoignable garde son dernier état connu.
    pub async fn video_refresh(&self, copies: Vec<VideoItem>) -> Res<VideoEntry> {
        let i = self.inner.clone();
        on_rt(async move {
            if copies.is_empty() {
                return Err(CoreError::msg("Vidéo Plex invalide."));
            }
            let ranks = i.ranks();
            let jobs = copies.iter().map(|c| {
                let i = &i;
                async move {
                    if !crate::is_plex(&c.source_id) {
                        return i.gregoarr_refresh(c).await.ok();
                    }
                    let path = format!("/library/metadata/{}?includeGuids=1", check_key(&c.id).ok()?);
                    let v = tokio::time::timeout(LIST_TIMEOUT, i.plex_get(&c.source_id, &path)).await.ok()?.ok()?;
                    plex::video_items(&v, &c.source_id, c.owned).into_iter().next()
                }
            });
            let answers = join_all(jobs).await;
            if answers.iter().all(Option::is_none) {
                return Err(CoreError::msg(UNREACHABLE));
            }
            let copies: Vec<VideoItem> = answers.into_iter().zip(copies.iter()).map(|(new, old)| new.unwrap_or_else(|| old.clone())).collect();
            Ok(entry_of(copies, |v| video_rank(&ranks, &v.source_id)))
        })
        .await
    }

    /// Flux HLS d'une version, à partir de `offset_ms`. `audio` / `subtitle` : pistes choisies
    /// (sous-titre 0 : aucun), enregistrées sur le serveur avant la lecture. `max_kbps` : plafond de
    /// débit, 0 pour l'original. `h264` : l'essai précédent n'a pas pu être lu, demander du H.264.
    pub async fn video_stream(&self, version: VideoVersion, audio: Option<i64>, subtitle: Option<i64>, offset_ms: u64, max_kbps: u32, h264: bool) -> Res<StreamInfo> {
        let i = self.inner.clone();
        on_rt(async move {
            let src = version.copy.source_id.clone();
            if !crate::is_plex(&src) {
                return i.gregoarr_stream(&version.copy).await;
            }
            let m = plex::machine_of(&src).ok_or("Source Plex invalide.")?.to_string();
            if (audio.is_some() || subtitle.is_some()) && version.part_id > 0 {
                i.plex_send(&src, Method::PUT, &plex::part_select_path(version.part_id, audio, subtitle)).await?;
            }
            let c = i.plex_live(&m).await?;
            let cap = larsen_index::rules::cap_for(max_kbps, version.bitrate.into());
            let cid = i.cfg().client_id;
            let size = i.cfg().subtitle_size;
            let ask = |target| plex::video_stream(&c, &cid, &version.copy.id, version.media_index, offset_ms, cap, &uuid::Uuid::new_v4().to_string(), target, size);
            if !version.hevc {
                return Ok(ask(if h264 { VideoTarget::H264 } else { VideoTarget::Ts })?);
            }
            if !h264 {
                let mut s = ask(VideoTarget::Fmp4)?;
                if let Some(url) = hevc_stream(&i.http, &s).await {
                    s.url = url;
                    return Ok(s);
                }
                if let Some(p) = s.session.as_deref().and_then(plex::video_stop_path) {
                    let _ = tokio::time::timeout(Duration::from_secs(4), plex::send(&i.http, &cid, &c, Method::GET, &p)).await;
                }
            }
            Ok(StreamInfo { h264_instead: true, ..ask(VideoTarget::H264)? })
        })
        .await
    }

    /// Ferme une conversion vidéo abandonnée (erreurs ignorées).
    pub async fn video_stop(&self, source_id: String, session: String) {
        let i = self.inner.clone();
        let _ = on_rt(async move {
            if !crate::is_plex(&source_id) {
                i.gregoarr_close(&source_id, &session).await;
                return Ok(());
            }
            let (Some(m), Some(path)) = (plex::machine_of(&source_id), plex::video_stop_path(&session)) else { return Ok(()) };
            let c = i.plex_conn(m)?;
            let cid = i.cfg().client_id;
            let _ = tokio::time::timeout(Duration::from_secs(4), plex::send(&i.http, &cid, &c, Method::GET, &path)).await;
            Ok(())
        })
        .await;
    }

    /// Pendant la lecture : position vers la copie jouée seulement (/:/timeline).
    pub async fn video_report(&self, copy: VideoItem, state: PlaybackState, position_ms: u64) -> Res<()> {
        let i = self.inner.clone();
        on_rt(async move {
            let sent = if crate::is_plex(&copy.source_id) {
                i.plex_get(&copy.source_id, &plex::timeline_for(check_key(&copy.id)?, copy.duration_ms, state, position_ms)).await.map(drop)
            } else {
                i.gregoarr_progress(&copy, state, position_ms).await
            };
            // À l'arrêt, la dernière position compte : gardée si le serveur est injoignable.
            if sent.is_err() && state == PlaybackState::Stopped && !rules::playback_done(position_ms, copy.duration_ms) {
                i.keep_for_later(What::Position, &copy, position_ms);
            }
            Ok(())
        })
        .await
    }

    /// À l'arrêt : la position va aussi vers les autres copies (/:/progress) ; au-delà de 90 %
    /// de la durée, l'œuvre est marquée vue partout.
    pub async fn video_stopped(&self, copies: Vec<VideoItem>, played: VideoItem, position_ms: u64) -> Res<()> {
        if rules::playback_done(position_ms, played.duration_ms) {
            return self.video_set_watched(copies, true).await;
        }
        let i = self.inner.clone();
        i.offline_mark(&copies, position_ms, None);
        on_rt(async move {
            join_all(copies.iter().filter(|c| c.uid != played.uid && is_key(&c.id)).map(|c| {
                let i = &i;
                async move {
                    let sent = if crate::is_plex(&c.source_id) {
                        i.plex_get(&c.source_id, &plex::progress_path(&c.id, position_ms)).await.map(drop)
                    } else {
                        i.gregoarr_state(c, None, position_ms, crate::now(), true).await
                    };
                    if sent.is_err() {
                        i.keep_for_later(What::Position, c, position_ms);
                    }
                }
            }))
            .await;
            Ok(())
        })
        .await
    }

    /// « Vu » ou « pas vu » sur toutes les copies (/:/scrobble, /:/unscrobble) ; une copie
    /// injoignable est mise à jour plus tard.
    pub async fn video_set_watched(&self, copies: Vec<VideoItem>, watched: bool) -> Res<()> {
        let i = self.inner.clone();
        i.offline_mark(&copies, 0, Some(watched));
        on_rt(async move {
            let jobs = copies.iter().filter(|c| !crate::is_plex(&c.source_id) || is_key(&c.id)).map(|c| {
                let i = &i;
                async move {
                    let sent = if crate::is_plex(&c.source_id) {
                        let path = if watched { plex::scrobble_path(&c.id) } else { plex::unscrobble_path(&c.id) };
                        i.plex_get(&c.source_id, &path).await.map(drop)
                    } else {
                        i.gregoarr_state(c, Some(watched), 0, crate::now(), false).await
                    };
                    if sent.is_err() {
                        i.keep_for_later(if watched { What::Watched } else { What::Unwatched }, c, 0);
                    }
                }
            });
            join_all(jobs).await;
            Ok(())
        })
        .await
    }

    /// Bibliothèques de films et de séries de tous les serveurs Plex joints, et de gregoarr s'il est lié.
    pub fn video_libraries(&self) -> Vec<VideoLibrary> {
        self.inner.all_video_libraries()
    }

    /// Films ou séries des bibliothèques données, chaque œuvre une seule fois (toutes ses copies
    /// réunies), triés par titre, et les serveurs injoignables. Erreur si aucun n'a répondu.
    pub async fn video_list(&self, library_ids: Vec<String>) -> Res<VideoListing> {
        let i = self.inner.clone();
        on_rt(async move {
            let known = i.all_video_libraries();
            let ranks = i.ranks();
            let jobs = library_ids.iter().map(|id| {
                let i = &i;
                let lib = known.iter().find(|l| &l.id == id);
                async move {
                    if let (Some((src, kind)), Some(lib)) = (crate::gvideo::parse_library(id), lib) {
                        return i.gregoarr_list(src, kind).await.map_err(|_| lib.server_name.clone());
                    }
                    let (Ok(Lib::Plex { source, section }), Some(lib)) = (parse_library(id), lib) else { return Ok(Vec::new()) };
                    let path = format!("/library/sections/{section}/all?includeGuids=1");
                    match tokio::time::timeout(LIST_TIMEOUT, i.plex_get(&source, &path)).await {
                        Ok(Ok(v)) => Ok(plex::video_items(&v, &source, lib.owned)),
                        _ => Err(lib.server_name.clone()),
                    }
                }
            });
            let answers = join_all(jobs).await;
            let mut unreachable: Vec<String> = answers.iter().filter_map(|a| a.as_ref().err().cloned()).collect();
            unreachable.sort();
            unreachable.dedup();
            if !answers.is_empty() && answers.iter().all(Result::is_err) {
                return Err(CoreError::msg(format!("Serveur injoignable : {}.", unreachable.join(", "))));
            }
            let all: Vec<VideoItem> = answers.into_iter().flatten().flatten().collect();
            let mut entries = group(all, |v| video_rank(&ranks, &v.source_id));
            entries.sort_by(|a, b| (norm(&a.item.title), a.item.year).cmp(&(norm(&b.item.title), b.item.year)));
            Ok(VideoListing { entries, unreachable })
        })
        .await
    }

    /// Sources gregoarr (liées par clé d'appareil) qui peuvent servir de la vidéo à cet iPhone.
    /// Une source injoignable, refusée ou sans « hls » n'apparaît pas.
    pub async fn video_sources(&self) -> Vec<VideoSource> {
        let i = self.inner.clone();
        on_rt(async move {
            let cands: Vec<_> = i
                .cfg()
                .subsonic
                .into_iter()
                .filter(|s| s.auth == "apikey")
                .filter_map(|s| i.secrets.get(&crate::store::key_subsonic(&s.id)).map(|k| (s, k)))
                .collect();
            let probes = cands.into_iter().map(|(s, key): (subsonic::SubCfg, String)| {
                let http = i.http.clone();
                async move {
                    let url = format!("{}{PREFIX}server", s.url.trim_end_matches('/'));
                    let r = http.get(url).bearer_auth(key).timeout(TIMEOUT).send().await.ok()?;
                    if !r.status().is_success() {
                        return None;
                    }
                    let v: Value = r.json().await.ok()?;
                    parse_server(&s.id, &s.name, &v)
                }
            });
            Ok::<_, crate::CoreError>(join_all(probes).await.into_iter().flatten().collect())
        })
        .await
        .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn f(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn mv(src: &str, id: &str, title: &str, year: u32) -> VideoItem {
        VideoItem {
            uid: format!("{src}|{id}"), source_id: src.into(), id: id.into(), kind: VideoKind::Movie, title: title.into(), original_title: String::new(), year, summary: String::new(),
            poster: None, backdrop: None, duration_ms: 6_000_000, view_offset_ms: 0, watched: false, last_viewed_at: 0, added_at: 0,
            tmdb: None, imdb: None, tvdb: None, show_id: None, show_title: String::new(), season: 0, episode: 0, leaf_count: 0, viewed_leaf_count: 0, genres: Vec::new(), owned: false,
        }
    }
    fn ids(mut v: VideoItem, tmdb: Option<&str>, imdb: Option<&str>) -> VideoItem {
        v.tmdb = tmdb.map(Into::into);
        v.imdb = imdb.map(Into::into);
        v
    }
    /// Partition : ensembles de (source, id), triés.
    fn parts(list: Vec<VideoItem>) -> Vec<Vec<(String, String)>> {
        let mut v: Vec<Vec<(String, String)>> = group(list, |_| 0).into_iter().map(|e| {
            let mut c: Vec<_> = e.copies.into_iter().map(|x| (x.source_id, x.id)).collect();
            c.sort();
            c
        }).collect();
        v.sort();
        v
    }
    fn orders<T: Clone>(v: &[T]) -> Vec<Vec<T>> {
        if v.len() <= 1 {
            return vec![v.to_vec()];
        }
        (0..v.len()).flat_map(|i| {
            let mut rest = v.to_vec();
            let x = rest.remove(i);
            orders(&rest).into_iter().map(move |mut o| {
                o.insert(0, x.clone());
                o
            })
        }).collect()
    }

    #[test]
    fn fiches_plex() {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(format!("{}/tests/fixtures/plex_movies.json", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap();
        let l = plex::video_items(&v, "plex:m", true);
        assert_eq!(l.len(), 3, "l'artiste est ignoré");
        let m = &l[0];
        assert_eq!((m.kind, m.title.as_str(), m.year, m.view_offset_ms, m.watched), (VideoKind::Movie, "La Cité perdue", 1999, 1_200_000, false));
        assert_eq!((m.tmdb.as_deref(), m.imdb.as_deref(), m.tvdb.as_deref()), (Some("101"), Some("tt0000101"), Some("9101")));
        assert_eq!(m.poster.as_deref(), Some("plex:m|/library/metadata/101/thumb/1"));
        let e = &l[1];
        assert_eq!((e.kind, e.show_title.as_str(), e.season, e.episode, e.watched), (VideoKind::Episode, "Les Voyageurs", 2, 5, true));
        assert_eq!(e.poster.as_deref(), Some("plex:m|/library/metadata/200/thumb/1"), "affiche de la série");
        assert!(l[2].watched, "série entièrement vue");
        assert_eq!(l[2].original_title, "The Travelers", "titre d'origine gardé pour la recherche");
        assert_eq!(m.original_title, "", "absent quand le serveur n'en donne pas");
        let secs = plex::parse_video_sections(&serde_json::from_str(&std::fs::read_to_string(format!("{}/tests/fixtures/plex_sections.json", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap());
        assert_eq!(secs, vec![("1".to_string(), "Films".to_string(), VideoKind::Movie)]);
    }

    #[test]
    fn regroupement_video() {
        // Même TMDB sur deux serveurs : une entrée, la copie du serveur maison d'abord.
        let mut maison = ids(mv("plex:b", "7", "La Cité perdue", 1999), Some("101"), None);
        maison.owned = true;
        let ami = ids(mv("plex:a", "1", "The Lost City", 1999), Some("101"), None);
        let g = group(vec![ami.clone(), maison.clone()], |v| rules::server_rank(v.owned, "remote"));
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].item.source_id, "plex:b");
        // TMDB différents, même titre et même année : deux œuvres (remake, homonyme).
        assert_eq!(parts(vec![ids(mv("plex:a", "1", "Dune", 2021), Some("1"), None), ids(mv("plex:b", "2", "Dune", 2021), Some("2"), None)]).len(), 2);
        // TMDB absent d'un côté : IMDB décide.
        assert_eq!(parts(vec![ids(mv("plex:a", "1", "X", 2000), Some("1"), Some("tt1")), ids(mv("plex:b", "2", "Y", 2000), None, Some("tt1"))]).len(), 1);
        // Sans identifiant : titre normalisé et année à ± 1.
        assert_eq!(parts(vec![mv("plex:a", "1", "Amélie", 2001), mv("plex:b", "2", "AMELIE", 2002)]).len(), 1);
        assert_eq!(parts(vec![mv("plex:a", "1", "Amélie", 2001), mv("plex:b", "2", "Amelie", 2004)]).len(), 2);
        assert_eq!(parts(vec![mv("plex:a", "1", "Amélie", 2001), mv("plex:b", "2", "Amelie", 0)]).len(), 2, "année inconnue d'un seul côté");
        // Film et série du même titre : jamais réunis.
        let mut show = mv("plex:b", "2", "Fargo", 1996);
        show.kind = VideoKind::Show;
        assert_eq!(parts(vec![mv("plex:a", "1", "Fargo", 1996), show]).len(), 2);
        // Deux éditions d'IMDB différents et une copie sans identifiant : jamais une seule
        // entrée, et le même résultat quel que soit l'ordre.
        let v = vec![ids(mv("plex:a", "1", "Solaris", 2002), None, Some("tt1")), ids(mv("plex:b", "2", "Solaris", 2002), None, Some("tt2")), mv("plex:c", "3", "Solaris", 2002)];
        let first = parts(v.clone());
        assert!(first.iter().all(|g| g.len() < 3), "{first:?}");
        for o in orders(&v) {
            assert_eq!(parts(o), first);
        }
        // Épisodes sans identifiant : série + saison + numéro.
        let ep = |src: &str, id: &str, show: &str, s: u32, e: u32| {
            let mut x = mv(src, id, "titre local", 0);
            x.kind = VideoKind::Episode;
            x.show_title = show.into();
            x.season = s;
            x.episode = e;
            x
        };
        assert_eq!(parts(vec![ep("plex:a", "1", "Les Voyageurs", 2, 5), ep("plex:b", "9", "les voyageurs", 2, 5)]).len(), 1);
        assert_eq!(parts(vec![ep("plex:a", "1", "Les Voyageurs", 2, 5), ep("plex:b", "9", "Les Voyageurs", 2, 6)]).len(), 2);
    }

    #[test]
    fn reprise_la_plus_recente() {
        let mut a = ids(mv("plex:a", "1", "X", 2000), Some("1"), None);
        a.view_offset_ms = 600_000;
        a.last_viewed_at = 100;
        let mut b = ids(mv("plex:b", "2", "X", 2000), Some("1"), None);
        b.view_offset_ms = 1_800_000;
        b.last_viewed_at = 200;
        let g = group(vec![a.clone(), b.clone()], |_| 0);
        assert_eq!((g[0].resume_ms, g[0].watched), (1_800_000, false));
        b.watched = true;
        let g = group(vec![a, b], |_| 0);
        assert_eq!((g[0].resume_ms, g[0].watched), (0, true), "vu en dernier : pas de reprise");
    }

    #[test]
    fn versions_et_chemins() {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(format!("{}/tests/fixtures/plex_movie_detail.json", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap();
        let copy = mv("plex:m", "101", "La Cité perdue", 1999);
        let l = plex::parse_versions(&v, &copy, "Maison");
        assert_eq!(l.len(), 2);
        assert_eq!((l[0].label.as_str(), l[0].part_id, l[0].media_index, l[0].height), ("4K · HEVC · 5.1", 5001, 0, 2160));
        assert_eq!(l[0].audio.iter().map(|a| (a.id, a.selected)).collect::<Vec<_>>(), vec![(2, true), (3, false)]);
        assert_eq!((l[0].subtitles[0].id, l[0].subtitles[0].forced, l[0].subtitles[0].language.as_str()), (4, true, "fra"));
        assert_eq!(l[1].label, "1080p · H264 · stéréo");
        assert_eq!(plex::part_select_path(5001, Some(3), Some(0)), "/library/parts/5001?allParts=1&audioStreamID=3&subtitleStreamID=0");
        assert_eq!(plex::video_stop_path("a-1").as_deref(), Some("/video/:/transcode/universal/stop?session=a-1"));
        assert!(plex::video_stop_path("../x").is_none());
        assert!(plex::progress_path("101", 5000).starts_with("/:/progress?key=101&"));
        assert!(is_key("101") && !is_key("1/../2") && !is_key(""));
    }

    #[test]
    fn methode_ios() {
        assert_eq!(ios_method(&f(&["direct"])), None, "le fichier d'origine ne se lit pas dans AVPlayer");
        assert_eq!(ios_method(&f(&[])), None);
        assert_eq!(ios_method(&f(&["direct", "hls"])), Some(VideoMethod::Hls));
        assert_eq!(ios_method(&f(&["HLS"])), None, "comparaison exacte");
    }

    #[test]
    fn reponse_server() {
        let direct = json!({"name":"gregoarr","version":"1.42.0","api":1,"sid":"0123456789abcdef0123456789abcdef","features":["direct"]});
        assert_eq!(parse_server("ss-a", "Maison", &direct), None);

        let hls = json!({"name":"gregoarr","api":1,"sid":"0123456789abcdef0123456789abcdef","features":["direct","hls"],"futur":true});
        let s = parse_server("ss-a", "Maison", &hls).unwrap();
        assert_eq!((s.source_id.as_str(), s.method, s.sid.as_deref()), ("ss-a", VideoMethod::Hls, Some("0123456789abcdef0123456789abcdef")));

        let sans_sid = json!({"api":1,"sid":"pas valide !","features":["hls"]});
        assert_eq!(parse_server("ss-a", "Maison", &sans_sid).unwrap().sid, None);

        assert_eq!(parse_server("ss-a", "Maison", &json!({"api":2,"features":["hls"]})), None, "API inconnue");
        assert_eq!(parse_server("ss-a", "Maison", &json!({"api":1})), None);
        assert_eq!(parse_server("ss-a", "Maison", &Value::Null), None);
    }

    /// Petit serveur HLS : `start.m3u8`, sa liste de segments et le segment d'initialisation.
    fn hls(master: &'static str, list: &'static str, init: &'static str) -> StreamInfo {
        use std::io::{Read, Write};
        let s = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/start.m3u8", s.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in s.incoming() {
                let mut c = c.unwrap();
                let mut b = [0u8; 4096];
                let n = c.read(&mut b).unwrap_or(0);
                let path = String::from_utf8_lossy(&b[..n]).split(' ').nth(1).unwrap_or("").to_string();
                let body = if path.ends_with("start.m3u8") { master } else if path.ends_with("m3u8") { list } else { init };
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        StreamInfo { url, headers: Default::default(), transcoded: true, session: None, h264_instead: false }
    }

    #[test]
    fn format_du_hevc() {
        const TS: &str = "#EXTM3U\n#EXTINF:1,\n0.ts\n";
        const MP4: &str = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:1,\n0.m4s\n";
        const HEVC: &str = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1,CODECS=\"hvc1.2.4.L120\"\ns/index.m3u8\n";
        const AVC: &str = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1,CODECS=\"avc1.640028\"\ns/index.m3u8\n";
        let ok = |s: StreamInfo| crate::runtime().block_on(async { hevc_stream(&reqwest::Client::new(), &s).await });
        assert!(ok(hls(HEVC, MP4, "ftyp stsd hvc1")).unwrap().ends_with("/s/index.m3u8"), "liste déjà ouverte");
        assert!(ok(hls(HEVC, MP4, "ftyp stsd hev1")).is_none(), "étiquette refusée par AVPlayer");
        assert!(ok(hls(HEVC, TS, "")).is_none(), "HEVC en MPEG-TS");
        assert!(ok(hls(AVC, TS, "")).is_some(), "le serveur a choisi le H.264");
        assert!(ok(hls("non", TS, "")).is_none());
    }
}

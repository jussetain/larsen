//! Fiche complète d'une œuvre, épisode à voir, épisodes voisins, choix des pistes par langue.

use crate::model::*;
use crate::util::norm;
use crate::video::{entry_of, is_key, ranked_group, reached, video_rank, LIST_TIMEOUT};
use crate::{is_plex, on_rt, plex, store, CoreError, Inner, LarsenCore, Res};
use futures::future::join_all;
use std::collections::HashMap;
use std::path::PathBuf;

/// Épisode à proposer par « Lire » sur une série (épisodes dans l'ordre) : celui commencé en
/// dernier, sinon celui qui suit le dernier vu, sinon le premier non vu, sinon le premier. Les
/// épisodes spéciaux (saison 0) ne passent qu'en dernier recours.
pub fn next_to_watch(eps: &[VideoEntry]) -> Option<usize> {
    let seen = |e: &VideoEntry| e.copies.iter().map(|c| c.last_viewed_at).max().unwrap_or(0);
    let regular = |i: &usize| eps[*i].item.season > 0;
    let todo = |i: &usize| !eps[*i].watched;
    let all = || 0..eps.len();
    if let Some(i) = all().filter(|i| todo(i) && eps[*i].resume_ms > 0).max_by_key(|i| seen(&eps[*i])) {
        // Commencé puis abandonné avant d'autres épisodes vus depuis : on suit le plus récent.
        if all().filter(|j| eps[*j].watched).all(|j| seen(&eps[j]) <= seen(&eps[i])) {
            return Some(i);
        }
    }
    let last = all().filter(|i| regular(i) && eps[*i].watched && seen(&eps[*i]) > 0).max_by_key(|i| (seen(&eps[*i]), *i));
    last.and_then(|l| (l + 1..eps.len()).find(|i| regular(i) && todo(i)))
        .or_else(|| all().find(|i| regular(i) && todo(i)))
        .or_else(|| all().find(|i| todo(i) && !all().any(|j| regular(&j))))
        .or_else(|| all().find(regular))
        .or_else(|| all().next())
}

/// Code de langue ramené à deux lettres (« fre », « fra », « fr-CA » → « fr »).
pub fn lang2(code: &str) -> String {
    let c = code.to_ascii_lowercase();
    let c = c.split(['-', '_']).next().unwrap_or("");
    match c {
        "fra" | "fre" => "fr",
        "eng" => "en",
        "deu" | "ger" => "de",
        "spa" => "es",
        "ita" => "it",
        "por" => "pt",
        "jpn" => "ja",
        "kor" => "ko",
        "zho" | "chi" => "zh",
        "nld" | "dut" => "nl",
        "rus" => "ru",
        "ara" => "ar",
        x => x,
    }
    .to_string()
}

/// Pistes à demander, d'après les langues voulues. Une langue absente du fichier laisse le choix
/// du serveur (audio) ; pour les sous-titres : les forcés suffisent quand l'audio est déjà dans
/// la langue des sous-titres.
pub fn choose_tracks(v: &VideoVersion, want: &VideoLanguages) -> VideoTracks {
    let current = |l: &[VideoTrackOption]| l.iter().find(|t| t.selected).cloned();
    let first = |l: &[VideoTrackOption], keep: &dyn Fn(&VideoTrackOption) -> bool| l.iter().find(|t| keep(t) && t.selected).or_else(|| l.iter().find(|t| keep(t))).cloned();
    let audio = if want.audio.is_empty() { None } else { first(&v.audio, &|t| lang2(&t.language) == lang2(&want.audio)) };
    let heard = audio.clone().or_else(|| current(&v.audio)).or_else(|| v.audio.first().cloned()).map(|t| lang2(&t.language)).unwrap_or_default();
    let forced = |lang: &str| first(&v.subtitles, &|t| t.forced && lang2(&t.language) == lang).map_or(0, |t| t.id);
    let subtitle = match want.subtitles.as_str() {
        "" => None,
        "off" => Some(0),
        "forced" => Some(forced(&heard)),
        lang if lang2(lang) == heard => Some(forced(&heard)),
        lang => {
            let l = lang2(lang);
            Some(first(&v.subtitles, &|t| !t.forced && lang2(&t.language) == l).map_or_else(|| forced(&l), |t| t.id))
        }
    };
    // Déjà le choix du serveur : rien à changer.
    let sub_now = current(&v.subtitles).map_or(0, |t| t.id);
    VideoTracks { audio: audio.filter(|t| !t.selected).map(|t| t.id), subtitle: subtitle.filter(|s| *s != sub_now) }
}

/// Clé d'une série pour retenir ses langues ; vide pour un film.
fn show_key(v: &VideoItem) -> String {
    match v.kind {
        VideoKind::Movie => String::new(),
        VideoKind::Show => norm(&v.title),
        _ => norm(&v.show_title),
    }
}

impl Inner {
    fn choices_path(&self) -> PathBuf {
        self.dir.join("video-langues.json")
    }

    async fn plex_related(&self, c: &VideoItem) -> Vec<VideoItem> {
        let path = format!("/library/metadata/{}/related?includeGuids=1&count=20", c.id);
        let Ok(Ok(v)) = tokio::time::timeout(LIST_TIMEOUT, self.plex_get(&c.source_id, &path)).await else { return Vec::new() };
        let mut out = plex::video_items(&v, &c.source_id, c.owned);
        for h in crate::util::arr(&v["MediaContainer"], "Hub") {
            out.extend(crate::util::arr(h, "Metadata").iter().filter_map(|m| plex::video_item(m, &c.source_id, c.owned)));
        }
        out.retain(|x| x.id != c.id && matches!(x.kind, VideoKind::Movie | VideoKind::Show));
        out
    }

    /// Copies Plex de la même œuvre qu'un élément gregoarr (lien larsen://).
    pub(crate) async fn plex_twins(&self, it: &VideoItem) -> Vec<VideoItem> {
        let want = if it.kind == VideoKind::Movie { VideoKind::Movie } else { VideoKind::Show };
        let title = if it.kind == VideoKind::Episode { &it.show_title } else { &it.title };
        let libs: Vec<VideoLibrary> = self.cfg().plex_video_libraries.into_iter().filter(|l| l.kind == want).collect();
        let jobs = libs.iter().map(|l| async move {
            let section = l.id.rsplit('/').next()?;
            let path = format!("/library/sections/{section}/all?includeGuids=1&title={}", crate::util::enc(title));
            let v = tokio::time::timeout(LIST_TIMEOUT, self.plex_get(&l.source_id, &path)).await.ok()?.ok()?;
            Some(plex::video_items(&v, &l.source_id, l.owned))
        });
        let found: Vec<VideoItem> = join_all(jobs).await.into_iter().flatten().flatten().collect();
        if it.kind != VideoKind::Episode {
            return found;
        }
        let shows: Vec<VideoItem> = found.into_iter().filter(|s| norm(&s.title) == norm(title)).collect();
        self.show_episodes(&shows).await.unwrap_or_default().into_iter().filter(|e| e.season == it.season && e.episode == it.episode).collect()
    }

    /// Tous les épisodes des copies d'une série.
    async fn show_episodes(&self, shows: &[VideoItem]) -> Res<Vec<VideoItem>> {
        let jobs = shows.iter().map(|c| async move {
            let id = match c.kind {
                VideoKind::Show => c.id.clone(),
                _ => c.show_id.clone()?,
            };
            if !is_key(&id) {
                return None;
            }
            if !is_plex(&c.source_id) {
                return self.gregoarr_episodes(&c.source_id, &id).await.ok();
            }
            let path = format!("/library/metadata/{id}/allLeaves?includeGuids=1");
            let v = tokio::time::timeout(LIST_TIMEOUT, self.plex_get(&c.source_id, &path)).await.ok()?.ok()?;
            Some(plex::video_items(&v, &c.source_id, c.owned))
        });
        Ok(reached(join_all(jobs).await)?.into_iter().flatten().collect())
    }
}

#[uniffi::export]
impl LarsenCore {
    /// Fiche complète : œuvre relue sur toutes ses copies, distribution, notes, titres associés.
    pub async fn video_details(&self, copies: Vec<VideoItem>) -> Res<VideoDetails> {
        let i = self.inner.clone();
        on_rt(async move {
            if copies.is_empty() {
                return Err(CoreError::msg("Vidéo invalide."));
            }
            let ranks = i.ranks();
            let jobs = copies.iter().map(|c| {
                let i = &i;
                async move {
                    if !is_plex(&c.source_id) || !is_key(&c.id) {
                        return None;
                    }
                    let path = format!("/library/metadata/{}?includeGuids=1", c.id);
                    tokio::time::timeout(LIST_TIMEOUT, i.plex_get(&c.source_id, &path)).await.ok()?.ok()
                }
            });
            let related = join_all(copies.iter().filter(|c| is_plex(&c.source_id) && is_key(&c.id) && matches!(c.kind, VideoKind::Movie | VideoKind::Show)).map(|c| i.plex_related(c)));
            let (answers, related) = futures::future::join(join_all(jobs), related).await;
            if answers.iter().all(Option::is_none) && copies.iter().all(|c| is_plex(&c.source_id)) {
                return Err(CoreError::msg("Aucun serveur ne répond. Vérifiez le réseau, puis réessayez."));
            }
            let mut fresh: Vec<VideoItem> = Vec::new();
            let mut raw: Vec<(String, serde_json::Value)> = Vec::new();
            for (old, v) in copies.iter().zip(answers) {
                let m = v.as_ref().and_then(|v| plex::items(v).first().cloned());
                fresh.push(m.as_ref().and_then(|m| plex::video_item(m, &old.source_id, old.owned)).unwrap_or_else(|| old.clone()));
                raw.extend(m.map(|m| (old.source_id.clone(), m)));
            }
            raw.sort_by_key(|(src, _)| video_rank(&ranks, src));
            let entry = entry_of(fresh, |v| video_rank(&ranks, &v.source_id));
            let mut d = plex::details_of(&serde_json::Value::Null, "", entry);
            // La copie préférée d'abord ; les autres remplissent ce qui manque.
            for (src, m) in &raw {
                let x = plex::details_of(m, src, d.entry.clone());
                for (a, b) in [(&mut d.tagline, x.tagline), (&mut d.content_rating, x.content_rating), (&mut d.studio, x.studio)] {
                    if a.is_empty() {
                        *a = b;
                    }
                }
                if d.genres.is_empty() { d.genres = x.genres }
                if d.directors.is_empty() { d.directors = x.directors }
                if d.cast.is_empty() { d.cast = x.cast }
                if d.ratings.is_empty() { d.ratings = x.ratings }
            }
            if d.genres.is_empty() {
                d.genres = d.entry.item.genres.clone();
            }
            // Titres associés : dans l'ordre du serveur, une seule fois chacun.
            let flat: Vec<VideoItem> = related.into_iter().flatten().collect();
            let place: HashMap<String, usize> = flat.iter().enumerate().rev().map(|(k, v)| (v.uid.clone(), k)).collect();
            d.related = ranked_group(flat, &ranks);
            d.related.sort_by_key(|e| e.copies.iter().filter_map(|c| place.get(&c.uid)).min().copied());
            d.related.truncate(20);
            Ok(d)
        })
        .await
    }

    /// Tous les épisodes d'une série, dans l'ordre (spéciaux au début), à partir des copies de
    /// la série, d'une saison ou d'un épisode.
    pub async fn video_episodes(&self, copies: Vec<VideoItem>) -> Res<Vec<VideoEntry>> {
        let i = self.inner.clone();
        on_rt(async move {
            let ranks = i.ranks();
            let mut out = ranked_group(i.show_episodes(&copies).await?, &ranks);
            out.sort_by_key(|e| (e.item.season, e.item.episode));
            Ok(out)
        })
        .await
    }

    /// Rang de l'épisode que « Lire » doit lancer (liste de `video_episodes`).
    pub fn video_next(&self, episodes: Vec<VideoEntry>) -> Option<u32> {
        next_to_watch(&episodes).map(|i| i as u32)
    }

    pub fn video_languages(&self) -> VideoLanguages {
        self.inner.cfg().video_languages
    }

    pub fn set_video_languages(&self, languages: VideoLanguages) {
        self.inner.update(|c| c.video_languages = languages);
    }

    /// Pistes à demander pour cette version : le choix retenu pour la série, sinon les langues
    /// préférées des réglages.
    pub fn video_tracks(&self, version: VideoVersion) -> VideoTracks {
        let mut want = self.inner.cfg().video_languages;
        let kept: HashMap<String, VideoLanguages> = store::read_json(&self.inner.choices_path()).unwrap_or_default();
        if let Some(k) = kept.get(&show_key(&version.copy)).filter(|_| !show_key(&version.copy).is_empty()) {
            if !k.audio.is_empty() {
                want.audio = k.audio.clone();
            }
            if !k.subtitles.is_empty() {
                want.subtitles = k.subtitles.clone();
            }
        }
        choose_tracks(&version, &want)
    }

    /// Retient, pour la série, les langues choisies pendant la lecture (sans effet pour un film).
    pub fn video_remember(&self, item: VideoItem, audio: Option<String>, subtitles: Option<String>) {
        let key = show_key(&item);
        if key.is_empty() {
            return;
        }
        let mut kept: HashMap<String, VideoLanguages> = store::read_json(&self.inner.choices_path()).unwrap_or_default();
        let e = kept.entry(key).or_default();
        if let Some(a) = audio {
            e.audio = a;
        }
        if let Some(s) = subtitles {
            e.subtitles = s;
        }
        store::write_json(&self.inner.choices_path(), &kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(season: u32, n: u32, watched: bool, resume: u64, seen: i64) -> VideoEntry {
        let v = VideoItem {
            uid: format!("plex:a|{season}{n}"), source_id: "plex:a".into(), id: format!("{season}{n}"), kind: VideoKind::Episode, title: format!("E{n}"), original_title: String::new(),
            year: 0, summary: String::new(), poster: None, backdrop: None, duration_ms: 100, view_offset_ms: resume, watched, last_viewed_at: seen, added_at: 0,
            tmdb: None, imdb: None, tvdb: None, show_id: Some("9".into()), show_title: "Série".into(), season, episode: n, leaf_count: 0, viewed_leaf_count: 0, genres: vec![], owned: true,
        };
        VideoEntry { item: v.clone(), copies: vec![v], resume_ms: resume, watched }
    }

    #[test]
    fn episode_a_voir() {
        // Jamais commencée : premier épisode, pas les spéciaux.
        assert_eq!(next_to_watch(&[ep(0, 1, false, 0, 0), ep(1, 1, false, 0, 0), ep(1, 2, false, 0, 0)]), Some(1));
        // En cours.
        assert_eq!(next_to_watch(&[ep(1, 1, true, 0, 10), ep(1, 2, false, 40, 20), ep(1, 3, false, 0, 0)]), Some(1));
        // Dernier vu, puis le suivant, même si un ancien a été sauté.
        assert_eq!(next_to_watch(&[ep(1, 1, false, 0, 0), ep(1, 2, true, 0, 30), ep(2, 1, false, 0, 0)]), Some(2));
        // Commencé il y a longtemps, d'autres vus depuis : on suit le plus récent.
        assert_eq!(next_to_watch(&[ep(1, 1, false, 40, 5), ep(1, 2, true, 0, 30), ep(1, 3, false, 0, 0)]), Some(2));
        // Fini : reste un sauté ; tout vu : le premier.
        assert_eq!(next_to_watch(&[ep(1, 1, false, 0, 0), ep(1, 2, true, 0, 30)]), Some(0));
        assert_eq!(next_to_watch(&[ep(1, 1, true, 0, 5), ep(1, 2, true, 0, 30)]), Some(0));
        assert_eq!(next_to_watch(&[]), None);
    }

    fn version() -> VideoVersion {
        let t = |id: i64, l: &str, selected: bool, forced: bool| VideoTrackOption { id, label: l.into(), language: l.into(), selected, forced };
        VideoVersion {
            copy: ep(1, 1, false, 0, 0).item, server_name: "A".into(), media_index: 0, part_id: 1, label: String::new(), width: 0, height: 0,
            audio: vec![t(1, "eng", true, false), t(2, "fra", false, false)],
            subtitles: vec![t(3, "fre", false, true), t(4, "fra", false, false), t(5, "eng", true, false)],
            markers: vec![], chapters: vec![], native: true, part_key: "/p".into(), size: 0, bitrate: 0, hevc: false,
        }
    }

    #[test]
    fn langues() {
        let pick = |a: &str, s: &str| {
            let r = choose_tracks(&version(), &VideoLanguages { audio: a.into(), subtitles: s.into() });
            (r.audio, r.subtitle)
        };
        assert_eq!(pick("", ""), (None, None), "choix du serveur");
        assert_eq!(pick("fr", ""), (Some(2), None));
        assert_eq!(pick("eng", ""), (None, None), "déjà choisie");
        assert_eq!(pick("ja", ""), (None, None), "langue absente");
        assert_eq!(pick("", "off"), (None, Some(0)));
        assert_eq!(pick("", "fr"), (None, Some(4)), "anglais sous-titré");
        assert_eq!(pick("fr", "fr"), (Some(2), Some(3)), "audio déjà en français : forcés seulement");
        assert_eq!(pick("fr", "forced"), (Some(2), Some(3)));
        assert_eq!(pick("", "forced"), (None, Some(0)), "pas de forcés en anglais");
        assert_eq!(pick("", "en"), (None, Some(0)));
        assert_eq!(pick("", "de"), (None, Some(0)));
    }

    #[test]
    fn choix_retenu_par_serie() {
        let dir = std::env::temp_dir().join(format!("larsen-core-test-langues-{}", uuid::Uuid::new_v4().simple()));
        let core = LarsenCore::new(dir.to_string_lossy().into(), std::sync::Arc::new(crate::store::tests::MemStore::default()));
        core.set_video_languages(VideoLanguages { audio: "en".into(), subtitles: "off".into() });
        assert_eq!(core.video_tracks(version()), VideoTracks { audio: None, subtitle: Some(0) });
        core.video_remember(version().copy, Some("fr".into()), None);
        assert_eq!(core.video_tracks(version()), VideoTracks { audio: Some(2), subtitle: Some(0) });
        let mut film = version().copy;
        film.kind = VideoKind::Movie;
        core.video_remember(film.clone(), Some("de".into()), None);
        assert_eq!(core.video_tracks(VideoVersion { copy: film, ..version() }), VideoTracks { audio: None, subtitle: Some(0) }, "rien de retenu pour un film");
        let _ = std::fs::remove_dir_all(dir);
    }
}

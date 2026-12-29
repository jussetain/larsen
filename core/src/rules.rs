//! Règles communes exposées à l'app : elles vivent dans `larsen_index::rules` (partagé avec
//! l'ordinateur) ; ici, seulement la conversion des objets de l'app.

use crate::model::{Track, VolumeMode};
use crate::{check_id, is_plex, on_rt, plex, CoreError, LarsenCore};
use larsen_index::matching::Query;
use larsen_index::rules::{self, Gains, Leveling, Song};
use larsen_index::search::Catalog;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

pub use larsen_index::rules::{server_rank, smooth_latency, subsonic_rank};

fn song(t: &Track) -> Song<'_> {
    Song { source: &t.source_id, album_id: t.album_id.as_deref(), artist: &t.artist, album: &t.album, disc: t.disc_number, number: t.track_number }
}

/// Vidéo vue, ou écoute comptée par le serveur : à 90 % de la durée.
#[uniffi::export]
pub fn playback_done(position_ms: u64, duration_ms: u64) -> bool {
    rules::playback_done(position_ms, duration_ms)
}

/// Épisode suivant enchaîné tout seul ? Jamais plus de 3 de suite sans action de la personne.
#[uniffi::export]
pub fn auto_next_allowed(enabled: bool, chained: u32) -> bool {
    rules::auto_next_allowed(enabled, chained)
}

/// Écoute à envoyer à Last.fm.
#[uniffi::export]
pub fn lastfm_due(listened_secs: f64, duration_secs: f64) -> bool {
    rules::lastfm_due(listened_secs, duration_secs)
}

/// Deux titres du même album (même s'ils ne se suivent pas dans l'album).
#[uniffi::export]
pub fn same_album(a: Track, b: Track) -> bool {
    rules::same_album(song(&a), song(&b))
}

/// Durée du fondu entre deux titres : celle du réglage, aucune dans un même album.
#[uniffi::export]
pub fn fade_between(setting_secs: f64, a: Track, b: Track) -> f64 {
    rules::fade_between(setting_secs, song(&a), song(&b))
}

/// Volume d'un titre, d'après ses voisins dans la file : facteur linéaire, au-dessus de 1 pour un
/// titre trop calme.
fn level_factor(mode: VolumeMode, t: &Track, previous: Option<&Track>, next: Option<&Track>, known: Option<Gains>, preamp: f64) -> f32 {
    let mode = match mode {
        VolumeMode::Off => Leveling::Off,
        VolumeMode::Track => Leveling::Track,
        VolumeMode::Album => Leveling::Album,
        VolumeMode::Auto => Leveling::Auto,
    };
    let ordered = rules::album_in_order(previous.map(song), song(t), next.map(song));
    10f64.powf(rules::level_db(mode, ordered, known.unwrap_or_else(|| gains(t)), preamp) / 20.0) as f32
}

fn gains(t: &Track) -> Gains {
    Gains { track: t.gain_db.map(f64::from), album: t.album_gain_db.map(f64::from), track_peak: t.peak.map(f64::from), album_peak: t.album_peak.map(f64::from) }
}

/// Volumes appris titre par titre (uid), quand la liste du serveur ne les donnait pas.
#[derive(Default)]
pub struct Levels(Mutex<HashMap<String, Gains>>);

#[uniffi::export]
impl LarsenCore {
    /// Facteur de volume d'un titre d'après ses voisins dans la file. Au-dessus de 1 : à amplifier.
    pub fn level_factor(&self, mode: VolumeMode, track: Track, previous: Option<Track>, next: Option<Track>, preamp_db: f64) -> f32 {
        let known = self.inner.levels.0.lock().unwrap().get(&track.uid).copied();
        level_factor(mode, &track, previous.as_ref(), next.as_ref(), known, preamp_db)
    }

    /// Demande au serveur le volume mesuré d'un titre si la liste ne le donnait pas (Plex ne
    /// l'écrit que dans la fiche du titre). Une seule fois par titre ; vrai si on vient de l'apprendre.
    pub async fn learn_level(&self, track: Track) -> bool {
        if !is_plex(&track.source_id) || track.gain_db.is_some() || track.album_gain_db.is_some() {
            return false;
        }
        let i = self.inner.clone();
        if i.levels.0.lock().unwrap().contains_key(&track.uid) {
            return false;
        }
        on_rt(async move {
            let id = check_id(&track.id)?;
            let v = i.plex_get(&track.source_id, &format!("/library/metadata/{id}")).await?;
            let Some(t) = plex::tracks_of(&v, &track.source_id).into_iter().next() else { return Ok(false) };
            let g = gains(&t);
            i.levels.0.lock().unwrap().insert(track.uid, g);
            Ok::<_, CoreError>(g != Gains::default())
        })
        .await
        .unwrap_or(false)
    }
}

/// Recherche parmi des œuvres déjà chargées (films, séries) : même règle que la musique, sur le
/// titre et le titre d'origine. `titles` : les titres de chaque œuvre (toutes ses copies). Rend
/// les indices de celles qui répondent, les meilleures d'abord.
#[uniffi::export]
pub fn match_titles(query: String, titles: Vec<Vec<String>>) -> Vec<u32> {
    let q = Query::new(&query);
    if q.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(u32, u32)> = titles
        .iter()
        .enumerate()
        .filter_map(|(i, ts)| ts.iter().filter(|t| !t.is_empty()).filter_map(|t| q.score(&[t])).min().map(|s| (s, i as u32)))
        .collect();
    hits.sort();
    hits.into_iter().map(|(_, i)| i).collect()
}

/// Films et séries prêts pour la recherche à chaque lettre : construit une fois par liste
/// chargée, il rend les rangs des œuvres trouvées, les meilleures d'abord.
#[derive(uniffi::Object)]
pub struct TitleIndex(Catalog);

#[uniffi::export]
impl TitleIndex {
    /// Pour chaque œuvre, ses titres (quatre au plus, le principal en premier) et son année.
    #[uniffi::constructor]
    pub fn new(titles: Vec<Vec<String>>, years: Vec<u32>) -> Self {
        let mut c = Catalog::default();
        for (i, t) in titles.iter().enumerate() {
            let t: Vec<&str> = t.iter().map(String::as_str).collect();
            c.add(&t, years.get(i).copied().unwrap_or(0) as i64);
        }
        TitleIndex(c.done())
    }

    pub fn search(&self, query: String, limit: u32) -> Vec<u32> {
        let hits = self.0.search(&Query::new(&query), limit as usize, &AtomicBool::new(false));
        hits.unwrap_or_default().into_iter().map(|h| h.at as u32).collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn t(src: &str, album: &str, disc: u32, n: u32) -> Track {
        Track {
            uid: format!("{src}|{album}{disc}{n}"), source_id: src.into(), id: format!("{album}{disc}{n}"), title: format!("Titre {n}"), artist: "Air".into(),
            album: album.into(), album_id: Some(album.into()), artist_id: None, duration_ms: 200_000, track_number: n, disc_number: disc, artwork: None,
            rating: 0, liked: false, part_key: None, codec: String::new(), bitrate: 0, guid: None, mbid: None, gain_db: Some(-6.0),
            album_gain_db: Some(-12.0), peak: None, album_peak: None, playlist_item_id: None,
        }
    }

    #[test]
    fn fondu() {
        assert_eq!(fade_between(6.0, t("a", "X", 1, 1), t("a", "Y", 1, 1)), 6.0);
        assert_eq!(fade_between(6.0, t("a", "X", 1, 1), t("a", "X", 1, 7)), 0.0, "même album, même sans se suivre");
        assert_eq!(fade_between(6.0, t("a", "X", 1, 1), t("b", "X", 1, 2)), 0.0, "même album sur deux serveurs");
    }

    #[test]
    fn volume_du_titre() {
        let f = |m, x: &Track, before: Option<Track>, after: Option<Track>, known| (level_factor(m, x, before.as_ref(), after.as_ref(), known, 0.0) * 1000.0).round();
        let x = t("a", "X", 1, 3);
        assert_eq!(f(VolumeMode::Auto, &x, Some(t("a", "X", 1, 2)), None, None), 251.0, "album lu dans l'ordre");
        assert_eq!(f(VolumeMode::Auto, &x, Some(t("a", "X", 1, 8)), Some(t("a", "Y", 1, 4)), None), 501.0, "file mélangée : gain du titre");
        assert_eq!(f(VolumeMode::Off, &x, None, None, None), 1000.0);
        let mut quiet = x.clone();
        (quiet.gain_db, quiet.album_gain_db, quiet.peak) = (Some(6.0), None, Some(0.708));
        assert_eq!(f(VolumeMode::Track, &quiet, None, None, None), 1412.0, "remonté jusqu'à son pic");
        (quiet.gain_db, quiet.peak) = (None, None);
        assert_eq!(f(VolumeMode::Track, &quiet, None, None, None), 501.0, "jamais mesuré");
        assert_eq!(f(VolumeMode::Track, &quiet, None, None, Some(Gains { track: Some(-12.0), ..Default::default() })), 251.0, "appris depuis la fiche du titre");
    }

    #[test]
    fn recherche_video() {
        let l = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let all = vec![l(&["Le Voyage de Chihiro", "Sen to Chihiro no kamikakushi"]), l(&["The Queen’s Gambit", ""]), l(&["Matrix", "The Matrix"]), l(&["Matrix Reloaded"])];
        let m = |q: &str| match_titles(q.into(), all.clone());
        assert_eq!(m("matrix"), vec![2, 3], "le titre exact d'abord");
        assert_eq!(m("sen to chihiro"), vec![0], "titre d'origine");
        assert_eq!(m("queens gambit"), vec![1]);
        assert_eq!(m("matirx"), vec![2, 3], "faute de frappe");
        assert!(m("trix").is_empty(), "un bout de mot au milieu ne répond pas");
        assert!(m(" ").is_empty());
    }
}

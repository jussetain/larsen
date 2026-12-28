//! Règles de lecture communes à l'iPhone et à l'ordinateur, sans réseau : quelle copie choisir,
//! quand une écoute ou une vidéo compte, quel réglage de volume appliquer. Chaque règle vit ici
//! une seule fois, avec ses cas de test ; l'app ne fait que les appeler.

use crate::matching::Query;
use crate::model::{Track, VolumeMode};
use larsen_index::dedupe::album_key;

/// Préférence d'une copie selon son serveur (plus petit = meilleur) : à soi, puis connexion
/// locale, ajoutée à la main, distante, relais. À égalité, la latence départage (`Inner::rank`).
pub fn server_rank(owned: bool, kind: &str) -> u8 {
    let link = match kind {
        "local" => 0,
        "manual" => 1,
        "remote" => 2,
        "relay" => 3,
        _ => 2,
    };
    if owned { link } else { 10 + link }
}

/// Latence retenue après une nouvelle mesure : on descend tout de suite, on remonte lentement
/// (une grosse réponse prend du temps sans que le serveur soit lent).
pub fn smooth_latency(old: Option<u32>, new: u32) -> u32 {
    match old {
        Some(o) if new > o => ((o as u64 * 7 + new as u64) / 8) as u32,
        _ => new,
    }
}

/// Vidéo vue, ou écoute comptée par le serveur : à 90 % de la durée.
#[uniffi::export]
pub fn playback_done(position_ms: u64, duration_ms: u64) -> bool {
    duration_ms > 0 && position_ms as u128 * 10 >= duration_ms as u128 * 9
}

/// Épisode suivant enchaîné tout seul ? Jamais plus de 3 de suite sans action de la personne.
#[uniffi::export]
pub fn auto_next_allowed(enabled: bool, chained: u32) -> bool {
    enabled && chained < 3
}

/// Écoute à envoyer à Last.fm : titre de plus de 30 s, écouté à moitié ou pendant 4 minutes.
#[uniffi::export]
pub fn lastfm_due(listened_secs: f64, duration_secs: f64) -> bool {
    duration_secs > 30.0 && listened_secs >= (duration_secs / 2.0).min(240.0)
}

/// Deux titres du même album (même s'ils ne se suivent pas dans l'album).
#[uniffi::export]
pub fn same_album(a: Track, b: Track) -> bool {
    match (&a.album_id, &b.album_id) {
        (Some(x), Some(y)) if a.source_id == b.source_id => x == y,
        // Copies prises sur deux serveurs : par le texte.
        _ => !a.album.is_empty() && album_key(&a.artist, &a.album) == album_key(&b.artist, &b.album),
    }
}

/// `b` suit `a` dans l'ordre de l'album.
fn follows(a: &Track, b: &Track) -> bool {
    let next = (b.disc_number == a.disc_number && b.track_number == a.track_number + 1) || (b.disc_number == a.disc_number + 1 && b.track_number == 1);
    a.track_number > 0 && next && same_album(a.clone(), b.clone())
}

/// Durée du fondu entre deux titres : celle du réglage, aucune dans un même album.
#[uniffi::export]
pub fn fade_between(setting_secs: f64, a: Track, b: Track) -> f64 {
    if same_album(a, b) { 0.0 } else { setting_secs.max(0.0) }
}

/// Facteur de volume d'un titre (ReplayGain), entre 0 et 1 : on atténue ce qui est trop fort, on
/// n'amplifie jamais. Auto : gain de l'album quand il est lu dans l'ordre (le titre d'avant ou
/// d'après dans la file est son voisin d'album), sinon gain du titre.
#[uniffi::export]
pub fn volume_factor(mode: VolumeMode, track: Track, previous: Option<Track>, next: Option<Track>) -> f32 {
    let album = match mode {
        VolumeMode::Off => return 1.0,
        VolumeMode::Track => false,
        VolumeMode::Album => true,
        VolumeMode::Auto => previous.is_some_and(|p| follows(&p, &track)) || next.is_some_and(|n| follows(&track, &n)),
    };
    let gain = if album { track.album_gain_db.or(track.gain_db) } else { track.gain_db.or(track.album_gain_db) };
    match gain {
        Some(g) if g.is_finite() && g < 0.0 => 10f32.powf(g / 20.0),
        _ => 1.0,
    }
}

/// Recherche parmi des œuvres déjà chargées (films, séries) : même règle que la musique, sur le
/// titre et le titre d'origine. `titles` : les titres de chaque œuvre (toutes ses copies). Rend
/// les indices de celles qui répondent, les meilleures d'abord.
#[uniffi::export]
pub fn match_titles(query: String, titles: Vec<Vec<String>>) -> Vec<u32> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let q = Query::new(&query);
    let mut hits: Vec<(u32, u32)> = titles
        .iter()
        .enumerate()
        .filter_map(|(i, ts)| ts.iter().filter(|t| !t.is_empty()).filter_map(|t| q.score(&[t])).min().map(|s| (s, i as u32)))
        .collect();
    hits.sort();
    hits.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn t(src: &str, album: &str, disc: u32, n: u32) -> Track {
        Track {
            uid: format!("{src}|{album}{disc}{n}"), source_id: src.into(), id: format!("{album}{disc}{n}"), title: format!("Titre {n}"), artist: "Air".into(),
            album: album.into(), album_id: Some(album.into()), artist_id: None, duration_ms: 200_000, track_number: n, disc_number: disc, artwork: None,
            rating: 0, liked: false, part_key: None, codec: String::new(), bitrate: 0, guid: None, mbid: None, gain_db: Some(-6.0),
            album_gain_db: Some(-12.0), playlist_item_id: None,
        }
    }

    #[test]
    fn preference_des_copies() {
        let order = [(true, "local"), (true, "manual"), (true, "remote"), (true, "relay"), (false, "local"), (false, "manual"), (false, "remote"), (false, "relay")];
        let ranks: Vec<u8> = order.iter().map(|(o, k)| server_rank(*o, k)).collect();
        assert!(ranks.windows(2).all(|w| w[0] < w[1]), "à soi d'abord, puis local, manuel, distant, relais");
        assert_eq!(smooth_latency(None, 80), 80);
        assert_eq!(smooth_latency(Some(80), 20), 20);
        assert_eq!(smooth_latency(Some(80), 880), 180, "une réponse lente ne déclasse pas d'un coup");
    }

    #[test]
    fn seuils() {
        assert!(!playback_done(89_999, 100_000));
        assert!(playback_done(90_000, 100_000));
        assert!(!playback_done(10, 0), "durée inconnue");
        assert!(auto_next_allowed(true, 2) && !auto_next_allowed(true, 3) && !auto_next_allowed(false, 0));
        assert!(!lastfm_due(30.0, 30.0), "30 s ou moins : jamais");
        assert!(!lastfm_due(99.0, 200.0));
        assert!(lastfm_due(100.0, 200.0));
        assert!(lastfm_due(240.0, 3600.0), "4 minutes suffisent");
    }

    #[test]
    fn fondu() {
        assert_eq!(fade_between(6.0, t("a", "X", 1, 1), t("a", "Y", 1, 1)), 6.0);
        assert_eq!(fade_between(6.0, t("a", "X", 1, 1), t("a", "X", 1, 7)), 0.0, "même album, même sans se suivre");
        assert_eq!(fade_between(6.0, t("a", "X", 1, 1), t("b", "X", 1, 2)), 0.0, "même album sur deux serveurs");
    }

    #[test]
    fn volume() {
        let near = |a: f32, b: f32| assert!((a - b).abs() < 0.001, "{a} / {b}");
        let (track, album) = (0.5012, 0.2512);
        let x = t("a", "X", 1, 3);
        near(volume_factor(VolumeMode::Off, x.clone(), None, None), 1.0);
        near(volume_factor(VolumeMode::Track, x.clone(), Some(t("a", "X", 1, 2)), None), track);
        near(volume_factor(VolumeMode::Album, x.clone(), None, None), album);
        near(volume_factor(VolumeMode::Auto, x.clone(), Some(t("a", "X", 1, 2)), None), album);
        near(volume_factor(VolumeMode::Auto, x.clone(), None, Some(t("a", "X", 1, 4))), album);
        near(volume_factor(VolumeMode::Auto, t("a", "X", 1, 9), None, Some(t("a", "X", 2, 1))), album);
        near(volume_factor(VolumeMode::Auto, x.clone(), Some(t("a", "X", 1, 8)), Some(t("a", "Y", 1, 4))), track);
        // Gain manquant : l'autre sert ; jamais d'amplification.
        let mut y = x.clone();
        y.album_gain_db = None;
        near(volume_factor(VolumeMode::Album, y.clone(), None, None), track);
        y.gain_db = Some(5.0);
        near(volume_factor(VolumeMode::Track, y, None, None), 1.0);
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

//! Règles de lecture communes à toutes les apps Larsen : fonctions pures, sans réseau, sans disque
//! et sans rien de propre à une plateforme. Chaque règle vit ici une seule fois, avec ses cas de
//! test ; les apps ne font que les appeler. Recherche : [`crate::matching`] ; doublons :
//! [`crate::dedupe`].

use crate::dedupe::album_key;
use serde_json::Value;

/* ───────────── Copie choisie ───────────── */

/// Préférence d'une copie selon son serveur (plus petit = meilleur) : à soi, puis connexion
/// locale, ajoutée à la main, distante, relais. À égalité, la latence départage.
pub fn server_rank(owned: bool, kind: &str) -> u8 {
    let link = match kind {
        "local" => 0,
        "manual" => 1,
        "relay" => 3,
        _ => 2,
    };
    if owned { link } else { 10 + link }
}

/// Copie d'une source Subsonic : à soi ; locale si son adresse est privée, manuelle sinon.
pub fn subsonic_rank(private_address: bool) -> u8 {
    server_rank(true, if private_address { "local" } else { "manual" })
}

/// Ordre des copies (rang, latence) : les indices, de la préférée à la dernière ; les suivantes
/// servent de repli.
pub fn copy_order(copies: &[(u8, u64)]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..copies.len()).collect();
    idx.sort_by_key(|&i| (copies[i], i));
    idx
}

/// Latence retenue après une nouvelle mesure : on descend tout de suite, on remonte lentement
/// (une grosse réponse prend du temps sans que le serveur soit lent).
pub fn smooth_latency(old: Option<u32>, new: u32) -> u32 {
    match old {
        Some(o) if new > o => ((o as u64 * 7 + new as u64) / 8) as u32,
        _ => new,
    }
}

/* ───────────── Seuils ───────────── */

/// Vidéo vue, ou écoute comptée par le serveur : à 90 % de la durée. Durée inconnue : jamais
/// (l'app décide à la fin du fichier).
pub fn playback_done(position_ms: u64, duration_ms: u64) -> bool {
    duration_ms > 0 && position_ms as u128 * 10 >= duration_ms as u128 * 9
}

/// Écoute à envoyer à Last.fm : titre de plus de 30 s, écouté à moitié ou pendant 4 minutes.
pub fn lastfm_due(listened_secs: f64, duration_secs: f64) -> bool {
    duration_secs > 30.0 && listened_secs >= (duration_secs / 2.0).min(240.0)
}

/// Épisode suivant enchaîné tout seul ? Jamais plus de 3 de suite sans action de la personne.
pub fn auto_next_allowed(enabled: bool, chained: u32) -> bool {
    enabled && chained < 3
}

/// Titre aimé sur Plex : note de 5 étoiles (10 sur 10).
pub fn plex_liked(user_rating: Option<f64>) -> bool {
    user_rating.is_some_and(|r| r >= 10.0)
}

/* ───────────── Volume et fondu ───────────── */

/// Ce qu'il faut savoir d'un titre pour ces règles.
#[derive(Debug, Clone, Copy, Default)]
pub struct Song<'a> {
    pub source: &'a str,
    pub album_id: Option<&'a str>,
    pub artist: &'a str,
    pub album: &'a str,
    pub disc: u32,
    pub number: u32,
}

/// Deux titres du même album (même s'ils ne se suivent pas dans l'album).
pub fn same_album(a: Song, b: Song) -> bool {
    match (a.album_id, b.album_id) {
        (Some(x), Some(y)) if a.source == b.source => x == y,
        // Copies prises sur deux serveurs : par le texte.
        _ => !a.album.is_empty() && album_key(a.artist, a.album) == album_key(b.artist, b.album),
    }
}

/// `b` suit `a` dans l'ordre de l'album.
pub fn follows(a: Song, b: Song) -> bool {
    let next = (b.disc == a.disc && b.number == a.number + 1) || (b.disc == a.disc + 1 && b.number == 1);
    a.number > 0 && next && same_album(a, b)
}

/// Album lu dans l'ordre : le titre d'avant ou d'après dans la file est son voisin d'album.
pub fn album_in_order(previous: Option<Song>, song: Song, next: Option<Song>) -> bool {
    previous.is_some_and(|p| follows(p, song)) || next.is_some_and(|n| follows(song, n))
}

/// Durée du fondu entre deux titres : celle du réglage, aucune dans un même album.
pub fn fade_between(setting_secs: f64, a: Song, b: Song) -> f64 {
    if same_album(a, b) { 0.0 } else { setting_secs.max(0.0) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Leveling {
    Off,
    /// Gain de l'album quand il est lu dans l'ordre, sinon du titre.
    #[default]
    Auto,
    Track,
    Album,
}

/// Volume mesuré d'un titre : gains en dB (façon ReplayGain), pics linéaires (1 = pleine échelle).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Gains {
    pub track: Option<f64>,
    pub album: Option<f64>,
    pub track_peak: Option<f64>,
    pub album_peak: Option<f64>,
}

/// Titre dont le volume n'a pas été mesuré : atténuation moyenne prudente, en dB.
pub const UNKNOWN_DB: f64 = -6.0;
/// Bornes du réglage « Pré-amplification », en dB (pas de 0,5).
pub const PREAMP_MAX: f64 = 12.0;

/// Correction de volume d'un titre, en dB : on baisse ce qui est trop fort et on remonte ce qui
/// est trop calme, sans jamais dépasser le pic connu du titre (pas de saturation). Gain ou pic
/// manquant : celui de l'album ou du titre sert à l'autre. `in_order` : album lu dans l'ordre.
pub fn level_db(mode: Leveling, in_order: bool, g: Gains, preamp: f64) -> f64 {
    let album = match mode {
        Leveling::Off => return 0.0,
        Leveling::Track => false,
        Leveling::Album => true,
        Leveling::Auto => in_order,
    };
    let ok = |x: Option<f64>| x.filter(|v| v.is_finite());
    let pick = |t: Option<f64>, a: Option<f64>| if album { ok(a).or(ok(t)) } else { ok(t).or(ok(a)) };
    let Some(gain) = pick(g.track, g.album) else { return UNKNOWN_DB };
    let preamp = if preamp.is_finite() { preamp.clamp(-PREAMP_MAX, PREAMP_MAX) } else { 0.0 };
    let want = gain + preamp;
    let safe = pick(g.track_peak, g.album_peak).filter(|p| *p > 0.0).map_or(want, |p| want.min(-20.0 * p.log10()));
    safe.clamp(-24.0, 12.0)
}

/* ───────────── Qualité vidéo ───────────── */

/// Plafonds proposés, en kbit/s, avec la définition demandée au serveur.
pub const VIDEO_CAPS: [(u32, &str); 6] =
    [(20_000, "1920x1080"), (12_000, "1920x1080"), (8_000, "1920x1080"), (4_000, "1280x720"), (2_000, "1280x720"), (700, "640x360")];

/// Plafond à demander au serveur, ou None pour lire le fichier d'origine : réglage vide ou
/// inconnu, ou fichier dont le débit connu est déjà sous le plafond.
pub fn cap_for(asked_kbps: u32, source_kbps: u64) -> Option<(u32, &'static str)> {
    let cap = VIDEO_CAPS.iter().copied().find(|(k, _)| *k == asked_kbps)?;
    (source_kbps == 0 || source_kbps > u64::from(cap.0)).then_some(cap)
}

/// Même règle avec les réglages en texte, séparés pour le réseau local et la distance.
pub fn video_cap(local: bool, quality_local: &str, quality_remote: &str, source_kbps: u64) -> Option<(u32, &'static str)> {
    cap_for(if local { quality_local } else { quality_remote }.trim().parse().ok()?, source_kbps)
}

/* ───────────── Hors ligne ───────────── */

/// Ce qu'on envoie d'un état de lecture gardé hors ligne, au retour du réseau.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Replay {
    /// Le serveur a un état plus récent (lu ou vu ailleurs entre-temps) : on n'y touche pas.
    Skip,
    Position,
    Seen,
}

/// Journal hors ligne : un état plus récent du serveur n'est jamais remplacé, donc un titre vu
/// entre-temps ailleurs ne repasse pas en « non vu ». Dates de même forme des deux côtés :
/// secondes Unix, ou texte ISO en UTC ([`iso_utc`]).
pub fn replay<T: PartialOrd>(local_at: T, local_seen: bool, server_at: Option<T>) -> Replay {
    match server_at {
        Some(s) if s > local_at => Replay::Skip,
        _ if local_seen => Replay::Seen,
        _ => Replay::Position,
    }
}

/// Date UTC « AAAA-MM-JJTHH:MM:SSZ » d'un instant Unix (secondes).
pub fn iso_utc(epoch_s: u64) -> String {
    let (days, rem) = ((epoch_s / 86_400) as i64, epoch_s % 86_400);
    // Jours → date civile (algorithme de Howard Hinnant).
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Nom de fichier d'un élément gardé : empreinte, sans titre, serveur ni jeton lisibles.
pub fn file_key(server: &str, key: &str, variant: &str) -> String {
    format!("{:x}", md5::compute(format!("larsen\u{0}{server}\u{0}{key}\u{0}{variant}")))
}

/// Place toujours laissée libre sur le disque.
pub const DISK_MARGIN: u64 = 500_000_000;

/// Pourquoi la file de téléchargement s'arrête ; rien n'est jamais effacé tout seul.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Full {
    Cap,
    Disk,
}

/// Place sous le plafond ; `cap` 0 : aucun plafond.
pub fn room(used: u64, cap: u64) -> u64 {
    if cap == 0 { u64::MAX } else { cap.saturating_sub(used) }
}

/// Place pour `need` octets (0 : taille inconnue) ? `free` : espace libre du disque, s'il est connu.
pub fn space_check(need: u64, room: u64, free: Option<u64>) -> Result<(), Full> {
    if room == 0 || need > room {
        Err(Full::Cap)
    } else if free.is_some_and(|f| need.saturating_add(DISK_MARGIN) > f) {
        Err(Full::Disk)
    } else {
        Ok(())
    }
}

/// `ratingKey` de l'épisode (saison, numéro) parmi les épisodes d'une série Plex (`allLeaves`).
pub fn episode_key(leaves: &[Value], season: i64, number: i64) -> Option<i64> {
    let num = |v: &Value| v.as_i64().or_else(|| v.as_str()?.parse().ok());
    leaves.iter().find(|m| num(&m["parentIndex"]) == Some(season) && num(&m["index"]) == Some(number)).and_then(|m| num(&m["ratingKey"])).filter(|k| *k > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn s<'a>(source: &'a str, album: &'a str, disc: u32, number: u32) -> Song<'a> {
        Song { source, album_id: Some(album), artist: "Air", album, disc, number }
    }

    #[test]
    fn copie_choisie() {
        let order = [(true, "local"), (true, "manual"), (true, "remote"), (true, "relay"), (false, "local"), (false, "manual"), (false, "remote"), (false, "relay")];
        let ranks: Vec<u8> = order.iter().map(|(o, k)| server_rank(*o, k)).collect();
        assert!(ranks.windows(2).all(|w| w[0] < w[1]), "à soi d'abord, puis local, manuel, distant, relais");
        let c = |owned, kind, ms| (server_rank(owned, kind), ms);
        assert_eq!(copy_order(&[c(false, "local", 5), c(true, "relay", 300)]), [1, 0]);
        assert_eq!(copy_order(&[c(false, "remote", 80), c(false, "remote", 20), c(false, "", 20)]), [1, 2, 0]);
        // Subsonic : à soi ; adresse privée avant adresse publique.
        assert_eq!(copy_order(&[c(false, "local", 1), (subsonic_rank(false), 80), (subsonic_rank(true), 90)]), [2, 1, 0]);
        assert_eq!(smooth_latency(None, 80), 80);
        assert_eq!(smooth_latency(Some(80), 20), 20);
        assert_eq!(smooth_latency(Some(80), 880), 180, "une réponse lente ne déclasse pas d'un coup");
    }

    #[test]
    fn seuils() {
        assert!(!playback_done(5_399_999, 6_000_000) && playback_done(5_400_000, 6_000_000));
        assert!(!playback_done(999_999, 0), "durée inconnue");
        assert!(auto_next_allowed(true, 2) && !auto_next_allowed(true, 3) && !auto_next_allowed(false, 0));
        assert!(!lastfm_due(30.0, 30.0), "30 s ou moins : jamais");
        assert!(!lastfm_due(99.0, 200.0) && lastfm_due(100.0, 200.0));
        assert!(!lastfm_due(239.9, 1200.0) && lastfm_due(240.0, 1200.0), "4 minutes suffisent");
        assert!(plex_liked(Some(10.0)) && !plex_liked(Some(9.0)) && !plex_liked(None));
    }

    #[test]
    fn volume_et_fondu() {
        assert_eq!(fade_between(6.0, s("a", "X", 1, 1), s("a", "Y", 1, 1)), 6.0);
        assert_eq!(fade_between(6.0, s("a", "X", 1, 1), s("a", "X", 1, 7)), 0.0, "même album, même sans se suivre");
        assert_eq!(fade_between(6.0, s("a", "X", 1, 1), s("b", "X", 1, 2)), 0.0, "même album sur deux serveurs");
        assert_eq!(fade_between(-1.0, s("a", "X", 1, 1), s("a", "Y", 1, 1)), 0.0);
        let x = s("a", "X", 1, 3);
        assert!(album_in_order(Some(s("a", "X", 1, 2)), x, None) && album_in_order(None, x, Some(s("a", "X", 1, 4))));
        assert!(album_in_order(None, s("a", "X", 1, 9), Some(s("a", "X", 2, 1))), "disque suivant");
        assert!(!album_in_order(Some(s("a", "X", 1, 8)), x, Some(s("a", "Y", 1, 4))));
        // Mêmes cas que l'ordinateur : mode, dans l'ordre, titre, album, pic titre, pic album, pré-ampli → dB.
        use Leveling::*;
        let g = |track, album, track_peak, album_peak| Gains { track, album, track_peak, album_peak };
        for (m, o, x, pre, want, why) in [
            (Off, true, g(Some(-6.0), Some(-12.0), None, None), 6.0, 0.0, "désactivé"),
            (Track, true, g(Some(-6.0), Some(-12.0), None, None), 0.0, -6.0, "titre"),
            (Album, false, g(Some(-6.0), Some(-12.0), None, None), 0.0, -12.0, "album"),
            (Auto, true, g(Some(-6.0), Some(-12.0), None, None), 0.0, -12.0, "auto, dans l'ordre"),
            (Auto, false, g(Some(-6.0), Some(-12.0), None, None), 0.0, -6.0, "auto, mélangé"),
            (Album, false, g(Some(-6.0), None, None, None), 0.0, -6.0, "album inconnu : titre"),
            (Track, false, g(None, Some(-9.0), None, None), 0.0, -9.0, "titre inconnu : album"),
            (Track, false, Gains::default(), 6.0, -6.0, "jamais mesuré : -6 dB, sans pré-ampli"),
            (Track, false, g(Some(5.0), None, None, None), 0.0, 5.0, "titre calme remonté"),
            (Track, false, g(Some(5.0), None, Some(0.5), None), 0.0, 5.0, "sous le pic (6,02 dB)"),
            (Track, false, g(Some(9.0), None, Some(0.5), None), 0.0, 6.0206, "arrêté au pic"),
            (Track, false, g(Some(-6.0), None, Some(1.0), None), 12.0, 0.0, "pré-ampli arrêté au pic"),
            (Track, false, g(Some(3.0), None, None, Some(1.0)), 0.0, 0.0, "pic du titre inconnu : celui de l'album"),
            (Album, false, g(Some(1.0), Some(4.0), Some(0.5), Some(1.0)), 0.0, 0.0, "pic de l'album en mode album"),
            (Track, false, g(Some(-6.0), None, Some(1.1), None), 12.0, -0.8279, "pic au-dessus de la pleine échelle"),
            (Track, false, g(Some(-30.0), None, None, None), 0.0, -24.0, "plancher"),
            (Track, false, g(Some(10.0), None, None, None), 40.0, 12.0, "plafond"),
            (Track, false, g(Some(5.0), None, Some(0.0), None), 0.0, 5.0, "pic nul ignoré"),
        ] {
            assert!((level_db(m, o, x, pre) - want).abs() < 0.001, "{why} : {}", level_db(m, o, x, pre));
        }
        assert_eq!(Leveling::default(), Leveling::Auto);
    }

    #[test]
    fn qualite_video() {
        assert_eq!(video_cap(true, "", "8000", 50_000), None, "originale en local");
        assert_eq!(video_cap(false, "", "8000", 50_000), Some((8_000, "1920x1080")));
        assert_eq!(video_cap(true, "4000", "", 50_000), Some((4_000, "1280x720")));
        assert_eq!(video_cap(false, "", "8000", 6_000), None, "déjà sous le plafond");
        assert_eq!(video_cap(false, "", "8000", 0), Some((8_000, "1920x1080")), "débit inconnu");
        assert_eq!((video_cap(false, "", "7777", 50_000), video_cap(false, "", "haute", 50_000), cap_for(0, 0)), (None, None, None));
    }

    #[test]
    fn journal_hors_ligne() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(1_798_495_200), "2026-12-28T22:00:00Z");
        assert_eq!(iso_utc(1_709_251_199), "2024-02-29T23:59:59Z");
        let at = "2026-12-28T20:00:00Z";
        assert_eq!(replay(at, false, None), Replay::Position);
        assert_eq!(replay(at, false, Some("2026-12-27T10:00:00Z")), Replay::Position);
        assert_eq!(replay(at, true, Some("")), Replay::Seen);
        assert_eq!(replay(at, false, Some("2026-12-28T21:00:00Z")), Replay::Skip, "lu ailleurs entre-temps");
        assert_eq!(replay(at, true, Some("2026-12-28T21:00:00Z")), Replay::Skip);
        assert_eq!((replay(100, true, Some(100)), replay(100, true, Some(101))), (Replay::Seen, Replay::Skip));
    }

    #[test]
    fn place_et_noms() {
        assert_eq!(space_check(10, room(0, 0), None), Ok(()));
        assert_eq!(space_check(10, room(95, 100), None), Err(Full::Cap));
        assert_eq!(space_check(0, room(100, 100), None), Err(Full::Cap), "taille inconnue, plafond atteint");
        assert_eq!(space_check(5, room(95, 100), Some(DISK_MARGIN + 5)), Ok(()));
        assert_eq!(space_check(5, room(95, 100), Some(DISK_MARGIN + 4)), Err(Full::Disk));
        let k = file_key("plex:a", "12", "raw");
        assert!(k.len() == 32 && k != file_key("plex:a", "12", "320") && k != file_key("plex:a1", "2", "raw"));
        let l = [json!({"parentIndex": 1, "index": 2, "ratingKey": "12"}), json!({"parentIndex": 2, "index": 2, "ratingKey": "22"})];
        assert_eq!((episode_key(&l, 2, 2), episode_key(&l, 3, 1)), (Some(22), None));
    }
}

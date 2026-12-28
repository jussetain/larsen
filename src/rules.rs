//! Règles communes à Larsen iOS et à Larsen ordinateur (décisions du 28/12/2026).
//!
//! Module sans dépendance à Tauri ni au réseau : chaque règle est une fonction pure, avec les
//! cas de test des règles communes, pour pouvoir rejoindre `core/` telle quelle.

/// Part de la durée à partir de laquelle une vidéo est vue, et une écoute comptée par le serveur.
pub const SEEN_PERCENT: u64 = 90;

/// Vidéo vue : à 90 % de la durée (ou fin du fichier). Durée inconnue : seulement à la fin.
pub fn video_seen(position_ms: u64, duration_ms: u64, eof: bool) -> bool {
    eof || (duration_ms > 0 && position_ms.saturating_mul(100) >= duration_ms.saturating_mul(SEEN_PERCENT))
}

/// Écoute comptée par le serveur : à 90 % de la durée.
pub fn listen_counted(position_ms: u64, duration_ms: u64) -> bool {
    duration_ms > 0 && position_ms.saturating_mul(100) >= duration_ms.saturating_mul(SEEN_PERCENT)
}

/// Écoute envoyée à Last.fm : à la moitié du titre ou après 4 minutes d'écoute.
pub fn lastfm_counted(played_ms: u64, duration_ms: u64) -> bool {
    played_ms >= 240_000 || (duration_ms > 0 && played_ms.saturating_mul(2) >= duration_ms)
}

/// Note Plex (sur 10) d'un titre aimé : 5 étoiles. « Titres aimés » = exactement ces titres.
pub const PLEX_LIKED_RATING: f64 = 10.0;

pub fn plex_liked(user_rating: Option<f64>) -> bool {
    user_rating.is_some_and(|r| r >= PLEX_LIKED_RATING)
}

/// Normalisation du volume réellement appliquée. Réglage : "off", "auto", "track" ou "album".
/// Auto : gain d'album si l'album est lu dans l'ordre, gain de titre sinon.
pub fn leveling(setting: &str, album_in_order: bool) -> &'static str {
    match setting {
        "off" => "off",
        "track" => "track",
        "album" => "album",
        _ if album_in_order => "album",
        _ => "track",
    }
}

/// Fondu entre deux titres, en secondes : celui du réglage (0 par défaut), mais jamais entre deux
/// titres qui se suivent dans un même album.
pub fn crossfade_s(setting_s: f64, same_album_in_order: bool) -> f64 {
    if same_album_in_order { 0.0 } else { setting_s.max(0.0) }
}

/// Une copie d'un titre (musique ou vidéo) sur un serveur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy<'a> {
    /// Serveur dont l'utilisateur est propriétaire.
    pub owned: bool,
    /// "local", "manual", "remote", "relay" ("" : inconnu, traité comme distant).
    pub kind: &'a str,
    pub latency_ms: u64,
}

fn kind_rank(kind: &str) -> u8 {
    match kind {
        "local" => 0,
        "manual" => 1,
        "relay" => 3,
        _ => 2,
    }
}

/// Copie d'une source Subsonic : elle compte comme « à soi » ; locale si son adresse est privée,
/// manuelle sinon.
pub fn subsonic_copy(private_address: bool, latency_ms: u64) -> Copy<'static> {
    Copy { owned: true, kind: if private_address { "local" } else { "manual" }, latency_ms }
}

/// Rang d'une copie seule (plus petit = préférée), sans la latence.
pub fn copy_rank(c: &Copy) -> usize {
    usize::from(!c.owned) * 4 + kind_rank(c.kind) as usize
}

/// Ordre des copies : serveur à soi, puis local, manuel, distant, relais, puis latence.
/// Rend les indices des copies, de la préférée à la dernière (les suivantes servent de repli).
pub fn copy_order(copies: &[Copy]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..copies.len()).collect();
    idx.sort_by_key(|&i| (!copies[i].owned, kind_rank(copies[i].kind), copies[i].latency_ms, i));
    idx
}

/// Date UTC « AAAA-MM-JJTHH:MM:SSZ » d'un instant Unix (secondes) : la forme des dates des serveurs,
/// pour les comparer telles quelles.
pub fn iso_utc(epoch_s: u64) -> String {
    let (days, rem) = ((epoch_s / 86_400) as i64, epoch_s % 86_400);
    // Jours → date civile (algorithme de Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Ce qu'on envoie d'un état de lecture gardé hors ligne, au retour du réseau.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Replay {
    /// Le serveur a un état plus récent (lu ou vu ailleurs entre-temps) : on n'y touche pas.
    Skip,
    Position,
    Seen,
}

/// Journal hors ligne : chaque état porte sa date. Un état plus récent du serveur n'est jamais
/// remplacé, donc un titre vu entre-temps ailleurs ne repasse pas en « non vu ».
pub fn replay(local_at: &str, local_seen: bool, server_at: Option<&str>) -> Replay {
    if server_at.is_some_and(|s| !s.is_empty() && s > local_at) {
        return Replay::Skip;
    }
    if local_seen { Replay::Seen } else { Replay::Position }
}

/// Plafonds de qualité vidéo proposés, en kbit/s, avec la définition demandée au serveur.
pub const VIDEO_CAPS: [(u32, &str); 5] = [(20_000, "1920x1080"), (12_000, "1920x1080"), (8_000, "1920x1080"), (4_000, "1280x720"), (2_000, "1280x720")];

/// Qualité vidéo : « Originale » par défaut. Rend le plafond (kbit/s, définition) à demander au
/// serveur, ou `None` pour lire le fichier d'origine : réglage vide ou inconnu, ou fichier dont
/// le débit connu est déjà sous le plafond. Réglages séparés pour le réseau local et la distance.
pub fn video_cap(local: bool, quality_local: &str, quality_remote: &str, source_kbps: u64) -> Option<(u32, &'static str)> {
    let asked: u32 = if local { quality_local } else { quality_remote }.trim().parse().ok()?;
    let cap = VIDEO_CAPS.iter().copied().find(|(k, _)| *k == asked)?;
    (source_kbps == 0 || source_kbps > u64::from(cap.0)).then_some(cap)
}

#[cfg(test)]
mod tests {
    #[test]
    fn journal_hors_ligne_ne_remplace_pas_plus_recent() {
        use super::{iso_utc, replay, Replay};
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(1_798_495_200), "2026-12-28T22:00:00Z");
        assert_eq!(iso_utc(1_709_251_199), "2024-02-29T23:59:59Z");
        let local = "2026-12-28T20:00:00Z";
        // Rien sur le serveur, ou un état plus ancien : on envoie.
        assert_eq!(replay(local, false, None), Replay::Position);
        assert_eq!(replay(local, false, Some("2026-12-27T10:00:00Z")), Replay::Position);
        assert_eq!(replay(local, true, Some("")), Replay::Seen);
        // Lu ou vu ailleurs entre-temps : on ne touche à rien, même pour une simple position.
        assert_eq!(replay(local, false, Some("2026-12-28T21:00:00Z")), Replay::Skip);
        assert_eq!(replay(local, true, Some("2026-12-28T21:00:00Z")), Replay::Skip);
    }

    #[test]
    fn subsonic_compte_comme_a_soi() {
        use super::{copy_order, subsonic_copy, Copy};
        let ami_local = Copy { owned: false, kind: "local", latency_ms: 1 };
        // À soi avant tout serveur d'ami ; adresse privée avant adresse publique.
        assert_eq!(copy_order(&[ami_local, subsonic_copy(false, 80), subsonic_copy(true, 90)]), vec![2, 1, 0]);
    }

    #[test]
    fn video_quality_is_original_by_default() {
        use super::video_cap;
        assert_eq!(video_cap(true, "", "", 50_000), None);
        assert_eq!(video_cap(false, "", "", 50_000), None);
        // Réglages séparés : plafond à distance, originale en local.
        assert_eq!(video_cap(false, "", "8000", 50_000), Some((8_000, "1920x1080")));
        assert_eq!(video_cap(true, "", "8000", 50_000), None);
        assert_eq!(video_cap(true, "4000", "", 50_000), Some((4_000, "1280x720")));
        // Fichier déjà sous le plafond : fichier d'origine. Débit inconnu : plafond appliqué.
        assert_eq!(video_cap(false, "", "8000", 6_000), None);
        assert_eq!(video_cap(false, "", "8000", 0), Some((8_000, "1920x1080")));
        // Valeur inconnue : originale.
        assert_eq!(video_cap(false, "", "7777", 50_000), None);
        assert_eq!(video_cap(false, "", "haute", 50_000), None);
    }

    use super::*;

    #[test]
    fn video_vue_a_90_pour_cent() {
        assert!(!video_seen(5_399_999, 6_000_000, false));
        assert!(video_seen(5_400_000, 6_000_000, false));
        assert!(video_seen(10, 6_000_000, true), "fin du fichier");
        assert!(!video_seen(999_999, 0, false), "durée inconnue : pas avant la fin");
    }

    #[test]
    fn ecoute_comptee() {
        assert!(listen_counted(180_000, 200_000) && !listen_counted(179_999, 200_000));
        assert!(lastfm_counted(100_000, 200_000), "la moitié");
        assert!(lastfm_counted(240_000, 1_200_000), "quatre minutes");
        assert!(!lastfm_counted(239_999, 1_200_000));
    }

    #[test]
    fn aime_vaut_cinq_etoiles() {
        assert!(plex_liked(Some(10.0)));
        assert!(!plex_liked(Some(9.0)) && !plex_liked(Some(7.0)) && !plex_liked(None));
    }

    #[test]
    fn volume_auto_et_fondu() {
        assert_eq!((leveling("auto", true), leveling("auto", false)), ("album", "track"));
        assert_eq!((leveling("off", true), leveling("track", true), leveling("album", false)), ("off", "track", "album"));
        assert_eq!(leveling("", false), "track", "réglage absent : Auto");
        assert_eq!((crossfade_s(0.0, false), crossfade_s(4.0, false), crossfade_s(4.0, true)), (0.0, 4.0, 0.0));
    }

    #[test]
    fn copie_choisie() {
        let c = |owned, kind, latency_ms| Copy { owned, kind, latency_ms };
        // Serveur à soi d'abord, même par relais.
        assert_eq!(copy_order(&[c(false, "local", 5), c(true, "relay", 300)]), [1, 0]);
        // Puis local, manuel, distant, relais.
        assert_eq!(copy_order(&[c(false, "relay", 1), c(false, "remote", 1), c(false, "manual", 1), c(false, "local", 1)]), [3, 2, 1, 0]);
        // À égalité, la latence ; puis l'ordre donné.
        assert_eq!(copy_order(&[c(false, "remote", 80), c(false, "remote", 20), c(false, "", 20)]), [1, 2, 0]);
    }
}

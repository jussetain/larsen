//! Écoute à plusieurs (« jam »), compatible avec l'app de bureau (ui/jam.js) : lecture du code
//! d'invitation, titres tels qu'ils circulent entre participants, et recherche d'un titre reçu dans
//! ses propres sources. Chacun écoute avec ses accès : ni jeton ni adresse ne circulent.

use crate::daily::SEARCH_TIMEOUT;
use crate::model::{JamTrack, Track};
use crate::util::norm;
use crate::{daily, multi, on_rt, plex, LarsenCore};
use std::time::Duration;

/// Code d'invitation : « K7QM2X », « larsen://jam/K7QM2X » ou « https://…/jam/#K7QM2X ».
#[uniffi::export]
pub fn jam_code(input: String) -> Option<String> {
    let s = input.trim();
    let rest = match s.to_ascii_lowercase().find("jam/") {
        Some(k) => &s[k + 4..],
        None if s.contains('/') => return None,
        None => s,
    };
    let rest = rest.trim_start_matches(['#', '/', '?']);
    let rest = rest.strip_prefix("c=").unwrap_or(rest);
    let code: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').filter(|c| *c != '-').collect();
    (4..=12).contains(&code.len()).then(|| code.to_ascii_uppercase())
}

/// Titre à annoncer aux autres participants.
#[uniffi::export]
pub fn jam_track(t: Track) -> JamTrack {
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    let plex_machine = plex::machine_of(&t.source_id);
    JamTrack {
        title: cut(&t.title, 200),
        artist: cut(&t.artist, 200),
        album: cut(&t.album, 200),
        duration_ms: t.duration_ms,
        guid: t.guid.unwrap_or_default(),
        mbid: t.mbid.unwrap_or_default(),
        srv: plex_machine.unwrap_or(&t.source_id).to_string(),
        rk: t.id,
        kind: if plex_machine.is_some() { "plex" } else { "subsonic" }.into(),
    }
}

/// Sans « feat. … ».
fn no_feat(s: &str) -> String {
    let l = s.to_lowercase();
    if l.len() != s.len() {
        return s.to_string();
    }
    let cut = [" feat.", " feat ", " ft.", " ft ", " featuring ", "(feat", "(ft", "[feat", "[ft"].iter().filter_map(|k| l.find(k)).min();
    cut.and_then(|i| s.get(..i)).unwrap_or(s).to_string()
}

/// Titre sans parenthèses, crochets, ponctuation ni invités.
fn loose(s: &str) -> String {
    let mut depth = 0u32;
    let mut out = String::new();
    for c in no_feat(s).chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            c if depth == 0 => out.push(if c.is_alphanumeric() { c } else { ' ' }),
            _ => {}
        }
    }
    norm(&out).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Premier artiste cité, sous la même forme.
fn loose_artist(s: &str) -> String {
    let mut a = no_feat(s);
    for sep in [",", ";", "/", "&", " x ", " et ", " and ", " with ", " avec "] {
        if let Some((x, _)) = a.split_once(sep) {
            a = x.to_string();
        }
    }
    loose(&a)
}

/// Même titre parmi des résultats de recherche : GUID Plex, puis MusicBrainz, puis artiste, titre
/// et durée à ± 2 s, enfin la même chose sans les invités ni les parenthèses, à ± 4 s.
pub fn pick<R: Ord>(d: &JamTrack, list: &[Track], rank: impl Fn(&Track) -> R) -> Option<Track> {
    let best = |f: &dyn Fn(&Track) -> bool| list.iter().filter(|t| f(t)).min_by_key(|t| rank(t)).cloned();
    let near = |t: &Track, ms: u64| d.duration_ms == 0 || t.duration_ms == 0 || t.duration_ms.abs_diff(d.duration_ms) <= ms;
    let (title, artist) = (norm(&d.title), norm(&d.artist));
    let (lt, la) = (loose(&d.title), loose_artist(&d.artist));
    (!d.guid.is_empty()).then(|| best(&|t| t.guid.as_deref() == Some(d.guid.as_str()))).flatten()
        .or_else(|| (!d.mbid.is_empty()).then(|| best(&|t| t.mbid.as_deref() == Some(d.mbid.as_str()))).flatten())
        .or_else(|| best(&|t| norm(&t.title) == title && norm(&t.artist) == artist && near(t, 2000)))
        .or_else(|| (!lt.is_empty() && !la.is_empty()).then(|| best(&|t| loose(&t.title) == lt && loose_artist(&t.artist) == la && near(t, 4000))).flatten())
}

#[uniffi::export]
impl LarsenCore {
    /// Le titre annoncé, chez moi : même serveur si je l'ai, sinon la meilleure copie de mes sources.
    pub async fn jam_resolve(&self, library_ids: Vec<String>, track: JamTrack) -> Option<Track> {
        let i = self.inner.clone();
        on_rt(async move {
            if track.kind == "plex" {
                if let Some((server, rk)) = daily::hint(&track.srv, &track.rk) {
                    let src = plex::source_id(&server);
                    let path = format!("/library/metadata/{rk}?includeGuids=1");
                    if let Ok(Ok(v)) = tokio::time::timeout(Duration::from_secs(8), i.plex_get(&src, &path)).await {
                        if let Some(t) = plex::tracks_of(&v, &src).into_iter().next() {
                            return Ok(Some(t));
                        }
                    }
                }
            }
            let ranks = i.ranks();
            let short = loose(&track.title);
            for q in [track.title.clone(), short] {
                if q.is_empty() {
                    continue;
                }
                let jobs = library_ids.iter().map(|l| tokio::time::timeout(SEARCH_TIMEOUT, i.search(l, &q, None)));
                let found: Vec<Track> = futures::future::join_all(jobs).await.into_iter().filter_map(|r| r.ok()?.ok()).flat_map(|r| r.tracks).collect();
                if let Some(t) = pick(&track, &found, |t| multi::rank_in(&ranks, &t.source_id)) {
                    return Ok(Some(t));
                }
            }
            Ok(None)
        })
        .await
        .unwrap_or(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        let c = |s: &str| jam_code(s.into());
        assert_eq!(c("larsen://jam/K7QM2X").as_deref(), Some("K7QM2X"));
        assert_eq!(c("https://exemple.org/jam/#k7qm2x").as_deref(), Some("K7QM2X"));
        assert_eq!(c("https://exemple.org/jam/?c=K7Q-M2X").as_deref(), Some("K7QM2X"));
        assert_eq!(c(" k7q-m2x ").as_deref(), Some("K7QM2X"));
        for bad in ["", "abc", "larsen://play?x=1", "https://exemple.org/K7QM2X", "ABCDEFGHJKLMN"] {
            assert_eq!(c(bad), None, "{bad}");
        }
    }

    fn t(src: &str, title: &str, artist: &str, ms: u64) -> Track {
        Track {
            uid: format!("{src}|{title}"), source_id: src.into(), id: "1".into(), title: title.into(), artist: artist.into(), album: "B".into(),
            album_id: None, artist_id: None, duration_ms: ms, track_number: 1, disc_number: 1, artwork: None, rating: 0, liked: false,
            part_key: Some("/library/parts/1".into()), codec: String::new(), bitrate: 0, guid: None, mbid: None, gain_db: None, album_gain_db: None, peak: None, album_peak: None, playlist_item_id: None,
        }
    }

    #[test]
    fn annonce_sans_acces() {
        let d = jam_track(t("plex:abc", "Un", "Air", 1000));
        assert_eq!((d.kind.as_str(), d.srv.as_str(), d.rk.as_str()), ("plex", "abc", "1"));
        assert_eq!(jam_track(t("ss-1", "Un", "Air", 1000)).kind, "subsonic");
    }

    #[test]
    fn meme_titre_ailleurs() {
        let d = JamTrack { title: "Digital Love (feat. X)".into(), artist: "Daft Punk & Y".into(), duration_ms: 300_000, ..Default::default() };
        let list = [t("a", "Digital Love", "Autre", 300_000), t("b", "Digital Love", "Daft Punk", 303_000), t("c", "Digital Love", "Daft Punk", 340_000)];
        assert_eq!(pick(&d, &list, |_| 0).unwrap().source_id, "b", "bon artiste, durée proche");
        let mut other = t("d", "Autre nom", "Z", 1);
        other.mbid = Some("m".into());
        let d = JamTrack { mbid: "m".into(), ..d };
        assert_eq!(pick(&d, &[list[1].clone(), other], |_| 0).unwrap().source_id, "d", "MusicBrainz avant le texte");
        let d = JamTrack { title: "Un".into(), artist: "Air".into(), duration_ms: 10_000, ..Default::default() };
        assert!(pick(&d, &[t("a", "Un", "Air", 20_000)], |_| 0).is_none(), "autre version : durée trop différente");
        assert_eq!(pick(&d, &[t("a", "Un", "Air", 11_000), t("b", "Un", "Air", 11_000)], |t| t.source_id != "b").unwrap().source_id, "b", "serveur préféré");
    }
}

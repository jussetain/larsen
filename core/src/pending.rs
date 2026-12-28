//! Ce qui n'a pas pu être dit aux serveurs (hors ligne, serveur éteint) : positions, « vu » et
//! écoutes sont gardés dans pending.json, puis envoyés au retour du réseau. Une position gardée ne
//! remplace jamais une lecture plus récente faite ailleurs.

use crate::model::{Track, VideoItem, VideoKind};
use crate::{is_plex, now, plex, store, Inner, Res};
use larsen_index::rules::{replay, Replay};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::Ordering;

/// Au-delà, on renonce : l'élément ou le serveur n'existe sans doute plus.
const MAX_AGE: u64 = 30 * 24 * 3600;
const MAX: usize = 5000;
/// Échecs de suite avant de laisser un serveur tranquille jusqu'au prochain envoi.
const FAILS: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum What {
    Watched,
    Unwatched,
    Position,
    /// Écoute comptée par le serveur.
    Scrobble,
    Lastfm,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub what: What,
    pub source_id: String,
    pub id: String,
    /// Vidéo : film et épisode ont chacun leurs numéros sur gregoarr.
    #[serde(default)]
    pub kind: Option<VideoKind>,
    #[serde(default)]
    pub season: u32,
    #[serde(default)]
    pub position_ms: u64,
    /// Heure de la lecture (secondes depuis 1970).
    pub at: u64,
    #[serde(default)]
    pub track: Option<Track>,
}

/// Ajoute à la liste ; pour une vidéo, le dernier état remplace les précédents.
pub fn push(list: &mut Vec<Pending>, p: Pending) {
    let video = |w: What| matches!(w, What::Watched | What::Unwatched | What::Position);
    if video(p.what) {
        list.retain(|x| !(video(x.what) && x.source_id == p.source_id && x.id == p.id && x.kind == p.kind));
    }
    list.push(p);
    let over = list.len().saturating_sub(MAX);
    list.drain(..over);
}

impl Inner {
    fn pending_path(&self) -> std::path::PathBuf {
        self.dir.join("pending.json")
    }

    fn pending_edit(&self, f: impl FnOnce(&mut Vec<Pending>)) {
        let mut l = self.pending.lock().unwrap();
        f(&mut l);
        store::write_json(&self.pending_path(), &*l);
    }

    pub(crate) fn keep_for_later(&self, what: What, v: &VideoItem, position_ms: u64) {
        self.pending_edit(|l| push(l, Pending { what, source_id: v.source_id.clone(), id: v.id.clone(), kind: Some(v.kind), season: v.season, position_ms, at: now(), track: None }));
    }

    pub(crate) fn keep_track_for_later(&self, what: What, t: &Track, at: u64) {
        self.pending_edit(|l| push(l, Pending { what, source_id: t.source_id.clone(), id: t.id.clone(), kind: None, season: 0, position_ms: 0, at, track: Some(t.clone()) }));
    }

    pub(crate) fn has_pending(&self, v: &VideoItem) -> bool {
        self.pending.lock().unwrap().iter().any(|p| p.source_id == v.source_id && p.id == v.id && p.kind == Some(v.kind))
    }

    async fn send_pending(&self, p: &Pending) -> Res<()> {
        match p.what {
            What::Lastfm => {
                let Some(t) = &p.track else { return Ok(()) };
                return Ok(self.lastfm_send("track.scrobble", t, Some(p.at as i64)).await?);
            }
            What::Scrobble if !is_plex(&p.source_id) => {
                let at = (p.at * 1000).to_string();
                self.ss_call(&p.source_id, "scrobble", &[("id", p.id.clone()), ("submission", "true".into()), ("time", at)]).await?;
                return Ok(());
            }
            What::Scrobble => {}
            _ if !is_plex(&p.source_id) => {
                let Some(kind) = p.kind else { return Ok(()) };
                let v = VideoItem { source_id: p.source_id.clone(), id: p.id.clone(), kind, season: p.season, ..Default::default() };
                let watched = match p.what {
                    What::Watched => Some(true),
                    What::Unwatched => Some(false),
                    _ => None,
                };
                return self.gregoarr_state(&v, watched, p.position_ms, p.at, p.what != What::Unwatched).await;
            }
            _ => {
                let v = self.plex_get(&p.source_id, &format!("/library/metadata/{}", p.id)).await?;
                let last = plex::video_items(&v, &p.source_id, true).first().map_or(0, |x| x.last_viewed_at);
                if replay(p.at as i64, true, Some(last)) == Replay::Skip {
                    return Ok(());
                }
            }
        }
        let path = match p.what {
            What::Unwatched => plex::unscrobble_path(&p.id),
            What::Position => plex::progress_path(&p.id, p.position_ms),
            _ => plex::scrobble_path(&p.id),
        };
        self.plex_get(&p.source_id, &path).await?;
        Ok(())
    }

    /// Envoie ce qui attend ; ce qui échoue encore reste pour la prochaine fois.
    pub(crate) async fn flush_pending(&self) {
        if self.pending.lock().unwrap().is_empty() || self.pending_flushing.swap(true, Ordering::SeqCst) {
            return;
        }
        let list = self.pending.lock().unwrap().clone();
        let mut fails: HashMap<String, u32> = HashMap::new();
        for p in list {
            let server = if p.what == What::Lastfm { "lastfm".to_string() } else { p.source_id.clone() };
            let old = now().saturating_sub(p.at) > MAX_AGE;
            if !old {
                if fails.get(&server).is_some_and(|n| *n >= FAILS) {
                    continue;
                }
                if self.send_pending(&p).await.is_err() {
                    *fails.entry(server).or_default() += 1;
                    continue;
                }
            }
            self.pending_edit(|l| {
                if let Some(i) = l.iter().position(|x| *x == p) {
                    l.remove(i);
                }
            });
        }
        self.pending_flushing.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(what: What, id: &str, ms: u64) -> Pending {
        Pending { what, source_id: "plex:a".into(), id: id.into(), kind: None, season: 0, position_ms: ms, at: 100, track: None }
    }

    #[test]
    fn le_dernier_etat_remplace() {
        let mut l = Vec::new();
        push(&mut l, p(What::Position, "1", 5));
        push(&mut l, p(What::Position, "1", 9));
        push(&mut l, p(What::Position, "2", 3));
        assert_eq!(l.iter().map(|x| (x.id.as_str(), x.position_ms)).collect::<Vec<_>>(), [("1", 9), ("2", 3)]);
        push(&mut l, p(What::Watched, "1", 0));
        assert_eq!(l.iter().filter(|x| x.id == "1").count(), 1, "vu remplace la position");
        // Chaque écoute compte.
        push(&mut l, p(What::Scrobble, "7", 0));
        push(&mut l, p(What::Scrobble, "7", 0));
        assert_eq!(l.iter().filter(|x| x.id == "7").count(), 2);
    }

}

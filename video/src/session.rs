//! Séance de lecture d'un film ou d'un épisode : ce qu'il faut faire à chaque évènement du lecteur.
//!
//! Une erreur de lecture (fichier remplacé sur le serveur : le flux répond 410) donne droit à
//! UN nouvel appel à /playback, puis à un rechargement à la dernière position ; une seconde
//! erreur termine la séance. Ce droit revient après quelques secondes de lecture réussie : un
//! long film peut voir son fichier remplacé plus d'une fois.

use crate::player::Event;

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    /// "movie" | "episode"
    pub kind: String,
    pub id: i64,
    /// Position demandée au (re)chargement en cours.
    start_ms: u64,
    /// Dernière position lue pendant la lecture.
    position_ms: u64,
    loaded: bool,
    retried: bool,
    /// Position au moment où le fichier en cours s'est ouvert.
    loaded_at_ms: Option<u64>,
}

/// Durée de lecture après laquelle un rechargement réussi est oublié.
const RETRY_AGAIN_AFTER_MS: u64 = 5_000;

/// Suite à donner à un évènement.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    None,
    /// Redemander /playback puis recharger à cette position.
    Reload { position_ms: u64 },
    /// La séance est finie : "eof", "error" ou "closed".
    Finish { reason: String, error: Option<String> },
}

impl Session {
    pub fn new(kind: &str, id: i64, start_ms: u64) -> Self {
        Self { kind: kind.to_string(), id, start_ms, position_ms: 0, loaded: false, retried: false, loaded_at_ms: None }
    }

    /// Dernière position connue : celle de la lecture, sinon celle du départ.
    pub fn position_ms(&self) -> u64 {
        if self.position_ms > 0 { self.position_ms } else { self.start_ms }
    }

    pub fn on_event(&mut self, ev: &Event) -> Action {
        match ev {
            Event::Loaded => {
                self.loaded = true;
                self.loaded_at_ms = None;
            }
            // Avant l'ouverture du fichier, la position rendue est encore celle du précédent.
            Event::State(s) if self.loaded => {
                self.position_ms = s.position_ms;
                // Quelques secondes ont été lues depuis l'ouverture : le rechargement a réussi.
                let from = *self.loaded_at_ms.get_or_insert(s.position_ms);
                if self.retried && s.position_ms >= from + RETRY_AGAIN_AFTER_MS {
                    self.retried = false;
                }
            }
            Event::Ended { reason, error } => match reason.as_str() {
                "eof" => return Action::Finish { reason: "eof".into(), error: None },
                "error" if !self.retried => {
                    self.retried = true;
                    self.loaded = false;
                    let at = self.position_ms();
                    self.start_ms = at;
                    return Action::Reload { position_ms: at };
                }
                "error" => return Action::Finish { reason: "error".into(), error: error.clone() },
                // "stop" (un autre fichier le remplace), "redirect", "quit" (Closed suivra) : rien.
                _ => self.loaded = false,
            },
            Event::Closed => return Action::Finish { reason: "closed".into(), error: None },
            _ => {}
        }
        Action::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::PlayerState;

    fn at(ms: u64) -> Event {
        Event::State(PlayerState { position_ms: ms, ..Default::default() })
    }
    fn ended(reason: &str) -> Event {
        Event::Ended { reason: reason.into(), error: (reason == "error").then(|| "loading failed".to_string()) }
    }

    #[test]
    fn one_reload_on_error_then_finish() {
        let mut s = Session::new("movie", 12, 42_000);
        // Erreur au chargement (410) : un rechargement, à la position de départ.
        assert_eq!(s.on_event(&at(0)), Action::None);
        assert_eq!(s.on_event(&ended("error")), Action::Reload { position_ms: 42_000 });
        // Le rechargement passe, la lecture avance, puis une seconde erreur : fin.
        assert_eq!(s.on_event(&Event::Loaded), Action::None);
        assert_eq!(s.on_event(&at(95_000)), Action::None);
        assert_eq!(s.position_ms(), 95_000);
        assert_eq!(s.on_event(&ended("error")), Action::Finish { reason: "error".into(), error: Some("loading failed".into()) });
    }

    #[test]
    fn reload_resumes_at_last_position() {
        let mut s = Session::new("episode", 41, 0);
        s.on_event(&Event::Loaded);
        s.on_event(&at(600_000));
        assert_eq!(s.on_event(&ended("error")), Action::Reload { position_ms: 600_000 });
        // Pendant le rechargement, une position à 0 ne remplace pas la dernière connue.
        s.on_event(&at(0));
        assert_eq!(s.position_ms(), 600_000);
    }

    #[test]
    fn reload_allowed_again_after_some_playback() {
        let mut s = Session::new("movie", 12, 0);
        s.on_event(&Event::Loaded);
        s.on_event(&at(600_000));
        assert_eq!(s.on_event(&ended("error")), Action::Reload { position_ms: 600_000 });
        // Rechargé, 2 s lues seulement : une nouvelle erreur termine la séance.
        let mut early = s.clone();
        early.on_event(&Event::Loaded);
        early.on_event(&at(600_000));
        early.on_event(&at(602_000));
        assert!(matches!(early.on_event(&ended("error")), Action::Finish { .. }));
        // Rechargé, lecture de plus de 5 s : l'erreur suivante donne droit à un nouveau rechargement.
        s.on_event(&Event::Loaded);
        s.on_event(&at(600_000));
        s.on_event(&at(603_000));
        s.on_event(&at(606_000));
        assert_eq!(s.on_event(&ended("error")), Action::Reload { position_ms: 606_000 });
        // Un déplacement en arrière ne compte pas comme de la lecture.
        s.on_event(&Event::Loaded);
        s.on_event(&at(606_000));
        s.on_event(&at(10_000));
        assert!(matches!(s.on_event(&ended("error")), Action::Finish { .. }));
    }

    #[test]
    fn end_reasons() {
        let mut s = Session::new("episode", 41, 0);
        s.on_event(&Event::Loaded);
        // Remplacé par un autre fichier, redirection : la séance continue.
        assert_eq!(s.on_event(&ended("stop")), Action::None);
        assert_eq!(s.on_event(&ended("redirect")), Action::None);
        assert_eq!(s.on_event(&ended("quit")), Action::None);
        assert_eq!(s.on_event(&Event::Tracks(vec![])), Action::None);
        assert_eq!(s.on_event(&ended("eof")), Action::Finish { reason: "eof".into(), error: None });
        assert_eq!(s.on_event(&Event::Closed), Action::Finish { reason: "closed".into(), error: None });
    }
}

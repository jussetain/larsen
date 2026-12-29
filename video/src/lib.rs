//! Larsen — vidéo (films, séries, animés), sans Tauri : testable seul, comme `larsen-index`.
//!
//! - [`api`] : client de l'API lecteur de gregoarr (`/api/player/v1/…`). Le serveur donne
//!   toutes les URL (flux, sous-titres, images), relatives à son origine et porteuses d'un
//!   jeton signé : ce client les rend absolues et sait les masquer dans un message.
//! - [`player`] : le lecteur (commandes, évènements), avec mpv piloté par son IPC JSON
//!   ([`mpv`]) dans une fenêtre séparée, et un faux lecteur pour les tests.
//! - [`session`] : la séance de lecture (un seul rechargement après une erreur de flux).

pub mod api;
pub mod mpv;
pub mod player;
pub mod session;

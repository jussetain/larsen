//! Larsen — vidéo (films, séries, animés), sans Tauri : testable seul, comme `larsen-index`.
//!
//! - [`api`] : client de l'API lecteur de gregoarr (`/api/player/v1/…`). Le serveur donne
//!   toutes les URL (flux, sous-titres, images), relatives à son origine et porteuses d'un
//!   jeton signé : ce client les rend absolues et sait les masquer dans un message.

pub mod api;

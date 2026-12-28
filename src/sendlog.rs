//! Journal des envois refusés : position, « vu » ou écoute qu'un serveur n'a pas acceptés.
//! Ces envois partent en tâche de fond ; sans ce journal, un refus passerait inaperçu.
//! Une ligne par refus, sans adresse ni jeton ; le fichier garde les 300 dernières lignes.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static FILE: OnceLock<PathBuf> = OnceLock::new();
static LOCK: Mutex<()> = Mutex::new(());
const KEEP: usize = 300;

pub fn init(dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = FILE.set(dir.join("envois-refuses.log"));
}

/// Retire d'un message tout ce qui ressemble à une adresse ou à un jeton.
pub fn clean(msg: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut skip = false;
    for w in msg.split_whitespace() {
        let l = w.to_ascii_lowercase();
        if std::mem::take(&mut skip) {
            continue; // le mot qui suit « Bearer »
        }
        if l.contains("://") {
            out.push("[adresse]");
        } else if l.starts_with("bearer") {
            out.push("[jeton]");
            skip = true;
        } else if l.contains("token") && l.contains('=') {
            out.push("[jeton]");
        } else {
            out.push(w);
        }
    }
    out.join(" ")
}

fn line(at: &str, target: &str, what: &str, err: &str) -> String {
    format!("{at} | {target} | {what} | {}", clean(err))
}

/// Note un envoi refusé. `target` : « plex » ou « gregoarr » ; `what` : ce qui était envoyé.
pub fn refused(target: &str, what: &str, err: &str) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let l = line(&crate::rules::iso_utc(now), target, what, err);
    eprintln!("Envoi refusé : {l}");
    let Some(path) = FILE.get() else { return };
    let _g = LOCK.lock().unwrap();
    let old = std::fs::read_to_string(path).unwrap_or_default();
    let mut all: Vec<&str> = old.lines().collect();
    all.push(&l);
    let from = all.len().saturating_sub(KEEP);
    let _ = std::fs::write(path, all[from..].join("\n") + "\n");
}

/// Résultat d'un envoi de fond : un refus est noté, jamais ignoré.
pub fn check<T, E: std::fmt::Display>(target: &str, what: &str, r: Result<T, E>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(e) => {
            refused(target, what, &e.to_string());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ni_adresse_ni_jeton_dans_le_journal() {
        let l = line("2026-12-28T22:00:00Z", "plex", "position", "error sending request for url (https://exemple.test:32400/x?X-Plex-Token=jeton-factice) Bearer jeton-factice X-Plex-Token=jeton-factice");
        assert!(!l.contains("exemple.test") && !l.contains("jeton-factice"), "{l}");
        assert!(l.starts_with("2026-12-28T22:00:00Z | plex | position | "));
        assert_eq!(clean("Élément introuvable sur le serveur vidéo"), "Élément introuvable sur le serveur vidéo");
    }
}

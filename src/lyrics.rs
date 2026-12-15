//! Paroles de secours via LRCLIB (https://lrclib.net), base communautaire gratuite et sans clé.
//! Utilisé seulement si l'utilisateur coche l'option dans les Réglages et que Plex n'a pas
//! de paroles synchronisées. LRCLIB reçoit : artiste, titre, album et durée du morceau.

use reqwest::Client;
use serde_json::{json, Value};
use std::time::Duration;

const BASE: &str = "https://lrclib.net/api";
const UA: &str = concat!("Larsen/", env!("CARGO_PKG_VERSION"), " (lecteur Plex personnel)");

/// Retire « (feat. X) », « [Remastered 2011] », « - 2011 Remaster », « (Live) »… pour une 2e tentative.
fn clean_title(t: &str) -> String {
    let mut s = t.to_string();
    for (open, close) in [('(', ')'), ('[', ']')] {
        while let (Some(a), Some(b)) = (s.find(open), s.find(close)) {
            if b <= a {
                break;
            }
            let inner = s[a + 1..b].to_lowercase();
            let noise = ["feat", "ft.", "with ", "remaster", "live", "edit", "version", "mono", "stereo", "deluxe", "bonus", "demo", "mix"];
            if noise.iter().any(|w| inner.contains(w)) {
                s.replace_range(a..=b, "");
            } else {
                break;
            }
        }
    }
    if let Some(i) = s.find(" - ") {
        let tail = s[i + 3..].to_lowercase();
        if ["remaster", "live", "edit", "version", "mono", "stereo"].iter().any(|w| tail.contains(w)) {
            s.truncate(i);
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Premier artiste seulement (« A feat. B », « A, B »).
fn first_artist(a: &str) -> String {
    let lower = a.to_lowercase();
    let mut cut = a.len();
    for sep in [" feat. ", " feat ", " ft. ", ", ", " with "] { // pas « & » : trop de groupes en ont un dans leur nom
        if let Some(i) = lower.find(sep) {
            cut = cut.min(i);
        }
    }
    a[..cut].trim().to_string()
}

fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

async fn get(http: &Client, params: &[(&str, String)]) -> Result<Option<Value>, String> {
    let r = http
        .get(format!("{BASE}/get"))
        .header("User-Agent", UA)
        .query(params)
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| format!("LRCLIB injoignable : {e}"))?;
    if r.status().as_u16() == 404 {
        return Ok(None);
    }
    if !r.status().is_success() {
        return Err(format!("LRCLIB a répondu {}", r.status()));
    }
    r.json::<Value>().await.map(Some).map_err(|e| e.to_string())
}

async fn search(http: &Client, title: &str, artist: &str) -> Result<Vec<Value>, String> {
    let r = http
        .get(format!("{BASE}/search"))
        .header("User-Agent", UA)
        .query(&[("track_name", title), ("artist_name", artist)])
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| format!("LRCLIB injoignable : {e}"))?;
    if !r.status().is_success() {
        return Ok(vec![]);
    }
    Ok(r.json::<Vec<Value>>().await.unwrap_or_default())
}

fn usable(v: &Value) -> bool {
    v["instrumental"].as_bool() == Some(true) || v["syncedLyrics"].is_string() || v["plainLyrics"].is_string()
}

fn shape(v: &Value) -> Value {
    json!({
        "id": v["id"],
        "instrumental": v["instrumental"].as_bool().unwrap_or(false),
        "synced": v["syncedLyrics"],
        "plain": v["plainLyrics"],
    })
}

/// Cherche les paroles d'un titre. `duration` en secondes (0 si inconnue). Renvoie null si rien.
pub async fn lookup(http: &Client, artist: &str, title: &str, album: &str, duration: u64) -> Result<Value, String> {
    let dur = |p: &mut Vec<(&str, String)>| {
        if duration > 0 {
            p.push(("duration", duration.to_string()));
        }
    };
    let a1 = first_artist(artist);
    let t1 = clean_title(title);

    // 1) correspondance exacte, 2) sans l'album (compilations), 3) titre nettoyé + premier artiste
    let mut tries: Vec<Vec<(&str, String)>> = Vec::new();
    let mut p = vec![("track_name", title.to_string()), ("artist_name", artist.to_string())];
    if !album.is_empty() {
        p.push(("album_name", album.to_string()));
    }
    dur(&mut p);
    tries.push(p);
    let mut p = vec![("track_name", title.to_string()), ("artist_name", artist.to_string())];
    dur(&mut p);
    tries.push(p);
    if t1 != title || a1 != artist {
        let mut p = vec![("track_name", t1.clone()), ("artist_name", a1.clone())];
        dur(&mut p);
        tries.push(p);
    }
    for p in &tries {
        if let Some(v) = get(http, p).await? {
            if usable(&v) {
                return Ok(shape(&v));
            }
        }
    }

    // 4) recherche large, avec un contrôle maison : même titre et même artiste (normalisés), durée à ±3 s
    let (nt, na) = (norm(&t1), norm(&a1));
    let best = search(http, &t1, &a1).await?.into_iter().filter(usable).find(|v| {
        let vt = norm(&clean_title(v["trackName"].as_str().unwrap_or_default()));
        let va = norm(&first_artist(v["artistName"].as_str().unwrap_or_default()));
        let d = v["duration"].as_f64().unwrap_or(0.0);
        vt == nt && (va == na || va.contains(&na) || na.contains(&va)) && (duration == 0 || (d - duration as f64).abs() <= 3.0)
    });
    Ok(best.map(|v| shape(&v)).unwrap_or(Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleaning() {
        assert_eq!(clean_title("Get Lucky (feat. Pharrell Williams)"), "Get Lucky");
        assert_eq!(clean_title("Heroes - 2017 Remaster"), "Heroes");
        assert_eq!(clean_title("Song [Live at Wembley]"), "Song");
        assert_eq!(clean_title("Song (Part 2)"), "Song (Part 2)");
        assert_eq!(first_artist("Daft Punk feat. Pharrell Williams"), "Daft Punk");
        assert_eq!(first_artist("Simon & Garfunkel"), "Simon & Garfunkel");
    }
}

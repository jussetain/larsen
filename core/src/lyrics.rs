//! Paroles : lecture des formats des serveurs (Plex : LRC, texte, XML ou JSON ; OpenSubsonic :
//! `getLyricsBySongId`), et paroles de secours LRCLIB (https://lrclib.net, option désactivée
//! par défaut ; LRCLIB reçoit artiste, titre, album et durée du morceau).
//!
//! Lecture LRC et Plex reprise de ui/nowplaying.js, recherche LRCLIB reprise de src/lyrics.rs.

use crate::model::{LyricLine, Lyrics};
use crate::util::{arr, f, s};
use quick_xml::events::Event;
use reqwest::Client;
use serde_json::Value;
use std::time::Duration;

/* ───────────────────────── Formats ───────────────────────── */

/// LRC (« [mm:ss.xx] texte », plusieurs horodatages par ligne, [offset:±ms], mots « enhanced »).
pub fn parse_lrc(txt: &str) -> Vec<LyricLine> {
    let mut offset = 0.0;
    let mut out: Vec<LyricLine> = Vec::new();
    for line in txt.lines() {
        let mut raw = line.trim_start();
        let lower = raw.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("[offset:") {
            if let Some(v) = rest.split(']').next().and_then(|x| x.trim().parse::<f64>().ok()) {
                offset = v / 1000.0;
            }
            continue;
        }
        let mut stamps = Vec::new();
        while let Some(rest) = raw.strip_prefix('[') {
            let Some(end) = rest.find(']') else { break };
            let Some(t) = parse_stamp(&rest[..end]) else { break };
            stamps.push(t);
            raw = &rest[end + 1..];
        }
        if stamps.is_empty() {
            continue;
        }
        let text = strip_word_stamps(raw).trim().to_string();
        for t in stamps {
            out.push(LyricLine { time: Some((t - offset).max(0.0)), text: text.clone() });
        }
    }
    out.sort_by(|a, b| a.time.unwrap_or(0.0).total_cmp(&b.time.unwrap_or(0.0)));
    out
}

/// « mm:ss », « mm:ss.xx » ou « mm:ss:xx » → secondes.
fn parse_stamp(s: &str) -> Option<f64> {
    let (m, rest) = s.split_once(':')?;
    let m: f64 = m.trim().parse().ok().filter(|_| m.len() <= 3 && m.chars().all(|c| c.is_ascii_digit()))?;
    let (sec, frac) = match rest.find(['.', ':']) {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => (rest, ""),
    };
    if sec.is_empty() || sec.len() > 2 || !sec.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) || frac.len() > 3 {
        return None;
    }
    let sec: f64 = sec.parse().ok()?;
    let frac = if frac.is_empty() { 0.0 } else { frac.parse::<f64>().ok()? / 10f64.powi(frac.len() as i32) };
    Some(m * 60.0 + sec + frac)
}

/// Retire les horodatages de mots « <mm:ss.xx> » (LRC « enhanced »).
fn strip_word_stamps(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('>') {
            Some(j) if parse_stamp(&after[..j]).is_some() => rest = &after[j + 1..],
            _ => {
                out.push('<');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Lignes horodatées en majorité → paroles synchronisées ; les rares lignes sans horodatage
/// (vides, ♪) reprennent celui de la ligne précédente.
fn finish(mut lines: Vec<LyricLine>, provider: &str) -> Option<Lyrics> {
    if lines.iter().all(|l| l.text.trim().is_empty()) {
        return None;
    }
    let stamped = lines.iter().filter(|l| l.time.is_some()).count();
    let synced = stamped >= 2.max((lines.len() as f64 * 0.8).ceil() as usize) && lines.iter().any(|l| l.time.unwrap_or(0.0) > 0.0);
    if synced {
        let mut prev = 0.0;
        for l in &mut lines {
            match l.time {
                Some(t) => prev = t,
                None => l.time = Some(prev),
            }
        }
    } else {
        for l in &mut lines {
            l.time = None;
        }
    }
    Some(Lyrics { synced, lines, provider: provider.into() })
}

fn plain(text: &str, provider: &str) -> Option<Lyrics> {
    let lines = text
        .lines()
        .filter(|l| {
            // Étiquettes LRC isolées ([ar:…], [ti:…]) : pas des paroles.
            let t = l.trim();
            !(t.starts_with('[') && t.ends_with(']') && t.contains(':') && t[1..].chars().next().is_some_and(|c| c.is_ascii_alphabetic()))
        })
        .map(|l| LyricLine { time: None, text: l.trim().to_string() })
        .collect();
    finish(lines, provider)
}

/// Paroles Plex (contenu de /library/streams/{id}) : JSON, XML, LRC ou texte brut.
pub fn parse_plex(raw: &str) -> Option<Lyrics> {
    let s = raw.trim_start_matches('\u{feff}').trim();
    if s.is_empty() {
        return None;
    }
    if s.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(s) {
            let ly = &v["MediaContainer"]["Lyrics"][0];
            let lines = arr(ly, "Line")
                .iter()
                .map(|l| LyricLine {
                    time: l.get("startOffset").filter(|x| !x.is_null()).map(|_| f(l, "startOffset") / 1000.0),
                    text: arr(l, "Span").iter().map(|x| s_of(x, "text")).collect::<String>(),
                })
                .collect();
            return finish(lines, "Plex");
        }
    }
    if s.starts_with('<') {
        if let Some(lines) = plex_xml(s) {
            return finish(lines, "Plex");
        }
    }
    let lrc = parse_lrc(s);
    if lrc.len() >= 2 {
        return finish(lrc, "Plex");
    }
    plain(s, "Plex")
}

fn s_of(v: &Value, k: &str) -> String {
    s(v, k)
}

/// XML Plex : <Line startOffset="ms"><Span text="…"/></Line>.
fn plex_xml(xml: &str) -> Option<Vec<LyricLine>> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut out = Vec::new();
    let mut cur: Option<LyricLine> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.name().as_ref() == "Line" || e.name().as_ref() == "Span" => {
                let is_line = e.name().as_ref() == "Line";
                let mut start: Option<f64> = None;
                let mut text = String::new();
                for a in e.attributes().flatten() {
                    #[allow(deprecated)]
                    let val = a.unescape_value().map(|v| v.into_owned()).unwrap_or_default();
                    match a.key.as_ref() {
                        "startOffset" => start = val.trim().parse::<f64>().ok().map(|ms| ms / 1000.0),
                        "text" => text = val,
                        _ => {}
                    }
                }
                if is_line {
                    if let Some(l) = cur.take() {
                        out.push(l);
                    }
                    cur = Some(LyricLine { time: start, text: String::new() });
                } else if let Some(l) = cur.as_mut() {
                    l.text.push_str(&text);
                }
            }
            Ok(Event::End(e)) if e.name().as_ref() == "Line" => {
                if let Some(l) = cur.take() {
                    out.push(l);
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => return None,
            _ => {}
        }
    }
    if let Some(l) = cur.take() {
        out.push(l);
    }
    (!out.is_empty()).then_some(out)
}

/// OpenSubsonic getLyricsBySongId : paroles synchronisées d'abord. `offset` (ms) : avance.
pub fn parse_subsonic_structured(r: &Value) -> Option<Lyrics> {
    let list = arr(&r["lyricsList"], "structuredLyrics");
    let has_lines = |l: &&Value| !arr(l, "line").is_empty();
    let pick = list.iter().find(|l| l["synced"].as_bool() == Some(true) && has_lines(l)).or_else(|| list.iter().find(has_lines))?;
    let synced = pick["synced"].as_bool() == Some(true);
    let off = f(pick, "offset") / 1000.0;
    let lines = arr(pick, "line")
        .iter()
        .map(|l| LyricLine { time: synced.then(|| (f(l, "start") / 1000.0 - off).max(0.0)), text: s(l, "value") })
        .collect();
    finish(lines, "Subsonic")
}

/// Subsonic getLyrics (texte brut).
pub fn parse_subsonic_plain(r: &Value) -> Option<Lyrics> {
    r["lyrics"]["value"].as_str().filter(|v| !v.trim().is_empty()).and_then(|v| plain(v, "Subsonic"))
}

/* ───────────────────────── LRCLIB ───────────────────────── */

const LRCLIB: &str = "https://lrclib.net/api";
const UA: &str = concat!("Larsen/", env!("CARGO_PKG_VERSION"), " (lecteur personnel, iOS)");

/// Retire « (feat. X) », « [Remastered 2011] », « - 2011 Remaster », « (Live) »… pour une 2e tentative.
pub fn clean_title(t: &str) -> String {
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
pub fn first_artist(a: &str) -> String {
    let lower = a.to_lowercase();
    let mut cut = a.len();
    for sep in [" feat. ", " feat ", " ft. ", ", ", " with "] {
        if let Some(i) = lower.find(sep) {
            cut = cut.min(i);
        }
    }
    a[..cut].trim().to_string()
}

fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

fn usable(v: &Value) -> bool {
    v["instrumental"].as_bool() == Some(true) || v["syncedLyrics"].is_string() || v["plainLyrics"].is_string()
}

/// Réponse LRCLIB → paroles (synchronisées d'abord).
pub fn from_lrclib(v: &Value) -> Option<Lyrics> {
    if let Some(sync) = v["syncedLyrics"].as_str() {
        let l = parse_lrc(sync);
        if l.len() >= 2 {
            return finish(l, "LRCLIB");
        }
    }
    if let Some(p) = v["plainLyrics"].as_str() {
        return plain(p, "LRCLIB");
    }
    if v["instrumental"].as_bool() == Some(true) {
        return Some(Lyrics { synced: false, lines: vec![LyricLine { time: None, text: "♪ Instrumental ♪".into() }], provider: "LRCLIB".into() });
    }
    None
}

async fn lrclib_get(http: &Client, params: &[(&str, String)]) -> Result<Option<Value>, String> {
    let r = http
        .get(format!("{LRCLIB}/get"))
        .header("User-Agent", UA)
        .query(params)
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| format!("LRCLIB injoignable : {}", e.without_url()))?;
    if r.status().as_u16() == 404 {
        return Ok(None);
    }
    if !r.status().is_success() {
        return Err(format!("LRCLIB a répondu {}", r.status()));
    }
    r.json::<Value>().await.map(Some).map_err(|e| e.to_string())
}

async fn lrclib_search(http: &Client, title: &str, artist: &str) -> Result<Vec<Value>, String> {
    let r = http
        .get(format!("{LRCLIB}/search"))
        .header("User-Agent", UA)
        .query(&[("track_name", title), ("artist_name", artist)])
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| format!("LRCLIB injoignable : {}", e.without_url()))?;
    if !r.status().is_success() {
        return Ok(vec![]);
    }
    Ok(r.json::<Vec<Value>>().await.unwrap_or_default())
}

/// Cherche les paroles d'un titre sur LRCLIB. `duration` en secondes (0 si inconnue).
pub async fn lrclib(http: &Client, artist: &str, title: &str, album: &str, duration: u64) -> Result<Option<Lyrics>, String> {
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
        if let Some(v) = lrclib_get(http, p).await? {
            if usable(&v) {
                return Ok(from_lrclib(&v));
            }
        }
    }
    // 4) recherche large, contrôlée : même titre et même artiste (normalisés), durée à ±3 s
    let (nt, na) = (norm(&t1), norm(&a1));
    let best = lrclib_search(http, &t1, &a1).await?.into_iter().filter(usable).find(|v| {
        let vt = norm(&clean_title(v["trackName"].as_str().unwrap_or_default()));
        let va = norm(&first_artist(v["artistName"].as_str().unwrap_or_default()));
        let d = v["duration"].as_f64().unwrap_or(0.0);
        vt == nt && (va == na || va.contains(&na) || na.contains(&va)) && (duration == 0 || (d - duration as f64).abs() <= 3.0)
    });
    Ok(best.and_then(|v| from_lrclib(&v)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn lrc() {
        let l = parse_lrc("[ar:Daft Punk]\n[offset:+500]\n[00:01.50][00:10.00]Refrain\n  [01:02.3]<01:02.30>Mot <01:03.00>à mot\n[xx:yy]bruit");
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].time, Some(1.0));
        assert_eq!(l[0].text, "Refrain");
        assert_eq!(l[1].time, Some(9.5));
        assert!((l[2].time.unwrap() - 61.8).abs() < 1e-9);
        assert_eq!(l[2].text, "Mot à mot");
    }

    #[test]
    fn plex_formats() {
        let x = parse_plex(&fixture("plex_lyrics.xml")).unwrap();
        assert!(x.synced);
        assert_eq!(x.lines.len(), 5);
        assert_eq!(x.lines[0].time, Some(1.5));
        assert_eq!(x.lines[1].text, "We're gonna celebrate");
        assert_eq!(x.lines[2].time, Some(4.2), "ligne sans horodatage : celui de la précédente");
        let j = parse_plex(&fixture("plex_lyrics.json")).unwrap();
        assert!(j.synced);
        assert_eq!(j.lines[1].text, "Deuxième ligne");
        assert_eq!(j.lines[1].time, Some(2.5));
        let lrc = parse_plex("[00:01.00]a\n[00:02.00]b").unwrap();
        assert!(lrc.synced);
        let txt = parse_plex("Première\nDeuxième").unwrap();
        assert!(!txt.synced);
        assert_eq!(txt.lines.len(), 2);
        assert!(parse_plex("  ").is_none());
    }

    #[test]
    fn subsonic() {
        let r = crate::subsonic::parse_response(fixture("subsonic_lyrics.json").as_bytes()).unwrap();
        let l = parse_subsonic_structured(&r).unwrap();
        assert!(l.synced);
        assert_eq!(l.lines[0].time, Some(1.0), "offset de 500 ms");
        assert_eq!(l.lines[1].text, "We're gonna celebrate");
        let p = parse_subsonic_plain(&serde_json::json!({ "lyrics": { "value": "a\nb" } })).unwrap();
        assert!(!p.synced && p.lines.len() == 2);
    }

    #[test]
    fn lrclib_shapes() {
        let v = serde_json::json!({ "syncedLyrics": "[00:01.00]a\n[00:02.00]b", "plainLyrics": "a\nb" });
        assert!(from_lrclib(&v).unwrap().synced);
        let v = serde_json::json!({ "instrumental": true });
        assert_eq!(from_lrclib(&v).unwrap().lines.len(), 1);
        assert_eq!(clean_title("Get Lucky (feat. Pharrell Williams)"), "Get Lucky");
        assert_eq!(clean_title("Heroes - 2017 Remaster"), "Heroes");
        assert_eq!(clean_title("Song (Part 2)"), "Song (Part 2)");
        assert_eq!(first_artist("Daft Punk feat. Pharrell Williams"), "Daft Punk");
        assert_eq!(first_artist("Simon & Garfunkel"), "Simon & Garfunkel");
    }
}

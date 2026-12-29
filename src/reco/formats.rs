//! Formats lus par Larsen, tous convertis vers `RecoPlaylist` (voir docs/recommandations.md) :
//!
//! - JSPF (https://www.xspf.org/jspf) : `{"playlist":{…}}`, une liste `{"playlists":[{"playlist":{…}}…]}`
//!   (réponse de ListenBrainz), un tableau de l'un ou l'autre, ou un objet playlist nu ;
//!   avec l'extension Larsen facultative (`extension[LARSEN_NS]`) et celle de ListenBrainz.
//! - Format natif de gregoarr (`GET /api/music/daily`).
//! - Fichiers importés : JSPF, XSPF (XML), M3U / M3U8 (#EXTINF), CSV (artiste, titre[, album]).
//!
//! Tout est tolérant : champs absents, `null`, nombres en texte, extensions en objet ou en tableau.

use super::model::*;
use serde::Deserialize;
use serde_json::Value;

/// Espace de noms de l'extension JSPF propre à Larsen.
pub const LARSEN_NS: &str = "https://github.com/jussetain/larsen/jspf";
/// Extensions de MusicBrainz / ListenBrainz.
pub const LB_PLAYLIST_NS: &str = "https://musicbrainz.org/doc/jspf#playlist";

/* ───────────── gregoarr natif ───────────── */

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct GTrack {
    #[serde(deserialize_with = "de_u64")]
    position: u64,
    #[serde(deserialize_with = "de_str")]
    title: String,
    #[serde(deserialize_with = "de_str")]
    artist: String,
    #[serde(deserialize_with = "de_str")]
    album: String,
    /// Secondes.
    #[serde(deserialize_with = "de_u64")]
    duration: u64,
    #[serde(deserialize_with = "de_str")]
    cover: String,
    #[serde(deserialize_with = "de_str")]
    because: String,
    #[serde(deserialize_with = "de_bool")]
    kept: bool,
    source: Option<PlexRef>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct GPlaylist {
    #[serde(deserialize_with = "de_str")]
    id: String,
    #[serde(deserialize_with = "de_str")]
    title: String,
    #[serde(deserialize_with = "de_str")]
    available_at: String,
    #[serde(deserialize_with = "de_strs")]
    seeds: Vec<String>,
    tracks: Vec<GTrack>,
}

/// Playlist au format de gregoarr. `keep` donne l'adresse de « Garder » d'une position (None : pas de « Garder »).
pub(crate) fn from_gregoarr(v: Value, keep: Option<&dyn Fn(&str, u64) -> String>) -> Result<RecoPlaylist, String> {
    let g: GPlaylist = serde_json::from_value(v).map_err(|e| format!("format inattendu : {e}"))?;
    let id = g.id.clone();
    Ok(RecoPlaylist {
        id: g.id,
        title: g.title,
        available_at: g.available_at,
        seeds: g.seeds,
        family: "gregoarr-daily".into(),
        tracks: g
            .tracks
            .into_iter()
            .map(|t| RecoTrack {
                keep_url: keep.map(|k| k(&id, t.position)).unwrap_or_default(),
                position: t.position,
                title: t.title,
                artist: t.artist,
                album: t.album,
                duration: t.duration,
                cover: t.cover,
                because: t.because,
                kept: t.kept,
                source: t.source,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    })
}

/// Le document ressemble au format natif de gregoarr (tableau `tracks` à la racine) ?
pub(crate) fn looks_gregoarr(v: &Value) -> bool {
    v.get("tracks").is_some_and(Value::is_array) && v.get("playlist").is_none()
}

/* ───────────── JSPF ───────────── */

/// Extension `ns` d'un objet JSPF : objet (ListenBrainz) ou tableau d'objets (spécification XSPF) fusionnés.
fn ext(o: &Value, ns: &str) -> Value {
    match o.get("extension").and_then(|e| e.get(ns)) {
        Some(Value::Object(m)) => Value::Object(m.clone()),
        Some(Value::Array(a)) => {
            let mut m = serde_json::Map::new();
            for x in a.iter().filter_map(Value::as_object) {
                m.extend(x.clone());
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

/// Identifiant d'une playlist : dernier segment d'une URL …/playlist/<id>, sinon l'identifiant lui-même.
fn playlist_id(p: &Value) -> String {
    let ids = val_strs(p.get("identifier").unwrap_or(&Value::Null));
    let Some(id) = ids.first() else { return String::new() };
    let tail = id.trim_end_matches('/').rsplit('/').next().unwrap_or(id);
    if id.contains("/playlist/") && !tail.is_empty() {
        tail.to_string()
    } else {
        short_hash(id)
    }
}

fn jspf_track(t: &Value, index: usize) -> Option<RecoTrack> {
    let title = val_str(&t["title"]);
    if title.is_empty() {
        return None;
    }
    let lx = ext(t, LARSEN_NS);
    let ids = val_strs(t.get("identifier").unwrap_or(&Value::Null));
    let plex = lx.get("plex").and_then(|p| serde_json::from_value::<PlexRef>(p.clone()).ok()).filter(|p| !p.server.is_empty() && !p.rating_key.is_empty());
    let pos = val_u64(&lx["position"]);
    Some(RecoTrack {
        position: if pos > 0 { pos } else { index as u64 + 1 },
        title,
        artist: val_str(&t["creator"]),
        album: val_str(&t["album"]),
        // JSPF : millisecondes.
        duration: (val_u64(&t["duration"]) + 500) / 1000,
        cover: val_str(&t["image"]),
        because: val_str(&lx["because"]),
        kept: lx["kept"].as_bool().unwrap_or(false),
        keep_url: val_str(&lx["keepUrl"]),
        mbid: ids.iter().find_map(|i| mbid_in(i)).unwrap_or_default(),
        source: plex,
        ..Default::default()
    })
}

/// Une playlist JSPF (l'objet sous la clé `playlist`, ou l'objet lui-même).
pub(crate) fn jspf_playlist(v: &Value) -> RecoPlaylist {
    let p = v.get("playlist").filter(|p| p.is_object()).unwrap_or(v);
    let lx = ext(p, LARSEN_NS);
    let lb = ext(p, LB_PLAYLIST_NS);
    let tracks: Vec<RecoTrack> = match p.get("track") {
        Some(Value::Array(a)) => a.iter().enumerate().filter_map(|(i, t)| jspf_track(t, i)).collect(),
        Some(t @ Value::Object(_)) => jspf_track(t, 0).into_iter().collect(),
        _ => Vec::new(),
    };
    let title = val_str(&p["title"]);
    let family = val_str(&lb["additional_metadata"]["algorithm_metadata"]["source_patch"]);
    RecoPlaylist {
        id: playlist_id(p),
        family: if family.is_empty() { title.clone() } else { family },
        title,
        annotation: plain_text(&val_str(&p["annotation"])),
        available_at: val_str(&lx["availableAt"]),
        seeds: val_strs(&lx["seeds"]),
        image: val_str(&p["image"]),
        tracks,
        ..Default::default()
    }
}

/// Un document JSPF : une playlist, une liste de playlists, ou un tableau.
pub(crate) fn jspf_doc(v: &Value) -> Result<Vec<RecoPlaylist>, String> {
    let items: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        Value::Object(o) if o.get("playlists").is_some_and(Value::is_array) => o["playlists"].as_array().unwrap().iter().collect(),
        Value::Object(o) if o.get("playlist").is_some_and(Value::is_object) || o.contains_key("track") || o.contains_key("title") => vec![v],
        _ => return Err("ce n'est pas du JSPF (clé « playlist » ou « playlists » attendue)".into()),
    };
    Ok(items.into_iter().filter(|x| x.is_object()).map(jspf_playlist).collect())
}

/// Liste « created for » de ListenBrainz (playlists sans titres) → (mbid, titre) d'au plus `max`
/// playlists, la plus récente de chaque famille (Weekly Jams, Weekly Exploration…).
pub(crate) fn lb_pick(listing: &Value, max: usize) -> Vec<(String, String)> {
    let mut seen = std::collections::HashSet::new();
    jspf_doc(listing)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !p.id.is_empty() && seen.insert(p.family.clone()))
        .take(max)
        .map(|p| (p.id, p.title))
        .collect()
}

/* ───────────── XSPF (XML) ───────────── */

pub(crate) fn unescape_xml(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(j) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..j];
        let c = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[j + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Position du début de chaque élément `<name …>` (pas `<nameAutre>`).
fn open_tags(s: &str, name: &str) -> Vec<(usize, usize)> {
    let pat = format!("<{name}");
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = s[from..].find(&pat).map(|i| i + from) {
        let after = i + pat.len();
        match s[after..].chars().next() {
            Some(c) if c == '>' || c == '/' || c.is_whitespace() => {
                if let Some(end) = s[after..].find('>') {
                    out.push((i, after + end + 1));
                }
            }
            _ => {}
        }
        from = after;
    }
    out
}
/// Contenu textuel de chaque `<name>…</name>` de `s`.
fn texts(s: &str, name: &str) -> Vec<String> {
    let close = format!("</{name}>");
    open_tags(s, name)
        .into_iter()
        .filter(|(i, j)| !s[*i..*j].ends_with("/>"))
        .filter_map(|(_, j)| s[j..].find(&close).map(|k| &s[j..j + k]))
        .map(|t| {
            let t = t.trim();
            let t = t.strip_prefix("<![CDATA[").and_then(|x| x.strip_suffix("]]>")).map(str::to_string).unwrap_or_else(|| unescape_xml(t));
            t.trim().to_string()
        })
        .collect()
}
fn text(s: &str, name: &str) -> String {
    texts(s, name).into_iter().next().unwrap_or_default()
}

pub(crate) fn xspf(s: &str) -> Result<RecoPlaylist, String> {
    let Some((list_start, _)) = open_tags(s, "trackList").first().copied() else { return Err("XSPF sans <trackList>".into()) };
    let head = &s[..list_start];
    let body = &s[list_start..];
    let mut tracks = Vec::new();
    for (k, (_, j)) in open_tags(body, "track").into_iter().enumerate() {
        let Some(end) = body[j..].find("</track>") else { continue };
        let b = &body[j..j + end];
        let title = text(b, "title");
        if title.is_empty() {
            continue;
        }
        let ids = texts(b, "identifier");
        tracks.push(RecoTrack {
            position: k as u64 + 1,
            title,
            artist: text(b, "creator"),
            album: text(b, "album"),
            duration: (val_u64(&Value::String(text(b, "duration"))) + 500) / 1000,
            cover: text(b, "image"),
            mbid: ids.iter().find_map(|i| mbid_in(i)).unwrap_or_default(),
            ..Default::default()
        });
    }
    Ok(RecoPlaylist { title: text(head, "title"), annotation: plain_text(&text(head, "annotation")), tracks, ..Default::default() })
}

/* ───────────── M3U / M3U8 ───────────── */

/// « Artiste - Titre » → (artiste, titre) ; sans séparateur, tout est le titre.
fn split_artist_title(s: &str) -> (String, String) {
    for sep in [" - ", " – ", " — "] {
        if let Some((a, t)) = s.split_once(sep) {
            return (a.trim().to_string(), t.trim().to_string());
        }
    }
    (String::new(), s.trim().to_string())
}

/// Première virgule hors guillemets (les attributs de #EXTINF peuvent en contenir).
fn extinf_comma(s: &str) -> Option<usize> {
    let mut q = false;
    for (i, c) in s.char_indices() {
        match c {
            '"' => q = !q,
            ',' if !q => return Some(i),
            _ => {}
        }
    }
    None
}

pub(crate) fn m3u(s: &str) -> RecoPlaylist {
    let mut pl = RecoPlaylist::default();
    let mut pending: Option<(u64, String, String)> = None; // (durée, artiste, titre) de #EXTINF
    let mut album = String::new();
    for line in s.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let (head, name) = match extinf_comma(rest) {
                Some(i) => (&rest[..i], &rest[i + 1..]),
                None => (rest, ""),
            };
            let dur = head.split_whitespace().next().and_then(|d| d.parse::<f64>().ok()).filter(|d| *d > 0.0).map(|d| d.round() as u64).unwrap_or(0);
            let (a, t) = split_artist_title(name);
            pending = Some((dur, a, t));
        } else if let Some(t) = line.strip_prefix("#PLAYLIST:") {
            pl.title = t.trim().to_string();
        } else if let Some(a) = line.strip_prefix("#EXTALB:") {
            album = a.trim().to_string();
        } else if let Some(a) = line.strip_prefix("#EXTART:") {
            if let Some(p) = pending.as_mut() {
                if p.1.is_empty() {
                    p.1 = a.trim().to_string();
                }
            }
        } else if line.starts_with('#') {
            continue;
        } else {
            let (dur, mut artist, mut title) = pending.take().unwrap_or_default();
            if title.is_empty() {
                // Nom du fichier : « 01 - Artiste - Titre.mp3 », « Artiste - Titre.flac »…
                let file = line.rsplit(['/', '\\']).next().unwrap_or(line);
                let stem = file.rsplit_once('.').map(|(a, _)| a).unwrap_or(file);
                let stem = stem.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches([' ', '.', '-', '_']).trim();
                (artist, title) = split_artist_title(stem);
            }
            if !title.is_empty() {
                let position = pl.tracks.len() as u64 + 1;
                pl.tracks.push(RecoTrack { position, title, artist, album: std::mem::take(&mut album), duration: dur, ..Default::default() });
            }
        }
    }
    pl
}

/* ───────────── CSV ───────────── */

fn csv_records(s: &str, sep: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut q = false;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' if q && it.peek() == Some(&'"') => {
                cell.push('"');
                it.next();
            }
            '"' if q => q = false,
            '"' if cell.trim().is_empty() => {
                cell.clear();
                q = true;
            }
            c if c == sep && !q => row.push(std::mem::take(&mut cell).trim().to_string()),
            '\r' if !q => {}
            '\n' if !q => {
                row.push(std::mem::take(&mut cell).trim().to_string());
                if row.iter().any(|c| !c.is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            c => cell.push(c),
        }
    }
    row.push(cell.trim().to_string());
    if row.iter().any(|c| !c.is_empty()) {
        rows.push(row);
    }
    rows
}

/// Durée « 3:45 », « 225 » (secondes) ou en millisecondes (`ms`).
fn csv_duration(s: &str, ms: bool) -> u64 {
    if let Some((m, sec)) = s.split_once(':') {
        let m: u64 = m.trim().parse().unwrap_or(0);
        let sec: f64 = sec.trim().parse().unwrap_or(0.0);
        return m * 60 + sec.round() as u64;
    }
    let n = val_u64(&Value::String(s.into()));
    if ms {
        (n + 500) / 1000
    } else {
        n
    }
}

pub(crate) fn csv(s: &str) -> Result<RecoPlaylist, String> {
    let s = s.trim_start_matches('\u{feff}');
    let first = s.lines().next().unwrap_or("");
    let sep = [',', ';', '\t'].into_iter().max_by_key(|c| first.matches(*c).count()).filter(|c| first.contains(*c)).unwrap_or(',');
    let mut rows = csv_records(s, sep);
    if rows.is_empty() {
        return Err("Fichier vide".into());
    }
    // En-tête reconnu ? Sinon : artiste, titre, album.
    let head: Vec<String> = rows[0].iter().map(|c| c.to_lowercase()).collect();
    let find = |keys: &[&str], not: &[&str]| head.iter().position(|h| keys.iter().any(|k| h.contains(k)) && !not.iter().any(|n| h.contains(n)));
    let artist = find(&["artist", "artiste", "creator", "interprète", "interprete"], &["album"]);
    let title = find(&["title", "titre", "track", "song", "morceau", "name", "nom"], &["artist", "artiste", "album", "uri", "id"]);
    let (ia, it, ial, idu, imb, ms) = if artist.is_some() && title.is_some() {
        let dur = find(&["duration", "durée", "duree", "length"], &[]);
        let ms = dur.is_some_and(|i| head[i].contains("ms"));
        rows.remove(0);
        (artist.unwrap(), title.unwrap(), find(&["album"], &["artist", "artiste"]), dur, find(&["mbid", "musicbrainz"], &[]), ms)
    } else {
        (0, 1, Some(2), None, None, false)
    };
    let get = |r: &Vec<String>, i: Option<usize>| i.and_then(|i| r.get(i)).cloned().unwrap_or_default();
    let tracks: Vec<RecoTrack> = rows
        .iter()
        .filter(|r| !get(r, Some(it)).is_empty())
        .enumerate()
        .map(|(k, r)| RecoTrack {
            position: k as u64 + 1,
            artist: get(r, Some(ia)),
            title: get(r, Some(it)),
            album: get(r, ial),
            duration: idu.map(|_| csv_duration(&get(r, idu), ms)).unwrap_or(0),
            mbid: {
                let m = get(r, imb);
                mbid_in(&format!("/recording/{m}")).unwrap_or_default()
            },
            ..Default::default()
        })
        .collect();
    Ok(RecoPlaylist { tracks, ..Default::default() })
}

/* ───────────── Import d'un fichier ───────────── */

/// Fichier importé (nom pour l'extension et le titre par défaut, contenu texte) → playlist.
pub(crate) fn parse_file(name: &str, content: &str) -> Result<RecoPlaylist, String> {
    let lower = name.to_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let body = content.trim_start_matches('\u{feff}').trim_start();
    let mut pl = if matches!(ext, "jspf" | "json") || (ext.is_empty() || ext == "txt") && (body.starts_with('{') || body.starts_with('[')) {
        let v: Value = serde_json::from_str(body).map_err(|e| format!("JSON illisible : {e}"))?;
        if looks_gregoarr(&v) {
            from_gregoarr(v, None)?
        } else {
            jspf_doc(&v)?.into_iter().next().ok_or("Aucune playlist dans ce fichier")?
        }
    } else if ext == "xspf" || body.starts_with("<?xml") || body.starts_with("<playlist") {
        xspf(body)?
    } else if matches!(ext, "m3u" | "m3u8") || body.starts_with("#EXTM3U") {
        m3u(body)
    } else {
        csv(body)?
    };
    if pl.tracks.is_empty() {
        return Err("Aucun titre reconnu dans ce fichier".into());
    }
    if pl.title.is_empty() {
        pl.title = name.rsplit(['/', '\\']).next().unwrap_or(name).rsplit_once('.').map(|(a, _)| a.to_string()).unwrap_or_else(|| name.to_string());
    }
    // Un fichier n'a pas d'adresse pour « Garder ».
    for t in &mut pl.tracks {
        t.keep_url.clear();
    }
    Ok(pl)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn jspf_minimal() {
        let v = json!({"playlist": {"title": "Mix", "track": [{"title": "Un", "creator": "A", "duration": 214400}, {"creator": "sans titre"}]}});
        let pl = jspf_doc(&v).unwrap();
        assert_eq!(pl.len(), 1);
        let p = pl[0].clone().finish("src", "Ma source", "url");
        assert_eq!(p.title, "Mix");
        assert_eq!(p.tracks.len(), 1);
        assert_eq!(p.tracks[0].artist, "A");
        assert_eq!(p.tracks[0].duration, 214);
        assert_eq!(p.tracks[0].position, 1);
        assert!(!p.can_keep);
        assert!(p.uid.starts_with("src:"));
        // Objet playlist nu.
        assert_eq!(jspf_doc(&json!({"title": "Nu", "track": []})).unwrap()[0].title, "Nu");
    }

    /// Forme réelle des réponses de ListenBrainz (serialize_jspf de listenbrainz-server) :
    /// `identifier` en tableau pour les titres, extensions en objet.
    #[test]
    fn jspf_listenbrainz() {
        let v = json!({"playlist": {
            "creator": "listenbrainz", "title": "Weekly Jams for alice, week of 2026-12-14 Mon",
            "identifier": "https://listenbrainz.org/playlist/0b7cb64f-3a8b-4d34-9dc0-2d2e0a9f5d11",
            "date": "2026-12-14T05:00:00.000000+00:00",
            "annotation": "<p>Weekly jams, <b>just for you</b>.</p>",
            "extension": {"https://musicbrainz.org/doc/jspf#playlist": {
                "created_for": "alice", "creator": "listenbrainz", "public": true,
                "additional_metadata": {"algorithm_metadata": {"source_patch": "weekly-jams"}}}},
            "track": [{
                "identifier": ["https://musicbrainz.org/recording/8f3471b5-7e6a-48da-86a9-c1c07a0f47ae"],
                "title": "Hearts A Mess", "creator": "Gotye", "album": "Like Drawing Blood", "duration": 366000,
                "extension": {"https://musicbrainz.org/doc/jspf#track": {
                    "added_by": "listenbrainz", "added_at": "2026-12-14T05:00:00+00:00",
                    "artist_identifiers": ["https://musicbrainz.org/artist/5f1a4b2c-1111-2222-3333-444455556666"]}}
            }]}});
        let p = jspf_doc(&v).unwrap().remove(0).finish("lb", "ListenBrainz", "listenbrainz");
        assert_eq!(p.id, "0b7cb64f-3a8b-4d34-9dc0-2d2e0a9f5d11");
        assert_eq!(p.family, "weekly-jams");
        assert_eq!(p.annotation, "Weekly jams, just for you .");
        let t = &p.tracks[0];
        assert_eq!(t.mbid, "8f3471b5-7e6a-48da-86a9-c1c07a0f47ae");
        assert_eq!((t.title.as_str(), t.artist.as_str(), t.album.as_str(), t.duration), ("Hearts A Mess", "Gotye", "Like Drawing Blood", 366));
        assert!(t.source.is_none());
    }

    #[test]
    fn listenbrainz_liste_createdfor() {
        let pl = |id: &str, title: &str, patch: &str| json!({"playlist": {"identifier": format!("https://listenbrainz.org/playlist/{id}"), "title": title,
            "extension": {"https://musicbrainz.org/doc/jspf#playlist": {"additional_metadata": {"algorithm_metadata": {"source_patch": patch}}}}}});
        let v = json!({"playlist_count": 4, "count": 25, "offset": 0, "playlists": [
            pl("a", "Weekly Jams (cette semaine)", "weekly-jams"),
            pl("b", "Weekly Exploration", "weekly-exploration"),
            pl("c", "Weekly Jams (semaine dernière)", "weekly-jams"),
            pl("d", "Daily Jams", "daily-jams")]});
        let picked = lb_pick(&v, 3);
        assert_eq!(picked.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), vec!["a", "b", "d"]);
        assert_eq!(lb_pick(&v, 1).len(), 1);
    }

    #[test]
    fn jspf_extension_larsen() {
        let v = json!({"playlists": [{"playlist": {
            "title": "Pour toi", "identifier": "https://reco.example/playlist/42",
            "extension": {LARSEN_NS: {"availableAt": "2026-12-18T09:00:00+01:00", "seeds": ["A – Un"]}},
            "track": [
              {"title": "Deux", "creator": "B", "extension": {LARSEN_NS: [{"because": "A – Un", "kept": true}, {"plex": {"server": "home-1", "ratingKey": 48213, "serverName": "Maison"}, "keepUrl": "/keep/42/1", "position": 5}]}},
              {"title": "Trois", "creator": "C", "extension": {LARSEN_NS: {"plex": {"server": "", "ratingKey": ""}}}}
            ]}}]});
        let p = jspf_doc(&v).unwrap().remove(0);
        assert_eq!(p.id, "42");
        assert_eq!(p.available_at, "2026-12-18T09:00:00+01:00");
        assert_eq!(p.seeds, vec!["A – Un"]);
        let t = &p.tracks[0];
        assert_eq!(t.because, "A – Un");
        assert!(t.kept);
        assert_eq!(t.position, 5);
        assert_eq!(t.keep_url, "/keep/42/1");
        let s = t.source.as_ref().unwrap();
        assert_eq!((s.server.as_str(), s.rating_key.as_str(), s.server_name.as_str()), ("home-1", "48213", "Maison"));
        // Emplacement vide : ignoré.
        assert!(p.tracks[1].source.is_none());
        assert_eq!(p.tracks[1].position, 2);
        let p = p.finish("u", "U", "url");
        assert!(p.can_keep && p.tracks.iter().any(|t| t.keepable));
    }

    #[test]
    fn gregoarr_natif() {
        let v = json!({"id": 5, "title": "Découvertes du jour", "availableAt": "2026-12-17T09:00:00+01:00", "seeds": ["Gotye – Hearts A Mess"],
            "tracks": [
              {"position": 7, "title": "Sept", "artist": "G", "duration": 200, "cover": null, "kept": false, "source": {"server": "srv-a", "serverName": "Ami", "ratingKey": "20001", "owned": false}},
              {"position": 4, "title": "Quatre", "artist": "I", "duration": 220.4, "because": "Gotye – Hearts A Mess", "kept": true, "source": null}]});
        assert!(looks_gregoarr(&v));
        let keep = |id: &str, pos: u64| format!("https://g.example/api/music/playlists/{id}/tracks/{pos}");
        let p = from_gregoarr(v, Some(&keep)).unwrap().finish("gregoarr", "gregoarr", "gregoarr");
        assert_eq!(p.uid, "gregoarr:5");
        assert_eq!(p.tracks.iter().map(|t| t.position).collect::<Vec<_>>(), vec![4, 7]);
        assert_eq!(p.tracks[0].duration, 220);
        assert!(p.tracks[0].kept && p.tracks[0].source.is_none());
        assert_eq!(p.tracks[1].source.as_ref().unwrap().rating_key, "20001");
        assert_eq!(p.tracks[1].keep_url, "https://g.example/api/music/playlists/5/tracks/7");
        assert!(p.can_keep);
        let out = serde_json::to_value(&p).unwrap();
        assert_eq!(out["availableAt"], "2026-12-17T09:00:00+01:00");
        assert_eq!(out["tracks"][1]["source"]["serverName"], "Ami");
        assert!(out["tracks"][0].get("keepUrl").is_none());
        assert_eq!(out["tracks"][0]["keepable"], true);
    }

    #[test]
    fn erreurs() {
        assert!(jspf_doc(&json!({"foo": 1})).is_err());
        assert!(jspf_doc(&json!(42)).is_err());
        assert!(from_gregoarr(json!({"tracks": "x"}), None).is_err());
        assert!(parse_file("x.json", "{pas du json").unwrap_err().contains("illisible"));
        assert!(parse_file("x.jspf", r#"{"playlist":{"title":"Vide","track":[]}}"#).unwrap_err().contains("Aucun titre"));
        assert!(parse_file("x.xspf", "<playlist></playlist>").is_err());
        assert!(parse_file("x.csv", "").is_err());
    }

    #[test]
    fn fichier_xspf() {
        let x = r#"<?xml version="1.0" encoding="UTF-8"?>
<playlist version="1" xmlns="http://xspf.org/ns/0/">
  <title>Soirée &amp; amis</title>
  <trackList>
    <track><location>file:///a.mp3</location><title>Daydream in Blue</title><creator>I Monster</creator><album>Neveroddoreven</album><duration>220000</duration>
      <identifier>https://musicbrainz.org/recording/8f3471b5-7e6a-48da-86a9-c1c07a0f47ae</identifier><trackNum>1</trackNum></track>
    <track><title><![CDATA[Rock & Roll]]></title><creator>Led Zeppelin</creator></track>
    <track><creator>Sans titre</creator></track>
  </trackList>
</playlist>"#;
        let p = parse_file("soiree.xspf", x).unwrap();
        assert_eq!(p.title, "Soirée & amis");
        assert_eq!(p.tracks.len(), 2);
        assert_eq!((p.tracks[0].artist.as_str(), p.tracks[0].album.as_str(), p.tracks[0].duration), ("I Monster", "Neveroddoreven", 220));
        assert_eq!(p.tracks[0].mbid, "8f3471b5-7e6a-48da-86a9-c1c07a0f47ae");
        assert_eq!(p.tracks[1].title, "Rock & Roll");
    }

    #[test]
    fn fichier_m3u() {
        let m = "\u{feff}#EXTM3U\n#PLAYLIST:Route\n#EXTINF:215,Daft Punk - Digital Love\nmusic/daft.mp3\n#EXTINF:-1 tvg-name=\"a,b\",Air – La femme d'argent\nhttp://h.example/x.flac\n\n04 - Massive Attack - Teardrop.flac\nC:\\Musique\\Sans séparateur.mp3\n";
        let p = parse_file("route.m3u8", m).unwrap();
        assert_eq!(p.title, "Route");
        let got: Vec<_> = p.tracks.iter().map(|t| (t.artist.as_str(), t.title.as_str(), t.duration)).collect();
        assert_eq!(got, vec![("Daft Punk", "Digital Love", 215), ("Air", "La femme d'argent", 0), ("Massive Attack", "Teardrop", 0), ("", "Sans séparateur", 0)]);
    }

    #[test]
    fn fichier_csv() {
        // Sans en-tête : artiste, titre, album ; guillemets et virgules.
        let p = parse_file("ma liste.csv", "Gotye,\"Hearts A Mess\",Like Drawing Blood\n\"Simon & Garfunkel\",\"The Boxer, Live\"\n\n").unwrap();
        assert_eq!(p.title, "ma liste");
        assert_eq!(p.tracks.len(), 2);
        assert_eq!(p.tracks[1].artist, "Simon & Garfunkel");
        assert_eq!(p.tracks[1].title, "The Boxer, Live");
        // En-tête (export Spotify type Exportify), point-virgule, durée en ms.
        let p = parse_file("x.csv", "Track Name;Artist Name(s);Album Name;Duration (ms)\nTeardrop;Massive Attack;Mezzanine;330000\n").unwrap();
        let t = &p.tracks[0];
        assert_eq!((t.title.as_str(), t.artist.as_str(), t.album.as_str(), t.duration), ("Teardrop", "Massive Attack", "Mezzanine", 330));
        // En-tête français, ordre inversé, durée mm:ss.
        let p = parse_file("y.csv", "titre,artiste,durée\nLa femme d'argent,Air,7:11\n").unwrap();
        assert_eq!((p.tracks[0].artist.as_str(), p.tracks[0].duration), ("Air", 431));
    }
}

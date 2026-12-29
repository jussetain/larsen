//! Import d'une playlist depuis un fichier : JSPF, XSPF, M3U / M3U8, CSV. Mêmes formats et mêmes
//! règles de lecture que l'app de bureau. Chaque titre est ensuite retrouvé dans les bibliothèques
//! (`match_import`), puis `create_playlist` crée la playlist, à la demande seulement.

use crate::model::{ImportedPlaylist, ImportedTrack, Track};
use crate::{daily, on_rt, CoreError, LarsenCore, Res};
use futures::stream::{self, StreamExt};
use serde_json::Value;

/// Espace de noms de Larsen dans un JSPF (emplacement Plex d'un titre).
pub(crate) const LARSEN_NS: &str = "https://github.com/jussetain/larsen/jspf";
/// Titres cherchés en même temps.
const PARALLEL: usize = 6;
/// Au-delà, le fichier n'est pas une playlist raisonnable.
const MAX_TRACKS: usize = 2000;

#[uniffi::export]
impl LarsenCore {
    /// Lit un fichier de playlist (`name` : son nom, pour le format et le titre par défaut).
    pub fn parse_playlist_file(&self, name: String, content: String) -> Res<ImportedPlaylist> {
        parse_file(&name, &content).map_err(CoreError::msg)
    }

    /// Retrouve ces titres dans les bibliothèques données : une case par titre, vide s'il manque.
    pub async fn match_import(&self, library_ids: Vec<String>, tracks: Vec<ImportedTrack>) -> Res<Vec<Option<Track>>> {
        let i = self.inner.clone();
        on_rt(async move {
            let (i, libs) = (&i, &library_ids);
            Ok(stream::iter(tracks)
                .map(|t| async move { i.resolve(&t.title, &t.artist, daily::hint(&t.server, &t.rating_key), libs).await })
                .buffered(PARALLEL)
                .collect()
                .await)
        })
        .await
    }
}

/// Texte d'une valeur JSON quelconque ("" pour null, objets, tableaux).
pub(crate) fn val_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

/// Entier positif (nombre, décimal arrondi ou texte) ; 0 sinon.
pub(crate) fn val_u64(v: &Value) -> u64 {
    match v {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f.round() as u64)).unwrap_or(0),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|f| *f >= 0.0).map(|f| f.round() as u64).unwrap_or(0),
        _ => 0,
    }
}

/// Liste de textes (un texte seul compte pour une liste d'un élément).
pub(crate) fn val_strs(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().map(val_str).filter(|s| !s.is_empty()).collect(),
        Value::String(s) if !s.trim().is_empty() => vec![s.trim().to_string()],
        _ => Vec::new(),
    }
}

/// MBID (UUID) présent dans un identifiant du type https://musicbrainz.org/recording/<mbid>.
fn mbid_in(s: &str) -> Option<String> {
    let i = s.find("/recording/")? + "/recording/".len();
    let id: String = s[i..].chars().take(36).collect();
    let ok = id.len() == 36 && id.chars().enumerate().all(|(k, c)| if [8, 13, 18, 23].contains(&k) { c == '-' } else { c.is_ascii_hexdigit() });
    ok.then(|| id.to_ascii_lowercase())
}

/// Extension `ns` d'un objet JSPF : objet (ListenBrainz) ou tableau d'objets (spécification XSPF) fusionnés.
pub(crate) fn ext(o: &Value, ns: &str) -> Value {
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

fn jspf_track(t: &Value) -> Option<ImportedTrack> {
    let title = val_str(&t["title"]);
    if title.is_empty() {
        return None;
    }
    let lx = ext(t, LARSEN_NS);
    let ids = val_strs(t.get("identifier").unwrap_or(&Value::Null));
    let plex = &lx["plex"];
    Some(ImportedTrack {
        title,
        artist: val_str(&t["creator"]),
        album: val_str(&t["album"]),
        // JSPF : millisecondes.
        duration: (val_u64(&t["duration"]) + 500) / 1000,
        mbid: ids.iter().find_map(|i| mbid_in(i)).unwrap_or_default(),
        server: val_str(&plex["server"]),
        rating_key: val_str(&plex["ratingKey"]),
    })
}

/// Une playlist JSPF (l'objet sous la clé `playlist`, ou l'objet lui-même).
fn jspf_playlist(v: &Value) -> ImportedPlaylist {
    let p = v.get("playlist").filter(|p| p.is_object()).unwrap_or(v);
    let tracks: Vec<ImportedTrack> = match p.get("track") {
        Some(Value::Array(a)) => a.iter().filter_map(jspf_track).collect(),
        Some(t @ Value::Object(_)) => jspf_track(t).into_iter().collect(),
        _ => Vec::new(),
    };
    ImportedPlaylist { title: val_str(&p["title"]), tracks }
}

/// Un document JSPF : une playlist, une liste de playlists, ou un tableau.
fn jspf_doc(v: &Value) -> Result<Vec<ImportedPlaylist>, String> {
    Ok(jspf_items(v)?.into_iter().map(jspf_playlist).collect())
}

/// Les playlists d'un document JSPF, telles quelles.
pub(crate) fn jspf_items(v: &Value) -> Result<Vec<&Value>, String> {
    let items: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        Value::Object(o) if o.get("playlists").is_some_and(Value::is_array) => o["playlists"].as_array().unwrap().iter().collect(),
        Value::Object(o) if o.get("playlist").is_some_and(Value::is_object) || o.contains_key("track") || o.contains_key("title") => vec![v],
        _ => return Err("ce n'est pas du JSPF (clé « playlist » ou « playlists » attendue)".into()),
    };
    Ok(items.into_iter().filter(|x| x.is_object()).collect())
}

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

fn xspf(s: &str) -> Result<ImportedPlaylist, String> {
    let Some((list_start, _)) = open_tags(s, "trackList").first().copied() else { return Err("XSPF sans <trackList>".into()) };
    let head = &s[..list_start];
    let body = &s[list_start..];
    let mut tracks = Vec::new();
    for (_, j) in open_tags(body, "track") {
        let Some(end) = body[j..].find("</track>") else { continue };
        let b = &body[j..j + end];
        let title = text(b, "title");
        if title.is_empty() {
            continue;
        }
        let ids = texts(b, "identifier");
        tracks.push(ImportedTrack {
            title,
            artist: text(b, "creator"),
            album: text(b, "album"),
            duration: (val_u64(&Value::String(text(b, "duration"))) + 500) / 1000,
            mbid: ids.iter().find_map(|i| mbid_in(i)).unwrap_or_default(),
            ..Default::default()
        });
    }
    Ok(ImportedPlaylist { title: text(head, "title"), tracks })
}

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

fn m3u(s: &str) -> ImportedPlaylist {
    let mut pl = ImportedPlaylist::default();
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
                pl.tracks.push(ImportedTrack { title, artist, album: std::mem::take(&mut album), duration: dur, ..Default::default() });
            }
        }
    }
    pl
}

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

fn csv(s: &str) -> Result<ImportedPlaylist, String> {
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
    let tracks: Vec<ImportedTrack> = rows
        .iter()
        .filter(|r| !get(r, Some(it)).is_empty())
        .map(|r| ImportedTrack {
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
    Ok(ImportedPlaylist { title: String::new(), tracks })
}

/// Fichier importé (nom pour l'extension et le titre par défaut, contenu texte) → playlist.
fn parse_file(name: &str, content: &str) -> Result<ImportedPlaylist, String> {
    let lower = name.to_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let body = content.trim_start_matches('\u{feff}').trim_start();
    let mut pl = if matches!(ext, "jspf" | "json") || (ext.is_empty() || ext == "txt") && (body.starts_with('{') || body.starts_with('[')) {
        let v: Value = serde_json::from_str(body).map_err(|e| format!("JSON illisible : {e}"))?;
        jspf_doc(&v)?.into_iter().next().ok_or("Aucune playlist dans ce fichier")?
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
    pl.tracks.truncate(MAX_TRACKS);
    Ok(pl)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn jspf() {
        let v = json!({"playlist": {"title": "Mix", "track": [{"title": "Un", "creator": "A", "duration": 214400}, {"creator": "sans titre"}]}});
        let p = parse_file("mix.jspf", &v.to_string()).unwrap();
        assert_eq!((p.title.as_str(), p.tracks.len()), ("Mix", 1));
        assert_eq!((p.tracks[0].artist.as_str(), p.tracks[0].duration), ("A", 214));
        // Objet playlist nu.
        assert_eq!(jspf_doc(&json!({"title": "Nu", "track": []})).unwrap()[0].title, "Nu");
        // ListenBrainz : identifiants en tableau.
        let v = json!({"playlist": {"title": "Weekly Jams", "track": [{
            "identifier": ["https://musicbrainz.org/recording/8f3471b5-7e6a-48da-86a9-c1c07a0f47ae"],
            "title": "Hearts A Mess", "creator": "Gotye", "album": "Like Drawing Blood", "duration": 366000}]}});
        assert_eq!(jspf_doc(&v).unwrap()[0].tracks[0].mbid, "8f3471b5-7e6a-48da-86a9-c1c07a0f47ae");
        // Emplacement Plex écrit par Larsen (extension en tableau ou en objet).
        let v = json!({"playlists": [{"playlist": {"title": "Pour toi", "track": [
            {"title": "Deux", "extension": {LARSEN_NS: [{"because": "x"}, {"plex": {"server": "home-1", "ratingKey": 48213}}]}},
            {"title": "Trois", "extension": {LARSEN_NS: {"plex": {"server": "", "ratingKey": ""}}}}]}}]});
        let t = &jspf_doc(&v).unwrap()[0].tracks;
        assert_eq!((t[0].server.as_str(), t[0].rating_key.as_str()), ("home-1", "48213"));
        assert!(t[1].server.is_empty());
    }

    #[test]
    fn erreurs() {
        assert!(jspf_doc(&json!({"foo": 1})).is_err());
        assert!(jspf_doc(&json!(42)).is_err());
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

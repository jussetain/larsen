//! Films et séries des serveurs Plex — bureau seulement.
//!
//! Le serveur maison et, si l'utilisateur l'a demandé, les serveurs partagés par des amis.
//! Chaque serveur est interrogé avec SON jeton (`multi::send_on`), jamais celui du compte.
//!
//! Les fiches de Plex sont converties dans la forme des titres de l'API lecteur de gregoarr
//! (`larsen_video::api::Item`), pour que la page n'ait qu'une seule forme à afficher :
//! `type`, `id`, `title`, `year`, `overview`, `poster`, `media`, `state`… plus `ref`
//! (référence complète : serveur et identifiant), `tmdbId` / `imdbId` / `tvdbId` (rapprochement
//! entre serveurs) et ce que Plex sait déjà : genres, classification, note, réalisation,
//! distribution.
//!
//! Lecture : mpv lit le fichier d'origine (`Part.key`), sans transcodage. La reprise passe par
//! `/:/timeline`, l'état vu par `/:/scrobble` et `/:/unscrobble`. Sur le serveur d'un ami, cet
//! état est celui du compte de l'utilisateur sur ce serveur ; rien d'autre n'y est écrit.

use crate::plex::ServerInfo;
use serde_json::{json, Map, Value};

/// Bibliothèque vidéo d'un serveur.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub key: String,
    /// "movie" | "show"
    pub kind: String,
    pub title: String,
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

/// Nombre, que Plex le donne en nombre ou en texte (`ratingKey`, `index`…).
fn num(v: &Value) -> i64 {
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(0)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// Éléments d'une réponse (`MediaContainer.Metadata`).
pub fn metadata(v: &Value) -> &[Value] {
    list(&v["MediaContainer"]["Metadata"])
}

/// Bibliothèques de films et de séries d'une réponse `/library/sections`.
pub fn sections(v: &Value) -> Vec<Section> {
    list(&v["MediaContainer"]["Directory"])
        .iter()
        .filter(|d| matches!(text(&d["type"]), "movie" | "show"))
        .map(|d| Section {
            key: match &d["key"] {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            },
            kind: text(&d["type"]).to_string(),
            title: text(&d["title"]).to_string(),
        })
        .filter(|s| !s.key.is_empty() && s.key.bytes().all(|b| b.is_ascii_digit()))
        .collect()
}

/// Référence d'un élément Plex : `p~<serveur>~<ratingKey>`.
pub fn make_ref(machine: &str, rk: i64) -> String {
    format!("p~{machine}~{rk}")
}

/// Date ISO (UTC) d'un horodatage Unix en secondes ; vide si absent.
pub fn iso(unix: i64) -> String {
    if unix <= 0 {
        return String::new();
    }
    let (days, rem) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    // Jours → date civile (algorithme de Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Image d'un élément, réduite par le serveur et servie à la page par Rust (stream.rs, route
/// « img ») : l'adresse ne porte pas de jeton.
fn image(s: &ServerInfo, path: &str, w: u32, h: u32) -> String {
    if path.is_empty() {
        return String::new();
    }
    crate::stream::image_url(&s.machine_id, path, w, h)
}

/// Identifiants externes d'une fiche (`Guid[]`, avec `includeGuids=1`) : (tmdb, imdb, tvdb).
pub fn ids(md: &Value) -> (i64, String, i64) {
    let mut out = (0, String::new(), 0);
    for g in list(&md["Guid"]) {
        match text(&g["id"]).split_once("://") {
            Some(("tmdb", v)) => out.0 = v.parse().unwrap_or(0),
            Some(("imdb", v)) if v.starts_with("tt") => out.1 = v.to_string(),
            Some(("tvdb", v)) => out.2 = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    out
}

/// Plage dynamique d'une piste vidéo, dans les mots de l'API lecteur : « dv », « hdr10 », « hlg ».
fn hdr(stream: &Value) -> &'static str {
    if stream["DOVIPresent"].as_bool() == Some(true) {
        return "dv";
    }
    match text(&stream["colorTrc"]) {
        "smpte2084" => "hdr10",
        "arib-std-b67" => "hlg",
        _ => "",
    }
}

fn codec(c: &str) -> String {
    match c {
        "h265" => "hevc".into(),
        other => other.to_lowercase(),
    }
}

/// Langues (codes courts) des pistes d'un type, sans doublon, dans l'ordre du fichier.
fn langs(streams: &[Value], kind: i64) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for st in streams.iter().filter(|st| num(&st["streamType"]) == kind) {
        let l = text(&st["languageTag"]).split('-').next().unwrap_or("").to_lowercase();
        if !l.is_empty() && !out.contains(&l) {
            out.push(l);
        }
    }
    out
}

/// Résumé du fichier (`media` d'un titre) : premier `Media`, première `Part`.
fn media_summary(md: &Value) -> Option<Value> {
    let m = list(&md["Media"]).first()?;
    let part = list(&m["Part"]).first();
    let streams = part.map(|p| list(&p["Stream"])).unwrap_or(&[]);
    let video = streams.iter().find(|st| num(&st["streamType"]) == 1);
    Some(json!({
        "container": text(&m["container"]),
        "durationMs": num(&m["duration"]).max(num(&md["duration"])),
        "height": video.map(|v| num(&v["height"])).filter(|h| *h > 0).unwrap_or_else(|| num(&m["height"])),
        "videoCodec": codec(text(&m["videoCodec"])),
        "hdr": video.map(hdr).unwrap_or(""),
        "audio": langs(streams, 2),
        "subtitles": langs(streams, 3),
    }))
}

/// État de lecture : reprise (`viewOffset`), vu (`viewCount` sans reprise en cours), dernière
/// modification (`lastViewedAt`).
fn state(md: &Value) -> Value {
    let offset = num(&md["viewOffset"]).max(0);
    let plays = num(&md["viewCount"]).max(0);
    json!({
        "positionMs": offset,
        "durationMs": num(&md["duration"]).max(0),
        "watched": plays > 0 && offset == 0,
        "plays": plays,
        "updatedAt": iso(num(&md["lastViewedAt"])),
    })
}

fn tags(md: &Value, key: &str) -> Vec<String> {
    list(&md[key]).iter().map(|t| text(&t["tag"]).to_string()).filter(|t| !t.is_empty()).collect()
}

/// Distribution et équipe, dans la forme demandée à gregoarr (`credits`).
fn credits(md: &Value, s: &ServerInfo) -> Value {
    // La photo d'une personne est une adresse externe (metadata-static.plex.tv) : donnée telle
    // quelle si elle est en https, sinon passée par le serveur.
    let photo = |t: &Value| match text(&t["thumb"]) {
        u if u.starts_with("https://") => u.to_string(),
        u => image(s, u, 240, 240),
    };
    let person = |t: &Value, job: &str| json!({ "personId": num(&t["id"]), "name": text(&t["tag"]), "job": job, "character": text(&t["role"]), "photo": photo(t) });
    let cast: Vec<Value> = list(&md["Role"]).iter().take(20).map(|t| person(t, "")).collect();
    let mut crew: Vec<Value> = list(&md["Director"]).iter().map(|t| person(t, "Réalisation")).collect();
    crew.extend(list(&md["Writer"]).iter().take(4).map(|t| person(t, "Scénario")));
    json!({ "cast": cast, "crew": crew })
}

/// Fiche Plex (film, série ou épisode) → titre dans la forme de l'API lecteur.
pub fn item(md: &Value, s: &ServerInfo, home: bool) -> Value {
    let kind = match text(&md["type"]) {
        "movie" => "movie",
        "show" => "show",
        "episode" => "episode",
        _ => return Value::Null,
    };
    let rk = num(&md["ratingKey"]);
    if rk <= 0 {
        return Value::Null;
    }
    let (tmdb, imdb, tvdb) = ids(md);
    let mut o = Map::new();
    let mut put = |k: &str, v: Value| {
        o.insert(k.to_string(), v);
    };
    put("type", json!(kind));
    put("id", json!(rk));
    put("ref", json!(make_ref(&s.machine_id, rk)));
    put("src", json!({ "kind": "plex", "id": s.machine_id, "name": s.name, "home": home, "conn": s.kind }));
    put("tmdbId", json!(tmdb));
    put("imdbId", json!(imdb));
    put("tvdbId", json!(tvdb));
    put("title", json!(text(&md["title"])));
    put("originalTitle", json!(text(&md["originalTitle"])));
    put("edition", json!(text(&md["editionTitle"])));
    put("year", json!(num(&md["year"])));
    put("overview", json!(text(&md["summary"])));
    put("runtimeMin", json!((num(&md["duration"]) + 30_000) / 60_000));
    put("airDate", json!(text(&md["originallyAvailableAt"])));
    put("addedAt", json!(iso(num(&md["addedAt"]))));
    put("backdrop", json!(image(s, text(&md["art"]), 1600, 900)));
    put("genres", json!(tags(md, "Genre")));
    put("certification", json!(text(&md["contentRating"])));
    let rating = md["audienceRating"].as_f64().or_else(|| md["rating"].as_f64());
    if let Some(r) = rating {
        put("rating", json!({ "value": (r * 10.0).round() / 10.0 }));
    }
    if md["Role"].is_array() || md["Director"].is_array() {
        put("credits", credits(md, s));
    }
    put("directors", json!(tags(md, "Director")));
    match kind {
        "show" => {
            put("kind", json!("series"));
            put("poster", json!(image(s, text(&md["thumb"]), 480, 720)));
            let (leaves, viewed) = (num(&md["leafCount"]), num(&md["viewedLeafCount"]));
            put("available", json!(leaves > 0));
            put("unwatchedCount", json!((leaves - viewed).max(0)));
            put("state", json!({ "positionMs": 0, "durationMs": 0, "watched": leaves > 0 && viewed >= leaves, "plays": viewed, "updatedAt": iso(num(&md["lastViewedAt"])) }));
        }
        _ => {
            let media = media_summary(md);
            put("available", json!(media.is_some()));
            put("media", media.unwrap_or(Value::Null));
            put("state", state(md));
            if kind == "episode" {
                put("still", json!(image(s, text(&md["thumb"]), 640, 360)));
                put("poster", json!(image(s, text(&md["grandparentThumb"]), 480, 720)));
                put("season", json!(num(&md["parentIndex"])));
                put("episode", json!(num(&md["index"])));
                let show = num(&md["grandparentRatingKey"]);
                put("show", json!({ "id": show, "title": text(&md["grandparentTitle"]), "ref": make_ref(&s.machine_id, show) }));
            } else {
                put("poster", json!(image(s, text(&md["thumb"]), 480, 720)));
            }
        }
    }
    Value::Object(o)
}

/// Saisons d'une série à partir de tous ses épisodes (`/allLeaves`), dans la forme de l'API
/// lecteur : `[{ number, episodeCount, availableCount, episodes }]`.
pub fn seasons(leaves: &[Value], s: &ServerInfo, home: bool) -> Vec<Value> {
    let mut by: Vec<(i64, Vec<Value>)> = Vec::new();
    for md in leaves {
        let it = item(md, s, home);
        if it.is_null() {
            continue;
        }
        let n = num(&md["parentIndex"]);
        match by.iter_mut().find(|(k, _)| *k == n) {
            Some((_, v)) => v.push(it),
            None => by.push((n, vec![it])),
        }
    }
    by.sort_by_key(|(n, _)| *n);
    by.into_iter()
        .map(|(n, mut eps)| {
            eps.sort_by_key(|e| e["episode"].as_i64().unwrap_or(0));
            let ok = eps.iter().filter(|e| e["available"].as_bool() == Some(true)).count();
            json!({ "number": n, "episodeCount": eps.len(), "availableCount": ok, "episodes": eps })
        })
        .collect()
}

/// Ce qu'il faut pour lire un film ou un épisode.
#[derive(Debug, Clone, PartialEq)]
pub struct Play {
    /// Adresse du fichier d'origine, avec le jeton du serveur. Ne quitte jamais Rust.
    pub url: String,
    pub duration_ms: i64,
    pub resume_ms: i64,
    /// `media` rendu à la page : conteneur, durée, pistes (sans adresse).
    pub media: Value,
    /// Sous-titres en fichiers séparés : (adresse, titre, langue).
    pub subs: Vec<(String, String, String)>,
}

fn with_token(s: &ServerInfo, path: &str) -> Option<String> {
    if !path.starts_with('/') {
        return None;
    }
    let mut u = reqwest::Url::parse(&format!("{}{}", s.uri, path)).ok()?;
    u.query_pairs_mut().append_pair("X-Plex-Token", &s.token);
    Some(u.into())
}

/// Lecture directe d'une fiche complète (`/library/metadata/{id}`) : première version, première
/// partie. `None` : pas de fichier.
pub fn play(md: &Value, s: &ServerInfo) -> Option<Play> {
    let m = list(&md["Media"]).first()?;
    let part = list(&m["Part"]).first()?;
    let url = with_token(s, text(&part["key"]))?;
    let streams = list(&part["Stream"]);
    let mut subs = Vec::new();
    let tracks: Vec<Value> = streams
        .iter()
        .filter_map(|st| {
            let kind = match num(&st["streamType"]) {
                1 => "video",
                2 => "audio",
                3 => "subtitle",
                _ => return None,
            };
            let lang = text(&st["languageTag"]).split('-').next().unwrap_or("").to_lowercase();
            let title = text(&st["title"]).to_string();
            // Sous-titres en fichier séparé : mpv les charge à part.
            let external = kind == "subtitle" && !text(&st["key"]).is_empty();
            if external {
                if let Some(u) = with_token(s, text(&st["key"])) {
                    let label = if title.is_empty() { text(&st["displayTitle"]).to_string() } else { title.clone() };
                    subs.push((u, label, lang.clone()));
                }
            }
            Some(json!({
                "type": kind, "codec": codec(text(&st["codec"])), "language": lang, "title": title,
                "channels": num(&st["channels"]), "width": num(&st["width"]), "height": num(&st["height"]),
                "default": st["default"].as_bool().unwrap_or(false) || num(&st["default"]) == 1,
                "forced": st["forced"].as_bool().unwrap_or(false) || num(&st["forced"]) == 1,
                "sdh": st["hearingImpaired"].as_bool().unwrap_or(false), "external": external,
                "hdr": if kind == "video" { hdr(st) } else { "" },
            }))
        })
        .collect();
    let duration = num(&m["duration"]).max(num(&md["duration"]));
    Some(Play {
        url,
        duration_ms: duration,
        resume_ms: num(&md["viewOffset"]).max(0),
        media: json!({ "container": text(&m["container"]), "durationMs": duration, "bitrate": num(&m["bitrate"]), "tracks": tracks, "chapters": [] }),
        subs,
    })
}

/// Clé de l'épisode (saison, numéro) parmi les épisodes d'une série (`allLeaves`).
pub fn episode_key(leaves: &[Value], season: i64, number: i64) -> Option<i64> {
    leaves.iter().find(|m| m["parentIndex"].as_i64() == Some(season) && m["index"].as_i64() == Some(number)).map(|m| num(&m["ratingKey"])).filter(|k| *k > 0)
}

/// Adresse du flux converti par le serveur (HLS), plafonné en débit et en définition. Comme
/// l'adresse du fichier d'origine, elle porte le jeton et ne quitte jamais Rust.
pub fn transcode_url(s: &ServerInfo, client_id: &str, rk: i64, kbps: u32, resolution: &str, session: &str) -> Option<String> {
    let mut u = reqwest::Url::parse(&format!("{}/video/:/transcode/universal/start.m3u8", s.uri)).ok()?;
    u.query_pairs_mut()
        .append_pair("path", &format!("/library/metadata/{rk}"))
        .append_pair("mediaIndex", "0")
        .append_pair("partIndex", "0")
        .append_pair("protocol", "hls")
        .append_pair("fastSeek", "1")
        .append_pair("directPlay", "0")
        .append_pair("directStream", "1")
        .append_pair("directStreamAudio", "1")
        .append_pair("videoQuality", "100")
        .append_pair("maxVideoBitrate", &kbps.to_string())
        .append_pair("videoResolution", resolution)
        .append_pair("copyts", "1")
        .append_pair("session", session)
        .append_pair("X-Plex-Session-Identifier", session)
        .append_pair("X-Plex-Client-Identifier", client_id)
        .append_pair("X-Plex-Product", "Larsen")
        .append_pair("X-Plex-Platform", "Generic")
        .append_pair("X-Plex-Client-Profile-Extra", "add-transcode-target(type=videoProfile&context=streaming&protocol=hls&container=mpegts&videoCodec=h264&audioCodec=aac,ac3,eac3,mp3)")
        .append_pair("X-Plex-Token", &s.token);
    Some(u.into())
}

/// Repères d'intro et de générique que donne le serveur (`Marker`), pour « Passer l'intro » et
/// « Passer le générique ». Les repères vides ou à l'envers sont écartés.
pub fn markers(md: &Value) -> Vec<Value> {
    md["Marker"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let kind = match text(&m["type"]) {
                "intro" => "intro",
                "credits" => "credits",
                _ => return None,
            };
            let (a, b) = (num(&m["startTimeOffset"]), num(&m["endTimeOffset"]));
            (a >= 0 && b > a).then(|| json!({ "type": kind, "startMs": a, "endMs": b }))
        })
        .collect()
}

/// Chemin de `/:/timeline` : position et état (« playing », « paused », « stopped ») d'une lecture.
pub fn timeline_path(rk: i64, state: &str, time_ms: u64, duration_ms: i64) -> String {
    format!("/:/timeline?ratingKey={rk}&key=%2Flibrary%2Fmetadata%2F{rk}&identifier=com.plexapp.plugins.library&state={state}&time={time_ms}&duration={}", duration_ms.max(0))
}

/// Chemin qui marque vu (`/:/scrobble`) ou pas vu (`/:/unscrobble`).
pub fn watched_path(rk: i64, watched: bool) -> String {
    format!("/:/{}?identifier=com.plexapp.plugins.library&key={rk}", if watched { "scrobble" } else { "unscrobble" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn srv() -> ServerInfo {
        ServerInfo { name: "Salon".into(), machine_id: "abc123".into(), uri: "https://plex.exemple.fr:32400".into(), token: "jeton-factice".into(), kind: "remote".into() }
    }

    fn movie() -> Value {
        json!({
            "ratingKey": "812", "type": "movie", "title": "La Nuit 77", "originalTitle": "Night 77", "year": 1987,
            "summary": "Une nuit d'été.", "duration": 6_720_000, "thumb": "/library/metadata/812/thumb/1", "art": "/library/metadata/812/art/1",
            "addedAt": 1_764_547_200, "viewOffset": 2_892_000, "viewCount": 1, "lastViewedAt": 1_766_000_000,
            "contentRating": "Tous publics", "audienceRating": 7.44, "originallyAvailableAt": "1987-06-03",
            "Guid": [{ "id": "imdb://tt0000077" }, { "id": "tmdb://4242" }, { "id": "tvdb://99" }, { "id": "autre://x" }],
            "Genre": [{ "tag": "Policier" }, { "tag": "Drame" }],
            "Director": [{ "id": 5, "tag": "Élise Varenne", "thumb": "https://images.exemple.fr/ev.jpg" }],
            "Role": [{ "id": 9, "tag": "Mona Keller", "role": "Claire", "thumb": "/library/people/9" }],
            "Media": [{ "container": "mkv", "duration": 6_720_000, "videoCodec": "hevc", "height": 1600, "bitrate": 52000, "Part": [{
                "key": "/library/parts/900/1700000000/file.mkv",
                "Stream": [
                    { "streamType": 1, "codec": "hevc", "height": 1600, "width": 3840, "DOVIPresent": true },
                    { "streamType": 2, "codec": "eac3", "languageTag": "fr", "channels": 6, "default": true },
                    { "streamType": 2, "codec": "truehd", "languageTag": "en-US", "channels": 8 },
                    { "streamType": 3, "codec": "pgs", "languageTag": "fr", "forced": true },
                    { "streamType": 3, "codec": "srt", "languageTag": "en", "key": "/library/streams/77", "displayTitle": "Anglais (SRT externe)" }
                ] }] }]
        })
    }

    #[test]
    fn lists_only_video_sections() {
        let v = json!({ "MediaContainer": { "Directory": [
            { "key": "1", "type": "movie", "title": "Films" }, { "key": 2, "type": "show", "title": "Séries" },
            { "key": "3", "type": "artist", "title": "Musique" }, { "key": "x/../y", "type": "movie", "title": "Piège" }] } });
        let s = sections(&v);
        assert_eq!(s.iter().map(|x| (x.key.as_str(), x.kind.as_str())).collect::<Vec<_>>(), [("1", "movie"), ("2", "show")]);
    }

    #[test]
    fn converts_a_movie() {
        let it = item(&movie(), &srv(), true);
        assert_eq!((it["type"].as_str(), it["id"].as_i64(), it["ref"].as_str()), (Some("movie"), Some(812), Some("p~abc123~812")));
        assert_eq!((it["tmdbId"].as_i64(), it["imdbId"].as_str(), it["tvdbId"].as_i64()), (Some(4242), Some("tt0000077"), Some(99)));
        assert_eq!((it["title"].as_str(), it["year"].as_i64(), it["runtimeMin"].as_i64()), (Some("La Nuit 77"), Some(1987), Some(112)));
        assert_eq!(it["available"], json!(true));
        let m = &it["media"];
        assert_eq!((m["height"].as_i64(), m["videoCodec"].as_str(), m["hdr"].as_str()), (Some(1600), Some("hevc"), Some("dv")));
        assert_eq!((m["audio"].clone(), m["subtitles"].clone()), (json!(["fr", "en"]), json!(["fr", "en"])));
        // En cours : pas « vu » tant qu'une reprise existe.
        let st = &it["state"];
        assert_eq!((st["positionMs"].as_i64(), st["watched"].as_bool(), st["plays"].as_i64()), (Some(2_892_000), Some(false), Some(1)));
        assert_eq!(st["updatedAt"].as_str(), Some("2025-12-17T19:33:20Z"));
        assert_eq!((it["genres"].clone(), it["certification"].as_str(), it["rating"]["value"].as_f64()), (json!(["Policier", "Drame"]), Some("Tous publics"), Some(7.4)));
        assert_eq!(it["credits"]["crew"][0]["photo"].as_str(), Some("https://images.exemple.fr/ev.jpg"));
        assert_eq!(it["credits"]["cast"][0]["character"].as_str(), Some("Claire"));
        assert_eq!(it["src"]["home"], json!(true));
        // Les images sont servies par Rust (plexstream, route « img ») : ni adresse du serveur ni jeton.
        let poster = it["poster"].as_str().unwrap();
        assert!(poster.contains("plexstream") && poster.contains("/abc123/img?"));
        assert!(poster.contains("url=%2Flibrary%2Fmetadata%2F812%2Fthumb%2F1") && poster.ends_with("w=480&h=720"));
        assert!(!it.to_string().contains("jeton-factice") && !poster.contains("exemple.fr"));
    }

    #[test]
    fn builds_a_capped_stream_address() {
        let s = ServerInfo { uri: "https://plex.exemple.fr:32400".into(), token: "jeton-factice".into(), ..Default::default() };
        let u = transcode_url(&s, "client-factice", 42, 8000, "1920x1080", "seance").unwrap();
        assert!(u.starts_with("https://plex.exemple.fr:32400/video/:/transcode/universal/start.m3u8?path=%2Flibrary%2Fmetadata%2F42&"));
        assert!(u.contains("maxVideoBitrate=8000") && u.contains("videoResolution=1920x1080") && u.contains("protocol=hls") && u.contains("directPlay=0"));
        assert!(u.contains("session=seance") && u.contains("X-Plex-Client-Identifier=client-factice"));
    }

    #[test]
    fn reads_intro_and_credits_markers() {
        let md = json!({ "Marker": [
            { "type": "intro", "startTimeOffset": 30_000, "endTimeOffset": 95_000 },
            { "type": "credits", "startTimeOffset": 2_500_000, "endTimeOffset": 2_640_000, "final": true },
            { "type": "commercial", "startTimeOffset": 1, "endTimeOffset": 2 },
            { "type": "intro", "startTimeOffset": 50, "endTimeOffset": 50 },
        ] });
        assert_eq!(markers(&md), vec![json!({ "type": "intro", "startMs": 30_000, "endMs": 95_000 }), json!({ "type": "credits", "startMs": 2_500_000, "endMs": 2_640_000 })]);
        assert!(markers(&json!({})).is_empty());
    }

    #[test]
    fn watched_needs_a_view_and_no_resume() {
        let mut md = movie();
        md["viewOffset"] = json!(0);
        assert_eq!(item(&md, &srv(), false)["state"]["watched"], json!(true));
        md["viewCount"] = json!(0);
        assert_eq!(item(&md, &srv(), false)["state"]["watched"], json!(false));
        // Sans fichier : indisponible. Type inconnu ou sans identifiant : ignoré.
        md["Media"] = json!([]);
        assert_eq!(item(&md, &srv(), false)["available"], json!(false));
        assert!(item(&json!({ "type": "artist", "ratingKey": "1" }), &srv(), false).is_null());
        assert!(item(&json!({ "type": "movie" }), &srv(), false).is_null());
    }

    #[test]
    fn groups_episodes_by_season() {
        let ep = |rk: i64, s: i64, e: i64, file: bool| json!({
            "ratingKey": rk.to_string(), "type": "episode", "title": format!("Épisode {e}"), "parentIndex": s, "index": e,
            "grandparentRatingKey": "50", "grandparentTitle": "Les Quais", "duration": 2_700_000,
            "Media": if file { json!([{ "container": "mkv", "Part": [{ "key": "/library/parts/1/file.mkv" }] }]) } else { json!([]) }
        });
        let all = [ep(13, 2, 2, true), ep(11, 1, 1, true), ep(12, 2, 1, false), ep(10, 0, 1, true)];
        let se = seasons(&all, &srv(), true);
        assert_eq!(se.iter().map(|s| s["number"].as_i64().unwrap()).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!((se[2]["episodeCount"].as_i64(), se[2]["availableCount"].as_i64()), (Some(2), Some(1)));
        assert_eq!(se[2]["episodes"][0]["episode"].as_i64(), Some(1));
        let e = &se[1]["episodes"][0];
        assert_eq!((e["show"]["ref"].as_str(), e["show"]["title"].as_str(), e["season"].as_i64()), (Some("p~abc123~50"), Some("Les Quais"), Some(1)));
    }

    #[test]
    fn show_counts_unwatched_episodes() {
        let it = item(&json!({ "ratingKey": "50", "type": "show", "title": "Les Quais", "leafCount": 12, "viewedLeafCount": 5 }), &srv(), true);
        assert_eq!((it["unwatchedCount"].as_i64(), it["state"]["watched"].as_bool(), it["available"].as_bool()), (Some(7), Some(false), Some(true)));
    }

    #[test]
    fn direct_play_keeps_the_token_out_of_the_page() {
        let p = play(&movie(), &srv()).unwrap();
        assert_eq!(p.url, "https://plex.exemple.fr:32400/library/parts/900/1700000000/file.mkv?X-Plex-Token=jeton-factice");
        assert_eq!((p.duration_ms, p.resume_ms), (6_720_000, 2_892_000));
        let tracks = p.media["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 5);
        assert_eq!((tracks[1]["type"].as_str(), tracks[1]["channels"].as_i64(), tracks[1]["default"].as_bool()), (Some("audio"), Some(6), Some(true)));
        assert_eq!((tracks[2]["language"].as_str(), tracks[3]["forced"].as_bool(), tracks[4]["external"].as_bool()), (Some("en"), Some(true), Some(true)));
        assert_eq!(p.subs, [("https://plex.exemple.fr:32400/library/streams/77?X-Plex-Token=jeton-factice".to_string(), "Anglais (SRT externe)".to_string(), "en".to_string())]);
        // Rien de ce que la page reçoit ne porte le jeton.
        assert!(!p.media.to_string().contains("jeton-factice"));
        assert!(play(&json!({ "Media": [] }), &srv()).is_none());
    }

    #[test]
    fn paths_and_dates() {
        assert_eq!(timeline_path(812, "paused", 61_000, 6_720_000), "/:/timeline?ratingKey=812&key=%2Flibrary%2Fmetadata%2F812&identifier=com.plexapp.plugins.library&state=paused&time=61000&duration=6720000");
        assert_eq!(watched_path(812, true), "/:/scrobble?identifier=com.plexapp.plugins.library&key=812");
        assert_eq!(watched_path(812, false), "/:/unscrobble?identifier=com.plexapp.plugins.library&key=812");
        assert_eq!((iso(0), iso(951_782_400), iso(1_764_547_200)), (String::new(), "2000-02-29T00:00:00Z".to_string(), "2025-12-01T00:00:00Z".to_string()));
    }
}

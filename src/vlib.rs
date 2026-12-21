//! Bibliothèque vidéo commune : références, rapprochement entre serveurs, tri et recherche.
//!
//! Un même film présent sur plusieurs serveurs (gregoarr, Plex maison, Plex d'amis) n'apparaît
//! qu'une fois. Rapprochement, dans cet ordre, comme pour la musique (`ui/multi.js`) :
//! 1. identifiant TMDB (avec le type : film ou série) ;
//! 2. identifiant IMDB, puis TVDB (séries) ;
//! 3. titre normalisé + année à un an près + type, refusé si deux identifiants du même genre
//!    se contredisent (deux œuvres distinctes de même titre).
//!
//! La copie montrée et lue par défaut : le serveur maison d'abord (gregoarr et Plex maison),
//! sinon la meilleure connexion (locale, manuelle, distante, relais). Les autres copies restent
//! dans `alts`, pour le choix de version sur la fiche. La reprise affichée est la plus récente
//! parmi les copies (`state.updatedAt`), sinon la plus avancée.
//!
//! Tout est pur ici (aucun appel réseau) : `video.rs` charge les catalogues et s'en sert.

use serde_json::{json, Value};
use std::collections::HashMap;

/// Référence d'un élément vidéo, telle que la page la donne.
#[derive(Debug, Clone, PartialEq)]
pub enum Ref {
    /// Élément d'une source gregoarr (« ss-… ») ; source vide : le serveur vidéo actif.
    Greg { source: String, id: i64 },
    /// Élément d'un serveur Plex.
    Plex { machine: String, rk: i64 },
}

fn ident(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn positive(s: &str) -> Option<i64> {
    (!s.is_empty() && s.len() <= 18 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten().filter(|n| *n > 0)
}

impl Ref {
    /// `42` (serveur actif), `g~<source>~<id>`, `p~<serveur>~<ratingKey>`. Tout le reste est refusé.
    pub fn parse(s: &str) -> Option<Ref> {
        let mut it = s.split('~');
        match (it.next()?, it.next(), it.next(), it.next()) {
            (id, None, None, None) => Some(Ref::Greg { source: String::new(), id: positive(id)? }),
            ("g", Some(src), Some(id), None) if ident(src) => Some(Ref::Greg { source: src.to_string(), id: positive(id)? }),
            ("p", Some(m), Some(rk), None) if ident(m) => Some(Ref::Plex { machine: m.to_string(), rk: positive(rk)? }),
            _ => None,
        }
    }
}

pub fn greg_ref(source: &str, id: i64) -> String {
    format!("g~{source}~{id}")
}

/// Texte normalisé pour comparer deux titres : sans accents, sans casse, sans ponctuation.
pub fn norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            'œ' => {
                out.push('o');
                'e'
            }
            'æ' => {
                out.push('a');
                'e'
            }
            c => c,
        };
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
    }
    out.trim_end().to_string()
}

fn kind_of(it: &Value) -> &str {
    it["type"].as_str().unwrap_or("")
}

/// Rang d'une copie : plus petit = préférée. Maison d'abord, puis la meilleure connexion.
fn rank(it: &Value) -> (u8, u8, bool) {
    let src = &it["src"];
    let conn = match src["conn"].as_str().unwrap_or("") {
        "local" => 0,
        "manual" => 1,
        "remote" | "" => 2,
        _ => 3,
    };
    (u8::from(src["home"].as_bool() != Some(true)), conn, it["available"].as_bool() != Some(true))
}

/// L'état le plus récent parmi les copies : `updatedAt` le plus grand, sinon la position la
/// plus avancée ; « vu » si la copie retenue l'est.
fn freshest<'a>(alts: &'a [Value]) -> Option<&'a Value> {
    alts.iter().map(|a| &a["state"]).filter(|s| s.is_object()).max_by(|a, b| {
        let key = |s: &Value| (s["updatedAt"].as_str().unwrap_or("").to_string(), s["watched"].as_bool() == Some(true), s["positionMs"].as_i64().unwrap_or(0));
        key(a).cmp(&key(b))
    })
}

struct Group {
    alts: Vec<Value>,
    order: usize,
}

/// Rapproche les titres (films et séries) de plusieurs serveurs. L'ordre d'arrivée est gardé.
pub fn merge(items: Vec<Value>) -> Vec<Value> {
    let mut groups: Vec<Group> = Vec::new();
    let (mut by_tmdb, mut by_imdb, mut by_tvdb): (HashMap<String, usize>, HashMap<String, usize>, HashMap<String, usize>) = Default::default();
    let mut by_text: HashMap<String, Vec<usize>> = HashMap::new();
    let id_of = |it: &Value, k: &str| -> Option<String> {
        let v = &it[k];
        let s = match v {
            Value::String(s) if !s.is_empty() => s.clone(),
            Value::Number(n) if n.as_i64().is_some_and(|n| n > 0) => n.to_string(),
            _ => return None,
        };
        Some(format!("{}:{s}", kind_of(it)))
    };
    for (order, it) in items.into_iter().enumerate() {
        if !matches!(kind_of(&it), "movie" | "show") {
            continue;
        }
        let (tmdb, imdb, tvdb) = (id_of(&it, "tmdbId"), id_of(&it, "imdbId"), id_of(&it, "tvdbId"));
        let text = format!("{}|{}", kind_of(&it), norm(it["title"].as_str().unwrap_or("")));
        let year = it["year"].as_i64().unwrap_or(0);
        let mut found = tmdb.as_ref().and_then(|k| by_tmdb.get(k)).or_else(|| imdb.as_ref().and_then(|k| by_imdb.get(k))).or_else(|| tvdb.as_ref().and_then(|k| by_tvdb.get(k))).copied();
        if found.is_none() {
            // Repli par le titre : même année à un an près, et aucun identifiant qui se contredit.
            found = by_text.get(&text).into_iter().flatten().copied().find(|g| {
                groups[*g].alts.iter().all(|a| {
                    let ya = a["year"].as_i64().unwrap_or(0);
                    let clash = |k: &str, mine: &Option<String>| mine.is_some() && id_of(a, k).is_some() && id_of(a, k) != *mine;
                    (year == 0 || ya == 0 || (year - ya).abs() <= 1) && !clash("tmdbId", &tmdb) && !clash("imdbId", &imdb) && !clash("tvdbId", &tvdb)
                })
            });
        }
        let g = match found {
            Some(g) => g,
            None => {
                groups.push(Group { alts: Vec::new(), order });
                groups.len() - 1
            }
        };
        // Un même serveur ne compte qu'une fois par groupe (deux éditions du même film chez lui).
        let same = |a: &Value| a["src"]["kind"] == it["src"]["kind"] && a["src"]["id"] == it["src"]["id"];
        if groups[g].alts.iter().any(same) {
            groups.push(Group { alts: vec![it], order });
            continue;
        }
        if let Some(k) = tmdb {
            by_tmdb.entry(k).or_insert(g);
        }
        if let Some(k) = imdb {
            by_imdb.entry(k).or_insert(g);
        }
        if let Some(k) = tvdb {
            by_tvdb.entry(k).or_insert(g);
        }
        let list = by_text.entry(text).or_default();
        if !list.contains(&g) {
            list.push(g);
        }
        groups[g].alts.push(it);
    }
    groups.sort_by_key(|g| g.order);
    groups.into_iter().map(|g| pick(g.alts)).collect()
}

/// Un groupe de copies → le titre montré : la copie préférée, avec l'état le plus récent, et
/// la liste des copies (`alts`) quand il y en a plusieurs.
pub fn pick(mut alts: Vec<Value>) -> Value {
    alts.sort_by_key(rank);
    let mut best = alts[0].clone();
    if alts.len() > 1 {
        if let Some(st) = freshest(&alts).cloned() {
            best["state"] = st;
        }
        // Série : le nombre d'épisodes à voir le plus bas (le serveur où l'on est le plus avancé).
        if let Some(n) = alts.iter().filter_map(|a| a["unwatchedCount"].as_i64()).min() {
            best["unwatchedCount"] = json!(n);
        }
        let list: Vec<Value> = alts.iter().map(|a| json!({ "ref": a["ref"], "src": a["src"], "media": a["media"], "available": a["available"] })).collect();
        best["alts"] = json!(list);
    }
    best
}

/// Tri d'une liste : « added » (ajouts récents), « title », « year » (récents d'abord).
pub fn sort(items: &mut [Value], by: &str) {
    let title = |it: &Value| norm(it["title"].as_str().unwrap_or(""));
    match by {
        "title" => items.sort_by_cached_key(title),
        "year" => items.sort_by_cached_key(|it| (std::cmp::Reverse(it["year"].as_i64().unwrap_or(0)), title(it))),
        _ => items.sort_by(|a, b| b["addedAt"].as_str().unwrap_or("").cmp(a["addedAt"].as_str().unwrap_or(""))),
    }
}

/// Une page d'une liste, dans la forme de l'API lecteur : `{ total, items }`.
pub fn page(items: &[Value], offset: usize, limit: usize) -> Value {
    let slice: Vec<&Value> = items.iter().skip(offset).take(limit.clamp(1, 500)).collect();
    json!({ "total": items.len(), "items": slice })
}

/// Recherche dans un catalogue déjà chargé : tous les mots de la requête dans le titre (ou le
/// titre original), les titres qui commencent par la requête d'abord.
pub fn search(items: &[Value], q: &str, limit: usize) -> Vec<Value> {
    let q = norm(q);
    if q.is_empty() {
        return Vec::new();
    }
    let words: Vec<&str> = q.split(' ').collect();
    let mut hits: Vec<(bool, usize, &Value)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| {
            let t = norm(it["title"].as_str().unwrap_or(""));
            let o = norm(it["originalTitle"].as_str().unwrap_or(""));
            let all = |s: &str| words.iter().all(|w| s.contains(w));
            (all(&t) || (!o.is_empty() && all(&o))).then(|| (!t.starts_with(&q), i, it))
        })
        .collect();
    hits.sort_by_key(|(late, i, _)| (*late, *i));
    hits.into_iter().take(limit).map(|(_, _, it)| it.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(kind: &str, src: &str, home: bool, conn: &str, title: &str, year: i64, tmdb: i64, imdb: &str) -> Value {
        json!({ "type": kind, "ref": format!("{src}~1"), "title": title, "year": year, "tmdbId": tmdb, "imdbId": imdb, "available": true,
            "src": { "kind": if src.starts_with('g') { "gregoarr" } else { "plex" }, "id": src, "home": home, "conn": conn } })
    }

    #[test]
    fn parses_references_strictly() {
        assert_eq!(Ref::parse("42"), Some(Ref::Greg { source: String::new(), id: 42 }));
        assert_eq!(Ref::parse("g~ss-1a~515"), Some(Ref::Greg { source: "ss-1a".into(), id: 515 }));
        assert_eq!(Ref::parse("p~abc123~812"), Some(Ref::Plex { machine: "abc123".into(), rk: 812 }));
        for bad in ["", "0", "-1", "4x", "p~abc", "p~~1", "p~a/b~1", "p~abc~1~2", "x~abc~1", "g~ss-1~0", "p~abc~../1", "12345678901234567890"] {
            assert_eq!(Ref::parse(bad), None, "{bad}");
        }
        assert_eq!(Ref::parse(&greg_ref("ss-1a", 7)), Some(Ref::Greg { source: "ss-1a".into(), id: 7 }));
    }

    #[test]
    fn normalizes_titles() {
        assert_eq!(norm("  L'Été  meurtrier : 2ᵉ PARTIE !"), "l ete meurtrier 2ᵉ partie");
        assert_eq!(norm("Cœur de Bœuf"), "coeur de boeuf");
        assert_eq!(norm("WALL·E"), "wall e");
    }

    #[test]
    fn merges_by_ids_then_title_and_year() {
        let out = merge(vec![
            it("movie", "p~ami", false, "remote", "La Nuit 77", 1987, 4242, ""),
            it("movie", "g~maison", true, "manual", "La nuit 77", 1987, 4242, ""),
            // Même identifiant IMDB, titre traduit.
            it("movie", "p~ami", false, "remote", "Northern Frequency", 1991, 0, "tt0000091"),
            it("movie", "p~maison", true, "local", "Fréquence nord", 1991, 0, "tt0000091"),
            // Titre et année seulement (un an d'écart toléré).
            it("movie", "p~ami", false, "remote", "Dernier appel", 2009, 0, ""),
            it("movie", "g~maison", true, "manual", "DERNIER APPEL !", 2010, 0, ""),
            // Même titre, identifiants différents : deux œuvres.
            it("movie", "p~ami", false, "remote", "Standard", 1996, 11, ""),
            it("movie", "g~maison", true, "manual", "Standard", 1996, 12, ""),
            // Même titre, années éloignées : deux œuvres.
            it("movie", "p~ami", false, "remote", "La Voix", 1961, 0, ""),
            it("movie", "g~maison", true, "manual", "La Voix", 2001, 0, ""),
            // Un film et une série de même titre et de même identifiant ne se mélangent pas.
            it("show", "p~ami", false, "remote", "La Nuit 77", 1987, 4242, ""),
        ]);
        let titles: Vec<(&str, usize)> = out.iter().map(|x| (x["title"].as_str().unwrap(), x["alts"].as_array().map_or(1, Vec::len))).collect();
        assert_eq!(titles, [("La nuit 77", 2), ("Fréquence nord", 2), ("DERNIER APPEL !", 2), ("Standard", 1), ("Standard", 1), ("La Voix", 1), ("La Voix", 1), ("La Nuit 77", 1)]);
        // La copie montrée est celle du serveur maison.
        assert_eq!(out[0]["src"]["id"].as_str(), Some("g~maison"));
        assert_eq!(out[0]["alts"][1]["src"]["id"].as_str(), Some("p~ami"));
    }

    #[test]
    fn two_editions_on_one_server_stay_apart() {
        let out = merge(vec![it("movie", "p~maison", true, "local", "Rue des Tanneurs", 2014, 9, ""), it("movie", "p~maison", true, "local", "Rue des Tanneurs", 2014, 9, "")]);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn prefers_home_then_best_connection_and_freshest_state() {
        let mut far = it("movie", "p~ami", false, "relay", "A", 2000, 1, "");
        let mut near = it("movie", "p~autre", false, "local", "A", 2000, 1, "");
        far["state"] = json!({ "positionMs": 900_000, "watched": false, "updatedAt": "2026-12-20T20:00:00Z" });
        near["state"] = json!({ "positionMs": 60_000, "watched": false, "updatedAt": "2026-12-01T20:00:00Z" });
        let out = pick(vec![far.clone(), near.clone()]);
        assert_eq!(out["src"]["id"].as_str(), Some("p~autre"));
        assert_eq!(out["state"]["positionMs"].as_i64(), Some(900_000));
        let mut home = it("movie", "g~maison", true, "remote", "A", 2000, 1, "");
        home["state"] = json!({ "positionMs": 0, "watched": false, "updatedAt": "" });
        let out = pick(vec![far, near, home]);
        assert_eq!(out["src"]["id"].as_str(), Some("g~maison"));
        assert_eq!((out["state"]["positionMs"].as_i64(), out["alts"].as_array().map(Vec::len)), (Some(900_000), Some(3)));
    }

    #[test]
    fn sorts_pages_and_searches() {
        let mk = |t: &str, y: i64, added: &str| json!({ "type": "movie", "title": t, "year": y, "addedAt": added, "originalTitle": if t == "Fréquence nord" { "Northern Frequency" } else { "" } });
        let mut list = vec![mk("Écho", 1990, "2026-01-01"), mk("la nuit 77", 1987, "2026-03-01"), mk("Fréquence nord", 1991, "2026-02-01"), mk("Nuit blanche", 1993, "2025-01-01")];
        sort(&mut list, "title");
        assert_eq!(list.iter().map(|x| x["title"].as_str().unwrap()).collect::<Vec<_>>(), ["Écho", "Fréquence nord", "la nuit 77", "Nuit blanche"]);
        sort(&mut list, "year");
        assert_eq!(list[0]["year"].as_i64(), Some(1993));
        sort(&mut list, "added");
        assert_eq!(list[0]["title"].as_str(), Some("la nuit 77"));
        let p = page(&list, 1, 2);
        assert_eq!((p["total"].as_i64(), p["items"].as_array().map(Vec::len)), (Some(4), Some(2)));
        assert_eq!(page(&list, 9, 2)["items"].as_array().map(Vec::len), Some(0));
        // « nuit » : le titre qui commence par la requête d'abord ; le titre original compte aussi.
        let hits = search(&list, "NUIT", 10);
        assert_eq!(hits.iter().map(|x| x["title"].as_str().unwrap()).collect::<Vec<_>>(), ["Nuit blanche", "la nuit 77"]);
        assert_eq!(search(&list, "northern", 10).len(), 1);
        assert_eq!(search(&list, "nuit 77", 10).len(), 1);
        assert!(search(&list, "  ", 10).is_empty());
    }
}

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

/// Rang d'une copie : plus petit = préférée. Règle commune (rules.rs) : serveur à soi, puis
/// local, manuel, distant, relais ; à égalité, une copie disponible d'abord.
fn rank(it: &Value) -> (usize, bool) {
    let src = &it["src"];
    let owned = src["home"].as_bool() == Some(true) || src["owned"].as_bool() == Some(true);
    (usize::from(crate::rules::server_rank(owned, src["conn"].as_str().unwrap_or(""))), it["available"].as_bool() != Some(true))
}

/// L'état le plus récent parmi les copies : `updatedAt` le plus grand, sinon la position la
/// plus avancée ; « vu » si la copie retenue l'est.
fn freshest<'a>(alts: &'a [Value]) -> Option<&'a Value> {
    alts.iter().map(|a| &a["state"]).filter(|s| s.is_object()).max_by(|a, b| {
        let key = |s: &Value| (s["updatedAt"].as_str().unwrap_or("").to_string(), s["watched"].as_bool() == Some(true), s["positionMs"].as_i64().unwrap_or(0));
        key(a).cmp(&key(b))
    })
}

/// Mentions d'édition : elles ne changent pas l'œuvre (« Blade Runner : The Final Cut » est
/// « Blade Runner »). Reconnues seulement en fin de titre, entre parenthèses ou crochets, ou
/// après « : » ou « - » : « The Final Cut » (2004) est un film à part entière, pas une édition.
const EDITIONS: &[&str] = &[
    "director s cut", "directors cut", "extended cut", "extended edition", "extended version", "extended", "remastered", "remaster",
    "remasterise", "version remasterisee", "unrated", "uncut", "theatrical cut", "theatrical version", "final cut", "ultimate cut",
    "ultimate edition", "special edition", "edition speciale", "collector s edition", "edition collector", "version longue",
    "version restauree", "version integrale", "version cinema", "redux", "imax", "imax edition", "anniversary edition", "open matte",
];

fn is_edition(text: &str) -> bool {
    let n = norm(text);
    let n = n.strip_prefix("the ").or_else(|| n.strip_prefix("la ")).unwrap_or(&n);
    EDITIONS.contains(&n) || ((n.ends_with("anniversary edition") || n.ends_with("anniversary")) && n.split(' ').count() <= 3)
}

/// Sépare un titre de sa mention d'édition : (titre, édition ou vide).
pub fn split_edition(title: &str) -> (String, String) {
    let t = title.trim();
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let (true, Some(i)) = (t.ends_with(close), t.rfind(open)) {
            let inner = &t[i + open.len_utf8()..t.len() - close.len_utf8()];
            if i > 0 && is_edition(inner) {
                return (t[..i].trim().to_string(), inner.trim().to_string());
            }
        }
    }
    for sep in [" : ", ": ", " - ", " – ", " — "] {
        if let Some(i) = t.rfind(sep) {
            let tail = &t[i + sep.len()..];
            if i > 0 && is_edition(tail) {
                return (t[..i].trim().to_string(), tail.trim().to_string());
            }
        }
    }
    (t.to_string(), String::new())
}

/// Identifiants d'un titre : TMDB, IMDB, TVDB (avec le type : un film et une série ne se mêlent pas).
fn ids_of(it: &Value) -> [Option<String>; 3] {
    let id = |k: &str| -> Option<String> {
        let s = match &it[k] {
            Value::String(s) if !s.is_empty() => s.clone(),
            Value::Number(n) if n.as_i64().is_some_and(|n| n > 0) => n.to_string(),
            _ => return None,
        };
        Some(format!("{}:{s}", kind_of(it)))
    };
    [id("tmdbId"), id("imdbId"), id("tvdbId")]
}

/// Clés de texte d'un titre : son titre et son titre original, sans mention d'édition.
fn texts_of(it: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for k in ["title", "originalTitle"] {
        let n = norm(&split_edition(it[k].as_str().unwrap_or("")).0);
        let key = format!("{}|{n}", kind_of(it));
        if !n.is_empty() && !out.contains(&key) {
            out.push(key);
        }
    }
    out
}

const VIA: [&str; 3] = ["tmdb", "imdb", "tvdb"];

#[derive(Default)]
struct Group {
    alts: Vec<Value>,
    /// Comment chaque copie a rejoint le groupe : « first », « tmdb », « imdb », « tvdb », « title ».
    via: Vec<&'static str>,
    order: usize,
    ids: [Vec<String>; 3],
    texts: Vec<String>,
    dead: bool,
}

impl Group {
    /// Un identifiant du même genre, mais différent : ce n'est pas la même œuvre.
    fn clashes(&self, ids: &[Option<String>; 3]) -> bool {
        (0..3).any(|k| ids[k].as_ref().is_some_and(|x| !self.ids[k].is_empty() && !self.ids[k].contains(x)))
    }
    fn clashes_group(&self, other: &Group) -> bool {
        (0..3).any(|k| !self.ids[k].is_empty() && !other.ids[k].is_empty() && !self.ids[k].iter().any(|x| other.ids[k].contains(x)))
    }
    fn years_fit(&self, year: i64) -> bool {
        self.alts.iter().all(|a| {
            let y = a["year"].as_i64().unwrap_or(0);
            year == 0 || y == 0 || (year - y).abs() <= 1
        })
    }
    fn has_server(&self, it: &Value) -> bool {
        self.alts.iter().any(|a| a["src"]["kind"] == it["src"]["kind"] && a["src"]["id"] == it["src"]["id"])
    }
    fn add(&mut self, it: Value, via: &'static str, ids: [Option<String>; 3], texts: Vec<String>) {
        for (k, id) in ids.into_iter().enumerate() {
            if let Some(id) = id.filter(|x| !self.ids[k].contains(x)) {
                self.ids[k].push(id);
            }
        }
        for t in texts {
            if !self.texts.contains(&t) {
                self.texts.push(t);
            }
        }
        self.alts.push(it);
        self.via.push(via);
    }
}

fn brief(it: &Value) -> Value {
    json!({ "title": it["title"], "year": it["year"], "server": it["src"]["name"], "tmdbId": it["tmdbId"], "imdbId": it["imdbId"], "tvdbId": it["tvdbId"] })
}

/// Rapproche les titres (films et séries) de plusieurs serveurs. L'ordre d'arrivée est gardé.
pub fn merge(items: Vec<Value>) -> Vec<Value> {
    merge_report(items).0
}

/// Comme [`merge`], avec le rapport de diagnostic : chiffres avant et après, et les
/// rapprochements douteux à regarder (`doubtful`).
pub fn merge_report(items: Vec<Value>) -> (Vec<Value>, Value) {
    let mut groups: Vec<Group> = Vec::new();
    let mut by_id: [HashMap<String, usize>; 3] = Default::default();
    let mut by_text: HashMap<String, Vec<usize>> = HashMap::new();
    let mut doubtful: Vec<Value> = Vec::new();
    let (mut before, mut no_id) = (0usize, 0usize);
    for (order, it) in items.into_iter().enumerate() {
        if !matches!(kind_of(&it), "movie" | "show") {
            continue;
        }
        before += 1;
        let ids = ids_of(&it);
        let texts = texts_of(&it);
        let year = it["year"].as_i64().unwrap_or(0);
        if ids.iter().all(Option::is_none) {
            no_id += 1;
        }
        // Groupes désignés par un identifiant, dans l'ordre TMDB, IMDB, TVDB.
        let mut cands: Vec<(usize, &'static str)> = Vec::new();
        for k in 0..3 {
            if let Some(g) = ids[k].as_ref().and_then(|x| by_id[k].get(x)).copied() {
                if cands.iter().all(|(c, _)| *c != g) {
                    if groups[g].clashes(&ids) {
                        doubtful.push(json!({ "kind": "ids-contradictoires", "why": format!("même identifiant {}, mais un autre identifiant diffère : non rapprochés", VIA[k].to_uppercase()), "items": [brief(&groups[g].alts[0]), brief(&it)] }));
                    } else {
                        cands.push((g, VIA[k]));
                    }
                }
            }
        }
        // Sinon le titre (ou le titre original) : même année à un an près, aucun identifiant
        // contradictoire, et pas le même serveur (deux films distincts sans identifiant chez lui).
        if cands.is_empty() {
            let hit = texts.iter().filter_map(|t| by_text.get(t)).flatten().copied().find(|g| {
                let gr = &groups[*g];
                !gr.dead && gr.years_fit(year) && !gr.clashes(&ids) && !gr.has_server(&it)
            });
            cands.extend(hit.map(|g| (g, "title")));
        }
        let g = match cands.first().copied() {
            Some((g, via)) => {
                // Un titre qui relie deux groupes jusque-là séparés (l'un connu par TMDB, l'autre par IMDB).
                for (other, _) in cands.iter().skip(1).copied() {
                    if groups[g].clashes_group(&groups[other]) {
                        continue;
                    }
                    let mut o = std::mem::take(&mut groups[other]);
                    o.dead = true;
                    for m in by_id.iter_mut() {
                        m.values_mut().filter(|x| **x == other).for_each(|x| *x = g);
                    }
                    by_text.values_mut().for_each(|l| l.iter_mut().filter(|x| **x == other).for_each(|x| *x = g));
                    let dst = &mut groups[g];
                    dst.order = dst.order.min(o.order);
                    for k in 0..3 {
                        for id in o.ids[k].drain(..) {
                            if !dst.ids[k].contains(&id) {
                                dst.ids[k].push(id);
                            }
                        }
                    }
                    dst.texts.extend(o.texts.drain(..));
                    dst.alts.append(&mut o.alts);
                    dst.via.append(&mut o.via);
                    groups[other] = o;
                }
                groups[g].add(it, via, ids.clone(), texts.clone());
                g
            }
            None => {
                let mut gr = Group { order, ..Default::default() };
                gr.add(it, "first", ids.clone(), texts.clone());
                groups.push(gr);
                groups.len() - 1
            }
        };
        for k in 0..3 {
            if let Some(id) = &ids[k] {
                by_id[k].entry(id.clone()).or_insert(g);
            }
        }
        for t in texts {
            let l = by_text.entry(t).or_default();
            if !l.contains(&g) {
                l.push(g);
            }
        }
    }

    // Rapprochements à regarder.
    let mut via_count: HashMap<&str, usize> = HashMap::new();
    for gr in groups.iter().filter(|g| !g.dead) {
        for v in gr.via.iter().filter(|v| **v != "first") {
            *via_count.entry(v).or_default() += 1;
        }
        if gr.alts.len() < 2 {
            continue;
        }
        let list: Vec<Value> = gr.alts.iter().map(brief).collect();
        let years: Vec<i64> = gr.alts.iter().filter_map(|a| a["year"].as_i64()).filter(|y| *y > 0).collect();
        let spread = years.iter().max().unwrap_or(&0) - years.iter().min().unwrap_or(&0);
        if gr.via.contains(&"title") {
            doubtful.push(json!({ "kind": "titre-seul", "why": "rapprochés par le titre et l'année, sans identifiant commun", "items": list }));
        } else if spread > 1 {
            doubtful.push(json!({ "kind": "annees", "why": format!("même identifiant, mais {spread} ans d'écart entre les fiches"), "items": list }));
        } else {
            // Même identifiant, mais aucun titre (ni titre original) en commun.
            let keys: Vec<Vec<String>> = gr.alts.iter().map(texts_of).collect();
            if keys.iter().skip(1).any(|k| !k.iter().any(|t| keys[0].contains(t))) {
                doubtful.push(json!({ "kind": "titres", "why": "même identifiant, mais des titres sans rapport (traduction, ou fiche mal identifiée sur un serveur)", "items": list }));
            }
        }
    }
    // Homonymes laissés séparés : attendus pour un remake, suspects si l'année est la même.
    let mut remakes = 0usize;
    let mut seen: Vec<(usize, usize)> = Vec::new();
    for l in by_text.values() {
        let live: Vec<usize> = l.iter().copied().filter(|g| !groups[*g].dead).collect();
        for (i, a) in live.iter().enumerate() {
            for b in &live[i + 1..] {
                let pair = (*a.min(b), *a.max(b));
                if a == b || seen.contains(&pair) {
                    continue;
                }
                seen.push(pair);
                let (ga, gb) = (&groups[*a], &groups[*b]);
                let close = ga.alts.iter().any(|x| gb.years_fit(x["year"].as_i64().unwrap_or(0)));
                if close {
                    let why = if ga.clashes_group(gb) { "même titre et même année, mais des identifiants différents : laissés séparés" } else { "même titre et même année sur le même serveur, sans identifiant : laissés séparés" };
                    doubtful.push(json!({ "kind": "homonymes", "why": why, "items": [brief(&ga.alts[0]), brief(&gb.alts[0])] }));
                } else {
                    remakes += 1;
                }
            }
        }
    }
    let mut live: Vec<Group> = groups.into_iter().filter(|g| !g.dead).collect();
    live.sort_by_key(|g| g.order);
    let merged = live.iter().filter(|g| g.alts.len() > 1).count();
    let out: Vec<Value> = live.into_iter().map(|g| pick_with(g.alts, g.via)).collect();
    let report = json!({
        "before": before, "after": out.len(), "merged": merged, "copies": before - out.len(), "noId": no_id, "remakes": remakes,
        "by": { "tmdb": via_count.get("tmdb").unwrap_or(&0), "imdb": via_count.get("imdb").unwrap_or(&0), "tvdb": via_count.get("tvdb").unwrap_or(&0), "title": via_count.get("title").unwrap_or(&0) },
        "doubtful": doubtful,
    });
    (out, report)
}

/// Un groupe de copies → le titre montré : la copie préférée, avec l'état le plus récent, et
/// la liste des copies (`alts`) quand il y en a plusieurs.
pub fn pick(alts: Vec<Value>) -> Value {
    let via = vec!["first"; alts.len()];
    pick_with(alts, via)
}

fn pick_with(alts: Vec<Value>, via: Vec<&'static str>) -> Value {
    let mut pairs: Vec<(Value, &'static str)> = alts.into_iter().zip(via).collect();
    pairs.sort_by_key(|(a, _)| rank(a));
    let alts: Vec<&Value> = pairs.iter().map(|(a, _)| a).collect();
    let mut best = alts[0].clone();
    if alts.len() > 1 {
        let owned: Vec<Value> = alts.iter().map(|a| (*a).clone()).collect();
        if let Some(st) = freshest(&owned).cloned() {
            best["state"] = st;
        }
        // Série : le nombre d'épisodes à voir le plus bas (le serveur où l'on est le plus avancé).
        if let Some(n) = alts.iter().filter_map(|a| a["unwatchedCount"].as_i64()).min() {
            best["unwatchedCount"] = json!(n);
        }
        let list: Vec<Value> = pairs
            .iter()
            .map(|(a, via)| {
                let edition = match a["edition"].as_str() {
                    Some(e) if !e.is_empty() => e.to_string(),
                    _ => split_edition(a["title"].as_str().unwrap_or("")).1,
                };
                json!({ "ref": a["ref"], "src": a["src"], "media": a["media"], "available": a["available"], "edition": edition, "via": via })
            })
            .collect();
        best["alts"] = json!(list);
    }
    best
}

/* ───────────────────────── Séries : épisodes de plusieurs serveurs ───────────────────────── */

/// Identifiant, dans une fiche de série gregoarr, de l'épisode d'une saison et d'un numéro donnés.
pub fn episode_id(show: &Value, season: i64, number: i64) -> Option<i64> {
    let s = show["seasons"].as_array()?.iter().find(|s| s["number"].as_i64() == Some(season))?;
    let e = s["episodes"].as_array()?.iter().find(|e| e["episode"].as_i64() == Some(number))?;
    e["id"].as_i64().filter(|n| *n > 0)
}

/// Réunit les saisons d'une série venues de plusieurs serveurs (`copies` : dans l'ordre de
/// préférence). Un épisode est reconnu par sa saison et son numéro ; la copie montrée est la
/// première qui a un fichier. Une saison présente sur un seul serveur est gardée telle quelle :
/// des saisons partielles se complètent.
pub fn merge_seasons(copies: Vec<Vec<Value>>) -> Vec<Value> {
    // (saison, numéro) → copies de l'épisode, dans l'ordre de préférence.
    let mut eps: Vec<((i64, i64), Vec<Value>)> = Vec::new();
    let mut loose: Vec<(i64, Value)> = Vec::new();
    for seasons in copies {
        for s in seasons {
            let n = s["number"].as_i64().unwrap_or(0);
            for e in s["episodes"].as_array().cloned().unwrap_or_default() {
                match e["episode"].as_i64() {
                    Some(k) => match eps.iter_mut().find(|(key, _)| *key == (n, k)) {
                        Some((_, list)) => list.push(e),
                        None => eps.push(((n, k), vec![e])),
                    },
                    // Sans numéro : impossible à rapprocher, gardé tel quel.
                    None => loose.push((n, e)),
                }
            }
        }
    }
    eps.sort_by_key(|(k, _)| *k);
    let mut out: Vec<(i64, Vec<Value>)> = Vec::new();
    let mut push = |n: i64, e: Value| match out.iter_mut().find(|(k, _)| *k == n) {
        Some((_, l)) => l.push(e),
        None => out.push((n, vec![e])),
    };
    for ((n, _), mut list) in eps {
        let at = list.iter().position(|e| e["available"].as_bool() == Some(true)).unwrap_or(0);
        let mut best = list.remove(at);
        list.insert(0, best.clone());
        if list.len() > 1 {
            if let Some(st) = freshest(&list).cloned() {
                best["state"] = st;
            }
            best["alts"] = json!(list.iter().map(|a| json!({ "ref": a["ref"], "src": a["src"], "media": a["media"], "available": a["available"] })).collect::<Vec<_>>());
        }
        push(n, best);
    }
    for (n, e) in loose {
        push(n, e);
    }
    out.sort_by_key(|(n, _)| *n);
    out.into_iter()
        .map(|(n, episodes)| {
            let ok = episodes.iter().filter(|e| e["available"].as_bool() == Some(true)).count();
            let seen = episodes.iter().filter(|e| e["state"]["watched"].as_bool() == Some(true)).count();
            json!({ "number": n, "episodeCount": episodes.len(), "availableCount": ok, "watchedCount": seen, "episodes": episodes })
        })
        .collect()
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

/// Filtres de la grille : un genre (comparé sans accents ni casse), et « non vus » (film pas vu ;
/// série avec au moins un épisode à voir).
pub fn keeps(it: &Value, genre: &str, unwatched: bool) -> bool {
    let g = norm(genre);
    let genre_ok = g.is_empty() || it["genres"].as_array().is_some_and(|a| a.iter().any(|x| norm(x.as_str().unwrap_or("")) == g));
    let todo = match it["unwatchedCount"].as_i64() {
        Some(n) => n > 0,
        None => it["state"]["watched"].as_bool() != Some(true),
    };
    genre_ok && (!unwatched || todo)
}

/// Titres d'une liste qui ressemblent à `it` : le plus de genres en commun d'abord, puis l'année
/// la plus proche. Sans genre commun, rien.
pub fn similar(items: &[Value], it: &Value, limit: usize) -> Vec<Value> {
    let genres_of = |x: &Value| -> Vec<String> { x["genres"].as_array().into_iter().flatten().filter_map(Value::as_str).map(norm).collect() };
    let (mine, year) = (genres_of(it), it["year"].as_i64().unwrap_or(0));
    let mut hits: Vec<(usize, i64, usize, &Value)> = items
        .iter()
        .enumerate()
        .filter(|(_, x)| x["ref"] != it["ref"])
        .filter_map(|(i, x)| {
            let shared = genres_of(x).iter().filter(|g| mine.contains(g)).count();
            let gap = match (year, x["year"].as_i64().unwrap_or(0)) {
                (a, b) if a > 0 && b > 0 => (a - b).abs(),
                _ => 1000,
            };
            (shared > 0).then_some((shared, gap, i, x))
        })
        .collect();
    hits.sort_by_key(|(shared, gap, i, _)| (std::cmp::Reverse(*shared), *gap, *i));
    hits.into_iter().take(limit).map(|(_, _, _, x)| x.clone()).collect()
}

/// Genres d'une liste, sans doublon, par ordre alphabétique.
pub fn genres(items: &[Value]) -> Vec<String> {
    let mut seen: std::collections::BTreeMap<String, String> = Default::default();
    for g in items.iter().flat_map(|it| it["genres"].as_array().into_iter().flatten()).filter_map(Value::as_str) {
        seen.entry(norm(g)).or_insert_with(|| g.to_string());
    }
    seen.into_values().collect()
}

/// Recherche dans un catalogue déjà chargé, selon la règle commune (matching.rs) : chaque mot
/// saisi doit répondre dans le titre ou le titre d'origine (faute de frappe tolérée), les
/// meilleurs d'abord.
pub fn search(items: &[Value], q: &str, limit: usize) -> Vec<(u32, Value)> {
    if norm(q).is_empty() {
        return Vec::new();
    }
    let q = crate::matching::Query::new(q);
    let mut hits: Vec<(u32, usize, &Value)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| q.score_year(&[it["title"].as_str().unwrap_or(""), it["originalTitle"].as_str().unwrap_or("")], it["year"].as_i64().unwrap_or(0)).map(|s| (s, i, it)))
        .collect();
    hits.sort_by_key(|(s, i, _)| (*s, *i));
    hits.into_iter().take(limit).map(|(s, _, it)| (s, it.clone())).collect()
}

/// Plusieurs listes de résultats (films, séries) : s'il y a un résultat sans faute dans l'une
/// d'elles, chacune ne garde que quelques résultats approchés (règle commune).
pub fn cap(lists: Vec<Vec<(u32, Value)>>) -> Vec<Vec<Value>> {
    let clean = lists.iter().flatten().any(|(s, _)| !larsen_index::matching::approx(*s));
    lists
        .into_iter()
        .map(|mut l| {
            larsen_index::search::cap(&mut l, clean, |x| x.0);
            l.into_iter().map(|(_, it)| it).collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(kind: &str, src: &str, home: bool, conn: &str, title: &str, year: i64, tmdb: i64, imdb: &str) -> Value {
        json!({ "type": kind, "ref": format!("{src}~1"), "title": title, "year": year, "tmdbId": tmdb, "imdbId": imdb, "available": true,
            "src": { "kind": if src.starts_with('g') { "gregoarr" } else { "plex" }, "id": src, "home": home, "conn": conn } })
    }

    /// Mesure (à lancer à la main, en mode release) : recherche dans 10 000 films générés.
    #[test]
    #[ignore]
    fn mesure_recherche_video() {
        let mots = ["nuit", "ombre", "retour", "fleuve", "dernier", "royaume", "silence", "frontière", "étoile", "voyage", "hiver", "interstellar", "mémoire", "cendres", "horizon", "øresund"];
        let films: Vec<Value> = (0..10_000usize)
            .map(|i| it("movie", "g~maison", true, "manual", &format!("{} {} {}", mots[i % 16], mots[(i / 16) % 16], i % 97), 1950 + (i % 75) as i64, i as i64 + 1, ""))
            .collect();
        for q in ["intersellar", "oresund", "1917", "dernier voyage", "silance 12", "n"] {
            let t = std::time::Instant::now();
            let n = search(&films, q, 40).len();
            println!("{q:>16} : {n:>2} résultats en {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
        }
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
    fn editions_are_one_card_with_versions() {
        // Même identifiant sur le même serveur : deux éditions, une seule carte.
        let mut cut = it("movie", "p~maison", true, "local", "Rue des Tanneurs (Director's Cut)", 2014, 9, "");
        cut["ref"] = json!("p~maison~2");
        let out = merge(vec![it("movie", "p~maison", true, "local", "Rue des Tanneurs", 2014, 9, ""), cut]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["alts"].as_array().unwrap().iter().map(|a| a["edition"].as_str().unwrap()).collect::<Vec<_>>(), ["", "Director's Cut"]);
        // Sans identifiant, la mention d'édition ne sépare pas deux serveurs.
        let out = merge(vec![it("movie", "g~maison", true, "manual", "Les Docks : Version longue", 1999, 0, ""), it("movie", "p~ami", false, "remote", "Les Docks", 1999, 0, "")]);
        assert_eq!((out.len(), out[0]["alts"][0]["via"].as_str(), out[0]["alts"][1]["via"].as_str()), (1, Some("first"), Some("title")));
        // Sans identifiant sur le MÊME serveur : deux films, on ne devine pas.
        assert_eq!(merge(vec![it("movie", "p~ami", false, "remote", "Les Docks", 1999, 0, ""), it("movie", "p~ami", false, "remote", "Les Docks", 1999, 0, "")]).len(), 2);
    }

    #[test]
    fn splits_editions_only_when_marked() {
        assert_eq!(split_edition("Blade Runner: The Final Cut"), ("Blade Runner".to_string(), "The Final Cut".to_string()));
        assert_eq!(split_edition("Métropole (Version restaurée)"), ("Métropole".to_string(), "Version restaurée".to_string()));
        assert_eq!(split_edition("Le Phare [Remastered]").0, "Le Phare");
        assert_eq!(split_edition("Nord - 25th Anniversary Edition").0, "Nord");
        // Un film qui s'appelle ainsi, une suite, un sous-titre : intacts.
        for whole in ["The Final Cut", "Extended", "Les Quais : Partie II", "Dune : Deuxième partie", "Alien (1979)", "Rocky II", "Mission : Impossible"] {
            assert_eq!(split_edition(whole), (whole.to_string(), String::new()), "{whole}");
        }
    }

    #[test]
    fn traps_remakes_sagas_and_false_positives() {
        let out = merge(vec![
            // Remake : même titre, 37 ans d'écart, sans identifiant.
            it("movie", "g~maison", true, "manual", "Les Dunes", 1984, 0, ""),
            it("movie", "p~ami", false, "remote", "Les Dunes", 2021, 0, ""),
            // Saga : titres proches, jamais rapprochés.
            it("movie", "g~maison", true, "manual", "Alien", 1979, 0, ""),
            it("movie", "p~ami", false, "remote", "Aliens", 1986, 0, ""),
            it("movie", "p~ami", false, "remote", "Les Quais 2", 2001, 0, ""),
            it("movie", "g~maison", true, "manual", "Les Quais", 2000, 0, ""),
            // Même titre, même année, identifiants différents : deux œuvres (signalées).
            it("movie", "g~maison", true, "manual", "Crash", 2004, 100, ""),
            it("movie", "p~ami", false, "remote", "Crash", 2005, 200, ""),
            // Même identifiant TMDB mais IMDB différent : fiche mal identifiée, non rapprochée.
            it("movie", "g~maison", true, "manual", "Le Pont", 2010, 300, "tt0000300"),
            it("movie", "p~ami", false, "remote", "Autre chose", 2010, 300, "tt0000999"),
        ]);
        assert_eq!(out.len(), 10);
        assert!(out.iter().all(|x| x.get("alts").is_none()));
    }

    #[test]
    fn matches_translated_and_original_titles() {
        let mut vf = it("movie", "g~maison", true, "manual", "Le Voyage de Mona", 2001, 0, "");
        vf["originalTitle"] = json!("Mona no Tabi");
        let vo = it("movie", "p~ami", false, "remote", "Mona no tabi", 2001, 0, "");
        let mut en = it("movie", "p~autre", false, "remote", "Mona's Journey", 2002, 0, "");
        en["originalTitle"] = json!("MONA NO TABI");
        let out = merge(vec![vf, vo, en]);
        assert_eq!((out.len(), out[0]["alts"].as_array().map(Vec::len)), (1, Some(3)));
    }

    #[test]
    fn bridges_groups_known_by_different_ids() {
        // A n'a que TMDB, B n'a que IMDB et un autre titre : C (les deux) les réunit.
        let a = it("movie", "g~maison", true, "manual", "Nord", 1990, 7, "");
        let b = it("movie", "p~ami", false, "remote", "North", 1990, 0, "tt0000007");
        let c = it("movie", "p~autre", false, "relay", "Norden", 1990, 7, "tt0000007");
        let out = merge(vec![a, b, c]);
        assert_eq!((out.len(), out[0]["alts"].as_array().map(Vec::len), out[0]["src"]["id"].as_str()), (1, Some(3), Some("g~maison")));
    }

    #[test]
    fn report_counts_and_lists_doubtful_matches() {
        let (out, r) = merge_report(vec![
            it("movie", "g~maison", true, "manual", "La Nuit 77", 1987, 4242, ""),
            it("movie", "p~ami", false, "remote", "La Nuit 77", 1987, 4242, ""),
            // Par le titre seul : douteux.
            it("movie", "g~maison", true, "manual", "Dernier appel", 2009, 0, ""),
            it("movie", "p~ami", false, "remote", "Dernier appel", 2010, 0, ""),
            // Même identifiant, titres sans rapport et années éloignées : douteux.
            it("movie", "g~maison", true, "manual", "Le Phare", 1950, 55, ""),
            it("movie", "p~ami", false, "remote", "Tout autre film", 2019, 55, ""),
            // Homonymes de la même année, identifiants différents : laissés séparés, signalés.
            it("movie", "g~maison", true, "manual", "Crash", 2004, 100, ""),
            it("movie", "p~ami", false, "remote", "Crash", 2005, 200, ""),
            // Remake : compté, pas signalé.
            it("movie", "g~maison", true, "manual", "Les Dunes", 1984, 1, ""),
            it("movie", "p~ami", false, "remote", "Les Dunes", 2021, 2, ""),
            it("artist", "p~ami", false, "remote", "Hors sujet", 0, 0, ""),
        ]);
        assert_eq!((r["before"].as_u64(), r["after"].as_u64(), r["merged"].as_u64(), r["copies"].as_u64()), (Some(10), Some(7), Some(3), Some(3)));
        assert_eq!((out.len(), r["noId"].as_u64(), r["remakes"].as_u64()), (7, Some(2), Some(1)));
        assert_eq!((r["by"]["tmdb"].as_u64(), r["by"]["title"].as_u64()), (Some(2), Some(1)));
        let kinds: Vec<&str> = r["doubtful"].as_array().unwrap().iter().map(|d| d["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["titre-seul", "annees", "homonymes"]);
    }

    #[test]
    fn finds_an_episode_by_season_and_number() {
        let show = json!({ "seasons": [{ "number": 0, "episodes": [{ "id": 9, "episode": 1 }] }, { "number": 2, "episodes": [{ "id": 41, "episode": 1 }, { "id": 42, "episode": 2 }, { "id": 0, "episode": 3 }] }] });
        assert_eq!(episode_id(&show, 2, 2), Some(42));
        assert_eq!(episode_id(&show, 0, 1), Some(9));
        // Saison ou numéro inconnu, identifiant nul, fiche sans saisons : rien.
        assert_eq!((episode_id(&show, 1, 1), episode_id(&show, 2, 9), episode_id(&show, 2, 3), episode_id(&json!({}), 1, 1)), (None, None, None, None));
    }

    #[test]
    fn merges_partial_seasons_from_several_servers() {
        let ep = |src: &str, s: i64, e: i64, ok: bool, pos: i64, at: &str| json!({ "type": "episode", "ref": format!("{src}~{s}{e}"), "season": s, "episode": e, "available": ok,
            "src": { "id": src }, "state": { "positionMs": pos, "watched": false, "updatedAt": at } });
        let season = |n: i64, eps: Vec<Value>| json!({ "number": n, "episodes": eps });
        // Maison : saison 1 complète, saison 2 avec un épisode sans fichier. Ami : saison 2 complète, saison 3.
        let home = vec![season(1, vec![ep("g~m", 1, 1, true, 0, ""), ep("g~m", 1, 2, true, 60_000, "2026-12-01")]), season(2, vec![ep("g~m", 2, 1, false, 0, "")])];
        let friend = vec![season(2, vec![ep("p~a", 2, 1, true, 0, ""), ep("p~a", 2, 2, true, 0, "")]), season(1, vec![ep("p~a", 1, 2, true, 900_000, "2026-12-20")]), season(3, vec![ep("p~a", 3, 1, true, 0, "")])];
        let out = merge_seasons(vec![home, friend]);
        assert_eq!(out.iter().map(|s| (s["number"].as_i64().unwrap(), s["episodeCount"].as_u64().unwrap(), s["availableCount"].as_u64().unwrap())).collect::<Vec<_>>(), [(1, 2, 2), (2, 2, 2), (3, 1, 1)]);
        // S01E02 : la copie de la maison est montrée, avec la reprise la plus récente (celle de l'ami).
        let e = &out[0]["episodes"][1];
        assert_eq!((e["ref"].as_str(), e["state"]["positionMs"].as_i64(), e["alts"].as_array().map(Vec::len)), (Some("g~m~12"), Some(900_000), Some(2)));
        // S02E01 : pas de fichier à la maison, c'est la copie de l'ami qui est montrée.
        assert_eq!(out[1]["episodes"][0]["ref"].as_str(), Some("p~a~21"));
        assert!(out[2]["episodes"][0].get("alts").is_none());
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
    fn filters_by_genre_and_unwatched() {
        let a = json!({ "genres": ["Drame", "Policier"], "state": { "watched": true } });
        let b = json!({ "genres": ["Comédie"], "state": { "watched": false } });
        let show = json!({ "genres": ["Drame"], "unwatchedCount": 3, "state": { "watched": false } });
        let done = json!({ "genres": ["Drame"], "unwatchedCount": 0, "state": { "watched": true } });
        assert!(keeps(&a, "drame", false) && !keeps(&b, "Drame", false) && keeps(&b, "comedie", false));
        assert!(!keeps(&a, "", true) && keeps(&b, "", true) && keeps(&show, "Drame", true) && !keeps(&done, "", true));
        assert_eq!(genres(&[a, b, show]), ["Comédie", "Drame", "Policier"]);
        // Titres similaires : genres en commun d'abord, puis année la plus proche ; jamais le titre lui-même.
        let mk = |r: &str, g: &[&str], y: i64| json!({ "ref": r, "genres": g, "year": y });
        let list = [mk("a", &["Drame", "Policier"], 2000), mk("b", &["Drame"], 2001), mk("c", &["Drame", "Policier"], 1980), mk("d", &["Comédie"], 2000), mk("e", &["drame"], 1999)];
        let refs: Vec<String> = similar(&list, &list[0], 3).iter().map(|x| x["ref"].as_str().unwrap().to_string()).collect();
        assert_eq!(refs, ["c", "b", "e"]);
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
        assert_eq!(hits.iter().map(|x| x.1["title"].as_str().unwrap()).collect::<Vec<_>>(), ["Nuit blanche", "la nuit 77"]);
        // Fautes de frappe, lettres repliées (ø), année, nombre exact.
        let films: Vec<Value> = [("Interstellar", 2014), ("Øresund", 2020), ("1917", 2019), ("1918", 2018), ("Dune", 1984), ("Dune", 2021), ("Internal Affairs", 1990)]
            .iter()
            .enumerate()
            .map(|(i, (t, y))| it("movie", "g~maison", true, "manual", t, *y, 100 + i as i64, ""))
            .collect();
        let found = |q: &str| search(&films, q, 10).into_iter().map(|(_, x)| format!("{} {}", x["title"].as_str().unwrap(), x["year"])).collect::<Vec<_>>();
        assert_eq!(found("intersellar"), ["Interstellar 2014"]);
        assert_eq!(found("oresund"), ["Øresund 2020"]);
        assert_eq!(found("1917"), ["1917 2019"]);
        assert_eq!(found("dune 2021"), ["Dune 2021"]);
        // Un résultat sans faute dans une liste : les approchés des autres listes sont plafonnés.
        let many: Vec<(u32, Value)> = search(&films, "dune", 10);
        let near: Vec<(u32, Value)> = (0..6).map(|i| (1000, json!({ "title": format!("Dun {i}") }))).collect();
        let out = cap(vec![many, near]);
        assert_eq!((out[0].len(), out[1].len()), (2, larsen_index::matching::MAX_APPROX));
        assert_eq!(search(&list, "northern", 10).len(), 1);
        assert_eq!(search(&list, "nuit 77", 10).len(), 1);
        assert!(search(&list, "  ", 10).is_empty());
        // Faute de frappe tolérée dès cinq lettres ; un mot sans rapport ne donne rien.
        assert_eq!(search(&list, "frequance", 10).len(), 1);
        assert!(search(&list, "nuit 78", 10).is_empty());
    }
}

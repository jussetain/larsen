//! Recherche dans un catalogue entier, à chaque lettre tapée, avec la règle de [`crate::matching`].
//!
//! [`Catalog`] : n'importe quelle liste gardée en mémoire (films, séries, épisodes, playlists).
//! [`Music`] : les artistes, albums et titres de l'index SQLite, lus une fois ; les copies d'une
//! même œuvre (`dkey`) ne font qu'un résultat. [`groups`] relit ensuite les lignes trouvées.
//!
//! Le score est celui de `Query::score` : il ne dépend que de la saisie et de l'élément. Les
//! réponses des serveurs, notées de la même façon, s'ajoutent donc sans changer l'ordre de ce qui
//! est déjà affiché.
//!
//! Une recherche dépassée s'abandonne : le drapeau `stop` est lu en route, et la réponse est None.

use crate::matching::{approx, mask, words, Query, MAX_APPROX};
use crate::{Episode, Shape};
use rusqlite::{params, Connection};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

const NONE: u32 = u32::MAX;
/// Champs gardés par élément.
const FIELDS: usize = 4;

/// Un résultat : le rang de l'élément (ordre des `add`) et son score (0 = le meilleur).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub at: usize,
    pub score: u32,
}

/// Liste prête pour la recherche. Chaque mot et chaque texte n'y sont qu'une fois : un artiste
/// partagé par mille titres n'est comparé qu'une fois.
#[derive(Default)]
pub struct Catalog {
    vocab: Vec<(Box<str>, u64)>,
    texts: Vec<Text>,
    docs: Vec<([u32; FIELDS], i32)>,
    word_ids: HashMap<Box<str>, u32>,
    text_ids: HashMap<Box<str>, u32>,
}

struct Text {
    joined: Box<str>,
    words: Box<[u32]>,
}

impl Catalog {
    /// Ajoute un élément : ses champs (le titre en premier, quatre au plus, les vides sont sautés)
    /// et son année (0 : inconnue).
    pub fn add(&mut self, fields: &[&str], year: i64) {
        let mut doc = [NONE; FIELDS];
        for (slot, f) in doc.iter_mut().zip(fields) {
            if !f.is_empty() {
                *slot = self.text(f);
            }
        }
        self.docs.push((doc, year as i32));
    }

    pub fn len(&self) -> usize {
        self.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    fn text(&mut self, raw: &str) -> u32 {
        if let Some(&id) = self.text_ids.get(raw) {
            return id;
        }
        let list = words(raw);
        let mut ids = Vec::with_capacity(list.len());
        for w in &list {
            ids.push(self.word(&w.joined));
            if w.parts.len() > 1 {
                for p in &w.parts {
                    ids.push(self.word(p));
                }
            }
        }
        let id = self.texts.len() as u32;
        self.texts.push(Text { joined: list.iter().map(|w| w.joined.as_str()).collect::<String>().into(), words: ids.into() });
        self.text_ids.insert(raw.into(), id);
        id
    }

    fn word(&mut self, w: &str) -> u32 {
        if let Some(&id) = self.word_ids.get(w) {
            return id;
        }
        let id = self.vocab.len() as u32;
        self.vocab.push((w.into(), mask(w)));
        self.word_ids.insert(w.into(), id);
        id
    }

    /// Liste complète : libère ce qui ne sert qu'aux ajouts.
    pub fn done(mut self) -> Self {
        self.word_ids = HashMap::new();
        self.text_ids = HashMap::new();
        self.vocab.shrink_to_fit();
        self.texts.shrink_to_fit();
        self.docs.shrink_to_fit();
        self
    }

    /// Tous les éléments qui répondent, dans l'ordre des ajouts. None : abandonnée.
    pub fn find(&self, q: &Query, stop: &AtomicBool) -> Option<Vec<Hit>> {
        if q.is_empty() {
            return Some(Vec::new());
        }
        // Coût de chaque mot cherché dans chaque texte.
        let mut costs: Vec<Vec<u32>> = Vec::with_capacity(q.atoms.len());
        for a in &q.atoms {
            let mut word = vec![NONE; self.vocab.len()];
            let mut any = false;
            for (i, (t, m)) in self.vocab.iter().enumerate() {
                if i % 8192 == 0 && stop.load(Ordering::Relaxed) {
                    return None;
                }
                if let Some(c) = a.cost(t, *m) {
                    word[i] = c;
                    any = true;
                }
            }
            costs.push(if any { self.texts.iter().map(|t| t.words.iter().map(|&w| word[w as usize]).min().unwrap_or(NONE)).collect() } else { Vec::new() });
        }
        let whole: Vec<bool> = self.texts.iter().map(|t| *t.joined == *q.joined).collect();
        let mut out = Vec::new();
        for (at, (doc, year)) in self.docs.iter().enumerate() {
            if at % 8192 == 0 && stop.load(Ordering::Relaxed) {
                return None;
            }
            let texts = || doc.iter().filter(|&&t| t != NONE).map(|&t| t as usize);
            let best = |a: usize| texts().filter_map(|t| costs[a].get(t).copied()).min().filter(|&c| c != NONE);
            let entire = doc.iter().position(|&t| t != NONE && whole[t as usize]);
            let starts = || doc[0] != NONE && self.texts[doc[0] as usize].joined.starts_with(&q.joined);
            if let Some(score) = q.total(best, entire, starts, *year as i64) {
                out.push(Hit { at, score });
            }
        }
        Some(out)
    }

    /// Les meilleurs d'abord (à égalité, l'ordre des ajouts), `limit` au plus, les approchés
    /// plafonnés s'il y a mieux. None : abandonnée.
    pub fn search(&self, q: &Query, limit: usize, stop: &AtomicBool) -> Option<Vec<Hit>> {
        let mut hits = self.find(q, stop)?;
        hits.sort_by_key(|h| (h.score, h.at));
        let clean = hits.first().is_some_and(|h| !approx(h.score));
        cap(&mut hits, clean, |h| h.score);
        hits.truncate(limit);
        Some(hits)
    }
}

/// Plafonne les résultats approchés d'une liste triée, quand la recherche a aussi des résultats
/// sans faute (`clean`, à juger sur toutes les listes : artistes, albums, titres).
pub fn cap<T>(list: &mut Vec<T>, clean: bool, score: impl Fn(&T) -> u32) {
    if clean {
        let mut kept = 0;
        list.retain(|x| {
            let a = approx(score(x));
            kept += a as usize;
            !a || kept <= MAX_APPROX
        });
    }
}

/// Un groupe de copies trouvé dans l'index : sa clé (`dkey`) et son score.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub dkey: String,
    pub score: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MusicFound {
    pub artists: Vec<Found>,
    pub albums: Vec<Found>,
    pub tracks: Vec<Found>,
}

/// Nombre de résultats voulus par liste.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub artists: usize,
    pub albums: usize,
    pub tracks: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { artists: 20, albums: 30, tracks: 50 }
    }
}

#[derive(Default)]
struct Table {
    catalog: Catalog,
    /// Bibliothèque (rang dans `Music::libs`) et groupe de chaque ligne.
    rows: Vec<(u32, u32)>,
    dkeys: Vec<Box<str>>,
}

/// Index musical en mémoire. À relire (`load`) après une synchronisation.
#[derive(Default)]
pub struct Music {
    libs: Vec<String>,
    artists: Table,
    albums: Table,
    tracks: Table,
}

impl Music {
    /// Lit l'index SQLite (sans les objets de l'app), dans l'ordre alphabétique.
    pub fn load(c: &Connection) -> rusqlite::Result<Music> {
        let mut libs: Vec<String> = Vec::new();
        // Artiste du titre, s'il n'est pas celui de l'album : il n'a pas de colonne, mais il est en
        // tête de la clé texte (« artiste|album|titre »).
        let sql = [
            "SELECT lib, dkey, title, title_sort, '', 0, '' FROM artists ORDER BY sort_key, rowid",
            "SELECT lib, dkey, title, parent_title, '', year, '' FROM albums ORDER BY sort_key, rowid",
            "SELECT lib, dkey, title, gp_title, parent_title, 0, tkey FROM tracks ORDER BY sort_key, rowid",
        ];
        let mut tables = Vec::new();
        for sql in sql {
            let mut t = Table::default();
            let mut groups: HashMap<Box<str>, u32> = HashMap::new();
            let mut st = c.prepare(sql)?;
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                let text = |i: usize| r.get_ref(i).ok().and_then(|v| v.as_str().ok()).unwrap_or("");
                let lib = text(0);
                let l = libs.iter().position(|x| x == lib).unwrap_or_else(|| {
                    libs.push(lib.into());
                    libs.len() - 1
                });
                let next = groups.len() as u32;
                let g = *groups.entry(text(1).into()).or_insert_with(|| {
                    t.dkeys.push(text(1).into());
                    next
                });
                t.rows.push((l as u32, g));
                let (title, second, album) = (text(2), text(3), text(4));
                let own = track_artist(text(6), album, title);
                let own = if own == crate::norm(second) { String::new() } else { own };
                let year: i64 = r.get::<_, Option<i64>>(5)?.unwrap_or(0);
                t.catalog.add(&[title, second, album, &own], year);
            }
            t.catalog = t.catalog.done();
            tables.push(t);
        }
        let mut it = tables.into_iter();
        let mut next = || it.next().unwrap_or_default();
        let (artists, albums, tracks) = (next(), next(), next());
        Ok(Music { libs, artists, albums, tracks })
    }

    /// Lignes en mémoire (artistes, albums, titres).
    pub fn len(&self) -> (usize, usize, usize) {
        (self.artists.rows.len(), self.albums.rows.len(), self.tracks.rows.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == (0, 0, 0)
    }

    /// Recherche dans les bibliothèques données. None : abandonnée.
    pub fn search(&self, q: &Query, libs: &[String], limits: Limits, stop: &AtomicBool) -> Option<MusicFound> {
        let keep: Vec<bool> = self.libs.iter().map(|l| libs.contains(l)).collect();
        let lists = [(&self.artists, limits.artists), (&self.albums, limits.albums), (&self.tracks, limits.tracks)]
            .into_iter()
            .map(|(t, limit)| Some((t.best(q, &keep, stop)?, limit, t)))
            .collect::<Option<Vec<_>>>()?;
        let clean = lists.iter().any(|(l, _, _)| l.first().is_some_and(|x| !approx(x.0)));
        let mut out = lists.into_iter().map(|(mut l, limit, t)| {
            cap(&mut l, clean, |x| x.0);
            l.truncate(limit);
            l.into_iter().map(|(score, _, g)| Found { dkey: t.dkeys[g as usize].to_string(), score }).collect::<Vec<_>>()
        });
        let mut next = || out.next().unwrap_or_default();
        Some(MusicFound { artists: next(), albums: next(), tracks: next() })
    }
}

impl Table {
    /// (score, rang, groupe), une fois par groupe, les meilleurs d'abord.
    fn best(&self, q: &Query, keep: &[bool], stop: &AtomicBool) -> Option<Vec<(u32, usize, u32)>> {
        let mut best: HashMap<u32, (u32, usize)> = HashMap::new();
        for h in self.catalog.find(q, stop)? {
            let (lib, g) = self.rows[h.at];
            if keep[lib as usize] {
                let e = best.entry(g).or_insert((h.score, h.at));
                *e = (*e).min((h.score, h.at));
            }
        }
        let mut l: Vec<(u32, usize, u32)> = best.into_iter().map(|(g, (s, at))| (s, at, g)).collect();
        l.sort_unstable();
        Some(l)
    }
}

/// Épisodes de l'index, en mémoire.
#[derive(Default)]
pub struct Episodes {
    libs: Vec<String>,
    /// Bibliothèque (rang dans `libs`) et ligne SQLite.
    rows: Vec<(usize, i64)>,
    catalog: Catalog,
}

impl Episodes {
    pub fn load(c: &Connection) -> rusqlite::Result<Episodes> {
        let mut out = Episodes::default();
        let mut st = c.prepare("SELECT lib, rowid, title, show, year FROM episodes ORDER BY show, season, idx, rowid")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let lib: String = r.get(0)?;
            let l = out.libs.iter().position(|x| *x == lib).unwrap_or_else(|| {
                out.libs.push(lib);
                out.libs.len() - 1
            });
            out.rows.push((l, r.get(1)?));
            out.catalog.add(&[&r.get::<_, String>(2)?, &r.get::<_, String>(3)?], r.get(4)?);
        }
        out.catalog = out.catalog.done();
        Ok(out)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Épisodes trouvés par leur titre, seul ou avec celui de la série (« friends thanksgiving »).
    /// Le nom de la série seul ne suffit pas : c'est la série qui répond, pas ses 200 épisodes.
    /// Les copies d'un même épisode sont toutes rendues, à regrouper. None : abandonnée.
    pub fn search(&self, c: &Connection, q: &Query, libs: &[String], limit: usize, stop: &AtomicBool) -> Option<rusqlite::Result<Vec<(u32, Episode)>>> {
        let keep: Vec<bool> = self.libs.iter().map(|l| libs.contains(l)).collect();
        let mut hits = self.catalog.find(q, stop)?;
        hits.retain(|h| keep[self.rows[h.at].0]);
        hits.sort_by_key(|h| (h.score, h.at));
        let clean = hits.first().is_some_and(|h| !approx(h.score));
        let read = || {
            let mut st = c.prepare(
                "SELECT lib, rk, machine_id, title, show, show_rk, season, idx, year, duration, thumb, tmdb, imdb, tvdb FROM episodes WHERE rowid=?1",
            )?;
            // Séries qui répondent à elles seules, déjà jugées.
            let mut alone: HashMap<String, bool> = HashMap::new();
            let mut out: Vec<(u32, Episode)> = Vec::new();
            for h in hits {
                if out.len() >= limit || stop.load(Ordering::Relaxed) {
                    break;
                }
                let mut rows = st.query([self.rows[h.at].1])?;
                let Some(r) = rows.next()? else { continue };
                let e = Episode {
                    lib: r.get(0)?, rk: r.get(1)?, machine_id: r.get(2)?, title: r.get(3)?, show: r.get(4)?, show_rk: r.get(5)?, season: r.get(6)?,
                    idx: r.get(7)?, year: r.get(8)?, duration: r.get(9)?, thumb: r.get(10)?, tmdb: r.get(11)?, imdb: r.get(12)?, tvdb: r.get(13)?,
                };
                let show = *alone.entry(e.show.clone()).or_insert_with(|| q.score(&[&e.show]).is_some());
                if !show || q.score(&[&e.title]).is_some() {
                    out.push((h.score, e));
                }
            }
            cap(&mut out, clean, |x| x.0);
            Ok(out)
        };
        Some(read())
    }
}

/// Artiste d'un titre d'après sa clé texte, normalisé ; vide si la clé manque.
fn track_artist(tkey: &str, album: &str, title: &str) -> String {
    if tkey.is_empty() {
        return String::new();
    }
    let end = format!("|{}|{}", crate::norm(album), crate::norm(title));
    tkey.strip_suffix(end.as_str()).unwrap_or("").to_string()
}

/// Lignes des groupes trouvés, dans l'ordre demandé : `[[copie, …], …]`, dans la forme de
/// [`crate::query`]. Un groupe disparu depuis donne une liste vide.
pub fn groups(c: &Connection, kind: &str, found: &[Found], libs: &[String], shape: Shape) -> rusqlite::Result<Vec<Vec<Value>>> {
    let table = match kind {
        "artists" | "albums" => kind,
        _ => "tracks",
    };
    let list = |l: Vec<&str>| serde_json::to_string(&l).unwrap_or_else(|_| "[]".into());
    let libs = list(libs.iter().map(String::as_str).collect());
    let keys = list(found.iter().map(|f| f.dkey.as_str()).collect());
    let own = if shape == Shape::Obj { " AND obj IS NOT NULL" } else { "" };
    let mut st = c.prepare(&format!(
        "SELECT dkey, {} FROM {table} WHERE dkey IN (SELECT value FROM json_each(?1)) AND lib IN (SELECT value FROM json_each(?2)){own}",
        crate::copy_sql(table, shape)
    ))?;
    let mut by: HashMap<String, Vec<Value>> = HashMap::new();
    for r in st.query_map(params![keys, libs], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (k, j) = r?;
        by.entry(k).or_default().push(serde_json::from_str(&j).unwrap_or(Value::Null));
    }
    Ok(found.iter().map(|f| by.remove(&f.dkey).unwrap_or_default()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Row;

    const GO: AtomicBool = AtomicBool::new(false);

    fn films() -> (Catalog, Vec<[&'static str; 2]>) {
        let l = vec![
            ["Interstellar", ""], ["1917", ""], ["1918", ""], ["Øresund", "Broen"], ["Le Voyage de Chihiro", "Sen to Chihiro no kamikakushi"],
            ["Matrix", "The Matrix"], ["Matrix Reloaded", ""], ["Dune", ""], ["Punk", ""], ["Pink", ""], ["Bohemian Rhapsody", ""],
            ["Matric A", ""], ["Matric B", ""], ["Matric C", ""], ["Matric D", ""],
        ];
        let mut c = Catalog::default();
        l.iter().for_each(|f| c.add(f, 2021));
        (c.done(), l)
    }

    #[test]
    fn catalogue() {
        let (c, l) = films();
        let s = |q: &str| c.search(&Query::new(q), 50, &GO).unwrap().iter().map(|h| l[h.at][0]).collect::<Vec<_>>();
        assert_eq!(s("intersellar"), ["Interstellar"]);
        assert_eq!(s("intresel"), ["Interstellar"], "mot pas fini, avec une faute");
        assert_eq!(s("bohemain rapsody"), ["Bohemian Rhapsody"]);
        assert_eq!(s("oresund"), ["Øresund"]);
        assert_eq!(s("Øresund"), ["Øresund"]);
        assert_eq!(s("1917"), ["1917"]);
        assert_eq!(s("dune 2021"), ["Dune"]);
        assert_eq!(s("punk"), ["Punk"]);
        assert_eq!(s("chihiro voyage"), ["Le Voyage de Chihiro"]);
        assert_eq!(s("sen to chihiro"), ["Le Voyage de Chihiro"], "titre d'origine");
        assert_eq!(s("matrix"), ["Matrix", "Matrix Reloaded", "Matric A", "Matric B", "Matric C"], "approchés à la fin, trois au plus");
        assert!(s("  ").is_empty());
        assert!(c.search(&Query::new("matrix"), 50, &AtomicBool::new(true)).is_none(), "abandonnée");
    }

    #[test]
    fn meme_score_que_la_liste() {
        let (c, l) = films();
        for q in ["matrix", "matirx", "the matrix", "1917", "dune 2021", "bohem rap", "chihiro sen", "pink", "oresund", "le"] {
            let q = Query::new(q);
            let hits = c.find(&q, &GO).unwrap();
            for (at, f) in l.iter().enumerate() {
                assert_eq!(hits.iter().find(|h| h.at == at).map(|h| h.score), q.score_year(f, 2021), "{f:?}");
            }
        }
    }

    #[test]
    fn musique() {
        let c = Connection::open_in_memory().unwrap();
        crate::init(&c).unwrap();
        let t = |rk: &str, title: &str, artist: &str, by: &str, album: &str| Row {
            rk: rk.into(), title: title.into(), artist: artist.into(), gp_title: by.into(), parent_title: album.into(), obj: Some(format!(r#"{{"id":"{rk}"}}"#)), ..Default::default()
        };
        let a = |rk: &str, title: &str| Row { rk: rk.into(), title: title.into(), ..Default::default() };
        crate::upsert_rows(&c, "artists", "p/1", "p", 1, &[a("1", "Ben PLG"), a("2", "Ben Harper"), a("3", "Radiohead"), a("4", "Queen")]).unwrap();
        crate::upsert_rows(&c, "tracks", "p/1", "p", 1, &[
            t("10", "Dans nos yeux", "", "Ben PLG", "Réalité rap musique"),
            t("11", "Épisode 28 : Les Globzoule", "", "Pen of Chaos", "Naheulbeuk"),
            t("12", "Bohemian Rhapsody", "", "Queen", "A Night at the Opera"),
            t("13", "Creep", "Radiohead", "Artistes divers", "Compilation"),
        ]).unwrap();
        crate::upsert_rows(&c, "tracks", "s", "s", 1, &[t("x", "Bohemian Rhapsody", "", "Queen", "A Night at the Opera")]).unwrap();
        crate::link_sources(&c).unwrap();
        let m = Music::load(&c).unwrap();
        let libs: Vec<String> = vec!["p/1".into(), "s".into()];
        let ids = |q: &str, libs: &[String]| {
            let f = m.search(&Query::new(q), libs, Limits::default(), &GO).unwrap();
            let g = groups(&c, "tracks", &f.tracks, libs, Shape::Obj).unwrap();
            (f.artists.len(), g.iter().map(|g| g.iter().map(|x| x["obj"]["id"].as_str().unwrap().to_string()).collect::<Vec<_>>()).collect::<Vec<_>>())
        };
        assert_eq!(ids("ben plg", &libs), (1, vec![vec!["10".to_string()]]));
        assert_eq!(ids("radiohaed", &libs), (1, vec![vec!["13".to_string()]]), "artiste d'un titre de compilation");
        assert_eq!(ids("bohemain rapsody", &libs), (0, vec![vec!["12".to_string(), "x".to_string()]]), "les copies ensemble");
        assert_eq!(ids("bohemain rapsody", &libs[1..]), (0, vec![vec!["x".to_string()]]), "bibliothèques choisies seulement");
        assert!(m.search(&Query::new("queen"), &libs, Limits::default(), &AtomicBool::new(true)).is_none());
    }

    #[test]
    fn episodes() {
        let c = Connection::open_in_memory().unwrap();
        crate::init(&c).unwrap();
        let e = |lib: &str, rk: &str, show: &str, idx: i64, title: &str| Episode { lib: lib.into(), rk: rk.into(), show: show.into(), idx, title: title.into(), ..Default::default() };
        crate::upsert_episodes(&c, 1, &[
            e("p/2", "1", "Radiohead Stories", 1, "Creep"),
            e("p/2", "2", "Radiohead Stories", 2, "Øresund"),
            e("p/2", "3", "Broen", 1, "Radiohead"),
            e("s/2", "4", "Broen", 1, "Radiohead"),
        ]).unwrap();
        let all = Episodes::load(&c).unwrap();
        let libs: Vec<String> = vec!["p/2".into()];
        let ids = |q: &str| all.search(&c, &Query::new(q), &libs, 20, &GO).unwrap().unwrap().into_iter().map(|x| x.1.rk).collect::<Vec<_>>();
        assert_eq!(ids("radiohaed"), ["3"], "pas tous les épisodes de la série du même nom");
        assert_eq!(ids("oresund"), ["2"]);
        assert_eq!(ids("radiohead creep"), ["1"]);
        assert_eq!(crate::due(&c, &libs, 0).unwrap(), libs, "jamais lue");
    }
}

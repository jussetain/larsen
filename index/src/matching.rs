//! Correspondance de la recherche, la même pour la musique et la vidéo, sur les deux applications.
//!
//! Chaque mot saisi doit répondre à quelque chose : mot entier, début de mot, ou mot approché
//! (une lettre fausse, manquante, en trop, ou deux lettres inversées). Classement : exact, début
//! de mot, approché ; un résultat approché ([`approx`]) ne passe jamais devant un autre.
//!
//! Fautes admises par mot, réglées sur essais :
//! - jusqu'à 3 lettres : aucune (« Pen » ne répond pas à « Ben ») ;
//! - 4 lettres : une, mais pas une lettre remplacée (« punk » donnerait « pink ») ;
//! - 5 à 7 lettres : une ; 8 et plus : deux ;
//! - jusqu'à 5 lettres, la première doit être juste (« hello » donnerait « cello ») ;
//! - un nombre ou une année : jamais (« 1917 » ne donne pas « 1918 »).
//!
//! Pour une liste courte : [`Query::score`]. Pour un catalogue : [`crate::search`], même score.

use crate::fold;
use serde_json::Value;

/// Champ d'une réponse de serveur (chaîne ou nombre), vide si absent.
fn field(v: &Value, k: &str) -> String {
    match &v[k] {
        Value::String(x) => x.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// Mots de liaison : facultatifs s'il reste au moins un autre mot (« the beatles » → « Beatles »).
const LINKS: &[&str] = &["the", "a", "an", "of", "and", "le", "la", "les", "l", "un", "une", "de", "du", "des", "d", "et", "feat", "ft"];

/// Un mot saisi ou affiché (sans espace) : ses parties et sa forme collée (« AC/DC » → ac, dc, acdc).
pub(crate) struct Word {
    pub parts: Vec<String>,
    pub joined: String,
}

/// Lettres comparées : sans accent, et ø, œ, æ, ß… repliées (o, oe, ae, ss). Ne sert qu'à la
/// recherche : les clés de dédoublonnage gardent `norm`.
pub(crate) fn words(x: &str) -> Vec<Word> {
    let mut flat = String::with_capacity(x.len());
    for c in fold(x).chars() {
        match c {
            'ð' => flat.push('d'),
            'þ' => flat.push_str("th"),
            'ı' => flat.push('i'),
            c => flat.push(c),
        }
    }
    flat.split(' ')
        .map(|w| {
            let parts: Vec<String> = w.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()).map(String::from).collect();
            Word { joined: parts.concat(), parts }
        })
        .filter(|w| !w.joined.is_empty())
        .collect()
}

const PREFIX: u32 = 1;
const TYPO: u32 = 100;
/// Première lettre fausse : rare, donc moins sûr.
const FIRST: u32 = 50;
/// Faute dans un mot pas encore fini.
const OPEN: u32 = 20;
/// Au-delà, un mot n'est comparé qu'exactement.
const MAX_LEN: usize = 40;

/// Score d'un résultat approché (au moins une faute dans la saisie).
pub fn approx(score: u32) -> bool {
    score >= 2 * TYPO && score != u32::MAX
}

/// Résultats approchés gardés par liste quand il y a déjà des résultats sans faute.
pub const MAX_APPROX: usize = 3;

/// Un des mots cherchés (forme collée ou partie), prêt à être comparé.
pub(crate) struct Atom {
    pub text: String,
    chars: Vec<char>,
    mask: u64,
    /// Fautes admises (voir l'en-tête).
    allowed: usize,
    /// Dernier mot, peut-être en cours de frappe : une faute est admise aussi dans un début de mot.
    open: bool,
    /// Écriture sans espaces entre les mots (japonais, chinois…) : cherchée n'importe où.
    dense: bool,
}

/// Ensemble des lettres d'un mot, pour écarter vite ceux qui ne peuvent pas répondre.
pub(crate) fn mask(t: &str) -> u64 {
    t.chars().fold(0, |m, c| m | 1 << (c as u32 % 64))
}

impl Atom {
    fn new(q: &str, last: bool) -> Self {
        let chars: Vec<char> = q.chars().collect();
        let allowed = match chars.len() {
            0..=3 => 0,
            _ if q.chars().any(char::is_numeric) => 0,
            4..=7 => 1,
            8..=MAX_LEN => 2,
            _ => 0,
        };
        Atom { text: q.into(), mask: mask(q), allowed, open: last && chars.len() >= 5, dense: chars.iter().any(|&c| c as u32 >= 0x2E80), chars }
    }

    /// Coût face à un mot affiché : exact 0, début de mot 1, puis 100 par faute et les réserves
    /// ci-dessus. None : sans rapport. `m` : `mask(t)`.
    pub fn cost(&self, t: &str, m: u64) -> Option<u32> {
        if (self.mask & !m).count_ones() as usize > self.allowed {
            return None;
        }
        if t.starts_with(&self.text) {
            return Some(if t.len() == self.text.len() { 0 } else { PREFIX });
        }
        if self.dense && t.contains(&self.text) {
            return Some(PREFIX);
        }
        if self.allowed == 0 || t.len() + self.allowed < self.chars.len() {
            return None;
        }
        self.near(t)
    }

    /// Distance d'édition bornée (deux lettres voisines inversées : une seule faute).
    fn near(&self, t: &str) -> Option<u32> {
        let (q, n, max) = (&self.chars, self.chars.len(), self.allowed);
        // Au-delà de n + max lettres, seule la fin d'un mot en cours de frappe reste à lire.
        let mut buf = ['\0'; MAX_LEN + 3];
        let (mut len, mut longer) = (0, false);
        for c in t.chars() {
            if c.is_numeric() {
                return None;
            }
            if len == n + max {
                longer = true;
                break;
            }
            buf[len] = c;
            len += 1;
        }
        let t = &buf[..len];
        if len < 4 || len + max < n || (longer && !self.open) {
            return None;
        }
        let first = q[0] == t[0] || (q[0] == t[1] && q[1] == t[0]);
        if !first && n <= 5 {
            return None;
        }
        let mut rows = [[0u8; MAX_LEN + 4]; 3];
        for j in 0..=len {
            rows[0][j] = j as u8;
        }
        let mut low = 0;
        for i in 1..=n {
            let (cur, prev, before) = (i % 3, (i + 2) % 3, (i + 1) % 3);
            rows[cur][0] = i as u8;
            let mut min = i as u8;
            for j in 1..=len {
                let mut v = (rows[prev][j] + 1).min(rows[cur][j - 1] + 1).min(rows[prev][j - 1] + (q[i - 1] != t[j - 1]) as u8);
                if i > 1 && j > 1 && q[i - 1] == t[j - 2] && q[i - 2] == t[j - 1] {
                    v = v.min(rows[before][j - 2] + 1);
                }
                rows[cur][j] = v;
                min = min.min(v);
            }
            if min as usize > max && low as usize > max {
                return None;
            }
            low = min;
        }
        let end = &rows[n % 3];
        let extra = if first { 0 } else { FIRST };
        let whole = if longer { usize::MAX } else { end[len] as usize };
        // Quatre lettres : une lettre remplacée ne passe pas (mêmes lettres : c'est une inversion).
        let swapped = n != 4 || len != 4 || {
            let (mut a, mut b) = (q.clone(), t.to_vec());
            a.sort_unstable();
            b.sort_unstable();
            a == b
        };
        if whole <= max && swapped {
            return Some(TYPO * whole as u32 + extra);
        }
        if !self.open {
            return None;
        }
        // Début de mot approché : il doit finir par la dernière lettre tapée (ou les deux
        // dernières, inversées), sinon « hello » répondrait à tous les « hell… ».
        (2..len + longer as usize)
            .filter(|&j| t[j - 1] == q[n - 1] || (t[j - 1] == q[n - 2] && t[j - 2] == q[n - 1]))
            .map(|j| end[j] as usize)
            .min()
            .filter(|&d| d <= max)
            .map(|d| TYPO * d as u32 + OPEN + extra)
    }
}

/// Un mot saisi : sa forme collée, ses parties s'il en a plusieurs (rangs dans `Query::atoms`).
struct Typed {
    joined: usize,
    parts: Vec<usize>,
    link: bool,
}

pub struct Query {
    words: Vec<Typed>,
    pub(crate) atoms: Vec<Atom>,
    pub(crate) joined: String,
}

impl Query {
    pub fn new(q: &str) -> Self {
        let list = words(q);
        let joined = list.iter().map(|w| w.joined.as_str()).collect();
        let last = list.len().saturating_sub(1);
        let (mut typed, mut atoms) = (Vec::new(), Vec::new());
        for (i, w) in list.iter().enumerate() {
            let mut add = |t: &str, open: bool| {
                atoms.push(Atom::new(t, open));
                atoms.len() - 1
            };
            let whole = add(&w.joined, i == last);
            let end = w.parts.len() - 1;
            let parts = if end == 0 { Vec::new() } else { w.parts.iter().enumerate().map(|(k, p)| add(p, i == last && k == end)).collect() };
            typed.push(Typed { joined: whole, parts, link: LINKS.contains(&w.joined.as_str()) });
        }
        Self { words: typed, atoms, joined }
    }

    /// Rien à comparer : saisie vide ou faite de ponctuation.
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Pertinence d'un élément (0 = la meilleure), d'après ses champs, le nom ou le titre en
    /// premier. None si un des mots saisis n'y est pas.
    pub fn score(&self, fields: &[&str]) -> Option<u32> {
        self.score_year(fields, 0)
    }

    /// Comme `score`, avec l'année de l'œuvre (0 : inconnue) : « dune 2021 ». L'année compte
    /// comme un mot, exacte, et seulement à côté d'un autre mot trouvé dans les champs.
    pub fn score_year(&self, fields: &[&str], year: i64) -> Option<u32> {
        // Que de la ponctuation (« !!! ») : rien à comparer mot à mot, on laisse le serveur juger.
        if self.is_empty() {
            return Some(0);
        }
        let fields: Vec<Vec<Word>> = fields.iter().map(|f| words(f)).collect();
        let texts: Vec<String> = fields.iter().map(|f| f.iter().map(|w| w.joined.as_str()).collect()).collect();
        let whole = texts.iter().position(|t| *t == self.joined);
        let targets: Vec<(&str, u64)> =
            fields.iter().flatten().flat_map(|w| std::iter::once(&w.joined).chain(if w.parts.len() > 1 { w.parts.as_slice() } else { &[] })).map(|t| (t.as_str(), mask(t))).collect();
        let best = |a: usize| targets.iter().filter_map(|&(t, m)| self.atoms[a].cost(t, m)).min();
        self.total(best, whole, || texts.first().is_some_and(|t| t.starts_with(&self.joined)), year)
    }

    /// Score d'après le meilleur coût de chaque mot cherché. `whole` : rang du champ égal à toute
    /// la saisie ; `starts` : le titre commence par elle.
    pub(crate) fn total(&self, best: impl Fn(usize) -> Option<u32>, whole: Option<usize>, starts: impl Fn() -> bool, year: i64) -> Option<u32> {
        // Champ entier (« acdc » pour « AC DC ») : le titre d'abord, puis l'artiste ou l'album.
        if let Some(i) = whole {
            return Some(i.min(1) as u32);
        }
        let (mut sum, mut found, mut dated, mut missing_link) = (0, false, false, false);
        for w in &self.words {
            let split = if w.parts.is_empty() { None } else { w.parts.iter().map(|&p| best(p)).sum::<Option<u32>>() };
            match best(w.joined).into_iter().chain(split).min() {
                Some(c) => {
                    sum += c;
                    found |= !w.link;
                }
                None if w.link => {
                    sum += PREFIX;
                    missing_link = true;
                }
                None if year > 0 && self.atoms[w.joined].text == year.to_string() => dated = true,
                None => return None,
            }
        }
        // Rien que des mots de liaison (« the d ») : ils doivent tous être là. Une année seule
        // ne répond pas à toutes les œuvres de cette année.
        if !found && (missing_link || dated) {
            return None;
        }
        // À qualité égale, un titre qui commence par la recherche passe devant.
        Some(2 + sum * 2 + !starts() as u32)
    }

    /// Les meilleurs d'abord ; à égalité, l'ordre reçu. Sans score : à la fin.
    pub fn sort<T>(&self, mut list: Vec<T>, score: impl Fn(&T) -> Option<u32>) -> Vec<T> {
        list.sort_by_cached_key(|x| score(x).unwrap_or(u32::MAX));
        list
    }
}

/// Éléments d'une réponse de serveur, avec leurs champs de comparaison lus dans le JSON (`keys`).
/// Sans recherche tapée (`q` absent), tout est gardé dans l'ordre reçu.
pub fn pick<T>(q: Option<&Query>, list: &[&Value], keys: &[&str], make: impl Fn(&Value) -> T) -> Vec<T> {
    let mut out: Vec<(u32, T)> = Vec::new();
    for m in list {
        let fields: Vec<String> = keys.iter().map(|k| field(m, k)).collect();
        let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
        if let Some(score) = q.map_or(Some(0), |q| q.score(&fields)) {
            out.push((score, make(m)));
        }
    }
    out.sort_by_key(|x| x.0);
    out.into_iter().map(|x| x.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(q: &str, fields: &[&str]) -> bool {
        Query::new(q).score(fields).is_some()
    }

    #[test]
    fn unrelated() {
        for f in [
            ["beinG dry blows my hiGh.", "Phony Ppl"],
            ["Épisode 28 : Les Globzoule", "Pen of Chaos"],
            ["Song That Might Play When", "Toby Fox"],
            ["Épisode 24 : Le Plan de Zan", "Pen of Chaos"],
        ] {
            assert!(!hit("Ben plg", &f), "{f:?}");
        }
        assert!(!hit("Ben plg", &["Diamonds on the Inside", "Ben Harper"]), "un seul mot sur deux");
        assert!(!hit("punk", &["Pink Moon", "Nick Drake"]), "mot court : pas de faute admise");
        assert!(!hit("2001", &["2011"]));
        assert!(!hit("1917", &["1918"]));
        assert!(!hit("hello", &["Cello Suites"]), "première lettre d'un mot court");
        assert!(!hit("hello", &["Hellfire"]), "un début de mot approché garde la dernière lettre");
        for (q, t) in [("ben", "Pen"), ("abc", "abd"), ("zz", "ZZZ Top")] {
            assert_eq!(hit(q, &[t]), t.to_lowercase().starts_with(q), "mot court : aucun approché ({q})");
        }
        assert!(!hit("the zzz", &["The Wall", "Pink Floyd"]));
        assert!(!hit("the de", &["The Wall", "Pink Floyd"]));
    }

    #[test]
    fn related() {
        assert!(hit("Ben plg", &["Dans nos yeux", "Ben PLG"]));
        assert!(hit("ben", &["Benny and the Jets"]), "début de mot");
        assert!(hit("beyonce", &["Halo", "Beyoncé"]));
        assert!(hit("ÉTÉ 67", &["ete 67"]));
        assert!(hit("punk daft", &["Daft Punk"]), "désordre");
        assert!(hit("stromae papaoutai", &["Papaoutai", "Stromae", "Racine carrée"]), "artiste et titre");
        assert!(hit("stromea", &["Papaoutai", "Stromae"]), "lettres inversées");
        assert!(hit("metalica", &["Metallica"]));
        assert!(hit("the beatles", &["Help!", "Beatles"]));
        assert!(hit("acdc", &["Thunderstruck", "AC/DC"]));
        assert!(hit("ac dc", &["Thunderstruck", "AC/DC"]));
        assert!(hit("ac/dc", &["Thunderstruck", "AC DC"]));
        assert!(hit("jay z", &["99 Problems", "JAY-Z"]));
        assert!(hit("dont stop", &["Don't Stop Me Now", "Queen"]));
        assert!(hit("don’t stop", &["Don't Stop Me Now", "Queen"]), "apostrophe courbe");
        assert!(hit("queen's gambit", &["Le Jeu de la dame", "The Queen’s Gambit"]));
        assert!(hit("amour", &["L’amour toujours"]));
        assert!(hit("coeur", &["Cœur de pirate"]));
        assert!(hit("ヒカル", &["First Love", "宇多田ヒカル"]));
        assert!(hit("!!!", &["Louden Up Now", "!!!"]));
        assert!(hit("the", &["The Wall"]));
    }

    #[test]
    fn fautes() {
        for (q, t) in [
            ("radiohaed", "Radiohead"),
            ("bohemain rapsody", "Bohemian Rhapsody"),
            ("rapsody bohemain", "Bohemian Rhapsody"),
            ("intersellar", "Interstellar"),
            ("qeen", "Queen"),
            ("abab", "ABBA"),
            ("colplay", "Coldplay"),
            ("coldpplay", "Coldplay"),
            ("boldplay", "Coldplay"),
            ("radioha", "Radiohead"), // mot pas fini, avec une faute
        ] {
            assert!(hit(q, &[t]), "{q} → {t}");
        }
        for q in ["radiohaed", "intersellar", "coldpplay"] {
            assert!(approx(Query::new(q).score(&["Radiohead", "Interstellar", "Coldplay"]).unwrap()));
        }
        assert!(!approx(Query::new("radio").score(&["Radiohead"]).unwrap()));
        assert!(!hit("radiohaed creep", &["Karma Police", "Radiohead"]), "chaque mot doit répondre");
    }

    #[test]
    fn lettres_speciales() {
        for (plain, name) in [("oresund", "Øresund"), ("coeur", "Cœur"), ("aeon", "Æon"), ("strasse", "Straße"), ("lodz", "Łódź"), ("dorde", "Đorđe")] {
            assert_eq!(Query::new(plain).score(&[name]), Some(0), "{plain} → {name}");
            assert_eq!(Query::new(name).score(&[name]), Some(0), "{name} → {name}");
            assert_eq!(Query::new(name).score(&[plain]), Some(0), "{name} → {plain}");
            assert_eq!(Query::new(plain).score(&["X", name]), Some(1));
        }
    }

    #[test]
    fn annees() {
        let s = |q: &str, t: &str, y: i64| Query::new(q).score_year(&[t], y);
        assert_eq!(s("1917", "1917", 2019), Some(0));
        assert!(s("1917", "1918", 1917).is_none(), "l'année seule ne suffit pas");
        assert!(s("dune 2021", "Dune", 2021).is_some());
        assert!(s("dune 2021", "Dune", 1984).is_none());
        assert!(s("the 2021", "Dune", 2021).is_none());
    }

    #[test]
    fn best_first() {
        let l = vec![["Hellos", "X"], ["Say Hello", "X"], ["Hallo", "X"], ["Autre", "Hello"], ["Hello", "X"], ["Hello You", "X"]];
        let q = Query::new("hello");
        let v = q.sort(l, |x| q.score(x));
        assert_eq!(v.iter().map(|x| x[0]).collect::<Vec<_>>(), ["Hello", "Autre", "Hello You", "Say Hello", "Hellos", "Hallo"]);
    }
}

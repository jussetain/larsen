//! Mesure de la recherche sur un catalogue inventé (aucune donnée réelle).
//! `cargo run --release -p larsen-index --example mesure -- [titres] [albums] [artistes] [vidéos]`

use larsen_index::matching::Query;
use larsen_index::search::{groups, Catalog, Limits, Music};
use larsen_index::{init, link_sources, rusqlite::Connection, upsert_rows, Row, Shape};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// Suite pseudo-aléatoire fixe : la même mesure à chaque lancement.
struct Rand(u64);
impl Rand {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

const SYL: &[&str] = &["ba", "ker", "lo", "mi", "ran", "tes", "vo", "chi", "del", "fa", "gur", "hé", "jo", "nal", "pir", "quo", "sa", "tou", "wen", "zy", "cra", "blu", "østre", "in", "or"];

/// Mots inventés de 2 à 10 lettres environ ; les premiers sont les plus fréquents.
fn vocabulary(r: &mut Rand, n: usize) -> Vec<String> {
    (0..n).map(|_| (0..1 + r.next(4)).map(|_| SYL[r.next(SYL.len())]).collect::<String>()).collect()
}

fn title(r: &mut Rand, v: &[String], max: usize) -> String {
    (0..1 + r.next(max))
        .map(|_| {
            let top = v.len() >> r.next(8);
            v[r.next(top.max(1))].as_str()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn main() {
    let arg = |i: usize, d: usize| std::env::args().nth(i).and_then(|x| x.parse().ok()).unwrap_or(d);
    let (tracks, albums, artists, videos) = (arg(1, 50_000), arg(2, 5_000), arg(3, 2_000), arg(4, 5_000));
    let mut r = Rand(42);
    let v = vocabulary(&mut r, 40_000);
    let mut names: Vec<String> = (0..artists).map(|_| title(&mut r, &v, 2)).collect();
    names[artists / 2] = "Radiohead".into();
    let c = Connection::open_in_memory().unwrap();
    init(&c).unwrap();
    let obj = Some(r#"{"id":"1"}"#.to_string());
    let rows: Vec<Row> = names.iter().enumerate().map(|(i, n)| Row { rk: format!("a{i}"), title: n.clone(), obj: obj.clone(), ..Default::default() }).collect();
    upsert_rows(&c, "artists", "l", "s", 1, &rows).unwrap();
    let discs: Vec<(String, usize)> = (0..albums).map(|_| (title(&mut r, &v, 4), r.next(artists))).collect();
    let rows: Vec<Row> = discs
        .iter()
        .enumerate()
        .map(|(i, (t, a))| Row { rk: format!("b{i}"), title: t.clone(), parent_title: names[*a].clone(), year: 1960 + r.next(66) as i64, obj: obj.clone(), ..Default::default() })
        .collect();
    upsert_rows(&c, "albums", "l", "s", 1, &rows).unwrap();
    let rows: Vec<Row> = (0..tracks)
        .map(|i| {
            let (album, a) = &discs[i * albums / tracks];
            let t = if i == tracks / 3 { "Bohemian Rhapsody".into() } else { title(&mut r, &v, 5) };
            Row { rk: format!("t{i}"), title: t, parent_title: album.clone(), gp_title: names[*a].clone(), duration: 200_000, obj: obj.clone(), ..Default::default() }
        })
        .collect();
    upsert_rows(&c, "tracks", "l", "s", 1, &rows).unwrap();
    link_sources(&c).unwrap();

    let t = Instant::now();
    let m = Music::load(&c).unwrap();
    println!("musique : {:?} (artistes, albums, titres), préparée en {:.0} ms", m.len(), t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now();
    let mut films = Catalog::default();
    for i in 0..videos {
        let name = if i == videos / 2 { "Interstellar".into() } else { title(&mut r, &v, 5) };
        films.add(&[&name, &title(&mut r, &v, 5)], 1950 + r.next(76) as i64);
    }
    let films = films.done();
    println!("vidéo : {}, préparée en {:.0} ms", films.len(), t.elapsed().as_secs_f64() * 1e3);

    let (go, libs) = (AtomicBool::new(false), vec!["l".to_string()]);
    println!("{:<34} {:>9} {:>9} {:>9}   résultats", "saisie (chaque lettre)", "médiane", "pire", "vidéo");
    for q in ["radiohaed", "bohemain rapsody", "intersellar", "oresund", "ben plg", "1917", "the sa ba mi lo", "ostre chitou delfa kerlomi"] {
        let (mut times, mut worst_video, mut last) = (Vec::new(), 0f64, String::new());
        for end in q.char_indices().map(|(i, c)| i + c.len_utf8()) {
            for _ in 0..3 {
                let t = Instant::now();
                let q = Query::new(&q[..end]);
                let f = m.search(&q, &libs, Limits::default(), &go).unwrap();
                for (k, l) in [("artists", &f.artists), ("albums", &f.albums), ("tracks", &f.tracks)] {
                    groups(&c, k, l, &libs, Shape::Obj).unwrap();
                }
                times.push(t.elapsed().as_secs_f64() * 1e3);
                let t = Instant::now();
                let n = films.search(&q, 50, &go).unwrap().len();
                worst_video = worst_video.max(t.elapsed().as_secs_f64() * 1e3);
                last = format!("{} artistes, {} albums, {} titres, {n} vidéos", f.artists.len(), f.albums.len(), f.tracks.len());
            }
        }
        times.sort_by(f64::total_cmp);
        println!("{q:<34} {:>6.1} ms {:>6.1} ms {:>6.1} ms   {last}", times[times.len() / 2], times[times.len() - 1], worst_video);
    }
}

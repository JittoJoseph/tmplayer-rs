//! What the titles have in common, as rows: by kind, by language, by how good they are said to
//! be, and by what was watched here. All of it is worked out on this PC.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;

use crate::meta::Work;
use crate::names::language;
use crate::shelf::Title;

/// A title with what is known of it.
#[derive(Clone)]
pub struct Entry {
    pub title: Arc<Title>,
    pub work: Option<Arc<Work>>,
    /// When it was last watched, 0 for never.
    pub watched: u64,
    pub finished: bool,
}

#[derive(Clone, Debug)]
pub struct Row {
    /// Stays the same while the row's titles change.
    pub id: String,
    pub name: String,
    /// Whether Browse has all of it, under the same name.
    pub whole: bool,
    pub titles: Vec<Arc<Title>>,
}

/// A row with fewer says little.
const LEAST: usize = 5;
const MOST: usize = 24;
/// How many of a row are seen without moving it.
const IN_SIGHT: usize = 8;

/// The kinds as people look for them, each from one or more of TMDB's.
const KINDS: &[(&str, &[&str])] = &[
    ("Action and adventure", &["Action", "Adventure"]),
    ("Comedies", &["Comedy"]),
    ("Thrillers", &["Thriller"]),
    ("Crime and mystery", &["Crime", "Mystery"]),
    ("Horror", &["Horror"]),
    ("Romance", &["Romance"]),
    ("Sci-fi and fantasy", &["Sci-Fi", "Fantasy"]),
    ("Dramas", &["Drama"]),
    ("Animation and family", &["Animation", "Family", "Kids"]),
    ("Documentaries", &["Documentary"]),
    ("History and war", &["History", "War", "Western"]),
    ("Music", &["Music"]),
    ("Reality", &["Reality"]),
];

pub const SERIES: &str = "Series";

fn in_kind(w: &Work, genres: &[&str]) -> bool {
    w.genres.iter().any(|g| genres.contains(&g.as_str()))
}

/// How good it is said to be, 0 to 1. A few votes count for little.
fn quality(w: &Work) -> f32 {
    let votes = w.votes as f32;
    ((votes * w.rating + 60.0 * 6.0) / (votes + 60.0) / 10.0).clamp(0.0, 1.0)
}

/// The kinds there is something of.
pub fn kinds(all: &[Entry]) -> Vec<String> {
    let has = |g: &[&str]| all.iter().filter_map(|e| e.work.as_deref()).any(|w| in_kind(w, g));
    KINDS.iter().filter(|(_, g)| has(g)).map(|k| k.0.to_string()).collect()
}

/// The languages two or more titles were made in, the most common first.
pub fn tongues(all: &[Entry]) -> Vec<String> {
    languages(all).into_iter().filter(|(_, n)| *n >= 2).map(|(l, _)| language(&l)).collect()
}

/// What to look at of everything. Nothing chosen is all of it, and what is chosen counts together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pick {
    pub series: bool,
    pub kind: Option<String>,
    pub tongue: Option<String>,
}

impl Pick {
    /// The choice that shows all of a row.
    pub fn of_row(name: &str) -> Pick {
        let name = name.to_string();
        match name.as_str() {
            SERIES => Pick { series: true, ..Default::default() },
            n if KINDS.iter().any(|k| k.0 == n) => Pick { kind: Some(name), ..Default::default() },
            _ => Pick { tongue: Some(name), ..Default::default() },
        }
    }
}

pub fn picked(all: &[Entry], pick: &Pick) -> Vec<Arc<Title>> {
    let genres = pick.kind.as_ref().map(|n| KINDS.iter().find(|k| k.0 == n).map_or(&[][..], |k| k.1));
    let fits = |e: &&Entry| {
        (!pick.series || e.title.show())
            && genres.is_none_or(|g| e.work.as_ref().is_some_and(|w| in_kind(w, g)))
            && pick.tongue.as_ref().is_none_or(|t| e.work.as_ref().is_some_and(|w| !w.language.is_empty() && language(&w.language) == *t))
    };
    all.iter().filter(fits).map(|e| e.title.clone()).collect()
}

/// The languages there are, the most frequent first.
fn languages(all: &[Entry]) -> Vec<(String, usize)> {
    let mut count: HashMap<&str, usize> = HashMap::new();
    for w in all.iter().filter_map(|e| e.work.as_ref()).filter(|w| !w.language.is_empty()) {
        *count.entry(&w.language).or_default() += 1;
    }
    let mut v: Vec<(String, usize)> = count.into_iter().map(|(l, n)| (l.into(), n)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

/// What the viewer leans to: each genre and language with a weight, the latest watched counting
/// most. All weights of a kind add up to 1.
struct Taste {
    genres: HashMap<String, f32>,
    languages: HashMap<String, f32>,
}

impl Taste {
    fn of(watched: &[&Entry]) -> Taste {
        let (mut genres, mut languages) = (HashMap::new(), HashMap::new());
        for (i, w) in watched.iter().take(30).enumerate().filter_map(|(i, e)| Some((i, e.work.as_ref()?))) {
            let weight = 1.0 / (1.0 + i as f32 * 0.15);
            for g in &w.genres {
                *genres.entry(g.clone()).or_insert(0.0) += weight / w.genres.len() as f32;
            }
            *languages.entry(w.language.clone()).or_insert(0.0) += weight;
        }
        for m in [&mut genres, &mut languages] {
            let sum: f32 = m.values().sum();
            m.values_mut().for_each(|v| *v /= sum.max(f32::EPSILON));
        }
        Taste { genres, languages }
    }

    fn likes(&self, w: &Work) -> f32 {
        let g: f32 = w.genres.iter().filter_map(|g| self.genres.get(g)).sum();
        g / (w.genres.len().max(1) as f32).sqrt() + self.languages.get(&w.language).copied().unwrap_or(0.0) * 0.3
    }
}

/// How much two works have in common; 0 when it is not enough to say so.
pub fn kinship(a: &Work, b: &Work) -> f32 {
    let same = a.genres.iter().filter(|g| b.genres.contains(g)).count();
    if same == 0 || same < a.genres.len().min(2) {
        return 0.0;
    }
    let either = a.genres.len() + b.genres.len() - same;
    let tongue = if !a.language.is_empty() && a.language == b.language { 0.35 } else { 0.0 };
    same as f32 / either as f32 + tongue + if a.show == b.show { 0.1 } else { 0.0 } + quality(b) * 0.2
}

/// The rows under "Recently added". `all` has the newest first.
pub fn arrange(all: &[Entry]) -> Vec<Row> {
    let known: Vec<(&Entry, &Work)> = all.iter().filter_map(|e| Some((e, e.work.as_deref()?))).collect();
    let mut watched: Vec<&Entry> = all.iter().filter(|e| e.watched > 0 && e.work.is_some()).collect();
    watched.sort_by_key(|e| Reverse(e.watched));
    let taste = Taste::of(&watched);

    // A title already in sight in another row stands further back in this one.
    let mut shown: HashMap<String, usize> = HashMap::new();
    let mut make = |id: &str, name: &str, whole: bool, mut list: Vec<(f32, &Entry)>| -> Option<Row> {
        if list.len() < LEAST {
            return None;
        }
        let at = |e: &Entry| shown.get(&e.title.key).copied().unwrap_or(0) as f32 * 0.5;
        list.sort_by(|a, b| (b.0 - at(b.1)).total_cmp(&(a.0 - at(a.1))));
        list.truncate(MOST);
        for (_, e) in list.iter().take(IN_SIGHT) {
            *shown.entry(e.title.key.clone()).or_default() += 1;
        }
        Some(Row { id: id.into(), name: name.into(), whole, titles: list.into_iter().map(|l| l.1.title.clone()).collect() })
    };

    let mut rows = vec![];
    if watched.len() >= 3 {
        let liked = known.iter().filter(|(e, _)| e.watched == 0).map(|(e, w)| (taste.likes(w), quality(w), *e)).filter(|p| p.0 > 0.1);
        rows.extend(make("picks", "Picked for you", false, liked.map(|(l, q, e)| (l + q * 0.8, e)).collect()));
    }
    let mut because = vec![];
    for e in watched.iter().take(6) {
        if because.len() == 2 {
            break;
        }
        let w = e.work.as_deref().expect("watched ones have one");
        let near = known.iter().filter(|(o, _)| o.title.key != e.title.key && !o.finished).map(|(o, x)| (kinship(w, x), *o)).filter(|n| n.0 > 0.0).collect();
        because.extend(make(&format!("because {}", e.title.key), &format!("Because you watched {}", w.title), false, near));
    }
    let mut because = because.into_iter();
    rows.extend(because.next());
    rows.extend(make("series", SERIES, true, all.iter().enumerate().filter(|(_, e)| e.title.show()).map(|(i, e)| (-(i as f32), e)).collect()));
    rows.extend(make("best", "Highly rated", false, known.iter().filter(|(_, w)| w.votes >= 50 && w.rating >= 7.4).map(|(e, w)| (quality(w) * 3.0, *e)).collect()));

    // Kinds the viewer leans to first, then the ones with most titles.
    let mut kinds: Vec<(f32, &str, Vec<(f32, &Entry)>)> = KINDS
        .iter()
        .map(|(name, genres)| {
            let list: Vec<_> = known.iter().filter(|(_, w)| in_kind(w, genres)).map(|(e, w)| (quality(w) + taste.likes(w) * 0.3 - if e.finished { 0.6 } else { 0.0 }, *e)).collect();
            let lean: f32 = genres.iter().filter_map(|g| taste.genres.get(*g)).sum();
            (lean * 2.0 + list.len() as f32 / known.len().max(1) as f32, *name, list)
        })
        .collect();
    kinds.sort_by(|a, b| b.0.total_cmp(&a.0));
    // A language that half of everything is in makes no row of its own.
    let mut tongues = languages(all).into_iter().filter(|(_, n)| *n * 2 < known.len()).take(4);
    for (i, (_, name, list)) in kinds.into_iter().enumerate() {
        rows.extend(make(&format!("kind {name}"), name, true, list));
        if i == 1 {
            rows.extend(because.next());
        }
        if i % 2 == 1 {
            if let Some((l, _)) = tongues.next() {
                let list = known.iter().filter(|(_, w)| w.language == l).map(|(e, w)| (quality(w), *e)).collect();
                rows.extend(make(&format!("tongue {l}"), &language(&l), true, list));
            }
        }
    }
    let again = watched.iter().filter(|e| e.finished).enumerate().map(|(i, e)| (-(i as f32), *e)).collect();
    rows.extend(make("again", "Watch again", false, again));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::Video;
    use crate::names::parse;
    use crate::shelf::Item;

    fn e(n: i64, genres: &[&str], language: &str, rating: f32) -> Entry {
        let file = format!("Invented Name {n} (2020) 1080p WEBRip.mkv");
        let name = Arc::new(parse(&file, "", 7000, 1 << 30));
        let item = Item { video: Arc::new(Video { chat: 1, message: n, ..Default::default() }), name: name.clone() };
        let work = Work { id: n as u64, title: format!("Invented Name {n}"), genres: genres.iter().map(|g| g.to_string()).collect(), language: language.into(), rating, votes: 900, ..Default::default() };
        Entry { title: Arc::new(Title { key: n.to_string(), name, items: vec![item] }), work: Some(Arc::new(work)), watched: 0, finished: false }
    }

    fn library() -> Vec<Entry> {
        let mut all: Vec<Entry> = (0..8).map(|n| e(n, &["Comedy", "Romance"], "ml", 6.0 + n as f32 * 0.2)).collect();
        all.extend((10..22).map(|n| e(n, &["Horror", "Thriller"], "en", 5.0 + (n - 10) as f32 * 0.3)));
        all
    }

    fn row<'a>(rows: &'a [Row], id: &str) -> Option<&'a Row> {
        rows.iter().find(|r| r.id == id)
    }

    #[test]
    fn rows_come_from_kinds_and_languages() {
        let rows = arrange(&library());
        assert_eq!(row(&rows, "kind Comedies").unwrap().titles.len(), 8);
        assert_eq!(row(&rows, "kind Horror").unwrap().titles.len(), 12);
        assert_eq!(row(&rows, "tongue ml").unwrap().name, "Malayalam");
        assert!(row(&rows, "kind Music").is_none(), "nothing in it");
        assert!(row(&rows, "picks").is_none() && !rows.iter().any(|r| r.id.starts_with("because")), "nothing was watched");
        // The same titles are not in sight in two rows when there are others.
        let sight = |id: &str| row(&rows, id).unwrap().titles.iter().take(4).map(|t| t.key.clone()).collect::<Vec<_>>();
        assert!(sight("kind Horror").iter().all(|k| !sight("kind Thrillers").contains(k)));
    }

    #[test]
    fn what_was_watched_leads_to_more_of_it() {
        let mut all = library();
        for (i, n) in [0usize, 1, 2].into_iter().enumerate() {
            (all[n].watched, all[n].finished) = (100 - i as u64, true);
        }
        let rows = arrange(&all);
        let because = rows.iter().find(|r| r.id.starts_with("because")).unwrap();
        assert_eq!(because.name, "Because you watched Invented Name 0");
        assert!(because.titles.iter().all(|t| (3..8).contains(&t.key.parse::<i32>().unwrap())), "of its kind, and not seen yet");
        let picks = row(&rows, "picks").unwrap();
        assert!(picks.titles[0].key.parse::<i32>().unwrap() < 8);
        assert!(!picks.titles.iter().any(|t| ["0", "1", "2"].contains(&t.key.as_str())));
    }

    #[test]
    fn browse_offers_only_what_there_is() {
        let all = library();
        assert_eq!(kinds(&all), ["Comedies", "Thrillers", "Horror", "Romance"]);
        assert_eq!(tongues(&all), ["English", "Malayalam"]);
        let n = |p: Pick| picked(&all, &p).len();
        let (romance, english) = (Pick::of_row("Romance"), Pick::of_row("English"));
        assert_eq!((n(Pick::default()), n(romance.clone()), n(english.clone()), n(Pick::of_row(SERIES))), (20, 8, 12, 0));
        // Both at once is what the two have in common.
        let both = Pick { tongue: english.tongue.clone(), ..romance.clone() };
        let (a, b) = (picked(&all, &romance), picked(&all, &english));
        assert_eq!(n(both), a.iter().filter(|t| b.iter().any(|u| u.key == t.key)).count());
        assert_eq!((n(Pick::of_row("no such thing")), n(Pick { kind: Some("no such thing".into()), ..Default::default() })), (0, 0));
    }

    #[test]
    fn nothing_known_makes_no_rows() {
        assert!(arrange(&[]).is_empty());
        let mut all = library();
        for e in &mut all {
            e.work = None;
        }
        assert!(arrange(&all).is_empty());
        for e in &mut all {
            e.work = Some(Arc::new(Work { rating: f32::NAN, ..Default::default() }));
            e.watched = 5;
        }
        arrange(&all);
    }
}

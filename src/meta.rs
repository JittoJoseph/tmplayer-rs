//! Posters, pictures and descriptions from TMDB for the titles the file names give.
//!
//! What was found is kept on the disk for weeks, so a title is asked about once. Only the cleaned
//! title and year, or TMDB's own number, leave this PC.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::names::{alike, squash, Name};
use crate::store::now;
use crate::web::{escape, Answer, Web};

/// TMPlayer's own open route to TMDB, used when this build and Settings have no key.
const ROUTE: &str = "https://web.tmplayer.org/tmdb/raw/3/";
const DIRECT: &str = "https://api.themoviedb.org/3/";
const PICTURES: &str = "https://image.tmdb.org/t/p/";
const DAY: u64 = 86_400;
const FOUND_FOR: u64 = 45 * DAY;
const MISSED_FOR: u64 = 5 * DAY;
const MOST: u64 = 4 * 1024 * 1024;
/// Calls start this far apart, whoever makes them.
const APART: Duration = Duration::from_millis(60);

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Work {
    pub id: u64,
    pub show: bool,
    pub title: String,
    pub original: String,
    pub year: Option<i32>,
    pub overview: String,
    pub poster: String,
    pub backdrop: String,
    pub genres: Vec<String>,
    pub rating: f32,
    pub popularity: f32,
    pub votes: u32,
    /// Of the original, as a code. Every work at TMDB has one.
    pub language: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Person {
    pub name: String,
    pub role: String,
    pub photo: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Details {
    pub work: Work,
    pub logo: String,
    /// Width over height.
    pub logo_shape: f32,
    pub tagline: String,
    pub minutes: u32,
    pub certificate: String,
    pub makers: Vec<String>,
    pub cast: Vec<Person>,
    pub imdb: String,
    pub seasons: Vec<(u32, String)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Episode {
    pub number: u32,
    pub title: String,
    pub overview: String,
    pub still: String,
    pub minutes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Ask {
    Match { title: String, year: Option<i32>, show: bool },
    Details { id: u64, show: bool },
    Season { id: u64, season: u32 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Known {
    Work(Option<Arc<Work>>),
    Details(Option<Arc<Details>>),
    Season(Arc<Vec<Episode>>),
}

#[derive(Serialize, Deserialize)]
struct Kept {
    at: u64,
    what: Known,
}

enum Slot {
    Waiting,
    Here(Known),
    Failed(Instant),
}

#[derive(Default)]
struct Queue {
    slots: HashMap<Ask, Slot>,
    /// The newest wish is served first: it is what the viewer looks at now.
    todo: Vec<Ask>,
    next: Option<Instant>,
    key: String,
    ended: bool,
}

struct Inner {
    folder: PathBuf,
    state: Mutex<Queue>,
    changed: Condvar,
    web: Web,
    wake: Box<dyn Fn() + Send + Sync>,
}

/// What is known, which may be that nothing is, or that it is not known yet.
pub enum Look<T> {
    Waiting,
    Here(T),
    Nothing,
}

impl<T> Look<T> {
    pub fn here(self) -> Option<T> {
        match self {
            Look::Here(t) => Some(t),
            _ => None,
        }
    }
}

pub struct Meta(Arc<Inner>);

impl Drop for Meta {
    fn drop(&mut self) {
        self.0.state.lock().ended = true;
        self.0.changed.notify_all();
    }
}

fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").trim().into()
}

/// A picture's own name at TMDB, or nothing when it is not one.
fn picture(v: &Value, k: &str) -> String {
    let p = v[k].as_str().unwrap_or("").trim_start_matches('/');
    let good = p.len() < 80 && p.contains('.') && !p.contains("..") && p.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if good { p.into() } else { String::new() }
}

/// Where a picture is. `size` is one of TMDB's own: w342, w780, w1280, original and so on.
pub fn address(picture: &str, size: &str) -> String {
    format!("{PICTURES}{size}/{picture}")
}

const GENRES: &[(u64, &str)] = &[
    (28, "Action"), (12, "Adventure"), (16, "Animation"), (35, "Comedy"), (80, "Crime"), (99, "Documentary"), (18, "Drama"), (10751, "Family"), (14, "Fantasy"),
    (36, "History"), (27, "Horror"), (10402, "Music"), (9648, "Mystery"), (10749, "Romance"), (878, "Sci-Fi"), (53, "Thriller"), (10752, "War"), (37, "Western"),
    (10759, "Action"), (10762, "Kids"), (10764, "Reality"), (10765, "Sci-Fi"), (10768, "War"),
];

fn work(v: &Value, show: bool) -> Option<Work> {
    let id = v["id"].as_u64().filter(|i| *i > 0)?;
    let (title, original, date) = if show { ("name", "original_name", "first_air_date") } else { ("title", "original_title", "release_date") };
    let ids = v["genre_ids"].as_array().into_iter().flatten().filter_map(Value::as_u64);
    let full = v["genres"].as_array().into_iter().flatten().filter_map(|g| g["id"].as_u64());
    let mut genres: Vec<String> = vec![];
    for g in ids.chain(full) {
        if let Some((_, n)) = GENRES.iter().find(|(i, _)| *i == g) {
            if !genres.iter().any(|x| x == n) {
                genres.push((*n).into());
            }
        }
    }
    Some(Work {
        id,
        show,
        title: text(v, title),
        original: text(v, original),
        year: v[date].as_str().and_then(|d| d.get(..4)).and_then(|y| y.parse().ok()),
        overview: text(v, "overview"),
        poster: picture(v, "poster_path"),
        backdrop: picture(v, "backdrop_path"),
        genres,
        rating: v["vote_average"].as_f64().unwrap_or(0.0) as f32,
        popularity: v["popularity"].as_f64().unwrap_or(0.0) as f32,
        votes: v["vote_count"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32,
        language: text(v, "original_language").chars().take(8).collect(),
    })
    .filter(|w| !w.title.is_empty())
}

/// How well a work fits what the file name says; `None` when it is another one.
fn fit(w: &Work, title: &str, year: Option<i32>) -> Option<f32> {
    let wanted = squash(title);
    let mut best = 0f32;
    for t in [&w.title, &w.original] {
        best = best.max(alike(&squash(t), &wanted));
        // "Harbour: The First Winter" goes by "Harbour" in many a file name.
        if let Some((head, _)) = t.split_once(':') {
            if squash(head) == wanted {
                best = best.max(0.9);
            }
        }
    }
    if best < 0.88 {
        return None;
    }
    let off = match (year, w.year) {
        // A later season carries its own year, never one before the show began.
        (Some(y), Some(have)) if w.show => if y + 1 >= have { 0 } else { return None },
        (Some(y), Some(have)) => (y - have).abs(),
        (Some(_), None) => 1,
        // With a title alone, only the same one will do.
        (None, _) if best < 0.97 => return None,
        (None, _) => 0,
    };
    if off > 1 {
        return None;
    }
    let pictured = if w.poster.is_empty() { 0.0 } else { 0.05 };
    Some(best - off as f32 * 0.06 + pictured + (w.popularity.max(0.0) + 1.0).ln() * 0.012)
}

fn choose(v: &Value, title: &str, year: Option<i32>, show: bool) -> Option<Work> {
    let all = v["results"].as_array()?.iter().filter_map(|r| work(r, show));
    all.filter_map(|w| fit(&w, title, year).map(|f| (f, w))).max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, w)| w)
}

fn details(v: &Value, show: bool) -> Option<Details> {
    let work = work(v, show)?;
    let logos = v["images"]["logos"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    // English first, then one without words; an SVG cannot be drawn.
    let logo = ["en", ""]
        .iter()
        .find_map(|l| logos.iter().find(|i| i["iso_639_1"].as_str().unwrap_or("") == *l && i["file_path"].as_str().is_some_and(|p| p.ends_with(".png"))));
    let people = if show { &v["aggregate_credits"]["cast"] } else { &v["credits"]["cast"] };
    let crew = v["credits"]["crew"].as_array().into_iter().flatten().filter(|c| c["job"] == "Director");
    let makers = if show { v["created_by"].as_array().into_iter().flatten().map(|c| text(c, "name")).collect() } else { crew.map(|c| text(c, "name")).collect::<Vec<_>>() };
    let certificate = if show {
        let all = v["content_ratings"]["results"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        ["IN", "US"].iter().find_map(|c| all.iter().find(|r| r["iso_3166_1"] == **c).map(|r| text(r, "rating")).filter(|t| !t.is_empty()))
    } else {
        let all = v["release_dates"]["results"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        ["IN", "US"].iter().find_map(|c| {
            let dates = all.iter().find(|r| r["iso_3166_1"] == **c)?["release_dates"].as_array()?;
            dates.iter().map(|d| text(d, "certification")).find(|t| !t.is_empty())
        })
    };
    Some(Details {
        logo: logo.map(|l| picture(l, "file_path")).unwrap_or_default(),
        logo_shape: logo.and_then(|l| l["aspect_ratio"].as_f64()).unwrap_or(2.5).clamp(0.3, 12.0) as f32,
        tagline: text(v, "tagline"),
        minutes: v["runtime"].as_u64().or_else(|| v["episode_run_time"][0].as_u64()).unwrap_or(0).min(1000) as u32,
        certificate: certificate.unwrap_or_default(),
        makers: makers.into_iter().filter(|m| !m.is_empty()).take(3).collect(),
        cast: people
            .as_array()
            .into_iter()
            .flatten()
            .take(18)
            .map(|c| Person {
                name: text(c, "name"),
                role: if show { text(&c["roles"][0], "character") } else { text(c, "character") },
                photo: picture(c, "profile_path"),
            })
            .filter(|p| !p.name.is_empty())
            .collect(),
        imdb: v["imdb_id"].as_str().or_else(|| v["external_ids"]["imdb_id"].as_str()).unwrap_or("").into(),
        seasons: v["seasons"].as_array().into_iter().flatten().filter_map(|s| Some((s["season_number"].as_u64()? as u32, text(s, "poster_path")))).collect(),
        work,
    })
}

fn episodes(v: &Value) -> Vec<Episode> {
    let all = v["episodes"].as_array().into_iter().flatten();
    all.filter_map(|e| {
        Some(Episode {
            number: u32::try_from(e["episode_number"].as_u64()?).ok()?,
            title: text(e, "name"),
            overview: text(e, "overview"),
            still: picture(e, "still_path"),
            minutes: e["runtime"].as_u64().unwrap_or(0).min(1000) as u32,
        })
    })
    .collect()
}

impl Ask {
    fn file(&self) -> String {
        match self {
            Ask::Match { title, year, show } => {
                let t: String = squash(title).chars().filter(|c| c.is_alphanumeric()).take(60).collect();
                format!("{}-{t}-{}.json", if *show { "show" } else { "one" }, year.unwrap_or(0))
            }
            Ask::Details { id, show } => format!("{}-{id}.json", if *show { "tv" } else { "single" }),
            Ask::Season { id, season } => format!("tv-{id}-s{season}.json"),
        }
    }
}

impl Meta {
    pub fn start(folder: PathBuf, key: String, wake: impl Fn() + Send + Sync + 'static) -> Meta {
        let _ = std::fs::create_dir_all(&folder);
        let inner = Arc::new(Inner { folder, state: Mutex::new(Queue { key, ..Default::default() }), changed: Condvar::new(), web: Web::new(), wake: Box::new(wake) });
        for _ in 0..4 {
            let inner = inner.clone();
            let _ = std::thread::Builder::new().name("artwork".into()).spawn(move || inner.serve());
        }
        Meta(inner)
    }

    /// The viewer's own TMDB key, or nothing.
    pub fn set_key(&self, key: &str) {
        self.0.state.lock().key = key.trim().into();
    }

    fn look(&self, ask: Ask) -> Look<Known> {
        let mut s = self.0.state.lock();
        match s.slots.get(&ask) {
            Some(Slot::Here(k)) => return Look::Here(k.clone()),
            Some(Slot::Waiting) => {
                // Still on screen, so still wanted before what has scrolled by.
                if let Some(i) = s.todo.iter().position(|a| *a == ask).filter(|i| *i + 24 < s.todo.len()) {
                    let a = s.todo.remove(i);
                    s.todo.push(a);
                }
                return Look::Waiting;
            }
            Some(Slot::Failed(until)) if Instant::now() < *until => return Look::Nothing,
            _ => {}
        }
        s.slots.insert(ask.clone(), Slot::Waiting);
        s.todo.push(ask);
        drop(s);
        self.0.changed.notify_one();
        Look::Waiting
    }

    /// The work a file name means.
    pub fn work(&self, n: &Name) -> Look<Arc<Work>> {
        if !n.known {
            return Look::Nothing;
        }
        let ask = Ask::Match { title: n.title.clone(), year: if n.show() { None } else { n.year }, show: n.show() };
        match self.look(ask) {
            Look::Here(Known::Work(Some(w))) => Look::Here(w),
            Look::Waiting => Look::Waiting,
            _ => Look::Nothing,
        }
    }

    pub fn details(&self, w: &Work) -> Look<Arc<Details>> {
        match self.look(Ask::Details { id: w.id, show: w.show }) {
            Look::Here(Known::Details(Some(d))) => Look::Here(d),
            Look::Waiting => Look::Waiting,
            _ => Look::Nothing,
        }
    }

    pub fn season(&self, w: &Work, season: u32) -> Look<Arc<Vec<Episode>>> {
        match self.look(Ask::Season { id: w.id, season }) {
            Look::Here(Known::Season(e)) => Look::Here(e),
            Look::Waiting => Look::Waiting,
            _ => Look::Nothing,
        }
    }
}

impl Inner {
    fn serve(&self) {
        loop {
            let ask = {
                let mut s = self.state.lock();
                loop {
                    if s.ended {
                        return;
                    }
                    if let Some(a) = s.todo.pop() {
                        break a;
                    }
                    self.changed.wait(&mut s);
                }
            };
            let path = self.folder.join(ask.file());
            let slot = match self.kept(&path) {
                Some((k, true)) => Slot::Here(k),
                old => match self.fetch(&ask) {
                    Ok(k) => {
                        let kept = Kept { at: now(), what: k };
                        if let Ok(b) = serde_json::to_vec(&kept) {
                            let _ = std::fs::write(&path, b);
                        }
                        Slot::Here(kept.what)
                    }
                    // An old answer is better than none.
                    Err(wait) => old.map_or_else(|| Slot::Failed(Instant::now() + Duration::from_secs(wait)), |o| Slot::Here(o.0)),
                },
            };
            self.state.lock().slots.insert(ask, slot);
            (self.wake)();
        }
    }

    /// What the disk has, and whether it is still good.
    fn kept(&self, path: &std::path::Path) -> Option<(Known, bool)> {
        let k: Kept = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let long = if matches!(k.what, Known::Work(None) | Known::Details(None)) { MISSED_FOR } else { FOUND_FOR };
        // A season still running gains episodes.
        let long = if matches!(k.what, Known::Season(_)) { 3 * DAY } else { long };
        // Written before languages were kept.
        let short = matches!(&k.what, Known::Work(Some(w)) if w.language.is_empty());
        let good = !short && now() < k.at.saturating_add(long);
        Some((k.what, good))
    }

    /// One TMDB answer, in turn with the other calls.
    fn call(&self, path: &str, query: &str) -> Result<Option<Value>, u64> {
        let (key, wait) = {
            let mut s = self.state.lock();
            let now = Instant::now();
            let at = s.next.map_or(now, |n| n.max(now));
            if at > now + Duration::from_secs(4) {
                return Err((at - now).as_secs().max(1));
            }
            s.next = Some(at + APART);
            (s.key.clone(), at - now)
        };
        std::thread::sleep(wait);
        let (url, token) = if key.is_empty() {
            (format!("{ROUTE}{path}?{query}"), None)
        } else if key.len() > 60 {
            (format!("{DIRECT}{path}?{query}"), Some(format!("Bearer {key}")))
        } else {
            (format!("{DIRECT}{path}?api_key={}&{query}", escape(&key)), None)
        };
        let headers: Vec<(&str, &str)> = token.iter().map(|t| ("Authorization", t.as_str())).collect();
        match self.web.get(&url, &headers, MOST) {
            Answer::Body(b) => serde_json::from_slice(&b).map(Some).map_err(|_| 600),
            Answer::Nothing => Ok(None),
            Answer::Later(s) => {
                self.state.lock().next = Some(Instant::now() + Duration::from_secs(s));
                Err(s)
            }
        }
    }

    fn fetch(&self, ask: &Ask) -> Result<Known, u64> {
        let kind = |show: bool| if show { "tv" } else { "movie" };
        Ok(match ask {
            Ask::Match { title, year, show } => {
                let path = format!("search/{}", kind(*show));
                let base = format!("query={}&include_adult=false&language=en-US", escape(title));
                let dated = year.filter(|_| !show).map(|y| format!("{base}&year={y}"));
                let mut found = None;
                for q in dated.into_iter().chain([base]) {
                    found = self.call(&path, &q)?.and_then(|v| choose(&v, title, *year, *show));
                    if found.is_some() {
                        break;
                    }
                }
                Known::Work(found.map(Arc::new))
            }
            Ask::Details { id, show } => {
                let more = if *show { "aggregate_credits,content_ratings,external_ids,images" } else { "credits,release_dates,external_ids,images" };
                let q = format!("language=en-US&append_to_response={more}&include_image_language=en,null");
                Known::Details(self.call(&format!("{}/{id}", kind(*show)), &q)?.and_then(|v| details(&v, *show)).map(Arc::new))
            }
            Ask::Season { id, season } => Known::Season(Arc::new(self.call(&format!("tv/{id}/season/{season}"), "language=en-US")?.map(|v| episodes(&v)).unwrap_or_default())),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn one(title: &str, year: &str, popularity: f32) -> Value {
        json!({"id": 7, "title": title, "original_title": title, "release_date": format!("{year}-05-01"), "poster_path": "/a1.jpg", "popularity": popularity, "genre_ids": [18, 878, 1]})
    }

    #[test]
    fn the_right_one_is_chosen() {
        let v = json!({"results": [one("Harbour Lights", "2021", 90.0), one("Harbour", "1999", 50.0), one("Harbour", "2020", 1.0), {"id": 0}, 5]});
        let w = choose(&v, "Harbour", Some(2021), false).unwrap();
        assert_eq!((w.year, w.poster.as_str(), w.genres), (Some(2020), "a1.jpg", vec!["Drama".to_string(), "Sci-Fi".into()]));
        assert!(choose(&v, "Harbour", Some(2010), false).is_none());
        assert!(choose(&v, "Garden", None, false).is_none());
        let short = json!({"results": [one("Harbour: The First Winter", "2021", 1.0)]});
        assert!(choose(&short, "Harbour", Some(2021), false).is_some());
        assert!(choose(&short, "Harbour", None, false).is_none());
    }

    #[test]
    fn a_show_may_have_a_later_year() {
        let v = json!({"results": [{"id": 3, "name": "Harbour", "first_air_date": "2015-01-01"}]});
        assert!(choose(&v, "harbour", Some(2023), true).is_some());
        assert!(choose(&v, "harbour", Some(2003), true).is_none());
    }

    #[test]
    fn details_are_read() {
        let d = details(
            &json!({"id": 7, "title": "Harbour", "runtime": 125, "images": {"logos": [{"file_path": "/x.svg", "iso_639_1": "en"}, {"file_path": "/y.png", "iso_639_1": "en", "aspect_ratio": 3.1}]},
                "credits": {"cast": [{"name": "A", "character": "B", "profile_path": "/../etc"}], "crew": [{"job": "Director", "name": "D"}, {"job": "Cook", "name": "E"}]},
                "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [{"certification": ""}, {"certification": "PG"}]}]}}),
            false,
        )
        .unwrap();
        assert_eq!((d.logo.as_str(), d.minutes, d.certificate.as_str(), d.makers, d.cast[0].photo.as_str()), ("y.png", 125, "PG", vec!["D".to_string()], ""));
        let e = episodes(&json!({"episodes": [{"episode_number": 2, "name": "Two", "runtime": 50}, {"name": "no number"}, null]}));
        assert_eq!((e.len(), e[0].number, e[0].minutes), (1, 2, 50));
    }

    #[test]
    fn garbage_is_nothing() {
        for v in [json!(null), json!([]), json!({"results": 4}), json!({"results": [null, {"id": -1}, {"id": 4, "title": 7}]})] {
            assert!(choose(&v, "a", None, false).is_none());
            assert!(details(&v, true).is_none());
            assert!(episodes(&v).is_empty());
        }
        for p in ["/../../x.jpg", "http://x/y.jpg", "/a b.jpg", "", "/noending"] {
            assert_eq!(picture(&json!({"p": p}), "p"), "", "{p}");
        }
    }

    /// Asks the real server about a title everyone may look up.
    #[test]
    #[ignore = "uses the network"]
    fn the_real_server_answers() {
        let dir = std::env::temp_dir().join(format!("tmplayer-meta-{}", std::process::id()));
        let m = Meta::start(dir.clone(), String::new(), || {});
        let n = crate::names::parse("Big.Buck.Bunny.2008.1080p.mkv", "", 0, 1 << 30);
        let wait = |f: &dyn Fn() -> bool| (0..200).any(|_| f() || { std::thread::sleep(Duration::from_millis(50)); false });
        assert!(wait(&|| m.work(&n).here().is_some()));
        let w = m.work(&n).here().unwrap();
        assert!(wait(&|| m.details(&w).here().is_some()));
        println!("{w:?}\n{:?}", m.details(&w).here().unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }
}

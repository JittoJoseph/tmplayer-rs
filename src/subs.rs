//! Subtitles from OpenSubtitles, for a video that came without them.

use serde_json::{json, Value};

use crate::web::{escape, Web};

const API: &str = "https://api.opensubtitles.com/api/v1";
const MOST: u64 = 4 << 20;

/// What to look for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Want {
    /// Its number at TMDB, or 0.
    pub tmdb: u64,
    pub title: String,
    pub episode: Option<(u32, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub file: u64,
    pub language: String,
    pub release: String,
    pub downloads: u64,
    /// Written for those who cannot hear the sound.
    pub impaired: bool,
}

/// The address of a search. The site sends a caller away whose parameters are not in order.
fn address(w: &Want, languages: &str) -> String {
    let mut q: Vec<(&str, String)> = vec![("languages", languages.into()), ("order_by", "download_count".into())];
    match (w.tmdb, w.episode) {
        (0, _) => q.push(("query", escape(&w.title.to_lowercase()))),
        (id, Some(_)) => q.push(("parent_tmdb_id", id.to_string())),
        (id, None) => q.push(("tmdb_id", id.to_string())),
    }
    if let Some((season, episode)) = w.episode {
        q.push(("season_number", season.to_string()));
        q.push(("episode_number", episode.to_string()));
    }
    q.sort();
    format!("{API}/subtitles?{}", q.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&"))
}

/// "ml, EN" as the site wants it: short codes, in order.
fn codes(languages: &str) -> String {
    let mut all: Vec<String> = languages
        .split([',', ' '])
        .map(|l| l.trim().to_lowercase())
        .filter(|l| (2..=5).contains(&l.len()) && l.chars().all(|c| c.is_ascii_alphabetic() || c == '-'))
        .collect();
    all.sort();
    all.dedup();
    if all.is_empty() { "en".into() } else { all.join(",") }
}

fn read(v: &Value) -> Vec<Found> {
    let one = |d: &Value| {
        let a = &d["attributes"];
        let file = a["files"].as_array()?.first()?;
        let text = |v: &Value| v.as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(160).collect::<String>();
        let release = [text(&a["release"]), text(&file["file_name"])].into_iter().find(|t| !t.trim().is_empty()).unwrap_or_default();
        Some(Found {
            file: file["file_id"].as_u64()?,
            language: text(&a["language"]),
            release,
            downloads: a["download_count"].as_u64().unwrap_or(0),
            impaired: a["hearing_impaired"] == true,
        })
    };
    v["data"].as_array().map(|d| d.iter().filter_map(one).take(40).collect()).unwrap_or_default()
}

fn problem(code: u16) -> String {
    match code {
        401 | 403 => "OpenSubtitles does not know this key.".into(),
        406 | 429 => "OpenSubtitles allows no more downloads today.".into(),
        c => format!("OpenSubtitles does not answer properly ({c})."),
    }
}

fn call(web: &Web, key: &str, url: &str, send: Option<&str>) -> Result<Value, String> {
    let headers = [("Api-Key", key), ("Accept", "application/json"), ("Content-Type", "application/json")];
    let r = web.ask(url, &headers, send, MOST).map_err(|_| "OpenSubtitles could not be reached.".to_string())?;
    if !(200..300).contains(&r.code) {
        return Err(problem(r.code));
    }
    serde_json::from_slice(&r.body).map_err(|_| problem(r.code))
}

pub fn search(key: &str, w: &Want, languages: &str) -> Result<Vec<Found>, String> {
    call(&Web::new(), key, &address(w, &codes(languages)), None).map(|v| read(&v))
}

/// The file itself, as text mpv can read.
pub fn fetch(key: &str, file: u64) -> Result<Vec<u8>, String> {
    let web = Web::new();
    let v = call(&web, key, &format!("{API}/download"), Some(&json!({"file_id": file}).to_string()))?;
    let link = v["link"].as_str().filter(|l| ours(l)).ok_or("OpenSubtitles gave no file.")?;
    let r = web.ask(link, &[], None, MOST).map_err(|_| "The subtitles could not be downloaded.".to_string())?;
    if r.code == 200 && !r.body.is_empty() { Ok(r.body) } else { Err("The subtitles could not be downloaded.".into()) }
}

/// Whether a link in an answer leads to the same site.
fn ours(link: &str) -> bool {
    let host = link.strip_prefix("https://").and_then(|l| l.split(['/', '?', '#']).next()).unwrap_or("");
    host == "opensubtitles.com" || host.ends_with(".opensubtitles.com")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_asked() {
        let w = Want { tmdb: 12, title: "Harbour".into(), episode: Some((1, 4)) };
        assert_eq!(address(&w, "en"), format!("{API}/subtitles?episode_number=4&languages=en&order_by=download_count&parent_tmdb_id=12&season_number=1"));
        let w = Want { title: "Night & Train".into(), ..Default::default() };
        assert_eq!(address(&w, "en,ml"), format!("{API}/subtitles?languages=en,ml&order_by=download_count&query=night%20%26%20train"));
        assert_eq!((codes("ml, EN,ml"), codes(""), codes("<x>, toolong")), ("en,ml".into(), "en".into(), "en".into()));
    }

    #[test]
    fn what_comes_back() {
        let v = json!({"data": [
            {"attributes": {"language": "en", "release": "Harbour\u{7} 1080p", "download_count": 9, "hearing_impaired": true, "files": [{"file_id": 5, "file_name": "x.srt"}]}},
            {"attributes": {"language": "en", "files": []}},
            {"attributes": {"release": "", "files": [{"file_id": 6, "file_name": "y.srt"}]}},
            7,
        ]});
        let f = read(&v);
        assert_eq!(f.len(), 2);
        assert_eq!((f[0].file, f[0].release.as_str(), f[0].impaired), (5, "Harbour 1080p", true));
        assert_eq!(f[1].release, "y.srt");
        for bad in [json!(null), json!({"data": "x"}), json!([1]), json!({"data": [{"attributes": null}]})] {
            assert!(read(&bad).is_empty());
        }
    }

    #[test]
    fn a_link_stays_on_the_site() {
        assert!(ours("https://www.opensubtitles.com/download/x.srt"));
        for bad in ["http://www.opensubtitles.com/x", "https://opensubtitles.com.example.org/x", "https://example.org/?opensubtitles.com", ""] {
            assert!(!ours(bad), "{bad}");
        }
    }
}

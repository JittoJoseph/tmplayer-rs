//! What the app remembers between runs, in one JSON file written whole or not at all.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::{Condvar, Mutex, MutexGuard};
use serde::{Deserialize, Serialize};

use crate::media::Video;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub volume: f64,
    pub software_decoding: bool,
    pub match_refresh: bool,
    pub autoplay_next: bool,
    pub cache_gb: u32,
    pub subtitle_scale: f32,
    pub audio_languages: String,
    pub subtitle_languages: String,
    pub download_dir: String,
    /// The viewer's own key for TMDB, which posters then come from directly.
    pub tmdb_key: String,
    /// Posters and descriptions from the web.
    pub artwork: bool,
    /// The viewer's own key for OpenSubtitles.
    pub subtitles_key: String,
    /// x, y, width, height in pixels, and whether it was maximised.
    pub window: Option<(i32, i32, u32, u32, bool)>,
    pub chats: Sources,
    /// Which chats they are is still to be asked.
    pub choose: bool,
}

/// Which chats the library is made from: all but some, or only some.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Sources {
    pub only: bool,
    pub chats: BTreeSet<i64>,
}

impl Sources {
    pub fn all(&self) -> bool {
        !self.only && self.chats.is_empty()
    }

    pub fn takes(&self, chat: i64) -> bool {
        self.chats.contains(&chat) == self.only
    }

    pub fn set(&mut self, chat: i64, on: bool) {
        if on == self.only {
            self.chats.insert(chat);
        } else {
            self.chats.remove(&chat);
        }
    }

    pub fn words(&self) -> String {
        let n = match self.chats.len() {
            1 => "1 chat".to_string(),
            n => format!("{n} chats"),
        };
        match (self.only, self.chats.is_empty()) {
            (false, true) => "Every chat, and those you join later.".into(),
            (false, false) => format!("All but {n}. Those you join later are in too."),
            (true, true) => "No chat yet. Turn on the ones you want.".into(),
            (true, false) => format!("Only {n}. Those you join later stay out until you turn them on."),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            volume: 100.0,
            software_decoding: false,
            match_refresh: false,
            autoplay_next: true,
            cache_gb: 2,
            subtitle_scale: 1.0,
            audio_languages: String::new(),
            subtitle_languages: String::new(),
            download_dir: String::new(),
            tmdb_key: String::new(),
            artwork: true,
            subtitles_key: String::new(),
            window: None,
            chats: Sources::default(),
            choose: false,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Watch {
    pub position: f64,
    pub duration: f64,
    pub updated: u64,
    pub finished: bool,
    pub video: Video,
    pub audio: Option<i64>,
    pub subtitle: Option<i64>,
}

/// A video streamed into TDLib's cache by this app, which this app may therefore delete.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Streamed {
    pub chat: i64,
    pub message: i64,
    pub bytes: u64,
    pub last: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Download {
    pub video: Video,
    pub saved: Option<PathBuf>,
    pub error: Option<String>,
    pub added: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    pub settings: Settings,
    pub watch: BTreeMap<String, Watch>,
    pub streamed: Vec<Streamed>,
    pub downloads: Vec<Download>,
    pub imported: bool,
    /// My List: a title's key with one of its videos.
    pub list: BTreeMap<String, Listed>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Listed {
    pub video: Video,
    pub added: u64,
}

/// Watched to here counts as finished; less than the first bit counts as not begun.
const DONE_AT: f64 = 0.94;
const BEGUN: f64 = 15.0;
const HISTORY: usize = 1000;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Data {
    pub fn note_position(&mut self, video: &Video, position: f64, duration: f64) {
        if !position.is_finite() || !duration.is_finite() || duration <= 0.0 {
            return;
        }
        let key = video.key();
        self.bring_over(video);
        let finished = position >= duration * DONE_AT;
        if position < BEGUN.min(duration * 0.1) && !self.watch.contains_key(&key) {
            return;
        }
        let w = self.watch.entry(key).or_default();
        w.position = if finished { 0.0 } else { position };
        w.duration = duration;
        w.finished = finished;
        w.updated = now();
        w.video = video.clone();
        if self.watch.len() > HISTORY {
            if let Some(oldest) = self.watch.iter().min_by_key(|(_, w)| w.updated).map(|(k, _)| k.clone()) {
                self.watch.remove(&oldest);
            }
        }
    }

    /// How far a file was watched, in whichever chat it was opened.
    pub fn seen(&self, video: &Video) -> Option<&Watch> {
        self.watch.iter().filter(|(k, w)| w.video.same(video) || **k == video.key()).map(|(_, w)| w).max_by_key(|w| w.updated)
    }

    /// Forgets that a file was watched, in every chat it is in.
    pub fn forget(&mut self, video: &Video) {
        let key = video.key();
        self.watch.retain(|k, w| *k != key && !w.video.same(video));
    }

    /// Moves what is known of the same file in other chats to this one, so it is there once.
    fn bring_over(&mut self, video: &Video) {
        let key = video.key();
        if self.watch.iter().any(|(k, w)| *k != key && w.video.same(video)) {
            let last = self.seen(video).cloned();
            self.forget(video);
            self.watch.extend(last.map(|w| (key, w)));
        }
    }

    /// Videos left part way, the latest first.
    pub fn unfinished(&self) -> Vec<&Watch> {
        let mut v: Vec<&Watch> = self.watch.values().filter(|w| !w.finished && w.position > 0.0).collect();
        v.sort_by_key(|w| std::cmp::Reverse(w.updated));
        v
    }
}

struct Inner {
    path: PathBuf,
    data: Mutex<Data>,
    dirty: Mutex<bool>,
    changed: Condvar,
}

#[derive(Clone)]
pub struct Store(Arc<Inner>);

impl Store {
    pub fn open(path: PathBuf) -> Store {
        let data = match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                log::error!("{} is damaged ({e}); it is kept beside a new one", path.display());
                let _ = std::fs::rename(&path, path.with_extension("damaged.json"));
                Data::default()
            }),
            Err(e) => {
                let mut new = Data::default();
                new.settings.choose = e.kind() == std::io::ErrorKind::NotFound;
                new
            }
        };
        let inner = Arc::new(Inner { path, data: Mutex::new(data), dirty: Mutex::new(false), changed: Condvar::new() });
        let weak = Arc::downgrade(&inner);
        let _ = std::thread::Builder::new().name("store".into()).spawn(move || {
            while let Some(inner) = weak.upgrade() {
                let mut dirty = inner.dirty.lock();
                if !*dirty {
                    inner.changed.wait_for(&mut dirty, Duration::from_secs(5));
                }
                if std::mem::take(&mut *dirty) {
                    drop(dirty);
                    inner.write();
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        });
        Store(inner)
    }

    pub fn get(&self) -> MutexGuard<'_, Data> {
        self.0.data.lock()
    }

    /// Changes the data and has it written soon.
    pub fn edit<T>(&self, f: impl FnOnce(&mut Data) -> T) -> T {
        let r = f(&mut self.0.data.lock());
        *self.0.dirty.lock() = true;
        self.0.changed.notify_one();
        r
    }

    pub fn flush(&self) {
        *self.0.dirty.lock() = false;
        self.0.write();
    }
}

impl Inner {
    fn write(&self) {
        let text = match serde_json::to_vec_pretty(&*self.data.lock()) {
            Ok(t) => t,
            Err(e) => return log::error!("settings: {e}"),
        };
        let tmp = self.path.with_extension("tmp");
        let r = self.path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&tmp, text)).and_then(|()| std::fs::rename(&tmp, &self.path));
        if let Err(e) = r {
            log::error!("{} could not be written: {e}", self.path.display());
        }
    }
}

/// One value of the Android DataStore files the Kotlin app keeps its settings in.
#[derive(Debug, PartialEq)]
enum Pref {
    Text(String),
    Number(i64),
}

/// Reads those files: a protobuf map of names to typed values. Anything unexpected ends the read.
fn preferences(b: &[u8]) -> HashMap<String, Pref> {
    fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
        let mut r = 0u64;
        for s in (0..64).step_by(7) {
            let c = *b.get(*i)?;
            *i += 1;
            r |= ((c & 127) as u64) << s;
            if c < 128 {
                return Some(r);
            }
        }
        None
    }
    fn chunk<'a>(b: &'a [u8], i: &mut usize) -> Option<&'a [u8]> {
        let n = usize::try_from(varint(b, i)?).ok()?;
        let r = b.get(*i..i.checked_add(n)?)?;
        *i += n;
        Some(r)
    }
    fn entry(b: &[u8]) -> Option<(String, Pref)> {
        let mut i = 0;
        (varint(b, &mut i)? == 0x0a).then_some(())?;
        let key = String::from_utf8(chunk(b, &mut i)?.to_vec()).ok()?;
        (varint(b, &mut i)? == 0x12).then_some(())?;
        let v = chunk(b, &mut i)?;
        let mut i = 0;
        let value = match varint(v, &mut i)? {
            0x2a => Pref::Text(String::from_utf8_lossy(chunk(v, &mut i)?).into_owned()),
            0x18 | 0x20 => Pref::Number(varint(v, &mut i)? as i64),
            _ => return None,
        };
        Some((key, value))
    }
    let (mut i, mut out) = (0, HashMap::new());
    while i < b.len() {
        if varint(b, &mut i) != Some(0x0a) {
            break;
        }
        let Some(e) = chunk(b, &mut i) else { break };
        if let Some((k, v)) = entry(e) {
            out.insert(k, v);
        }
    }
    out
}

/// Brings over what the Kotlin app knew: finished videos, and places in unfinished ones. Read only.
pub fn import(old: &Path) -> BTreeMap<String, Watch> {
    const SEP: char = '\u{1f}';
    let read = |name| preferences(&std::fs::read(old.join(name)).unwrap_or_default());
    let ids = |key: &str| -> Option<(i64, i64)> {
        let (c, m) = key.split_once('_')?;
        Some((c.parse().ok()?, m.parse().ok()?))
    };
    let mut out = BTreeMap::new();
    for (k, v) in read("watched.preferences_pb") {
        // time, how, file, title, chat, size, seconds, file name, caption
        let (Some(key), Pref::Text(line)) = (k.strip_prefix("w_"), v) else { continue };
        let Some((chat, message)) = ids(key) else { continue };
        let f: Vec<&str> = line.split(SEP).collect();
        let number = |i: usize| f.get(i).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let Some(title) = f.get(3).filter(|t| !t.is_empty()) else { continue };
        let video = Video { chat, message, title: title.to_string(), ..Default::default() };
        out.insert(key.to_string(), Watch { finished: true, updated: (number(0).max(0) / 1000) as u64, video, ..Default::default() });
    }
    let prefs = read("tmplayer.preferences_pb");
    for (k, v) in &prefs {
        let (Some(key), Pref::Number(ms)) = (k.strip_prefix("resume_"), v) else { continue };
        let Some((chat, message)) = ids(key) else { continue };
        let Some(Pref::Text(meta)) = prefs.get(&format!("meta_{key}")) else { continue };
        // file, title, chat, size, seconds, updated
        let f: Vec<&str> = meta.split(SEP).collect();
        let number = |i: usize| f.get(i).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let Some(title) = f.get(1).filter(|t| !t.is_empty()) else { continue };
        let duration = match prefs.get(&format!("duration_{key}")) {
            Some(Pref::Number(ms)) if *ms > 0 => *ms as f64 / 1000.0,
            _ => number(4).max(0) as f64,
        };
        let video = Video { chat, message, title: title.to_string(), size: number(3).max(0) as u64, seconds: number(4).max(0), ..Default::default() };
        out.insert(
            key.to_string(),
            Watch { position: *ms as f64 / 1000.0, duration, updated: (number(5).max(0) / 1000) as u64, video, ..Default::default() },
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(message: i64) -> Video {
        Video { chat: 1, message, title: "A".into(), ..Default::default() }
    }

    #[test]
    fn chats_are_left_out_or_picked() {
        let mut s = Sources::default();
        assert!(s.all() && s.takes(1) && s.takes(-5));
        s.set(1, false);
        assert!(!s.all() && !s.takes(1) && s.takes(2), "one joined later is in");
        s.set(1, true);
        assert_eq!(s, Sources::default());
        let mut s = Sources { only: true, ..Default::default() };
        assert!(!s.all() && !s.takes(1));
        s.set(1, true);
        assert!(s.takes(1) && !s.takes(2), "one joined later stays out");
        assert!(s.words().starts_with("Only 1 chat."));
        s.set(1, false);
        s.set(2, false);
        assert_eq!(s, Sources { only: true, ..Default::default() });
    }

    #[test]
    fn settings_from_before_take_every_chat() {
        let old: Settings = serde_json::from_str(r#"{"volume": 60.0}"#).unwrap();
        assert!(old.chats.all() && old.volume == 60.0);
        let mut new = Settings::default();
        new.chats.set(-1001234567890123, false);
        assert_eq!(serde_json::from_str::<Settings>(&serde_json::to_string(&new).unwrap()).unwrap().chats, new.chats);
    }

    #[test]
    fn a_place_is_kept_and_an_end_is_an_end() {
        let mut d = Data::default();
        d.note_position(&video(1), 5.0, 1000.0);
        assert!(d.watch.is_empty(), "a glance is not watching");
        d.note_position(&video(1), 300.0, 1000.0);
        d.note_position(&video(2), 990.0, 1000.0);
        d.note_position(&video(3), f64::NAN, 1000.0);
        assert_eq!(d.unfinished().len(), 1);
        assert!(d.watch["1_2"].finished);
        d.note_position(&video(1), 2.0, 1000.0);
        assert_eq!(d.watch["1_1"].position, 2.0, "going back to the start counts once begun");
    }

    #[test]
    fn a_damaged_file_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("tmplayer-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.json");
        std::fs::write(&path, "{ not json").unwrap();
        let s = Store::open(path.clone());
        assert_eq!(s.get().settings, Settings::default());
        assert!(path.with_extension("damaged.json").exists());
        s.edit(|d| d.settings.cache_gb = 7);
        s.flush();
        assert_eq!(Store::open(path).get().settings.cache_gb, 7);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn entry(key: &str, value: &[u8]) -> Vec<u8> {
        let mut e = vec![0x0a, key.len() as u8];
        e.extend(key.as_bytes());
        e.extend([0x12, value.len() as u8]);
        e.extend(value);
        let mut out = vec![0x0a, e.len() as u8];
        out.extend(e);
        out
    }

    #[test]
    fn the_old_settings_are_read_and_garbage_is_not() {
        let mut b = entry("resume_5_6", &[0x20, 0xc0, 0x3e]);
        b.extend(entry("name", &[0x2a, 2, b'h', b'i']));
        let p = preferences(&b);
        assert_eq!(p["resume_5_6"], Pref::Number(8000));
        assert_eq!(p["name"], Pref::Text("hi".into()));
        for n in 0..b.len() {
            preferences(&b[..n]);
        }
        preferences(&[0xff; 64]);
        preferences(&[0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f]);
    }
}

//! What a Telegram message says about the video in it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::td::int;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Picture {
    /// TDLib's number for the file. Only good until the app closes.
    #[serde(skip)]
    pub file: i32,
    /// A few hundred bytes of JPEG, base64, shown until the real one is here.
    pub mini: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Video {
    pub chat: i64,
    pub message: i64,
    pub date: i64,
    #[serde(skip)]
    pub file: i32,
    pub unique: String,
    pub size: u64,
    pub seconds: i64,
    pub width: i64,
    pub height: i64,
    pub title: String,
    pub file_name: String,
    pub caption: String,
    pub thumb: Picture,
    /// Its sender does not allow it to be saved.
    pub locked: bool,
}

const ENDINGS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "webm", "ts", "m2ts", "mts", "wmv", "flv", "mpg", "mpeg", "vob", "ogv", "3gp", "rmvb",
];

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn is_video_file(mime: &str, name: &str) -> bool {
    mime.starts_with("video/") || name.rsplit_once('.').is_some_and(|(_, e)| ENDINGS.contains(&e.to_lowercase().as_str()))
}

/// A release name as a person would write it: `Some.Show_S01E02.mkv` is `Some Show S01E02`.
pub fn tidy(name: &str) -> String {
    let stem = match name.rsplit_once('.') {
        Some((s, e)) if ENDINGS.contains(&e.to_lowercase().as_str()) => s,
        _ => name,
    };
    // Dots stay where they are punctuation: in a name that already has spaces, and between digits.
    let spaced = stem.contains(' ');
    let chars: Vec<char> = stem.chars().collect();
    let digit = |i: Option<usize>| i.and_then(|i| chars.get(i)).is_some_and(char::is_ascii_digit);
    let mut out = String::with_capacity(stem.len());
    for (i, &c) in chars.iter().enumerate() {
        let single = |j: Option<usize>| !digit(j.and_then(|j| j.checked_sub(1))) || j.is_none();
        let decimal = digit(i.checked_sub(1)) && digit(Some(i + 1)) && single(i.checked_sub(1)) && !digit(Some(i + 2));
        out.push(match c {
            '_' => ' ',
            '.' if !spaced && !decimal => ' ',
            c if c.is_control() => ' ',
            c => c,
        });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Video {
    pub fn key(&self) -> String {
        format!("{}_{}", self.chat, self.message)
    }

    /// Whether both are the same file, also when it was sent to two chats.
    pub fn same(&self, other: &Video) -> bool {
        (self.chat, self.message) == (other.chat, other.message) || !self.unique.is_empty() && self.unique == other.unique
    }

    /// The video in a TDLib `message`, or `None` when there is none.
    pub fn from_message(m: &Value) -> Option<Video> {
        // A message made to vanish after one look is not a video to keep in a list.
        if !m["self_destruct_type"].is_null() {
            return None;
        }
        let content = &m["content"];
        let (body, file) = match text(content, "@type") {
            "messageVideo" => (&content["video"], &content["video"]["video"]),
            "messageDocument" => {
                let d = &content["document"];
                if !is_video_file(text(d, "mime_type"), text(d, "file_name")) {
                    return None;
                }
                (d, &d["document"])
            }
            _ => return None,
        };
        let id = file["id"].as_i64().filter(|i| *i > 0)?;
        let caption = content["caption"]["text"].as_str().unwrap_or("").trim().to_string();
        let file_name = text(body, "file_name").to_string();
        let first = caption.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        let named = tidy(&file_name);
        // Telegram's own recorder names files video.mp4 or by number: the caption says more.
        let telling = named.chars().filter(|c| c.is_alphabetic()).count() > 3 && !named.to_lowercase().starts_with("video");
        let title = match (telling, first.is_empty()) {
            (true, _) => named,
            (false, false) => tidy(first),
            (false, true) if !named.is_empty() => named,
            _ => "Video".into(),
        };
        let size = int(&file["size"]).max(int(&file["expected_size"])).max(0) as u64;
        Some(Video {
            chat: int(&m["chat_id"]),
            message: int(&m["id"]),
            date: int(&m["date"]),
            file: id as i32,
            unique: text(&file["remote"], "unique_id").into(),
            size,
            seconds: int(&body["duration"]).max(0),
            width: int(&body["width"]),
            height: int(&body["height"]),
            title,
            file_name,
            caption,
            thumb: Picture {
                file: body["thumbnail"]["file"]["id"].as_i64().unwrap_or(0) as i32,
                mini: body["minithumbnail"]["data"].as_str().unwrap_or("").into(),
            },
            locked: m["can_be_saved"] == false,
        })
    }

    /// The TDLib `file` object inside the message this came from.
    pub fn file_in(m: &Value) -> &Value {
        let c = &m["content"];
        if c["@type"] == "messageVideo" { &c["video"]["video"] } else { &c["document"]["document"] }
    }

    pub fn quality(&self) -> Option<&'static str> {
        let (long, short) = (self.width.max(self.height), self.width.min(self.height));
        Some(match () {
            _ if long >= 3200 || short >= 1800 => "4K",
            _ if long >= 1800 || short >= 1000 => "1080p",
            _ if long >= 1200 || short >= 700 => "720p",
            _ if long > 0 => "SD",
            _ => return None,
        })
    }
}

pub fn clock(seconds: f64) -> String {
    let s = if seconds.is_finite() { seconds.max(0.0) as u64 } else { 0 };
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

pub fn bytes(n: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let n = n as f64;
    if n >= GB { format!("{:.2} GB", n / GB) } else { format!("{:.0} MB", (n / 1024.0 / 1024.0).max(if n > 0.0 { 1.0 } else { 0.0 })) }
}

pub fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_read_like_titles() {
        assert_eq!(tidy("Some.Show.S01E02.1080p.mkv"), "Some Show S01E02 1080p");
        assert_eq!(tidy("holiday_clip_5.1.mp4"), "holiday clip 5.1");
        assert_eq!(tidy("Talk no. 4 (final).mp4"), "Talk no. 4 (final)");
        assert_eq!(tidy(""), "");
    }

    #[test]
    fn a_video_and_a_file_that_is_one() {
        let v = Video::from_message(&json!({"id": 5, "chat_id": -100, "date": 9, "content": {"@type": "messageVideo", "caption": {"text": "\nBeach day\nmore"},
            "video": {"duration": 61, "width": 1920, "height": 800, "file_name": "video.mp4", "video": {"id": 3, "size": 10, "remote": {"unique_id": "u"}}}}})).unwrap();
        assert_eq!((v.title.as_str(), v.seconds, v.file, v.quality()), ("Beach day", 61, 3, Some("1080p")));
        let d = |name: &str, mime: &str| Video::from_message(&json!({"id": 5, "content": {"@type": "messageDocument", "document": {"file_name": name, "mime_type": mime, "document": {"id": 4}}}}));
        assert_eq!(d("My.Talk.MKV", "application/octet-stream").unwrap().title, "My Talk");
        assert!(d("notes.pdf", "application/pdf").is_none());
        let body = json!({"@type": "messageVideo", "video": {"video": {"id": 3}}});
        assert!(Video::from_message(&json!({"id": 5, "content": body, "self_destruct_type": {"@type": "messageSelfDestructTypeImmediately"}})).is_none());
        assert!(Video::from_message(&json!({"id": 5, "content": body, "can_be_saved": false})).unwrap().locked);
        assert!(!Video::from_message(&json!({"id": 5, "content": body, "self_destruct_type": null})).unwrap().locked);
    }

    #[test]
    fn garbage_is_no_video() {
        for v in [json!(null), json!([]), json!({"content": 4}), json!({"content": {"@type": "messageVideo"}}), json!({"content": {"@type": "messageVideo", "video": {"video": {"id": -1}}}})] {
            assert!(Video::from_message(&v).is_none());
        }
    }

    #[test]
    fn small_things() {
        assert_eq!(base64("SGVsbG8="), Some(b"Hello".to_vec()));
        assert_eq!(base64("S*"), None);
        assert_eq!((clock(3725.9), clock(59.0), clock(f64::NAN)), ("1:02:05".into(), "0:59".into(), "0:00".into()));
        assert_eq!(bytes(1_717_986_918), "1.60 GB");
    }
}

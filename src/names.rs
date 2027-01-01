//! What a file's name and caption say about the video: its title, year, episode and quality.
//!
//! Names come from strangers, so nothing here can fail: a name that says nothing is a clip under
//! its own words.

use std::sync::LazyLock;

use regex::Regex;

use crate::media::tidy;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Name {
    pub title: String,
    pub year: Option<i32>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    /// The last one, in a file that holds several.
    pub until: Option<u32>,
    pub episode_title: String,
    pub part: Option<u32>,
    pub quality: Option<&'static str>,
    pub hdr: bool,
    pub source: Option<&'static str>,
    pub sound: Option<&'static str>,
    pub languages: Vec<&'static str>,
    /// The name of a work, and not only of a file: worth a poster.
    pub known: bool,
}

fn re(s: &str) -> Regex {
    Regex::new(s).expect("a fixed pattern")
}

macro_rules! pattern {
    ($name:ident, $text:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| re($text));
    };
}

const SPLIT: usize = 400;

// Words no title holds: a size, a codec, a source.
pattern!(
    HARD,
    r"(?i)\b(?:\d{3,4}[pi]|[48]k|uhd|blu-?ray|b[dr]-?rip|bdremux|remux|web-?rip|web-?dl|web dl|hd-?rip|hd-?tv(?:rip)?|dvd-?(?:rip|scr|r)|pdtv|vodrip|pre-?dvd|hd-?ts|ds4k|[xh] ?\.?26[456]|hevc|avc|xvid|divx|av1|10 ?bit|8 ?bit|hdr(?:10)?(?:\+|plus)?|dovi|e-?ac-?3|ac3|aac\d?|ddp?\+?\d|ddp|dts(?:-hd)?|truehd|atmos|flac|\d+ ?kbps|[em]-?subs?|esubs?|\d+(?:\.\d+)? ?[mg]b)\b"
);
// Words a title can hold, which end it only once something else has shown it is a release.
pattern!(
    SOFT,
    r"(?i)[\s\[(]+(?:hq|true|proper|repack|extended|unrated|uncut|remastered|imax|criterion|theatrical|director'?s cut|hybrid|dual audio|multi audio|dubbed|complete|web|hdr|dv|nf|amzn|dsnp|hmax|zee5|sonyliv|jhs|hotstar|malayalam|tamil|telugu|hindi|kannada|english|bengali|marathi|punjabi|korean|japanese|multi)[\s\])]*$"
);
pattern!(EPISODE, r"(?i)\bs(\d{1,2})[\s._-]*e(?:p(?:isode)?)?[\s.]?(\d{1,4})(?:[\s._]?-?[\s._]?e(\d{1,4})|-(\d{1,3})\b)?");
pattern!(EPISODE_LONG, r"(?i)\bseason[\s._-]*(\d{1,2})[\s._,-]*(?:episode|ep)[\s._-]*(\d{1,4})\b");
pattern!(EPISODE_X, r"(?i)\b(\d{1,2})x(\d{2,3})\b");
pattern!(EPISODE_ONLY, r"(?i)\b(?:episode|ep)[\s._-]*(\d{1,4})\b");
pattern!(SEASON_ONLY, r"(?i)\b(?:season[\s._-]*|s)(\d{1,2})\b");
pattern!(YEAR, r"(?:19|20)\d{2}");
pattern!(DATE, r"(?:19|20)\d{2}[-._ ]?(?:0[1-9]|1[0-2])[-._ ]?(?:0[1-9]|[12]\d|3[01])");
pattern!(LEAD, r"^(?:\s*(?:\[[^\]]{1,40}\]|www\.[\w.-]+\.\w{2,6}|[\w-]+\.(?:com|net|org|my|ms|in|cc)\b)[\s._-]*)+");
pattern!(HANDLE, r"^\s*@(?:\w+[\s-]+|[A-Za-z0-9]+[_.])[-\s]*");
pattern!(PART, r"(?i)\b(?:cd|disc)[\s._-]?(\d)\b");
pattern!(LABEL, r"(?i)^(?:file ?name|name|title|movie|video)\s*[:\-]\s*");
pattern!(JUNK, r"(?i)^(?:(?:img|vid|mov|dsc|pxl|wa|screen ?recording|screenshot|video|movie|record|clip|untitled|download)\b[\s\d_-]*|[\da-f\s-]{6,})$");
pattern!(EXTRA, r"(?i)\b(?:trailer|teaser|promo|lyrical|video song|making of|interview|first look|glimpse)\b");

// "DDP5.1" and "5 1", but not the end of "E05.1080p".
pattern!(SOUND, r"(?:^|\D)([57])[._ ]1(?:\D|$)");

const LANGUAGES: &[(&str, &str)] = &[
    ("malayalam", "Malayalam"), ("mal", "Malayalam"), ("tamil", "Tamil"), ("tam", "Tamil"), ("telugu", "Telugu"), ("tel", "Telugu"), ("hindi", "Hindi"), ("hin", "Hindi"),
    ("kannada", "Kannada"), ("kan", "Kannada"), ("english", "English"), ("eng", "English"), ("bengali", "Bengali"), ("marathi", "Marathi"), ("punjabi", "Punjabi"),
    ("korean", "Korean"), ("japanese", "Japanese"), ("chinese", "Chinese"), ("spanish", "Spanish"), ("french", "French"), ("german", "German"), ("italian", "Italian"),
    ("russian", "Russian"), ("arabic", "Arabic"), ("turkish", "Turkish"),
];

fn this_year() -> i32 {
    1970 + (crate::store::now() / 31_556_952) as i32
}

fn short(s: &str) -> &str {
    match s.char_indices().nth(SPLIT) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// Letters set in another alphabet's clothes, which some captions are full of, and emoji, go.
fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii() || (c.is_alphanumeric() && !('\u{1D400}'..='\u{1D7FF}').contains(c)) || "\u{2019}\u{2026}".contains(*c)).collect()
}

fn trim(s: &str) -> String {
    let s = s.trim_matches(|c: char| c.is_whitespace() || "-_.,:;|~+&([{".contains(c));
    // A closing bracket stays where its opening one does.
    let open = s.contains('(') || s.contains('[');
    let s = if open { s } else { s.trim_matches(|c: char| c.is_whitespace() || ")]}".contains(c)) };
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn number(m: Option<regex::Match>) -> Option<u32> {
    m.and_then(|m| m.as_str().parse().ok())
}

/// One line of text taken apart.
fn read(raw: &str) -> Name {
    let text = LEAD.replace(short(raw), "").into_owned();
    let text = tidy(&HANDLE.replace(&text, ""));
    let mut n = Name::default();
    let hard = HARD.find(&text).map(|m| m.start());

    let episode = [&*EPISODE, &*EPISODE_LONG, &*EPISODE_X].into_iter().find_map(|r| r.captures(&text));
    let mut end = text.len();
    let mut after = None;
    if let Some(c) = episode {
        let whole = c.get(0).expect("a match");
        (n.season, n.episode) = (number(c.get(1)), number(c.get(2)));
        n.until = number(c.get(3).or(c.get(4))).filter(|u| Some(*u) > n.episode);
        end = whole.start();
        after = Some(whole.end());
    } else if let Some(c) = EPISODE_ONLY.captures(&text).filter(|c| c.get(0).is_some_and(|m| m.start() > 0)) {
        let whole = c.get(0).expect("a match");
        (n.season, n.episode) = (Some(1), number(c.get(1)));
        end = whole.start();
        after = Some(whole.end());
    } else if let Some(c) = SEASON_ONLY.captures(&text).filter(|c| c.get(0).is_some_and(|m| m.start() > 0)) {
        n.season = number(c.get(1));
        end = c.get(0).expect("a match").start();
    }
    end = end.min(hard.unwrap_or(text.len()));

    // The last year before the technical words is the year; one before it belongs to the title.
    // "2012 (2009)", "Runner 2049 2017".
    let dated = DATE.find(&text).filter(|d| !HARD.is_match(&text[..d.start()]));
    if dated.is_none() {
        let limit = hard.unwrap_or(text.len());
        let b = text.as_bytes();
        let apart = |i: Option<usize>| i.and_then(|i| b.get(i)).is_none_or(|c| !c.is_ascii_alphanumeric());
        let years = YEAR.find_iter(&text).filter(|m| m.start() > 0 && m.start() < limit.max(1) && apart(m.start().checked_sub(1)) && apart(Some(m.end())));
        let bracketed = |m: &regex::Match| matches!(b.get(m.start().wrapping_sub(1)), Some(b'(' | b'['));
        let all: Vec<_> = years.filter(|m| m.as_str().parse::<i32>().is_ok_and(|y| y <= this_year() + 1)).collect();
        if let Some(y) = all.iter().find(|m| bracketed(m)).or(all.last()) {
            n.year = y.as_str().parse().ok();
            end = end.min(y.start());
        }
    }

    let mut title = trim(&text[..end]);
    if let Some(c) = PART.captures(&text) {
        n.part = number(c.get(1));
        title = trim(PART.split(&title).next().unwrap_or(""));
    }
    if let Some(at) = title.find('@').filter(|a| *a > 0) {
        title = trim(&title[..at]);
    }
    if hard.is_some() || n.year.is_some() || n.episode.is_some() {
        while let Some(m) = SOFT.find(&title).filter(|m| m.start() > 0) {
            title = trim(&title[..m.start()]);
        }
    }
    n.title = title;
    if let Some(a) = after {
        let rest = &text[a..];
        let stop = [HARD.find(rest).map(|m| m.start()), YEAR.find(rest).map(|m| m.start()), rest.find('@'), rest.find('[')].into_iter().flatten().min().unwrap_or(rest.len());
        let mut t = trim(&rest[..stop]);
        while let Some(m) = SOFT.find(&format!(" {t}")).map(|m| m.start()) {
            t = trim(&format!(" {t}")[..m]);
        }
        n.episode_title = t;
    }
    n
}

fn tags(text: &str, n: &mut Name) {
    let low = short(text).to_lowercase();
    let t = format!(" {} ", low.replace(|c: char| !c.is_ascii_alphanumeric() && c != '+', " "));
    let has = |w: &str| t.contains(w);
    n.quality = [("2160p", "4K"), (" 4k ", "4K"), ("1440p", "1440p"), ("1080p", "1080p"), ("1080i", "1080p"), ("720p", "720p"), ("576p", "SD"), ("480p", "SD"), ("360p", "SD")]
        .into_iter()
        .find(|(w, _)| has(w))
        .map(|(_, q)| q);
    n.hdr = [" hdr ", " hdr10", " dv ", " dovi ", " dolby vision "].into_iter().any(has);
    n.source = [
        ("bluray", "Blu-ray"), ("blu ray", "Blu-ray"), ("bdrip", "Blu-ray"), ("brrip", "Blu-ray"), ("remux", "Blu-ray"), ("web dl", "WEB"), ("webdl", "WEB"), ("webrip", "WEB"), ("web rip", "WEB"),
        ("hdrip", "HDRip"), ("hdtv", "TV"), ("dvd", "DVD"),
    ]
    .into_iter()
    .find(|(w, _)| has(w))
    .map(|(_, s)| s);
    n.sound = match SOUND.captures(&low).and_then(|c| c.get(1)).map(|m| m.as_str()) {
        _ if has("atmos") => Some("Atmos"),
        Some("7") => Some("7.1"),
        Some(_) => Some("5.1"),
        None if has(" 8ch ") => Some("7.1"),
        None if has(" 6ch ") => Some("5.1"),
        None => None,
    };
    for (w, l) in LANGUAGES {
        if has(&format!(" {w} ")) && !n.languages.contains(l) {
            n.languages.push(l);
        }
    }
}

/// What the name and the caption of a video say together. `seconds` and `size` are 0 when unknown.
pub fn parse(file_name: &str, caption: &str, seconds: i64, size: u64) -> Name {
    let line = plain(caption).lines().map(str::trim).find(|l| l.chars().filter(|c| c.is_alphanumeric()).count() > 2).unwrap_or("").to_string();
    let line = LABEL.replace(line.trim_start_matches(|c: char| !c.is_alphanumeric() && !"[@(".contains(c)), "").into_owned();
    let stem = tidy(file_name);
    let junk = |s: &str| s.chars().filter(|c| c.is_alphabetic()).count() < 2 && s.chars().filter(|c| c.is_ascii_digit()).count() != 1 && YEAR.find(s).is_none() || JUNK.is_match(s);

    let mut n = read(file_name);
    let telling = |n: &Name| n.year.is_some() || n.episode.is_some();
    if !telling(&n) || junk(&stem) {
        // Only a caption that reads like a name, not a story with a year in it.
        let c = read(&line);
        if telling(&c) && !c.title.is_empty() && c.title.len() < 80 && (HARD.is_match(&line) || c.episode.is_some()) {
            n = c;
        }
    }
    tags(&format!("{file_name} {line}"), &mut n);
    let long = seconds == 0 || seconds >= 15 * 60;
    let heavy = size == 0 || size > 120_000_000;
    let release = HARD.is_match(&stem) || HARD.is_match(&line);
    let episode = n.season.is_some() && n.episode.is_some();
    n.known = !n.title.is_empty()
        && !junk(&n.title)
        && !EXTRA.is_match(&stem)
        && heavy
        && (long && n.year.is_some() && (release || size > 300_000_000) || long && release && n.title.len() < 60 || episode && (seconds == 0 || seconds >= 4 * 60));
    if !n.known {
        // A clip goes by what was written with it, unless its file has a name of its own.
        n.title = if junk(&stem) || stem.is_empty() {
            let t = caption.lines().map(str::trim).find(|l| l.chars().any(char::is_alphanumeric)).unwrap_or("");
            let t: String = t.chars().filter(|c| !matches!(*c as u32, 0x1F1E6..=0x1F1FF | 0x2600..=0x27BF | 0x1F300..=0x1FAFF | 0xFE0F | 0x200D)).collect();
            let t = trim(&t);
            if t.is_empty() { if stem.is_empty() { "Video".into() } else { stem } } else { t }
        } else {
            stem
        };
        (n.year, n.season, n.episode, n.until) = (None, None, None, None);
        n.episode_title.clear();
    }
    n
}

const NUMBERS: &[(&str, &str)] = &[
    ("one", "1"), ("two", "2"), ("three", "3"), ("four", "4"), ("five", "5"), ("six", "6"), ("seven", "7"), ("eight", "8"), ("nine", "9"), ("ten", "10"),
    ("ii", "2"), ("iii", "3"), ("iv", "4"), ("vi", "6"), ("vii", "7"), ("viii", "8"), ("ix", "9"), ("and", ""), ("&", ""), ("the", ""),
];

/// A title boiled down to what two spellings of it share.
pub fn squash(title: &str) -> String {
    let mut out = String::new();
    let low: String = title
        .to_lowercase()
        .chars()
        .map(|c| match c {
            '\u{e0}'..='\u{e5}' => 'a',
            '\u{e8}'..='\u{eb}' => 'e',
            '\u{ec}'..='\u{ef}' => 'i',
            '\u{f2}'..='\u{f6}' | '\u{f8}' | '\u{14d}' => 'o',
            '\u{f9}'..='\u{fc}' | '\u{16b}' => 'u',
            '\u{e7}' => 'c',
            '\u{f1}' => 'n',
            c => c,
        })
        .filter(|c| !"'\u{2019}`.".contains(*c))
        .collect();
    for w in low.split(|c: char| !c.is_alphanumeric() && c != '&').filter(|w| !w.is_empty()) {
        out.push_str(NUMBERS.iter().find(|(a, _)| *a == w).map_or(w, |(_, b)| b));
    }
    if out.is_empty() { low.chars().filter(|c| c.is_alphanumeric()).collect() } else { out }
}

/// How alike two squashed titles are, 0 to 1: the share of letter pairs they have in common.
pub fn alike(a: &str, b: &str) -> f32 {
    if a == b {
        return 1.0;
    }
    let pairs = |s: &str| -> Vec<(char, char)> { s.chars().zip(s.chars().skip(1)).collect() };
    let (x, mut y) = (pairs(a), pairs(b));
    let all = x.len() + y.len();
    if all == 0 {
        return 0.0;
    }
    let mut same = 0;
    for p in x {
        if let Some(i) = y.iter().position(|q| *q == p) {
            y.swap_remove(i);
            same += 1;
        }
    }
    2.0 * same as f32 / all as f32
}

impl Name {
    /// The same for every copy and every episode of one work.
    pub fn key(&self) -> String {
        let t = squash(&self.title);
        match (self.show(), self.year) {
            (true, _) => format!("show:{t}"),
            (false, Some(y)) => format!("one:{t}:{y}"),
            (false, None) => format!("one:{t}"),
        }
    }

    pub fn show(&self) -> bool {
        self.season.is_some()
    }

    /// "S1 E8", "S1 E8-9".
    pub fn code(&self) -> String {
        match (self.season, self.episode, self.until) {
            (Some(s), Some(e), Some(u)) => format!("S{s} E{e}-{u}"),
            (Some(s), Some(e), None) => format!("S{s} E{e}"),
            (Some(s), None, _) => format!("Season {s}"),
            _ => String::new(),
        }
    }
}

/// Codes as files have them, the one to ask for first, and the names.
const TONGUES: &[(&str, &str)] = &[
    ("en eng", "English"), ("ml mal", "Malayalam"), ("hi hin", "Hindi"), ("ta tam", "Tamil"), ("te tel", "Telugu"), ("kn kan", "Kannada"), ("bn ben", "Bengali"),
    ("mr mar", "Marathi"), ("gu guj", "Gujarati"), ("pa pan", "Punjabi"), ("ur urd", "Urdu"), ("ar ara", "Arabic"), ("bg bul", "Bulgarian"), ("ca cat", "Catalan"),
    ("cs cze ces", "Czech"), ("da dan", "Danish"), ("de ger deu", "German"), ("el gre ell", "Greek"), ("es spa", "Spanish"), ("et est", "Estonian"), ("eu baq eus", "Basque"),
    ("fa per fas", "Persian"), ("fi fin", "Finnish"), ("fil", "Filipino"), ("fr fre fra", "French"), ("gl glg", "Galician"), ("he heb iw", "Hebrew"), ("hr hrv", "Croatian"),
    ("hu hun", "Hungarian"), ("id ind", "Indonesian"), ("is ice isl", "Icelandic"), ("it ita", "Italian"), ("ja jpn", "Japanese"), ("ko kor", "Korean"), ("lt lit", "Lithuanian"),
    ("lv lav", "Latvian"), ("ms may msa", "Malay"), ("nb nob no nor", "Norwegian"), ("nl dut nld", "Dutch"), ("pl pol", "Polish"), ("pt por", "Portuguese"), ("ro rum ron", "Romanian"),
    ("ru rus", "Russian"), ("sk slo slk", "Slovak"), ("sl slv", "Slovenian"), ("sr srp", "Serbian"), ("sv swe", "Swedish"), ("th tha", "Thai"), ("tr tur", "Turkish"),
    ("uk ukr", "Ukrainian"), ("vi vie", "Vietnamese"), ("zh chi zho yue cmn", "Chinese"),
];

/// Every language there is a name for, with the code to ask for it by, in the order of their names.
pub fn languages() -> Vec<(&'static str, &'static str)> {
    let mut all: Vec<_> = TONGUES.iter().map(|(c, n)| (c.split(' ').next().unwrap_or(c), *n)).collect();
    all.sort_by_key(|l| l.1);
    all
}

/// A language from its code, as files name it: "en", "eng" or "en-US".
pub fn language(code: &str) -> String {
    let code = code.replace('_', "-");
    let (base, rest) = code.split_once('-').unwrap_or((&code, ""));
    let base = base.to_lowercase();
    match TONGUES.iter().find(|(c, _)| c.split(' ').any(|c| c == base)) {
        Some((_, n)) if rest.is_empty() => n.to_string(),
        Some((_, n)) => format!("{n} ({rest})"),
        None => code.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(f: &str) -> Name {
        parse(f, "", 0, 2_000_000_000)
    }

    #[test]
    fn titles_and_years() {
        for (f, title, year) in [
            ("Harbour_Notes_Part_Two_2024_REPACK_1080p_10bit_WEBRip_6CH_x265_HEVC_GRP.mkv", "Harbour Notes Part Two", 2024),
            ("@C_H_A_N-Harbour.2021.1080p.BluRay.x265-GRP_CD1.mkv", "Harbour", 2021),
            ("Night Train (2026) Malayalam HQ HDRip - 1080p - x265 -.mkv", "Night Train", 2026),
            ("N_T:_Night_Train_2026_@SOMECHANNEL_Tamil_HQ_HDRip_1080p_HEVC.mkv", "N T: Night Train", 2026),
            ("[CC].Garden.Party.2012.Malayalam.1080p.WEBRip.x265.mkv", "Garden Party", 2012),
            ("www.some-site.my - Lucky Garden (2024)[Telugu - 72.mkv", "Lucky Garden", 2024),
            ("@CW The.Sum.of.Parts.2002.720p.10bit.BluRay.x265.Esubs.mkv", "The Sum of Parts", 2002),
            ("Runner.2049.2017.1080p.BluRay.mkv", "Runner 2049", 2017),
            ("2012.2009.1080p.BluRay.mkv", "2012", 2009),
            ("8.Mile.Road.2002.1080p.Bluray.x265.Site.com.mkv", "8 Mile Road", 2002),
            ("Garden.2021.1080p.AMZN.DDP.5.1.x265.[Group].mkv", "Garden", 2021),
            ("Fox.2009.CRITERION.COLLECTION.1080p.10bit.BluRa.mkv", "Fox", 2009),
        ] {
            let n = film(f);
            assert_eq!((n.title.as_str(), n.year, n.known), (title, Some(year), true), "{f}");
        }
        assert_eq!(film("@C_H-Harbour.2021.1080p.BluRay_CD1.mkv").part, Some(1));
    }

    #[test]
    fn episodes() {
        for (f, title, s, e, name) in [
            ("Harbour.2023.S01E08.Crash.and.Burn.1080p.WebRip.x265.10Bit.AC3.mkv", "Harbour", 1, 8, "Crash and Burn"),
            ("Limits S01E22 720p x265 [@Channel].mkv", "Limits", 1, 22, ""),
            ("The.Office.Block.S09E26.1080p.AMZN.WEB-DL.DDP2.0~Group.mkv", "The Office Block", 9, 26, ""),
            ("[MS] Pharmacy S01E02 Malayalam 720p JHS WEBDL HEVC DDP5.1.mkv", "Pharmacy", 1, 2, ""),
            ("Harbour Season 2 Episode 5.mkv", "Harbour", 2, 5, ""),
            ("Harbour 3x07 The Wind.mkv", "Harbour", 3, 7, "The Wind"),
        ] {
            let n = film(f);
            assert_eq!((n.title.as_str(), n.season, n.episode, n.episode_title.as_str(), n.known), (title, Some(s), Some(e), name, true), "{f}");
            assert_eq!(n.year.is_some(), f.contains("2023"), "{f}");
        }
        let n = film("Harbour.S01E07.1080p.HDRip.Hindi.5.1-Tamil.mkv");
        assert_eq!((n.sound, n.hdr, n.languages.as_slice()), (Some("5.1"), false, &["Tamil", "Hindi"][..]));
        assert_eq!(film("Harbour.S01E07.1080p.mkv").sound, None);
        assert_eq!(film("Harbour.S01E01E02.1080p.mkv").code(), "S1 E1-2");
        assert_eq!(film("Harbour.S01E01.1080p.mkv").key(), film("Harbour 2023 S02E04 720p.mkv").key());
    }

    #[test]
    fn a_clip_is_no_title() {
        let n = parse("IMG_1234.MP4", "\u{1F6A8} Someone said in 2026: hello there\nmore", 20, 900_000);
        assert_eq!((n.title.as_str(), n.known, n.year), ("Someone said in 2026: hello there", false, None));
        assert!(!parse("-1234567890123456789.mp4", "", 12, 7_000_000).known);
        assert!(!parse("Some Game V 2024.06.02 - 15.23.58.01.mp4", "", 268, 1_620_000_000).known);
        assert!(!parse("Night Train (2026) Official Trailer 1080p.mp4", "", 150, 90_000_000).known);
        assert_eq!(parse("", "", 0, 0).title, "Video");
    }

    #[test]
    fn the_caption_helps_when_the_name_does_not() {
        let n = parse("", "www.site.ms - HARBOUR (2022) 1080p TRUE WEB-DL - HQ - AVC", 5973, 1_797_000_000);
        assert_eq!((n.title.as_str(), n.year, n.quality), ("HARBOUR", Some(2022), Some("1080p")));
        let n = parse("Harbour_2026_10.mkv", "\u{1F5C2} File Name: Harbour_2026_2160p_HDR_MAL_HIN_WEBRip 5.1", 0, 1 << 31);
        assert_eq!((n.quality, n.hdr, n.sound, n.languages.as_slice()), (Some("4K"), true, Some("5.1"), &["Malayalam", "Hindi"][..]));
    }

    #[test]
    fn spellings_meet() {
        assert_eq!(squash("The Curious Four: New Steps"), squash("Curious 4 New Steps"));
        assert_eq!(squash("It's a Day & Night"), squash("Its A Day and Night"));
        assert!(alike(&squash("Harbour Notes"), &squash("Harbor Notes")) > 0.85);
        assert!(alike("harbour", "garden") < 0.3);
        assert_eq!(alike("", ""), 1.0);
        assert_eq!(alike("a", "b"), 0.0);
    }

    #[test]
    fn garbage_is_survived() {
        for s in ["", ".", "...", "@", "@@@", "[", "]]]]", "S01E", "s99e9999e1", "(((2024", "\u{0}\u{1}", "\u{1F600}", "2024", "1080p", "e\u{301}2024\u{200d}"] {
            let _ = parse(s, s, -5, 0);
            let _ = read(s).key();
        }
        let _ = parse(&"a.2024.".repeat(20_000), &"\u{0d2e}S01E01 ".repeat(20_000), i64::MAX, u64::MAX);
    }

    /// Reads a list of real names kept outside the repository: `[{"fn", "cap", "d", "s"}]`.
    #[test]
    #[ignore = "needs TMPLAYER_NAMES"]
    fn a_private_list() {
        let list: serde_json::Value = serde_json::from_slice(&std::fs::read(std::env::var("TMPLAYER_NAMES").unwrap()).unwrap()).unwrap();
        for v in list.as_array().unwrap() {
            let n = parse(v["fn"].as_str().unwrap_or(""), v["cap"].as_str().unwrap_or(""), v["d"].as_i64().unwrap_or(0), v["s"].as_u64().unwrap_or(0));
            println!("{} | {} | {:?} {} {:?} {:?} | {}", if n.known { "T" } else { "-" }, n.title, n.year, n.code(), n.episode_title, [n.quality, n.source, n.sound], n.languages.join(","));
        }
    }
}

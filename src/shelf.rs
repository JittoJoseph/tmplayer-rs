//! Messages put together into titles: the copies of one video, and the episodes of one show.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use crate::media::Video;
use crate::names::{parse, Name};
use crate::store::{Data, Sources, Watch};

#[derive(Clone, Debug)]
pub struct Item {
    pub video: Arc<Video>,
    pub name: Arc<Name>,
}

#[derive(Clone, Debug)]
pub struct Title {
    pub key: String,
    /// The name of the newest of its videos.
    pub name: Arc<Name>,
    /// The newest first, with every message a file is in. What is shown goes by [`Title::copies`].
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Default)]
pub struct Shelf {
    pub titles: Vec<Arc<Title>>,
    /// What is no title: a clip, a recording, a video from a friend.
    pub clips: Vec<Arc<Video>>,
}

/// What each message's name means, worked out once.
#[derive(Default)]
pub struct Names(HashMap<(i64, i64), Arc<Name>>);

impl Names {
    pub fn of(&mut self, v: &Video) -> Arc<Name> {
        if self.0.len() > 20_000 {
            self.0.clear();
        }
        self.0.entry((v.chat, v.message)).or_insert_with(|| Arc::new(parse(&v.file_name, &v.caption, v.seconds, v.size))).clone()
    }
}

/// The chat with oneself, Saved Messages, once it is known.
static SAVED: AtomicI64 = AtomicI64::new(0);

pub fn set_saved(chat: i64) {
    SAVED.store(chat, Ordering::Relaxed);
}

pub fn saved() -> i64 {
    SAVED.load(Ordering::Relaxed)
}

/// Of the same file in several chats the highest is shown: the one in Saved Messages, else the newest.
fn rank(v: &Video, saved: i64) -> (bool, i64, i64) {
    (saved != 0 && v.chat == saved, v.date, v.message)
}

/// Each file once.
fn once(mut items: Vec<Item>, saved: i64) -> Vec<Item> {
    items.sort_by_key(|i| Reverse(rank(&i.video, saved)));
    let mut had = HashSet::new();
    items.retain(|i| i.video.unique.is_empty() || had.insert(i.video.unique.clone()));
    items
}

/// A higher one is a better picture.
fn quality(i: &Item) -> u8 {
    match i.name.quality.or_else(|| i.video.quality()) {
        Some("4K") => 5,
        Some("1440p") => 4,
        Some("1080p") => 3,
        Some("720p") => 2,
        Some(_) => 1,
        None => 0,
    }
}

/// Leaves out what is from a chat that is not wanted, unless that is all there is: a video the
/// viewer began there still has a title.
pub fn wanted(items: &mut Vec<Item>, from: &Sources) {
    if items.iter().any(|i| from.takes(i.video.chat)) {
        items.retain(|i| from.takes(i.video.chat));
    }
}

pub fn gather(names: &mut Names, videos: &[Arc<Video>]) -> Shelf {
    gather_for(names, videos, saved())
}

fn gather_for(names: &mut Names, videos: &[Arc<Video>], saved: i64) -> Shelf {
    // The same file may have words beside it in one chat and none in another: all go by the one
    // that says what it is.
    let mut first: HashMap<&str, &Arc<Video>> = HashMap::new();
    for v in videos.iter().filter(|v| !v.unique.is_empty()) {
        let had = first.entry(&v.unique).or_insert(v);
        if (names.of(v).known, rank(v, saved)) > (names.of(had).known, rank(had, saved)) {
            *had = v;
        }
    }
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut titles: Vec<Title> = vec![];
    let mut clips = vec![];
    for v in videos {
        let shown = first.get(v.unique.as_str()).copied().unwrap_or(v);
        let name = names.of(shown);
        if !name.known {
            if v.key() == shown.key() {
                clips.push(v.clone());
            }
            continue;
        }
        names.0.insert((v.chat, v.message), name.clone());
        let key = name.key();
        let item = Item { video: v.clone(), name: name.clone() };
        match at.get(&key) {
            Some(i) => titles[*i].items.push(item),
            None => {
                at.insert(key.clone(), titles.len());
                titles.push(Title { key, name, items: vec![item] });
            }
        }
    }
    // A copy whose name has no year joins the one that has, when there is only one.
    for i in (0..titles.len()).rev() {
        if titles[i].name.show() || titles[i].name.year.is_some() {
            continue;
        }
        let start = format!("{}:", titles[i].key);
        let mut dated = titles.iter().enumerate().filter(|(_, t)| t.key.starts_with(&start)).map(|(j, _)| j);
        if let (Some(j), None) = (dated.next(), dated.next()) {
            let lost = titles.remove(i);
            let j = if j > i { j - 1 } else { j };
            titles[j].items.extend(lost.items);
        }
    }
    for t in &mut titles {
        t.items.sort_by_key(|i| Reverse((i.video.date, i.video.message)));
    }
    titles.sort_by_key(|t| Reverse(t.items[0].video.date));
    Shelf { titles: titles.into_iter().map(Arc::new).collect(), clips }
}

impl Title {
    pub fn show(&self) -> bool {
        self.name.show()
    }

    pub fn newest(&self) -> &Item {
        &self.items[0]
    }

    /// The copies of a single video, the best first; of a show, all its files. A file that is in
    /// several chats is there once.
    pub fn copies(&self) -> Vec<Item> {
        self.copies_for(saved())
    }

    fn copies_for(&self, saved: i64) -> Vec<Item> {
        let mut all = once(self.items.clone(), saved);
        all.sort_by_key(|i| (i.name.part, Reverse(quality(i)), Reverse(i.video.size)));
        all
    }

    /// Season and episode, each with its copies, the best first. A file without an episode number
    /// stands at 0.
    pub fn episodes(&self) -> BTreeMap<(u32, u32), Vec<Item>> {
        let mut all: BTreeMap<(u32, u32), Vec<Item>> = BTreeMap::new();
        for i in self.copies() {
            all.entry((i.name.season.unwrap_or(1), i.name.episode.unwrap_or(0))).or_default().push(i);
        }
        all
    }

    /// The last of its videos that was watched, if any was.
    pub fn watched<'a>(&self, d: &'a Data) -> Option<(&Item, &'a Watch)> {
        self.items.iter().filter_map(|i| Some((i, d.watch.get(&i.video.key())?))).max_by_key(|(_, w)| w.updated)
    }

    /// What Play means: where it was left, else the episode after the last one seen, else the
    /// first. The number is how much of it is behind the viewer, 0 to 1.
    pub fn next(&self, d: &Data) -> (Item, f32) {
        let last = self.watched(d);
        if let Some((i, w)) = &last {
            if !w.finished && w.position > 0.0 {
                let shown = self.copies().into_iter().find(|c| c.video.same(&i.video)).unwrap_or_else(|| (*i).clone());
                return (shown, (w.position / w.duration.max(1.0)) as f32);
            }
        }
        if !self.show() {
            return (self.copies().swap_remove(0), 0.0);
        }
        let all = self.episodes();
        let after = last.and_then(|(i, _)| {
            let at = (i.name.season.unwrap_or(1), i.name.until.or(i.name.episode).unwrap_or(0));
            all.range((std::ops::Bound::Excluded(at), std::ops::Bound::Unbounded)).next()
        });
        (after.or_else(|| all.iter().next()).expect("a title has a video").1[0].clone(), 0.0)
    }

    /// Every episode in order, in the copy closest to `like`: what plays after what.
    pub fn queue(&self, like: &Item) -> Vec<Arc<Video>> {
        if !self.show() {
            // The second disc follows the first.
            let parts = like.name.part.is_some();
            let mut all: Vec<Item> = self.copies().into_iter().filter(|i| parts && i.name.part.is_some() && quality(i) == quality(like)).collect();
            all.dedup_by_key(|i| i.name.part);
            return all.into_iter().map(|i| i.video).collect();
        }
        let near = |i: &&Item| (!i.video.same(&like.video), quality(i).abs_diff(quality(like)), i.video.chat != like.video.chat);
        self.episodes().values().filter_map(|c| c.iter().min_by_key(near)).map(|i| i.video.clone()).collect()
    }

    pub fn finished(&self, d: &Data) -> bool {
        let seen = |i: &Item| d.watch.get(&i.video.key()).is_some_and(|w| w.finished);
        if !self.show() {
            return self.items.iter().any(seen);
        }
        // Of every message, also those not shown: it may have been watched from one of them.
        let mut all: HashMap<_, bool> = HashMap::new();
        for i in &self.items {
            *all.entry((i.name.season.unwrap_or(1), i.name.episode.unwrap_or(0))).or_default() |= seen(i);
        }
        all.values().all(|seen| *seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(message: i64, name: &str) -> Arc<Video> {
        Arc::new(Video { chat: 1, message, date: message, file_name: name.into(), size: 1 << 30, ..Default::default() })
    }

    fn shelf() -> Shelf {
        let all = [
            v(9, "Harbour.S01E02.1080p.WEBRip.mkv"),
            v(8, "Harbour.S01E01.720p.WEBRip.mkv"),
            v(7, "Night.Train.2020.720p.WEBRip.mkv"),
            v(6, "IMG_0001.mp4"),
            v(5, "Harbour.S01E01.1080p.WEBRip.mkv"),
            v(4, "Night Train 1080p BluRay.mkv"),
            v(3, "Harbour.S02E01.1080p.WEBRip.mkv"),
        ];
        gather(&mut Names::default(), &all)
    }

    #[test]
    fn copies_and_episodes_come_together() {
        let s = shelf();
        assert_eq!((s.titles.len(), s.clips.len()), (2, 1));
        let (show, one) = (&s.titles[0], &s.titles[1]);
        assert_eq!(show.episodes().keys().copied().collect::<Vec<_>>(), [(1, 1), (1, 2), (2, 1)]);
        assert_eq!(one.copies().iter().map(|i| i.video.message).collect::<Vec<_>>(), [4, 7]);
        let like = show.items.iter().find(|i| i.video.message == 8).unwrap();
        assert_eq!(show.queue(like).iter().map(|v| v.message).collect::<Vec<_>>(), [8, 9, 3]);
        assert!(one.queue(&one.items[0]).is_empty());
    }

    fn sent(chat: i64, message: i64, unique: &str, name: &str) -> Arc<Video> {
        Arc::new(Video { chat, unique: unique.into(), ..(*v(message, name)).clone() })
    }

    #[test]
    fn a_chat_that_is_not_wanted_gives_no_versions() {
        let from = |chat: i64| Item { video: Arc::new(Video { chat, ..Default::default() }), name: Arc::new(parse("Harbour.2020.1080p.mkv", "", 0, 0)) };
        let left = |chats: &[i64], s: &Sources| {
            let mut items: Vec<Item> = chats.iter().map(|c| from(*c)).collect();
            wanted(&mut items, s);
            items.iter().map(|i| i.video.chat).collect::<Vec<_>>()
        };
        let mut s = Sources::default();
        assert_eq!(left(&[1, 2, 3], &s), [1, 2, 3]);
        s.set(2, false);
        assert_eq!(left(&[1, 2, 3], &s), [1, 3]);
        assert_eq!(left(&[2], &s), [2], "all there is of it");
        assert_eq!(left(&[], &s), [] as [i64; 0]);
    }

    #[test]
    fn the_same_file_in_many_chats_is_shown_once() {
        const ME: i64 = 77;
        let name = "Night.Train.2020.1080p.WEBRip.mkv";
        let all = [
            sent(1, 9, "a", name),
            sent(2, 8, "a", name),
            sent(ME, 3, "a", name),
            // Another file, and two of which nothing is known to be the same.
            sent(2, 7, "b", "Night.Train.2020.720p.WEBRip.mkv"),
            sent(3, 6, "", "Night.Train.2020.480p.WEBRip.mkv"),
            sent(4, 5, "", "Night.Train.2020.480p.WEBRip.mkv"),
            sent(1, 4, "c", "IMG_0001.mp4"),
            sent(2, 2, "c", "IMG_0001.mp4"),
        ];
        let shown = |saved| {
            let s = gather_for(&mut Names::default(), &all, saved);
            assert_eq!(s.titles.len(), 1);
            (s.titles[0].copies_for(saved).iter().map(|i| i.video.message).collect::<Vec<_>>(), s.clips.iter().map(|v| v.message).collect::<Vec<_>>())
        };
        assert_eq!(shown(ME), (vec![3, 7, 6, 5], vec![4]), "the one in Saved Messages, though it is the oldest");
        assert_eq!(shown(0), (vec![9, 7, 6, 5], vec![4]), "else the newest");
    }

    #[test]
    fn a_file_goes_by_the_chat_that_says_what_it_is() {
        let all = [sent(1, 9, "a", ""), sent(2, 8, "a", "Night.Train.2020.1080p.WEBRip.mkv")];
        let s = gather_for(&mut Names::default(), &all, 0);
        assert_eq!((s.titles.len(), s.clips.len()), (1, 0));
        assert_eq!(s.titles[0].copies_for(0).iter().map(|i| i.video.message).collect::<Vec<_>>(), [9]);
    }

    #[test]
    fn how_far_it_was_watched_goes_with_the_file() {
        let one = |chat, message| sent(chat, message, "a", "Harbour.S01E01.1080p.WEBRip.mkv");
        let (old, new, second) = (one(1, 1), one(2, 5), sent(1, 2, "b", "Harbour.S01E02.1080p.WEBRip.mkv"));
        let mut d = Data::default();
        d.note_position(&old, 300.0, 1000.0);
        let s = gather_for(&mut Names::default(), &[new.clone(), second.clone(), old.clone()], 0);
        let t = &s.titles[0];
        let (next, part) = t.next(&d);
        assert_eq!((next.video.message, (part * 10.0).round()), (5, 3.0), "the one shown, from where the other was left");
        assert_eq!(d.seen(&new).unwrap().position, 300.0);
        // Watched to its end in the other chat, it is left part way nowhere.
        d.note_position(&new, 990.0, 1000.0);
        assert!(d.unfinished().is_empty() && d.watch.len() == 1);
        assert_eq!(t.next(&d).0.video.message, 2);
        assert!(!t.finished(&d));
        d.note_position(&second, 990.0, 1000.0);
        assert!(t.finished(&d));
        assert_eq!(t.queue(&t.items.iter().find(|i| i.video.message == 1).unwrap().clone()).iter().map(|v| v.message).collect::<Vec<_>>(), [5, 2]);
        d.forget(&old);
        assert!(d.seen(&new).is_none() && d.seen(&second).is_some());
    }

    #[test]
    fn play_goes_on_where_it_was() {
        let s = shelf();
        let show = &s.titles[0];
        let mut d = Data::default();
        assert_eq!(show.next(&d).0.video.message, 5);
        d.note_position(&v(9, ""), 30.0, 100.0);
        assert_eq!(show.next(&d).0.video.message, 9);
        assert!((show.next(&d).1 - 0.3).abs() < 0.01);
        d.note_position(&v(9, ""), 99.0, 100.0);
        assert_eq!(show.next(&d).0.video.message, 3);
        assert!(!show.finished(&d));
        for m in [5, 3] {
            d.note_position(&v(m, ""), 99.0, 100.0);
        }
        assert!(show.finished(&d));
    }
}

//! Messages put together into titles: the copies of one video, and the episodes of one show.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::media::Video;
use crate::names::{parse, Name};
use crate::store::{Data, Watch};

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
    /// The newest first.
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

pub fn gather(names: &mut Names, videos: &[Arc<Video>]) -> Shelf {
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut titles: Vec<Title> = vec![];
    let mut clips = vec![];
    for v in videos {
        let name = names.of(v);
        if !name.known {
            clips.push(v.clone());
            continue;
        }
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

    /// The copies of a single video, the best first; of a show, all its files.
    pub fn copies(&self) -> Vec<Item> {
        let mut all = self.items.clone();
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
                return ((*i).clone(), (w.position / w.duration.max(1.0)) as f32);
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
        let near = |i: &&Item| (i.video.key() != like.video.key(), quality(i).abs_diff(quality(like)), i.video.chat != like.video.chat);
        self.episodes().values().filter_map(|c| c.iter().min_by_key(near)).map(|i| i.video.clone()).collect()
    }

    pub fn finished(&self, d: &Data) -> bool {
        let seen = |i: &Item| d.watch.get(&i.video.key()).is_some_and(|w| w.finished);
        if self.show() { self.episodes().values().all(|c| c.iter().any(seen)) } else { self.items.iter().any(seen) }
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

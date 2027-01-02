//! Sending titles on to another chat: what goes, in which order, and going through with it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::media::Video;
use crate::meta::Work;
use crate::rows::Entry;
use crate::shelf::{Item, Title};
use crate::store::{now, Store};
use crate::td::{int, Answer, TdError};

const AT_ONCE: usize = 50;
const NEWEST: usize = 50;
const PAUSE: u64 = 5;
const LONGEST_PAUSE: u64 = 60;
const TRIES: u32 = 3;
const SILENCE: Duration = Duration::from_secs(300);
pub const NAME: usize = 60;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Want {
    Uhd,
    #[default]
    Full,
    Hd,
    All,
}

impl Want {
    pub const EACH: [Want; 4] = [Want::Uhd, Want::Full, Want::Hd, Want::All];

    pub fn name(self) -> &'static str {
        match self {
            Want::Uhd => "4K",
            Want::Full => "1080p",
            Want::Hd => "720p",
            Want::All => "All copies",
        }
    }

    fn rank(self, quality: &str) -> usize {
        let order: &[&str] = match self {
            Want::Uhd => &["4K", "1440p", "1080p", "720p"],
            Want::Full | Want::All => &["1080p", "720p", "1440p", "4K"],
            Want::Hd => &["720p", "1080p", "", "1440p", "4K"],
        };
        order.iter().position(|q| *q == quality).unwrap_or(order.len())
    }
}

/// Titles that are the same work under two names, as one.
#[derive(Clone, Debug)]
pub struct Group {
    pub title: Arc<Title>,
    pub work: Option<Arc<Work>>,
    pub items: Vec<Item>,
}

impl Group {
    pub fn name(&self) -> &str {
        self.work.as_ref().map_or(self.title.name.title.as_str(), |w| w.title.as_str())
    }
}

pub fn join<'a>(all: impl IntoIterator<Item = &'a Entry>) -> Vec<Group> {
    let mut at: HashMap<(u64, bool), usize> = HashMap::new();
    let mut groups: Vec<Group> = vec![];
    for e in all {
        let had = e.work.as_ref().and_then(|w| at.get(&(w.id, w.show))).copied();
        match had {
            Some(i) => groups[i].items.extend(e.title.items.iter().cloned()),
            None => {
                if let Some(w) = &e.work {
                    at.insert((w.id, w.show), groups.len());
                }
                groups.push(Group { title: e.title.clone(), work: e.work.clone(), items: e.title.items.clone() });
            }
        }
    }
    groups
}

/// One file to send, and every message that has it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Piece {
    /// The title's place in the library, the newest being 0.
    pub title: usize,
    pub part: (u32, u32),
    pub name: String,
    pub unique: String,
    pub size: u64,
    pub quality: String,
    pub from: Vec<(i64, i64)>,
    pub locked: bool,
}

impl Piece {
    fn is(&self, v: &Video) -> bool {
        if self.unique.is_empty() { self.from.contains(&(v.chat, v.message)) } else { self.unique == v.unique }
    }

    fn in_chat(&self, chat: i64, after: i64) -> Option<i64> {
        self.from.iter().filter(|f| f.0 == chat && f.1 > after).map(|f| f.1).min()
    }
}

pub fn pieces<'a>(groups: impl Iterator<Item = (usize, &'a Group)>, want: Want, from: Option<&BTreeSet<i64>>, locked: impl Fn(i64) -> bool) -> Vec<Piece> {
    let mut out = vec![];
    for (title, g) in groups {
        let mut slots: BTreeMap<(u32, u32, u32, String), Vec<Piece>> = BTreeMap::new();
        for i in g.items.iter().filter(|i| from.is_none_or(|f| f.contains(&i.video.chat))) {
            let (n, v) = (&i.name, &i.video);
            let alone = if v.unique.is_empty() { v.key() } else { v.unique.clone() };
            let slot = match (n.show(), n.episode) {
                (true, Some(e)) => (n.season.unwrap_or(1), e, n.until.unwrap_or(0), String::new()),
                (true, None) => (n.season.unwrap_or(0), 0, 0, alone),
                (false, _) => (0, n.part.unwrap_or(0), 0, String::new()),
            };
            let held = v.locked || locked(v.chat);
            let list = slots.entry(slot).or_default();
            let at = list.iter().position(|p| p.is(v)).unwrap_or_else(|| {
                let quality = n.quality.or_else(|| v.quality()).unwrap_or("").to_string();
                let code = match (n.show(), n.part) {
                    (true, _) => format!(" {}", n.code()),
                    (false, Some(p)) => format!(" part {p}"),
                    _ => String::new(),
                };
                list.push(Piece { title, part: (n.season.unwrap_or(0), n.episode.or(n.part).unwrap_or(0)), name: format!("{}{code}", g.name()), unique: v.unique.clone(), size: v.size, quality, from: vec![], locked: true });
                list.len() - 1
            });
            let p = &mut list[at];
            // A file that is free in one chat goes from there, whatever the others allow.
            if p.locked && !held {
                p.from.clear();
                p.locked = false;
            }
            if p.locked == held && !p.from.contains(&(v.chat, v.message)) {
                p.from.push((v.chat, v.message));
            }
        }
        for list in slots.values_mut() {
            list.sort_by_key(|p| (p.locked, want.rank(&p.quality), Reverse(p.size)));
            if want != Want::All {
                list.truncate(1);
            }
        }
        let whole = !g.title.show() && slots.iter().any(|(s, l)| (s.0, s.1) == (0, 0) && s.3.is_empty() && l.iter().any(|p| !p.locked));
        if whole && want != Want::All {
            slots.retain(|s, _| s.1 == 0);
        }
        out.extend(slots.into_values().flatten());
    }
    out
}

/// Messages of one chat that go in one request.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Batch {
    pub chat: i64,
    pub pieces: Vec<(i64, Piece)>,
}

pub fn plan(all: Vec<Piece>, slow: bool) -> Vec<Batch> {
    let titles: BTreeSet<usize> = all.iter().map(|p| p.title).collect();
    let late: HashSet<usize> = titles.into_iter().take(if slow { usize::MAX } else { NEWEST }).collect();
    let (last, first): (Vec<Piece>, Vec<Piece>) = all.into_iter().filter(|p| !p.from.is_empty()).partition(|p| late.contains(&p.title));
    let most = if slow { 1 } else { AT_ONCE };
    let mut batches = quick(first, most);
    batches.extend(neat(last, most));
    batches
}

/// The fewest requests: always the chat that has the most of what is left.
fn quick(mut left: Vec<Piece>, most: usize) -> Vec<Batch> {
    let mut out: Vec<Batch> = vec![];
    while !left.is_empty() {
        let mut count: BTreeMap<i64, usize> = BTreeMap::new();
        for p in &left {
            for chat in p.from.iter().map(|f| f.0).collect::<BTreeSet<_>>() {
                *count.entry(chat).or_default() += 1;
            }
        }
        let Some((&chat, _)) = count.iter().max_by_key(|(_, n)| **n) else { break };
        let (mine, rest): (Vec<Piece>, Vec<Piece>) = left.into_iter().partition(|p| p.in_chat(chat, i64::MIN).is_some());
        left = rest;
        let mut mine: Vec<(i64, Piece)> = mine.into_iter().filter_map(|p| Some((p.in_chat(chat, i64::MIN)?, p))).collect();
        mine.sort_by_key(|m| m.0);
        out.extend(mine.chunks(most).map(|c| Batch { chat, pieces: c.to_vec() }));
    }
    let age = |b: &Batch| b.pieces.iter().map(|p| p.1.title).sum::<usize>() * 1000 / b.pieces.len().max(1);
    out.sort_by_key(|b| Reverse(age(b)));
    out
}

/// As in the library, the newest last. Telegram takes the messages of a chat only from old to new,
/// so a request ends where that order would be broken.
fn neat(mut all: Vec<Piece>, most: usize) -> Vec<Batch> {
    all.sort_by(|a, b| (b.title, a.part, &a.name, &a.unique).cmp(&(a.title, b.part, &b.name, &b.unique)));
    let firsts = |p: &Piece| p.from.iter().filter_map(|f| Some((f.0, p.in_chat(f.0, i64::MIN)?))).collect::<BTreeMap<i64, i64>>();
    let mut out = vec![];
    let mut run: Vec<(Piece, BTreeMap<i64, i64>)> = vec![];
    let end = |run: &mut Vec<(Piece, BTreeMap<i64, i64>)>, out: &mut Vec<Batch>| {
        if let Some(chat) = run.last().and_then(|(_, at)| at.keys().next().copied()) {
            out.push(Batch { chat, pieces: run.drain(..).map(|(p, at)| (at[&chat], p)).collect() });
        }
    };
    for p in all {
        let on: BTreeMap<i64, i64> = match run.last() {
            Some((_, at)) if run.len() < most => at.iter().filter_map(|(chat, last)| Some((*chat, p.in_chat(*chat, *last)?))).collect(),
            _ => BTreeMap::new(),
        };
        if on.is_empty() {
            end(&mut run, &mut out);
            let at = firsts(&p);
            run.push((p, at));
        } else {
            run.push((p, on));
        }
    }
    end(&mut run, &mut out);
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Me,
    #[default]
    Person,
    Group,
    Channel,
}

/// Who may write in a group or channel, as Telegram tells it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Seat {
    pub channel: bool,
    pub members: i64,
    pub public: bool,
    pub slow: bool,
    pub may: May,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum May {
    #[default]
    No,
    /// As far as the chat lets its members.
    Member,
    Yes,
}

pub fn allows(permissions: &Value) -> bool {
    permissions["can_send_videos"] == true && permissions["can_send_documents"] == true
}

pub fn seat(g: &Value) -> Seat {
    let channel = g["is_channel"] == true;
    let s = &g["status"];
    let may = match s["@type"].as_str().unwrap_or("") {
        "chatMemberStatusCreator" => May::Yes,
        "chatMemberStatusAdministrator" if !channel || s["rights"]["can_post_messages"] == true => May::Yes,
        "chatMemberStatusMember" if !channel => May::Member,
        "chatMemberStatusRestricted" if !channel && s["is_member"] == true && allows(&s["permissions"]) => May::Member,
        _ => May::No,
    };
    // Some groups ask for Stars for each message. This app never pays.
    let paid = int(&g["paid_message_star_count"]) > 0 && may != May::Yes;
    Seat {
        channel,
        members: int(&g["member_count"]).max(0),
        public: g["usernames"]["active_usernames"].as_array().is_some_and(|a| !a.is_empty()),
        slow: g["is_slow_mode_enabled"] == true && may == May::Member,
        may: if g["is_active"] == false || paid { May::No } else { may },
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Target {
    /// 0 for a channel that is still to be made.
    pub chat: i64,
    pub name: String,
    pub kind: Kind,
    pub new: bool,
    pub link: String,
    pub slow: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Sending,
    #[default]
    Paused,
    Stopped,
    Done,
    Refused,
    Limited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Why {
    Locked,
    Gone,
    Trouble,
}

impl Why {
    pub fn words(self) -> &'static str {
        match self {
            Why::Locked => "Forwarding is off",
            Why::Gone => "Not there any more",
            Why::Trouble => "Telegram did not take it",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Job {
    id: u64,
    pub to: Target,
    batches: VecDeque<Batch>,
    done: usize,
    left: Vec<(String, Option<Why>)>,
    quiet: bool,
    hide: bool,
    pub state: State,
    until: u64,
    pause: u64,
    tries: u32,
    /// A request is on its way, and how it ended is not written down yet.
    flying: bool,
    #[serde(skip)]
    fresh: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Sending,
    Paused,
    Waiting(u64),
    Offline,
    Stopped,
    Done,
    Refused,
    Limited,
}

#[derive(Clone, Debug)]
pub struct Progress {
    pub to: Target,
    pub stage: Stage,
    pub done: usize,
    pub total: usize,
    pub seconds: u64,
    pub left: Vec<(String, Option<Why>)>,
    pub again: bool,
}

impl Progress {
    pub fn over(&self) -> bool {
        matches!(self.stage, Stage::Stopped | Stage::Done | Stage::Refused | Stage::Limited)
    }
}

pub fn seconds(batches: usize, slow: u64) -> u64 {
    batches as u64 * (slow.max(PAUSE) + 1)
}

impl Job {
    pub fn new(to: Target, all: Vec<Piece>, quiet: bool, hide: bool) -> Job {
        let (held, free): (Vec<Piece>, Vec<Piece>) = all.into_iter().partition(|p| p.locked);
        let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_micros() as u64);
        Job {
            id,
            batches: plan(free, to.slow > 0).into(),
            left: held.into_iter().map(|p| (p.name, Some(Why::Locked))).collect(),
            pause: to.slow.max(PAUSE),
            to,
            quiet,
            hide,
            state: State::Sending,
            fresh: true,
            ..Default::default()
        }
    }

    pub fn rest(&self) -> Vec<Piece> {
        self.batches.iter().flat_map(|b| b.pieces.iter().map(|p| p.1.clone())).collect()
    }

    fn remaining(&self) -> usize {
        self.batches.iter().map(|b| b.pieces.len()).sum()
    }

    pub fn progress(&self, online: bool, now: u64) -> Progress {
        let stage = match self.state {
            State::Sending if self.until > now => Stage::Waiting(self.until - now),
            State::Sending if !online => Stage::Offline,
            State::Sending => Stage::Sending,
            State::Paused => Stage::Paused,
            State::Stopped => Stage::Stopped,
            State::Done => Stage::Done,
            State::Refused => Stage::Refused,
            State::Limited => Stage::Limited,
        };
        Progress {
            to: self.to.clone(),
            stage,
            done: self.done,
            total: self.done + self.remaining(),
            seconds: seconds(self.batches.len(), self.pause),
            left: self.left.clone(),
            again: !self.fresh,
        }
    }

    fn settle(&mut self) {
        self.batches.retain(|b| !b.pieces.is_empty());
        if self.batches.is_empty() && !matches!(self.state, State::Done) {
            self.state = State::Done;
        }
    }

    /// From another chat if it has the file too, and else it is left out.
    fn elsewhere(&mut self, mut p: Piece, at: (i64, i64), why: Why) {
        p.from.retain(|f| *f != at);
        if p.from.is_empty() {
            self.left.push((p.name, Some(why)));
        } else {
            self.batches.extend(plan(vec![p], true));
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Trouble {
    Wait(u64),
    Limited,
    Refused,
    Held,
    Closed,
    Other,
}

fn trouble(e: &TdError) -> Trouble {
    let text = e.message.to_lowercase();
    let has = |all: &[&str]| all.iter().any(|w| text.contains(w));
    let after = ["retry after ", "flood_wait_", "flood_premium_wait_", "slowmode_wait_"].iter().find_map(|w| {
        let digits: String = text.split_once(w)?.1.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u64>().ok()
    });
    match after {
        Some(n) => Trouble::Wait(n.clamp(1, 7 * 24 * 3600)),
        None if e.code == 429 => Trouble::Wait(60),
        None if has(&["tdlib is closed", "request aborted"]) => Trouble::Closed,
        None if has(&["peer_flood", "user_banned_in_channel", "user_restricted", "frozen"]) => Trouble::Limited,
        None if has(&["protected content", "can't be forwarded", "can't be copied", "chat_forwards_restricted", "message_id_invalid"]) => Trouble::Held,
        None if has(&["write access", "enough rights", "administrator rights", "chat not found", "write_forbidden", "admin_required", "channel_private", "_forbidden", "deactivated", "blocked", "is banned", "peer_id_invalid", "chat_restricted", "payment", "privacy"]) => Trouble::Refused,
        _ => Trouble::Other,
    }
}

pub enum Heard {
    Sent(i64),
    Failed { old: i64, new: i64, error: TdError },
    Poke,
}

pub fn heard(v: &Value) -> Option<Heard> {
    let old = v["old_message_id"].as_i64()?;
    match v["@type"].as_str()? {
        "updateMessageSendSucceeded" => Some(Heard::Sent(old)),
        "updateMessageSendFailed" => {
            let error = TdError { code: int(&v["error"]["code"]), message: v["error"]["message"].as_str().unwrap_or("").into() };
            Some(Heard::Failed { old, new: int(&v["message"]["id"]), error })
        }
        _ => None,
    }
}

/// Telegram, as far as sending needs it.
pub trait Wire {
    fn ask(&self, request: Value) -> Answer;
    fn heard(&self, wait: Duration) -> Option<Heard>;
    fn online(&self) -> bool;
    fn closing(&self) -> bool;
}

/// Sends the next lot, if there is a job that wants it. Says how long to rest after it.
pub fn turn(w: &dyn Wire, store: &Store) -> Duration {
    const SOON: Duration = Duration::from_secs(1);
    let job = store.get().sending.clone().filter(|j| j.state == State::Sending);
    let Some(mut job) = job else { return SOON };
    if job.until > now() {
        return Duration::from_secs((job.until - now()).min(5));
    }
    if !w.online() || w.closing() {
        return SOON;
    }
    // The job may have been taken away or changed by the time something is known.
    let id = job.id;
    let edit = |f: &mut dyn FnMut(&mut Job)| {
        store.edit(|d| {
            if let Some(j) = d.sending.as_mut().filter(|j| j.id == id) {
                f(j);
            }
        })
    };
    if let Err(e) = open(w, &mut job.to) {
        let t = trouble(&e);
        edit(&mut |j| {
            // A channel whose making had no answer may be there, and is not made twice.
            let unsure = job.to.chat == 0 && e.code == 408;
            let last = unsure || t == Trouble::Other && j.tries + 1 >= TRIES;
            stumble(j, if last { &Trouble::Refused } else { &t });
        });
        return SOON;
    }
    edit(&mut |j| j.to = job.to.clone());
    store.flush();
    if job.flying {
        let there = match already(w, &job) {
            Ok(there) => there,
            Err(e) => {
                let t = trouble(&e);
                edit(&mut |j| stumble(j, if t == Trouble::Other { &Trouble::Wait(10) } else { &t }));
                return SOON;
            }
        };
        edit(&mut |j| {
            j.flying = false;
            for b in &mut j.batches {
                let before = b.pieces.len();
                b.pieces.retain(|p| !there.contains(&p.1.unique));
                j.done += before - b.pieces.len();
            }
            j.settle();
        });
        return Duration::ZERO;
    }
    let Some(batch) = job.batches.front().cloned() else {
        edit(&mut Job::settle);
        return SOON;
    };

    let (mut ready, mut lost) = match look(w, &batch) {
        Ok(found) => found,
        Err(e) => {
            let t = trouble(&e);
            edit(&mut |j| stumble(j, if t == Trouble::Refused { &Trouble::Other } else { &t }));
            return SOON;
        }
    };
    let (mut sent, mut back, mut trouble_met) = (0, vec![], None);
    if !ready.is_empty() {
        edit(&mut |j| j.flying = true);
        store.flush();
        while let Some(Heard::Sent(_) | Heard::Failed { .. }) = w.heard(Duration::ZERO) {}
        let request = json!({
            "@type": "forwardMessages", "chat_id": job.to.chat, "from_chat_id": batch.chat,
            "message_ids": ready.iter().map(|r| r.0).collect::<Vec<_>>(),
            "options": {"@type": "messageSendOptions", "disable_notification": job.quiet},
            "send_copy": job.hide, "remove_caption": false,
        });
        match w.ask(request) {
            Err(e) => match trouble(&e) {
                Trouble::Closed => return SOON,
                Trouble::Held => lost.extend(ready.drain(..).map(|r| (r, Why::Locked))),
                t => {
                    // No answer is no proof that nothing went.
                    if e.code == 408 {
                        return SOON;
                    }
                    back = std::mem::take(&mut ready);
                    trouble_met = Some(t);
                }
            },
            Ok(a) => {
                let list = a["messages"].as_array().cloned().unwrap_or_default();
                let mut waiting: HashMap<i64, (i64, Piece)> = HashMap::new();
                for (n, r) in ready.drain(..).enumerate() {
                    match list.get(n).map(|m| (int(&m["id"]), &m["sending_state"])) {
                        Some((id, state)) if id != 0 && state.is_null() => sent += 1,
                        Some((id, _)) if id != 0 => drop(waiting.insert(id, r)),
                        _ => lost.push((r, Why::Locked)),
                    }
                }
                let mut since = std::time::Instant::now();
                while !waiting.is_empty() {
                    if w.closing() || since.elapsed() > SILENCE {
                        return SOON;
                    }
                    match w.heard(SOON) {
                        Some(Heard::Sent(old)) if waiting.remove(&old).is_some() => {
                            sent += 1;
                            since = std::time::Instant::now();
                        }
                        Some(Heard::Failed { old, new, error }) => {
                            let Some(r) = waiting.remove(&old) else { continue };
                            since = std::time::Instant::now();
                            // What failed stays in the chat as a message that was never sent.
                            let _ = w.ask(json!({"@type": "deleteMessages", "chat_id": job.to.chat, "message_ids": [new], "revoke": false}));
                            log::info!("a video was not sent: {error}");
                            match trouble(&error) {
                                Trouble::Held => lost.push((r, Why::Locked)),
                                t => {
                                    back.push(r);
                                    if trouble_met.is_none() || t != Trouble::Other {
                                        trouble_met = Some(t);
                                    }
                                }
                            }
                        }
                        _ if !w.online() => since = std::time::Instant::now(),
                        _ => {}
                    }
                }
            }
        }
    }
    edit(&mut |j| {
        j.flying = false;
        j.fresh = true;
        if j.batches.front() == Some(&batch) {
            j.batches.pop_front();
        }
        j.done += sent;
        if sent > 0 {
            j.tries = 0;
        }
        for ((message, p), why) in lost.drain(..) {
            j.elsewhere(p, (batch.chat, message), why);
        }
        back.sort_by_key(|b| b.0);
        if !back.is_empty() {
            j.batches.push_front(Batch { chat: batch.chat, pieces: std::mem::take(&mut back) });
        }
        if let Some(t) = &trouble_met {
            stumble(j, t);
        }
        j.settle();
    });
    let pause = store.get().sending.as_ref().map_or(0, |j| j.pause);
    if sent == 0 && trouble_met.is_none() { Duration::ZERO } else { Duration::from_secs(pause) }
}

fn stumble(j: &mut Job, t: &Trouble) {
    match t {
        Trouble::Wait(n) => {
            j.until = now() + n + 2;
            j.pause = (j.pause * 2).min(LONGEST_PAUSE.max(j.to.slow));
        }
        Trouble::Limited if j.state != State::Stopped => j.state = State::Limited,
        Trouble::Refused if j.state != State::Stopped => j.state = State::Refused,
        Trouble::Other | Trouble::Held => {
            j.tries += 1;
            j.until = now() + 10 * j.tries as u64;
            if j.tries >= TRIES {
                j.tries = 0;
                if j.to.chat == 0 {
                    j.state = State::Refused;
                } else if let Some(b) = j.batches.pop_front() {
                    j.left.extend(b.pieces.into_iter().map(|p| (p.1.name, Some(Why::Trouble))));
                }
            }
        }
        _ => {}
    }
}

fn open(w: &dyn Wire, to: &mut Target) -> Result<(), TdError> {
    if to.chat == 0 {
        let made = w.ask(json!({"@type": "createNewSupergroupChat", "title": to.name, "is_forum": false, "is_channel": true, "description": "", "message_auto_delete_time": 0, "for_import": false}))?;
        to.chat = int(&made["id"]);
        if to.chat == 0 {
            return Err(TdError { code: 400, message: "the channel was not made".into() });
        }
    } else if let Err(e) = w.ask(json!({"@type": "getChat", "chat_id": to.chat})) {
        if to.chat < 0 {
            return Err(e);
        }
        w.ask(json!({"@type": "createPrivateChat", "user_id": to.chat, "force": false}))?;
    }
    if to.new && to.link.is_empty() {
        if let Ok(l) = w.ask(json!({"@type": "createChatInviteLink", "chat_id": to.chat, "name": "", "expiration_date": 0, "member_limit": 0, "creates_join_request": false})) {
            to.link = l["invite_link"].as_str().filter(|l| l.starts_with("https://t.me/")).unwrap_or("").into();
        }
    }
    Ok(())
}

type Found = (Vec<(i64, Piece)>, Vec<((i64, Piece), Why)>);

/// TDLib forwards only messages it has loaded, and a message may be gone or be another by now.
fn look(w: &dyn Wire, b: &Batch) -> Result<Found, TdError> {
    if let Err(e) = w.ask(json!({"@type": "getChat", "chat_id": b.chat})) {
        return match trouble(&e) {
            Trouble::Refused => Ok((vec![], b.pieces.iter().map(|p| (p.clone(), Why::Gone)).collect())),
            _ => Err(e),
        };
    }
    let ids: Vec<i64> = b.pieces.iter().map(|p| p.0).collect();
    let found = w.ask(json!({"@type": "getMessages", "chat_id": b.chat, "message_ids": ids}))?;
    let videos: HashMap<i64, Video> = found["messages"].as_array().into_iter().flatten().filter_map(Video::from_message).map(|v| (v.message, v)).collect();
    let (mut ready, mut lost) = (vec![], vec![]);
    for (message, p) in b.pieces.iter().cloned() {
        match videos.get(&message) {
            Some(v) if v.locked => lost.push(((message, p), Why::Locked)),
            Some(v) if p.unique.is_empty() || v.unique == p.unique => ready.push((message, p)),
            _ => lost.push(((message, p), Why::Gone)),
        }
    }
    Ok((ready, lost))
}

/// The files that came to the chat since the job began, those on their way included.
fn already(w: &dyn Wire, job: &Job) -> Result<HashSet<String>, TdError> {
    let since = (job.id / 1_000_000) as i64 - 120;
    let mine: HashSet<&str> = job.batches.iter().flat_map(|b| &b.pieces).map(|p| p.1.unique.as_str()).collect();
    let (mut from, mut there) = (0, HashSet::new());
    for _ in 0..80 {
        let a = w.ask(json!({"@type": "getChatHistory", "chat_id": job.to.chat, "from_message_id": from, "offset": 0, "limit": 100, "only_local": false}))?;
        let list = a["messages"].as_array().cloned().unwrap_or_default();
        let Some(last) = list.iter().map(|m| int(&m["id"])).filter(|i| *i != 0).min().filter(|l| *l != from) else { break };
        for m in &list {
            let Some(v) = Video::from_message(m).filter(|v| v.date >= since && mine.contains(v.unique.as_str())) else { continue };
            if m["sending_state"]["@type"] == "messageSendingStateFailed" {
                let _ = w.ask(json!({"@type": "deleteMessages", "chat_id": job.to.chat, "message_ids": [v.message], "revoke": false}));
            } else {
                there.insert(v.unique);
            }
        }
        if list.iter().all(|m| int(&m["date"]) < since) {
            break;
        }
        from = last;
    }
    Ok(there)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::parse;
    use std::cell::RefCell;

    fn item(chat: i64, message: i64, unique: &str, file: &str, size: u64) -> Item {
        let video = Video { chat, message, date: message, unique: unique.into(), file_name: file.into(), size, ..Default::default() };
        Item { name: Arc::new(parse(file, "", 0, size)), video: Arc::new(video) }
    }

    fn group(items: Vec<Item>) -> Group {
        let title = Arc::new(Title { key: items[0].name.key(), name: items[0].name.clone(), items: items.clone() });
        Group { title, work: None, items }
    }

    fn pick(g: &Group, want: Want, locked: &[i64]) -> Vec<(String, String, bool)> {
        pieces([(0, g)].into_iter(), want, None, |c| locked.contains(&c)).into_iter().map(|p| (p.unique, p.quality, p.locked)).collect()
    }

    fn short(all: &[(String, String, bool)]) -> Vec<&str> {
        all.iter().map(|p| p.0.as_str()).collect()
    }

    #[test]
    fn one_copy_goes_and_it_is_the_one_asked_for() {
        let g = group(vec![
            item(1, 1, "uhd", "Night.Train.2020.2160p.mkv", 40),
            item(1, 2, "hd", "Night.Train.2020.720p.mkv", 9),
            item(1, 3, "small", "Night.Train.2020.1080p.mkv", 10),
            item(2, 4, "big", "Night.Train.2020.1080p.BluRay.mkv", 20),
            item(3, 5, "big", "Night.Train.2020.1080p.BluRay.mkv", 20),
        ]);
        assert_eq!(short(&pick(&g, Want::Full, &[])), ["big"]);
        assert_eq!(short(&pick(&g, Want::Uhd, &[])), ["uhd"]);
        assert_eq!(short(&pick(&g, Want::Hd, &[])), ["hd"]);
        assert_eq!(pick(&g, Want::All, &[]).len(), 4, "the same file in two chats is one copy");
        assert_eq!(short(&pick(&g, Want::Full, &[2, 3])), ["small"], "a free copy before a better one that is locked");
        assert_eq!(pick(&g, Want::Full, &[1, 2, 3]), [("big".to_string(), "1080p".to_string(), true)]);
        let p = pieces([(0, &g)].into_iter(), Want::Full, None, |c| c == 2);
        assert_eq!(p[0].from, [(3, 5)], "from the chat that lets it go");
        let only = pieces([(0, &g)].into_iter(), Want::Full, Some(&BTreeSet::from([1])), |_| false);
        assert_eq!(only[0].unique, "small");
    }

    #[test]
    fn a_series_goes_whole_and_so_do_parts() {
        let g = group(vec![
            item(1, 1, "a", "Harbour.S01E01.720p.mkv", 1 << 30),
            item(1, 2, "b", "Harbour.S01E01.1080p.mkv", 1 << 30),
            item(1, 3, "c", "Harbour.S01E02.720p.mkv", 1 << 30),
            item(1, 4, "d", "Harbour.S02E01.2160p.mkv", 1 << 30),
        ]);
        assert_eq!(short(&pick(&g, Want::Full, &[])), ["b", "c", "d"]);
        let part = |n: u32, unique: &str, message: i64| {
            let mut i = item(1, message, unique, "Night.Train.2020.1080p.mkv", 1);
            Arc::make_mut(&mut i.name).part = Some(n);
            i
        };
        let halves = group(vec![part(1, "one", 1), part(2, "two", 2)]);
        assert_eq!(short(&pick(&halves, Want::Full, &[])), ["one", "two"]);
        let both = group(vec![part(1, "one", 1), part(2, "two", 2), item(1, 3, "whole", "Night.Train.2020.1080p.mkv", 2)]);
        assert_eq!(short(&pick(&both, Want::Full, &[])), ["whole"]);
    }

    #[test]
    fn two_names_of_one_work_are_sent_once() {
        let entry = |g: Group, id: u64| Entry { title: g.title, work: Some(Arc::new(Work { id, ..Default::default() })), watched: 0, finished: false };
        let all = [
            entry(group(vec![item(1, 9, "a", "Night.Train.2020.1080p.mkv", 1)]), 7),
            entry(group(vec![item(1, 8, "b", "Lantern.2021.1080p.mkv", 1)]), 8),
            entry(group(vec![item(1, 7, "c", "Nachtzug.2020.1080p.mkv", 2)]), 7),
        ];
        let joined = join(&all);
        assert_eq!(joined.iter().map(|g| g.items.len()).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(pieces(joined.iter().enumerate(), Want::Full, None, |_| false).len(), 2);
    }

    fn piece(title: usize, from: &[(i64, i64)]) -> Piece {
        Piece { title, name: format!("T{title}"), unique: format!("u{title}"), from: from.to_vec(), ..Default::default() }
    }

    fn order(b: &[Batch]) -> Vec<(i64, Vec<usize>)> {
        b.iter().map(|b| (b.chat, b.pieces.iter().map(|p| p.1.title).collect())).collect()
    }

    #[test]
    fn the_newest_go_last_and_in_order() {
        let all = vec![piece(0, &[(1, 90)]), piece(1, &[(1, 95), (2, 10)]), piece(2, &[(2, 5)]), piece(3, &[(1, 80)])];
        let b = plan(all.clone(), false);
        assert_eq!(order(&b), [(1, vec![3]), (2, vec![2, 1]), (1, vec![0])]);
        assert!(b.iter().all(|b| b.pieces.windows(2).all(|w| w[0].0 < w[1].0)), "Telegram takes them only from old to new");
        assert_eq!(plan(all, true).len(), 4, "one at a time in slow mode");
    }

    #[test]
    fn the_rest_go_in_the_fewest_requests() {
        let mut all: Vec<Piece> = (0..50).map(|t| piece(t, &[(9, 1000 - t as i64)])).collect();
        all.extend((50..170).map(|t| piece(t, if t % 2 == 0 { &[(1, 1), (2, 2)] } else { &[(2, 3)] }).clone()).enumerate().map(|(n, mut p)| {
            p.from.iter_mut().for_each(|f| f.1 += 10 * (500 - n as i64));
            p
        }));
        let b = plan(all, false);
        assert_eq!(b.iter().map(|b| (b.chat, b.pieces.len())).collect::<Vec<_>>(), [(2, 50), (2, 50), (2, 20), (9, 50)]);
        assert_eq!(b[0].pieces[0].1.title, 169, "the oldest first");
        assert_eq!(b[3].pieces[49].1.title, 0, "the newest at the very end");
        assert!(b.iter().all(|b| b.pieces.windows(2).all(|w| w[0].0 < w[1].0)));
        assert!(plan(vec![], false).is_empty());
        assert!(plan(vec![piece(1, &[])], false).is_empty());
    }

    #[test]
    fn telegrams_answers_are_understood() {
        let t = |code, m: &str| trouble(&TdError { code, message: m.into() });
        assert_eq!(t(429, "Too Many Requests: retry after 75"), Trouble::Wait(75));
        assert_eq!(t(420, "FLOOD_WAIT_12"), Trouble::Wait(12));
        assert_eq!(t(429, "garbage"), Trouble::Wait(60));
        assert_eq!(t(429, "retry after 99999999999999999999999"), Trouble::Wait(60));
        assert_eq!(t(400, "PEER_FLOOD"), Trouble::Limited);
        for m in ["Have no write access to the chat", "Not enough rights to send videos to the chat", "Chat not found", "CHAT_WRITE_FORBIDDEN", "ALLOW_PAYMENT_REQUIRED_5", "USER_IS_BLOCKED"] {
            assert_eq!(t(400, m), Trouble::Refused, "{m}");
        }
        assert_eq!(t(400, "Message has protected content and can't be forwarded"), Trouble::Held);
        assert_eq!(t(500, "TDLib is closed"), Trouble::Closed);
        assert_eq!(t(400, ""), Trouble::Other);
    }

    #[test]
    fn who_may_write_where() {
        let may = |v: Value| seat(&v).may;
        let member = json!({"@type": "chatMemberStatusMember"});
        assert_eq!(may(json!({"status": {"@type": "chatMemberStatusCreator"}, "is_channel": true})), May::Yes);
        assert_eq!(may(json!({"status": {"@type": "chatMemberStatusAdministrator", "rights": {"can_post_messages": true}}, "is_channel": true})), May::Yes);
        assert_eq!(may(json!({"status": {"@type": "chatMemberStatusAdministrator", "rights": {}}, "is_channel": true})), May::No);
        assert_eq!(may(json!({"status": member, "is_channel": true})), May::No);
        assert_eq!(may(json!({"status": member})), May::Member);
        assert_eq!(may(json!({"status": member, "is_active": false})), May::No);
        assert_eq!(may(json!({"status": member, "paid_message_star_count": 5})), May::No, "never where a message costs Stars");
        assert_eq!(may(json!({"status": {"@type": "chatMemberStatusRestricted", "is_member": true, "permissions": {"can_send_videos": true}}})), May::No);
        for v in [Value::Null, json!([]), json!("x"), json!({"status": 5, "member_count": "x", "usernames": 7})] {
            assert_eq!(seat(&v), Seat::default(), "{v}");
        }
        for v in [Value::Null, json!({"old_message_id": "x"}), json!({"@type": "updateMessageSendSucceeded"}), json!({"@type": "updateOther", "old_message_id": 5})] {
            assert!(heard(&v).is_none(), "{v}");
        }
    }

    /// A Telegram with one source chat (1), which takes what it is given unless told otherwise.
    #[derive(Default)]
    struct Fake {
        asked: RefCell<Vec<Value>>,
        told: RefCell<VecDeque<Heard>>,
        here: RefCell<Vec<(i64, Value)>>,
        gone: Vec<i64>,
        mute: bool,
        /// What the next requests to forward come to, before all goes well again.
        fate: RefCell<VecDeque<Fate>>,
        offline: bool,
        closing: RefCell<bool>,
    }

    enum Fate {
        Error(i64, &'static str),
        EachFails(i64, &'static str),
        Nulls,
        Closes,
    }

    fn message(chat: i64, id: i64, unique: &str) -> Value {
        json!({"id": id, "chat_id": chat, "date": now(), "content": {"@type": "messageVideo", "video": {"video": {"id": 1, "remote": {"unique_id": unique}}}}})
    }

    impl Fake {
        fn forwards(&self) -> Vec<Vec<i64>> {
            self.asked.borrow().iter().filter(|r| r["@type"] == "forwardMessages").map(|r| r["message_ids"].as_array().unwrap().iter().map(int).collect()).collect()
        }

        fn count(&self, kind: &str) -> usize {
            self.asked.borrow().iter().filter(|r| r["@type"] == kind).count()
        }
    }

    impl Wire for Fake {
        fn ask(&self, r: Value) -> Answer {
            self.asked.borrow_mut().push(r.clone());
            let error = |code, m: &str| Err(TdError { code, message: m.into() });
            match r["@type"].as_str().unwrap() {
                "getMessages" => {
                    let chat = int(&r["chat_id"]);
                    Ok(json!({"messages": r["message_ids"].as_array().unwrap().iter().map(int).map(|m| if self.gone.contains(&m) { Value::Null } else { message(chat, m, &format!("u{}", m % 1000)) }).collect::<Vec<_>>()}))
                }
                "createNewSupergroupChat" if self.mute => error(408, "no answer"),
                "createNewSupergroupChat" => Ok(json!({"id": -500})),
                "createChatInviteLink" => Ok(json!({"invite_link": "https://t.me/+abc"})),
                "getChatHistory" => {
                    let from = int(&r["from_message_id"]);
                    let mut all: Vec<Value> = self.here.borrow().iter().filter(|m| from == 0 || m.0 < from).map(|m| m.1.clone()).collect();
                    all.reverse();
                    Ok(json!({"messages": all}))
                }
                "forwardMessages" => {
                    let ids: Vec<i64> = r["message_ids"].as_array().unwrap().iter().map(int).collect();
                    let to = int(&r["chat_id"]);
                    let fate = self.fate.borrow_mut().pop_front();
                    let pending = |id: i64| json!({"id": id + 7_000_000, "sending_state": {"@type": "messageSendingStatePending"}});
                    match fate {
                        Some(Fate::Error(code, m)) => return error(code, m),
                        Some(Fate::Nulls) => return Ok(json!({"messages": ids.iter().map(|_| Value::Null).collect::<Vec<_>>()})),
                        Some(Fate::EachFails(code, m)) => self.told.borrow_mut().extend(ids.iter().map(|id| Heard::Failed { old: id + 7_000_000, new: id + 8_000_000, error: TdError { code, message: m.into() } })),
                        Some(Fate::Closes) => {
                            *self.closing.borrow_mut() = true;
                            self.here.borrow_mut().extend(ids.iter().map(|id| (id + 9_000_000, message(to, id + 9_000_000, &format!("u{}", id % 1000)))));
                        }
                        None => {
                            self.told.borrow_mut().extend(ids.iter().map(|id| Heard::Sent(id + 7_000_000)));
                            self.here.borrow_mut().extend(ids.iter().map(|id| (id + 9_000_000, message(to, id + 9_000_000, &format!("u{}", id % 1000)))));
                        }
                    }
                    Ok(json!({"messages": ids.into_iter().map(pending).collect::<Vec<_>>()}))
                }
                _ => Ok(json!({"@type": "ok"})),
            }
        }

        fn heard(&self, _: Duration) -> Option<Heard> {
            self.told.borrow_mut().pop_front()
        }

        fn online(&self) -> bool {
            !self.offline
        }

        fn closing(&self) -> bool {
            *self.closing.borrow()
        }
    }

    fn desk(name: &str, to: Target, n: usize) -> (Store, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!("tmplayer-send-{name}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let store = Store::open(path.clone());
        // Two chats in turn, so that no two go together.
        let all = (0..n).map(|t| piece(t, &[((t % 2) as i64 + 1, 1000 * (n - t) as i64 + t as i64)])).collect();
        store.edit(|d| d.sending = Some(Job::new(to, all, true, false)));
        (store, path)
    }

    fn now_is(store: &Store) -> (State, usize, usize) {
        let d = store.get();
        let j = d.sending.as_ref().unwrap();
        (j.state, j.done, j.remaining())
    }

    fn group_chat() -> Target {
        Target { chat: -9, name: "Somewhere".into(), kind: Kind::Group, ..Default::default() }
    }

    fn again(store: &Store) {
        store.edit(|d| d.sending.as_mut().unwrap().until = 0);
    }

    #[test]
    fn all_of_it_arrives_once() {
        let (store, path) = desk("all", Target { new: true, kind: Kind::Channel, name: "My videos".into(), ..Default::default() }, 4);
        let w = Fake::default();
        for _ in 0..4 {
            assert_eq!(turn(&w, &store), Duration::from_secs(PAUSE));
        }
        assert_eq!(now_is(&store), (State::Done, 4, 0));
        assert_eq!(w.forwards().iter().flatten().map(|m| m % 1000).collect::<Vec<_>>(), [3, 2, 1, 0]);
        assert_eq!((w.count("createNewSupergroupChat"), w.count("createChatInviteLink"), w.count("getChatHistory")), (1, 1, 0));
        let to = store.get().sending.as_ref().unwrap().to.clone();
        assert_eq!((to.chat, to.link.as_str()), (-500, "https://t.me/+abc"));
        turn(&w, &store);
        assert_eq!(w.forwards().len(), 4, "a job that is done asks for nothing");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_channel_is_not_made_twice() {
        let (store, path) = desk("mute", Target { new: true, kind: Kind::Channel, ..Default::default() }, 2);
        let w = Fake { mute: true, ..Default::default() };
        for _ in 0..3 {
            turn(&w, &store);
            again(&store);
        }
        assert_eq!((w.count("createNewSupergroupChat"), now_is(&store)), (1, (State::Refused, 0, 2)));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_break_is_kept_and_nothing_is_lost() {
        let (store, path) = desk("wait", group_chat(), 2);
        let w = Fake::default();
        w.fate.borrow_mut().extend([Fate::EachFails(429, "Too Many Requests: retry after 90"), Fate::Error(429, "Too Many Requests: retry after 30")]);
        turn(&w, &store);
        assert_eq!(now_is(&store), (State::Sending, 0, 2));
        assert_eq!(w.count("deleteMessages"), 1, "what failed does not stay in the chat");
        let p = store.get().sending.as_ref().unwrap().progress(true, now());
        assert!(matches!(p.stage, Stage::Waiting(n) if (85..=92).contains(&n)), "{:?}", p.stage);
        turn(&w, &store);
        assert_eq!(w.forwards().len(), 1, "nothing is asked during the break");
        again(&store);
        turn(&w, &store);
        again(&store);
        assert!(turn(&w, &store) > Duration::from_secs(PAUSE), "and it goes slower from then on");
        turn(&w, &store);
        assert_eq!(now_is(&store), (State::Done, 2, 0));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn after_a_close_nothing_is_sent_twice() {
        let (store, path) = desk("close", group_chat(), 3);
        let w = Fake::default();
        w.fate.borrow_mut().push_back(Fate::Closes);
        turn(&w, &store);
        assert_eq!(now_is(&store), (State::Sending, 0, 3), "how it ended is not known");
        store.flush();
        let store = Store::open(path.clone());
        *w.closing.borrow_mut() = false;
        assert!(store.get().sending.as_ref().unwrap().progress(true, now()).again);
        turn(&w, &store);
        assert_eq!(now_is(&store), (State::Sending, 1, 2), "it is found there");
        turn(&w, &store);
        turn(&w, &store);
        assert_eq!(now_is(&store), (State::Done, 3, 0));
        let mut all: Vec<i64> = w.forwards().into_iter().flatten().collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!((all.len(), w.forwards().len()), (3, 3));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn what_cannot_go_is_left_out_and_said() {
        let (store, path) = desk("left", group_chat(), 3);
        store.edit(|d| {
            let j = d.sending.as_mut().unwrap();
            j.batches[1].pieces[0].1.from.push((5, 4001));
        });
        let w = Fake { gone: vec![1002, 2001], ..Default::default() };
        for _ in 0..6 {
            turn(&w, &store);
        }
        assert_eq!(now_is(&store), (State::Done, 2, 0), "one of them came from another chat");
        assert_eq!(store.get().sending.as_ref().unwrap().left, [("T2".to_string(), Some(Why::Gone))]);

        let (store, other) = desk("nulls", group_chat(), 1);
        let w = Fake::default();
        w.fate.borrow_mut().push_back(Fate::Nulls);
        turn(&w, &store);
        assert_eq!(now_is(&store), (State::Done, 0, 0));
        for p in [path, other] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn it_ends_where_it_is_not_welcome() {
        for (error, state) in [("Have no write access to the chat", State::Refused), ("PEER_FLOOD", State::Limited)] {
            let (store, path) = desk(&format!("no{}", error.len()), group_chat(), 2);
            let w = Fake::default();
            w.fate.borrow_mut().push_back(Fate::EachFails(400, error));
            turn(&w, &store);
            turn(&w, &store);
            assert_eq!(now_is(&store), (state, 0, 2));
            assert_eq!(w.forwards().len(), 1);
            assert_eq!(store.get().sending.as_ref().unwrap().rest().len(), 2, "to send elsewhere");
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn an_error_nobody_knows_does_not_go_on_forever() {
        let (store, path) = desk("odd", group_chat(), 2);
        let w = Fake::default();
        w.fate.borrow_mut().extend((0..3).map(|_| Fate::Error(400, "SOMETHING_NEW")));
        for _ in 0..4 {
            turn(&w, &store);
            again(&store);
        }
        assert_eq!(now_is(&store), (State::Done, 1, 0));
        assert_eq!(store.get().sending.as_ref().unwrap().left, [("T1".to_string(), Some(Why::Trouble))]);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn paused_stopped_and_offline_ask_for_nothing() {
        let (store, path) = desk("rest", group_chat(), 2);
        let w = Fake { offline: true, ..Default::default() };
        turn(&w, &store);
        assert_eq!(store.get().sending.as_ref().unwrap().progress(false, now()).stage, Stage::Offline);
        let w = Fake { asked: w.asked, ..Default::default() };
        for s in [State::Paused, State::Stopped] {
            store.edit(|d| d.sending.as_mut().unwrap().state = s);
            turn(&w, &store);
        }
        store.edit(|d| d.sending = None);
        turn(&w, &store);
        assert!(w.asked.borrow().is_empty());
        let _ = std::fs::remove_file(path);
    }
}

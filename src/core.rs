//! Telegram on one side, the UI on the other.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use parking_lot::{Mutex, MutexGuard};
use serde_json::{json, Value};

use crate::media::{Picture, Video};
use crate::os;
use crate::send::{self, Heard, Job, Kind, May, Progress, Seat, State, Wire};
use crate::store::{now, Download, Store, Streamed};
use crate::stream::Hub;
use crate::td::{int, Answer, Td, TdError};

const API_ID: &str = env!("TG_API_ID");
const API_HASH: &str = env!("TG_API_HASH");
const PAGE: i64 = 100;
const FILTERS: [&str; 2] = ["searchMessagesFilterVideo", "searchMessagesFilterDocument"];
const WAIT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Auth {
    #[default]
    Starting,
    Phone,
    Qr(String),
    Code(String, usize),
    Password(String),
    Ready,
    Busy,
    Failed(String),
    Closed,
}

#[derive(Clone, Debug, Default)]
pub struct Chat {
    pub id: i64,
    pub title: String,
    pub photo: Picture,
    pub order: i64,
    pub locked: bool,
    pub secret: bool,
    pub colour: u8,
    pub accent: i64,
    pub peer: Peer,
    pub allows: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Peer {
    #[default]
    Unknown,
    User(i64),
    Basic(i64),
    Super(i64),
}

fn peer(t: &Value) -> Peer {
    match t["@type"].as_str().unwrap_or("") {
        "chatTypePrivate" => Peer::User(int(&t["user_id"])),
        "chatTypeBasicGroup" => Peer::Basic(int(&t["basic_group_id"])),
        "chatTypeSupergroup" => Peer::Super(int(&t["supergroup_id"])),
        _ => Peer::Unknown,
    }
}

/// A chat one can write in.
#[derive(Clone, Debug)]
pub struct Room {
    pub chat: Chat,
    pub kind: Kind,
    pub members: i64,
    pub slow: bool,
}

/// Telegram's own notices, its replies and its codes.
const NOBODY: [i64; 3] = [777_000, 1_271_266_957, 489_000];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FeedKey {
    Chat(i64, String),
    Everywhere(String),
}

const SAVED: &str = "Saved Messages";

fn accents(v: &Value) -> HashMap<i64, u8> {
    v.as_array().into_iter().flatten().filter_map(|c| Some((c["id"].as_i64()?, c["built_in_accent_color_id"].as_u64().filter(|n| *n < 7)? as u8))).collect()
}

fn colour(accent: i64, chat: i64, newer: &HashMap<i64, u8>) -> u8 {
    match accent {
        0..7 => accent as u8,
        _ => newer.get(&accent).copied().unwrap_or((chat.unsigned_abs() % 7) as u8),
    }
}

fn named(c: &Chat) -> Chat {
    let mut c = c.clone();
    if c.id == crate::shelf::saved() {
        c.title = SAVED.into();
    } else if c.title.trim().is_empty() {
        c.title = "Deleted account".into();
    }
    c
}

impl FeedKey {
    fn wants(&self, v: &Video) -> bool {
        let query = match self {
            FeedKey::Chat(chat, _) if *chat != v.chat => return false,
            FeedKey::Chat(_, q) | FeedKey::Everywhere(q) => q.to_lowercase(),
        };
        let words = |s: &str| s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect::<Vec<_>>();
        let asked = words(&query);
        if asked.is_empty() {
            return query.trim().is_empty();
        }
        let has = words(&format!("{} {} {}", v.title, v.file_name, v.caption).to_lowercase());
        asked.iter().all(|a| has.iter().any(|h| h.starts_with(a.as_str())))
    }
}

#[derive(Clone, Debug)]
struct Cursor {
    filter: &'static str,
    next: Value,
    frontier: i64,
    done: bool,
}

#[derive(Clone, Debug)]
pub struct Feed {
    items: Vec<Arc<Video>>,
    seen: HashSet<(i64, i64)>,
    cursors: Vec<Cursor>,
    waiting: usize,
    pub shown: usize,
    pub error: Option<String>,
    used: u64,
}

impl Feed {
    fn new() -> Feed {
        let cursor = |filter| Cursor { filter, next: Value::Null, frontier: i64::MAX, done: false };
        Feed {
            items: vec![],
            seen: HashSet::new(),
            cursors: FILTERS.map(cursor).to_vec(),
            waiting: 0,
            shown: 0,
            error: None,
            used: 0,
        }
    }

    pub fn videos(&self) -> &[Arc<Video>] {
        &self.items[..self.shown]
    }

    pub fn loading(&self) -> bool {
        self.waiting > 0
    }

    pub fn done(&self) -> bool {
        self.cursors.iter().all(|c| c.done)
    }

    fn take(&mut self, at: usize, everywhere: bool, answer: Answer) {
        self.waiting -= 1;
        let c = &mut self.cursors[at];
        match answer {
            Err(e) => {
                self.error = Some(e.message);
                c.done = true;
            }
            Ok(a) => {
                let messages = a["messages"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                let key = if everywhere { "date" } else { "id" };
                if let Some(last) = messages.iter().map(|m| int(&m[key])).filter(|n| *n > 0).min() {
                    c.frontier = c.frontier.min(last);
                }
                let next = if everywhere { a["next_offset"].clone() } else { a["next_from_message_id"].clone() };
                let over = match &next {
                    Value::String(s) => s.is_empty(),
                    n => int(n) == 0,
                };
                c.done = over || next == c.next;
                c.next = next;
                for v in messages.iter().filter_map(Video::from_message) {
                    if self.seen.insert((v.chat, v.message)) {
                        self.items.push(Arc::new(v));
                    }
                }
            }
        }
        self.settle(everywhere);
    }

    fn add(&mut self, v: &Video, everywhere: bool) -> bool {
        let new = self.seen.insert((v.chat, v.message));
        if new {
            self.items.push(Arc::new(v.clone()));
            self.settle(everywhere);
        }
        new
    }

    /// Takes out what was deleted. It stays in `seen`, as a page on its way may still have it.
    fn remove(&mut self, gone: &HashSet<(i64, i64)>, everywhere: bool) -> bool {
        let before = self.items.len();
        self.items.retain(|v| !gone.contains(&(v.chat, v.message)));
        let less = self.items.len() < before;
        if less {
            self.settle(everywhere);
        }
        less
    }

    fn settle(&mut self, everywhere: bool) {
        let rank = |v: &Video| if everywhere { v.date } else { v.message };
        self.items.sort_by_key(|v| Reverse((rank(v), v.message)));
        let frontier = self.cursors.iter().filter(|c| !c.done).map(|c| c.frontier).max().unwrap_or(i64::MIN);
        self.shown = self.items.partition_point(|v| rank(v) >= frontier);
    }
}

#[derive(Default)]
pub struct Model {
    accents: HashMap<i64, u8>,
    pub auth: Auth,
    pub auth_error: Option<String>,
    pub auth_busy: bool,
    chats: HashMap<i64, Chat>,
    order: Vec<i64>,
    order_stale: bool,
    feeds: HashMap<FeedKey, Feed>,
    fresh: HashMap<String, Option<Arc<Video>>>,
    pub online: bool,
    caught_up: u64,
    pub me: String,
    people: HashMap<i64, bool>,
    seats: HashMap<Peer, Seat>,
    slow: HashMap<i64, u64>,
}

impl Model {
    pub fn chats(&mut self) -> Vec<Chat> {
        if std::mem::take(&mut self.order_stale) {
            self.order = self.chats.values().filter(|c| c.order > 0).map(|c| c.id).collect();
            self.order.sort_by_key(|id| Reverse((self.chats[id].order, *id)));
        }
        self.order.iter().filter_map(|id| self.chats.get(id)).map(named).collect()
    }

    pub fn chats_beside(&self, wanted: impl Fn(i64) -> bool) -> Vec<Chat> {
        let mut all: Vec<Chat> = self.chats.values().filter(|c| c.order <= 0 && !c.secret && wanted(c.id)).map(named).collect();
        all.sort_by(|a, b| (&a.title, a.id).cmp(&(&b.title, b.id)));
        all
    }

    /// Saved Messages first, then as in Telegram. Neither bots nor channels everybody can see.
    pub fn rooms(&mut self) -> Vec<Room> {
        let me = crate::shelf::saved();
        let mut all: Vec<Room> = self.chats().into_iter().filter(|c| c.id != me).filter_map(|c| self.room(c)).collect();
        if me != 0 {
            let chat = self.chats.get(&me).cloned().unwrap_or(Chat { id: me, ..Default::default() });
            all.insert(0, Room { chat: named(&chat), kind: Kind::Me, members: 1, slow: false });
        }
        all
    }

    fn room(&self, chat: Chat) -> Option<Room> {
        let seat = self.seats.get(&chat.peer).copied().unwrap_or_default();
        let (kind, may) = match chat.peer {
            Peer::User(id) => (Kind::Person, chat.allows && !NOBODY.contains(&id) && self.people.get(&id).copied().unwrap_or(false)),
            Peer::Basic(_) | Peer::Super(_) => (if seat.channel { Kind::Channel } else { Kind::Group }, seat.may == May::Yes || seat.may == May::Member && chat.allows),
            Peer::Unknown => return None,
        };
        (may && !chat.secret && !(seat.channel && seat.public)).then_some(Room { chat, kind, members: seat.members, slow: seat.slow })
    }

    /// How long a chat in slow mode makes one wait between two messages.
    pub fn slow_for(&self, chat: i64) -> Option<u64> {
        self.slow.get(&chat).copied()
    }

    pub fn chat(&self, id: i64) -> Option<Chat> {
        self.chats.get(&id).map(named)
    }

    pub fn is_locked(&self, chat: i64) -> bool {
        self.chats.get(&chat).is_some_and(|c| c.locked)
    }

    pub fn knows(&self, id: i64) -> bool {
        self.chats.contains_key(&id)
    }

    pub fn keep(&mut self, key: &FeedKey) {
        if let Some(f) = self.feeds.get_mut(key) {
            f.used = now();
        }
    }

    pub fn chat_title(&self, id: i64) -> &str {
        if id != 0 && id == crate::shelf::saved() {
            return SAVED;
        }
        self.chats.get(&id).map_or("", |c| &c.title)
    }

    pub fn feed(&self, key: &FeedKey) -> Option<&Feed> {
        self.feeds.get(key)
    }

    fn arrived(&mut self, m: &Value) -> bool {
        if !m["sending_state"].is_null() || !m["scheduling_state"].is_null() {
            return false;
        }
        let Some(v) = Video::from_message(m) else { return false };
        if self.chats.get(&v.chat).is_none_or(|c| c.secret) {
            return false;
        }
        let mut new = false;
        for (key, feed) in &mut self.feeds {
            if key.wants(&v) {
                new |= feed.add(&v, matches!(key, FeedKey::Everywhere(_)));
            }
        }
        new
    }

    fn deleted(&mut self, v: &Value) -> HashSet<(i64, i64)> {
        if v["is_permanent"] != true || v["from_cache"] == true {
            return HashSet::new();
        }
        let chat = int(&v["chat_id"]);
        let gone: HashSet<_> = v["message_ids"].as_array().into_iter().flatten().map(|m| (chat, int(m))).collect();
        let mut any = false;
        for (key, feed) in &mut self.feeds {
            any |= feed.remove(&gone, matches!(key, FeedKey::Everywhere(_)));
        }
        if any { gone } else { HashSet::new() }
    }

    fn set_position(&mut self, chat: i64, p: &Value) {
        if p["list"]["@type"] != "chatListMain" {
            return;
        }
        if let Some(c) = self.chats.get_mut(&chat) {
            c.order = int(&p["order"]);
            self.order_stale = true;
        }
    }
}

pub enum Note {
    Play(Box<Video>),
    Problem(String),
    Done(String),
    Gone(HashSet<(i64, i64)>),
}

pub struct Places {
    pub natives: PathBuf,
    pub home: PathBuf,
    database: PathBuf,
    files: PathBuf,
    pub shared: bool,
    pub offline: bool,
}

impl Places {
    /// Uses the session the Kotlin app is signed in with when there is one. Only one of the two can
    /// have it open at a time, which TDLib sees to with a lock.
    pub fn find(natives: PathBuf, home: Option<PathBuf>, own: bool, offline: bool) -> Places {
        let cache = home.as_ref().map_or_else(os::cache, |h| h.join("cache"));
        let home = home.unwrap_or_else(os::home);
        let (old, old_cache, elsewhere) = os::other_app();
        let shared = !own && !offline && old.join("tdlib").join("td.binlog").is_file();
        let (database, files) = if shared {
            let named = std::env::var("TMPLAYER_CACHE_DIR").ok().map(|v| PathBuf::from(v.trim().trim_matches('"'))).filter(|p| p.is_absolute());
            let chosen = [&old, &elsewhere].iter().find_map(|d| chosen_root(&std::fs::read_to_string(d.join("desktop.properties")).ok()?));
            let files = match (named, chosen) {
                (Some(dir), _) => dir.join("cache"),
                (None, Some(root)) if root.is_dir() => root.join("TMPlayer").join("cache"),
                _ => old_cache,
            };
            (old.join("tdlib"), files)
        } else {
            (home.join("tdlib"), cache)
        };
        Places { natives, home, database, files, shared, offline }
    }

    pub fn old_app(&self) -> Option<&Path> {
        self.shared.then(|| self.database.parent()).flatten()
    }

    fn back_up(&self) -> std::io::Result<()> {
        let to = self.home.join("session-before-first-use");
        if !self.shared || to.exists() {
            return Ok(());
        }
        let part = self.home.join("session-before-first-use.part");
        std::fs::create_dir_all(&part)?;
        for name in ["td.binlog", "db.sqlite", "db.sqlite-wal"] {
            let from = self.database.join(name);
            if from.exists() {
                std::fs::copy(from, part.join(name))?;
            }
        }
        std::fs::rename(part, to)
    }
}

/// Whether another program holds TDLib's log, which is how TDLib keeps a session to one of them.
/// It would find out by itself, but only after trying for ten seconds without a word.
fn in_use(log: &Path) -> bool {
    match std::fs::OpenOptions::new().read(true).write(true).open(log) {
        // Dropping the file lets go of the lock.
        Ok(f) => matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
        Err(e) => os::is_held(&e),
    }
}

fn chosen_root(properties: &str) -> Option<PathBuf> {
    ["cache_root=", "storage_root="].iter().find_map(|name| {
        let raw = properties.lines().find_map(|l| l.trim().strip_prefix(name))?;
        let (mut out, mut escaped) = (String::new(), false);
        for c in raw.chars() {
            if c == '\\' && !escaped {
                escaped = true;
            } else {
                out.push(c);
                escaped = false;
            }
        }
        let p = PathBuf::from(out.trim());
        p.is_absolute().then_some(p)
    })
}

pub struct Core {
    pub places: Places,
    pub store: Store,
    pub hub: Arc<Hub>,
    model: Mutex<Model>,
    td: Mutex<Option<Arc<Td>>>,
    notes: (Sender<Note>, Receiver<Note>),
    wanted: Mutex<HashMap<i32, Download>>,
    pub pictures: (Sender<(i32, String)>, Receiver<(i32, String)>),
    asked_pictures: Mutex<HashSet<i32>>,
    playing: Mutex<Option<Video>>,
    slowed: Mutex<Option<Instant>>,
    wake: Box<dyn Fn() + Send + Sync>,
    closing: AtomicBool,
    sender: (Sender<Heard>, Receiver<Heard>),
    sends: Mutex<()>,
}

impl Core {
    pub fn start(places: Places, wake: impl Fn() + Send + Sync + 'static) -> Arc<Core> {
        let store = Store::open(places.home.join("data.json"));
        if let Some(old) = places.old_app() {
            if !store.get().imported {
                let past = crate::store::import(old);
                store.edit(|d| {
                    for (k, w) in past {
                        d.watch.entry(k).or_insert(w);
                    }
                    d.imported = true;
                });
            }
        }
        let core = Arc::new(Core {
            places,
            store,
            hub: Default::default(),
            model: Default::default(),
            td: Default::default(),
            notes: crossbeam_channel::unbounded(),
            wanted: Default::default(),
            pictures: crossbeam_channel::unbounded(),
            asked_pictures: Default::default(),
            playing: Default::default(),
            slowed: Default::default(),
            wake: Box::new(wake),
            closing: AtomicBool::new(false),
            sender: crossbeam_channel::unbounded(),
            sends: Default::default(),
        });
        let post = Post(core.clone());
        let _ = std::thread::Builder::new().name("send".into()).spawn(move || post.go_on());
        core.connect();
        core
    }

    pub fn connect(self: &Arc<Core>) {
        {
            let mut m = self.model();
            *m = Model::default();
            if self.places.offline {
                m.auth = Auth::Ready;
                return;
            }
            if API_ID.parse::<i64>().is_err() || API_HASH.is_empty() {
                m.auth = Auth::Failed("This build has no Telegram API ID. Put TG_API_ID and TG_API_HASH in local.properties and build again.".into());
                return;
            }
        }
        if in_use(&self.places.database.join("td.binlog")) {
            self.model().auth = Auth::Busy;
            (self.wake)();
            return;
        }
        self.hub.forget();
        self.asked_pictures.lock().clear();
        let core = Arc::downgrade(self);
        let started = Td::start(&self.places.natives, &self.places.home.join("tdlib.log"), move |td, v| {
            if let Some(core) = core.upgrade() {
                core.update(td, v);
            }
        });
        match started {
            Ok(td) => {
                self.hub.connect(td.clone());
                *self.td.lock() = Some(td);
            }
            Err(e) => self.model().auth = Auth::Failed(e),
        }
    }

    pub fn model(&self) -> MutexGuard<'_, Model> {
        self.model.lock()
    }

    pub fn notes(&self) -> &Receiver<Note> {
        &self.notes.1
    }

    fn note(&self, n: Note) {
        let _ = self.notes.0.send(n);
        (self.wake)();
    }

    fn td(&self) -> Option<Arc<Td>> {
        self.td.lock().clone()
    }

    fn update(self: &Arc<Core>, td: &Arc<Td>, v: Value) {
        let mut wake = true;
        match v["@type"].as_str().unwrap_or("") {
            "updateAuthorizationState" => self.authorization(td, &v["authorization_state"]),
            "updateFile" => wake = self.file(&v["file"]),
            "updateSpeedLimitNotification" if v["is_upload"] != true => {
                log::info!("Telegram slows this account's downloads");
                *self.slowed.lock() = Some(Instant::now());
            }
            "updateNewChat" => {
                let c = &v["chat"];
                let id = int(&c["id"]);
                let mut m = self.model();
                let accent = int(&c["accent_color_id"]);
                let colour = colour(accent, id, &m.accents);
                m.chats.insert(id, Chat { id, colour, accent, title: c["title"].as_str().unwrap_or("").into(), photo: photo(&c["photo"]), order: 0, locked: c["has_protected_content"] == true, secret: c["type"]["@type"] == "chatTypeSecret", peer: peer(&c["type"]), allows: send::allows(&c["permissions"]) });
                for p in c["positions"].as_array().into_iter().flatten() {
                    m.set_position(id, p);
                }
            }
            "updateChatPosition" => self.model().set_position(int(&v["chat_id"]), &v["position"]),
            "updateChatLastMessage" | "updateChatDraftMessage" => {
                let mut m = self.model();
                for p in v["positions"].as_array().into_iter().flatten() {
                    m.set_position(int(&v["chat_id"]), p);
                }
                // After a long time away this is all TDLib tells of a busy channel.
                m.arrived(&v["last_message"]);
            }
            "updateNewMessage" => wake = self.model().arrived(&v["message"]),
            "updateDeleteMessages" => {
                wake = false;
                let gone = self.model().deleted(&v);
                if !gone.is_empty() {
                    self.note(Note::Gone(gone));
                }
            }
            "updateMessageSendSucceeded" | "updateMessageSendFailed" => {
                wake = v["@type"] == "updateMessageSendSucceeded" && self.model().arrived(&v["message"]);
                if let Some(h) = send::heard(&v) {
                    let _ = self.sender.0.send(h);
                }
            }
            "updateUser" => {
                let u = &v["user"];
                self.model().people.insert(int(&u["id"]), u["type"]["@type"] == "userTypeRegular");
                wake = false;
            }
            "updateBasicGroup" | "updateSupergroup" => {
                let (g, big) = if v["supergroup"].is_null() { (&v["basic_group"], false) } else { (&v["supergroup"], true) };
                let id = int(&g["id"]);
                self.model().seats.insert(if big { Peer::Super(id) } else { Peer::Basic(id) }, send::seat(g));
                wake = false;
            }
            "updateChatPermissions" => {
                if let Some(c) = self.model().chats.get_mut(&int(&v["chat_id"])) {
                    c.allows = send::allows(&v["permissions"]);
                }
                wake = false;
            }
            "updateChatTitle" => {
                if let Some(c) = self.model().chats.get_mut(&int(&v["chat_id"])) {
                    c.title = v["title"].as_str().unwrap_or("").into();
                }
            }
            "updateChatHasProtectedContent" => {
                if let Some(c) = self.model().chats.get_mut(&int(&v["chat_id"])) {
                    c.locked = v["has_protected_content"] == true;
                }
            }
            "updateChatAccentColors" => {
                let mut m = self.model();
                let (id, accent) = (int(&v["chat_id"]), int(&v["accent_color_id"]));
                let colour = colour(accent, id, &m.accents);
                if let Some(c) = m.chats.get_mut(&id) {
                    (c.colour, c.accent) = (colour, accent);
                }
            }
            "updateAccentColors" => {
                let m = &mut *self.model();
                m.accents = accents(&v["colors"]);
                for c in m.chats.values_mut() {
                    c.colour = colour(c.accent, c.id, &m.accents);
                }
            }
            "updateChatPhoto" => {
                if let Some(c) = self.model().chats.get_mut(&int(&v["chat_id"])) {
                    c.photo = photo(&v["photo"]);
                }
            }
            "updateConnectionState" => {
                let on = v["state"]["@type"] == "connectionStateReady";
                if !std::mem::replace(&mut self.model().online, on) && on {
                    self.catch_up(td);
                    let _ = self.sender.0.send(Heard::Poke);
                }
            }
            _ => wake = false,
        }
        if wake {
            (self.wake)();
        }
    }

    fn authorization(self: &Arc<Core>, td: &Arc<Td>, s: &Value) {
        let kind = s["@type"].as_str().unwrap_or("");
        log::info!("telegram: {kind}");
        if kind == "authorizationStateWaitTdlibParameters" {
            if let Err(e) = self.places.back_up() {
                log::warn!("the session could not be copied: {e}");
            }
            let request = json!({
                "@type": "setTdlibParameters",
                "use_test_dc": false,
                "database_directory": self.places.database.to_string_lossy(),
                "files_directory": self.places.files.to_string_lossy(),
                "database_encryption_key": "",
                "use_file_database": true,
                "use_chat_info_database": true,
                "use_message_database": true,
                "use_secret_chats": false,
                "api_id": API_ID.parse::<i64>().unwrap_or(0),
                "api_hash": API_HASH,
                "system_language_code": "en",
                "device_model": "TMPlayer (Rust)",
                "system_version": os::SYSTEM,
                "application_version": env!("CARGO_PKG_VERSION"),
            });
            let core = self.clone();
            td.then(request, move |a| {
                if let Err(e) = a {
                    log::error!("TDLib parameters: {e}");
                    let locked = e.message.to_lowercase().contains("lock");
                    core.model().auth = if locked { Auth::Busy } else { Auth::Failed(e.message) };
                    (core.wake)();
                }
            });
            return;
        }
        let mut m = self.model();
        m.auth_busy = false;
        m.auth_error = None;
        let signing = matches!(m.auth, Auth::Phone | Auth::Qr(_) | Auth::Code(..) | Auth::Password(_));
        m.auth = match kind {
            "authorizationStateWaitPhoneNumber" => Auth::Phone,
            "authorizationStateWaitOtherDeviceConfirmation" => Auth::Qr(s["link"].as_str().unwrap_or("").into()),
            "authorizationStateWaitCode" => Auth::Code(
                match s["code_info"]["type"]["@type"].as_str().unwrap_or("") {
                    "authenticationCodeTypeTelegramMessage" => "It is in your Telegram app",
                    "authenticationCodeTypeSms" => "It comes by SMS",
                    "authenticationCodeTypeCall" => "Telegram is calling you with it",
                    _ => "Telegram sent it to you",
                }
                .into(),
                s["code_info"]["type"]["length"].as_u64().filter(|n| (4..=8).contains(n)).unwrap_or(0) as usize,
            ),
            "authorizationStateWaitPassword" => Auth::Password(s["password_hint"].as_str().unwrap_or("").into()),
            "authorizationStateReady" => Auth::Ready,
            "authorizationStateClosed" => Auth::Closed,
            "authorizationStateClosing" | "authorizationStateLoggingOut" => return,
            _ => Auth::Failed("This account needs a step this app does not know. Sign in with the Telegram app first.".into()),
        };
        let ready = m.auth == Auth::Ready;
        if ready && signing {
            self.store.edit(|d| d.settings.choose = true);
        }
        drop(m);
        if ready {
            self.load_chats(td);
            let core = self.clone();
            td.then(json!({"@type": "getMe"}), move |a| {
                if let Ok(u) = a {
                    crate::shelf::set_saved(u["id"].as_i64().unwrap_or(0));
                    core.model().me = format!("{} {}", u["first_name"].as_str().unwrap_or(""), u["last_name"].as_str().unwrap_or("")).trim().into();
                    (core.wake)();
                }
            });
            let core = self.clone();
            let _ = std::thread::Builder::new().name("after sign in".into()).spawn(move || {
                core.resume_downloads();
                core.trim();
            });
        }
    }

    fn load_chats(self: &Arc<Core>, td: &Arc<Td>) {
        let (core, again) = (self.clone(), td.clone());
        td.then(json!({"@type": "loadChats", "chat_list": {"@type": "chatListMain"}, "limit": 200}), move |a| {
            // 404 means there are no more.
            if a.is_ok() {
                core.load_chats(&again);
            }
        });
    }

    pub fn sign_in(self: &Arc<Core>, request: Value) {
        let Some(td) = self.td() else { return };
        {
            let mut m = self.model();
            m.auth_busy = true;
            m.auth_error = None;
        }
        let core = self.clone();
        td.then(request, move |a| {
            let mut m = core.model();
            m.auth_busy = false;
            if let Err(e) = a {
                m.auth_error = Some(match e.message.as_str() {
                    "PHONE_NUMBER_INVALID" => "That phone number is not valid. Include the country code.".into(),
                    "PHONE_CODE_INVALID" => "That code is not right.".into(),
                    "PASSWORD_HASH_INVALID" => "That password is not right.".into(),
                    other => other.to_string(),
                });
            }
            drop(m);
            (core.wake)();
        });
    }

    pub fn more(self: &Arc<Core>, key: &FeedKey) {
        let Some(td) = self.td() else { return };
        let mut m = self.model();
        if m.auth != Auth::Ready {
            return;
        }
        if !m.feeds.contains_key(key) && m.feeds.len() >= 24 {
            if let Some(old) = m.feeds.iter().filter(|(_, f)| f.waiting == 0).min_by_key(|(_, f)| f.used).map(|(k, _)| k.clone()) {
                m.feeds.remove(&old);
            }
        }
        let feed = m.feeds.entry(key.clone()).or_insert_with(Feed::new);
        feed.used = now();
        if feed.waiting > 0 || feed.done() {
            return;
        }
        let front = feed.cursors.iter().filter(|c| !c.done).map(|c| c.frontier).max().unwrap_or(0);
        let due: Vec<(usize, Value)> = feed
            .cursors
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.done && c.frontier == front)
            .map(|(i, c)| {
                let filter = json!({"@type": c.filter});
                let request = match key {
                    FeedKey::Chat(chat, query) => json!({"@type": "searchChatMessages", "chat_id": chat, "query": query,
                        "from_message_id": if c.next.is_null() { json!(0) } else { c.next.clone() }, "offset": 0, "limit": PAGE, "filter": filter}),
                    FeedKey::Everywhere(query) => json!({"@type": "searchMessages", "query": query,
                        "offset": c.next.as_str().unwrap_or(""), "limit": PAGE, "filter": filter}),
                };
                (i, request)
            })
            .collect();
        feed.waiting = due.len();
        drop(m);
        let everywhere = matches!(key, FeedKey::Everywhere(_));
        for (i, request) in due {
            let (core, key) = (self.clone(), key.clone());
            td.then(request, move |a| {
                let again = {
                    let mut m = core.model();
                    let Some(feed) = m.feeds.get_mut(&key) else { return };
                    let before = feed.shown;
                    feed.take(i, everywhere, a);
                    feed.waiting == 0 && feed.shown == before && !feed.done()
                };
                if again {
                    core.more(&key);
                }
                (core.wake)();
            });
        }
    }

    /// Asks for the newest videos again after the connection was gone, as when the computer slept:
    /// TDLib does not tell of every message it missed.
    fn catch_up(self: &Arc<Core>, td: &Arc<Td>) {
        {
            let mut m = self.model();
            if !m.feeds.contains_key(&FeedKey::Everywhere(String::new())) || now().saturating_sub(m.caught_up) < 60 {
                return;
            }
            m.caught_up = now();
        }
        for filter in FILTERS {
            let core = self.clone();
            td.then(json!({"@type": "searchMessages", "query": "", "offset": "", "limit": PAGE, "filter": {"@type": filter}}), move |a| {
                let Ok(a) = a else { return };
                let mut m = core.model();
                let new = a["messages"].as_array().into_iter().flatten().filter(|v| m.arrived(v)).count();
                drop(m);
                if new > 0 {
                    (core.wake)();
                }
            });
        }
    }

    pub fn refresh(self: &Arc<Core>, key: &FeedKey) {
        {
            let mut m = self.model();
            if m.feeds.get(key).is_some_and(|f| f.waiting > 0) {
                return;
            }
            m.feeds.remove(key);
        }
        self.more(key);
    }

    pub fn open(self: &Arc<Core>, video: &Video) {
        let Some(td) = self.td() else { return };
        let (core, title) = (self.clone(), video.title.clone());
        self.message(&td, video.chat, video.message, move |v| match v {
            Ok(v) => core.note(Note::Play(Box::new(v))),
            Err(e) => core.note(Note::Problem(format!("\"{title}\" could not be opened: {e}"))),
        });
    }

    /// A video from the history as Telegram has it now. TDLib's file ids are only good for one
    /// run, and an old one may be another file's, so until the answer is here it has none.
    pub fn fresh(self: &Arc<Core>, video: &Video) -> Arc<Video> {
        let key = video.key();
        let known = self.model().fresh.get(&key).cloned();
        if let Some(Some(v)) = known {
            return v;
        }
        if let (None, Some(td)) = (known, self.td()) {
            self.model().fresh.insert(key.clone(), None);
            let core = self.clone();
            self.message(&td, video.chat, video.message, move |v| {
                if let Ok(v) = v {
                    core.model().fresh.insert(key, Some(Arc::new(v)));
                    (core.wake)();
                }
            });
        }
        let mut old = video.clone();
        old.file = 0;
        old.thumb.file = 0;
        Arc::new(old)
    }

    fn message(self: &Arc<Core>, td: &Arc<Td>, chat: i64, message: i64, then: impl FnOnce(Result<Video, String>) + Send + 'static) {
        let (core, again) = (self.clone(), td.clone());
        // A chat TDLib has not loaded since it started is unknown to it until asked for.
        td.then(json!({"@type": "getChat", "chat_id": chat}), move |_| {
            again.then(json!({"@type": "getMessage", "chat_id": chat, "message_id": message}), move |a| {
                then(match a {
                    Err(e) if e.code == 404 => Err("the message is no longer in the chat.".into()),
                    Err(e) => Err(e.message),
                    Ok(m) => {
                        core.hub.absorb(Video::file_in(&m));
                        Video::from_message(&m).ok_or_else(|| "the message has no video any more.".into())
                    }
                });
            });
        });
    }

    pub fn why_waiting(&self) -> &'static str {
        if !self.hub.streams() {
            "The video plays as soon as enough of it is here."
        } else if !self.model().online {
            "There is no connection to Telegram. The video plays when it is back."
        } else if self.slowed.lock().is_some_and(|t| t.elapsed() < Duration::from_secs(600)) {
            "Telegram is slowing down this account's downloads for now. The video plays as soon as enough of it is here."
        } else if self.hub.silence() > Duration::from_secs(20) {
            "Telegram is not sending this video right now. It plays by itself when Telegram does. Other videos may still work."
        } else {
            "Waiting for Telegram. The video plays as soon as enough of it is here."
        }
    }

    pub fn stream_opened(&self, video: &Video) {
        *self.playing.lock() = Some(video.clone());
        self.hub.start(video.file);
        self.store.edit(|d| {
            d.streamed.retain(|s| (s.chat, s.message) != (video.chat, video.message));
            d.streamed.push(Streamed { chat: video.chat, message: video.message, bytes: 0, last: now() });
        });
    }

    /// Stops pulling the video in. A download of the same file, whose place streaming moved,
    /// is pointed back at what it still lacks.
    pub fn stream_closed(self: &Arc<Core>) {
        let Some(video) = self.playing.lock().take() else { return };
        // Before the download is cancelled, or the last reads would begin it again.
        self.hub.stop();
        let state = self.hub.get(video.file).unwrap_or_default();
        self.store.edit(|d| {
            if let Some(s) = d.streamed.iter_mut().find(|s| (s.chat, s.message) == (video.chat, video.message)) {
                s.bytes = state.downloaded;
                s.last = now();
            }
        });
        let Some(td) = self.td() else { return };
        if self.wanted.lock().contains_key(&video.file) {
            td.send(download_request(video.file));
        } else {
            td.send(json!({"@type": "cancelDownloadFile", "file_id": video.file, "only_if_pending": false}));
        }
        let core = self.clone();
        let _ = std::thread::Builder::new().name("trim".into()).spawn(move || core.trim());
    }

    /// Deletes what this app streamed beyond the limit, oldest first. Files it did not stream,
    /// which may be the other app's downloads, are never touched.
    fn trim(self: &Arc<Core>) {
        let Some(td) = self.td() else { return };
        let (limit, mut all) = {
            let d = self.store.get();
            (d.settings.cache_gb as u64 * 1024 * 1024 * 1024, d.streamed.clone())
        };
        all.sort_by_key(|s| Reverse(s.last));
        let mut total = 0;
        for s in all {
            total += s.bytes;
            let busy = self.playing.lock().as_ref().is_some_and(|v| (v.chat, v.message) == (s.chat, s.message));
            if total > limit && !busy {
                self.drop_cached(&td, &s);
                total -= s.bytes;
            }
        }
    }

    fn drop_cached(self: &Arc<Core>, td: &Arc<Td>, s: &Streamed) {
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.message(td, s.chat, s.message, move |v| {
            let _ = tx.send(v);
        });
        let gone = match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(v)) if self.wanted.lock().contains_key(&v.file) => false,
            Ok(Ok(v)) => td.call(json!({"@type": "deleteFile", "file_id": v.file}), Duration::from_secs(5)).is_ok(),
            Ok(Err(_)) => true,
            Err(_) => false,
        };
        if gone {
            self.store.edit(|d| d.streamed.retain(|x| (x.chat, x.message) != (s.chat, s.message)));
        }
    }

    pub fn cached_bytes(&self) -> u64 {
        self.store.get().streamed.iter().map(|s| s.bytes).sum()
    }

    pub fn clear_cache(self: &Arc<Core>) {
        let core = self.clone();
        let _ = std::thread::Builder::new().name("clear".into()).spawn(move || {
            let Some(td) = core.td() else { return };
            let all = core.store.get().streamed.clone();
            for s in &all {
                core.drop_cached(&td, s);
            }
            core.note(Note::Done("Streamed videos were cleared.".into()));
        });
    }

    pub fn download_folder(&self) -> PathBuf {
        let set = self.store.get().settings.download_dir.clone();
        if !set.is_empty() {
            return set.into();
        }
        os::downloads().join("TMPlayer")
    }

    pub fn download(self: &Arc<Core>, video: &Video) -> bool {
        if video.locked || self.model().chats.get(&video.chat).is_some_and(|c| c.locked) {
            self.note(Note::Problem("This chat does not allow its videos to be saved.".into()));
            return false;
        }
        let fresh = self.store.edit(|d| {
            let known = d.downloads.iter_mut().find(|x| x.video.same(video));
            match known {
                Some(x) if x.error.is_none() && x.saved.as_ref().is_none_or(|p| p.exists()) => false,
                Some(x) => {
                    *x = Download { video: video.clone(), added: x.added, ..Default::default() };
                    true
                }
                None => {
                    d.downloads.push(Download { video: video.clone(), added: now(), ..Default::default() });
                    true
                }
            }
        });
        if fresh {
            self.begin_download(video.chat, video.message);
        }
        true
    }

    fn resume_downloads(self: &Arc<Core>) {
        let left: Vec<Video> = self.store.get().downloads.iter().filter(|d| d.saved.is_none() && d.error.is_none()).map(|d| d.video.clone()).collect();
        for v in left {
            self.begin_download(v.chat, v.message);
        }
    }

    fn begin_download(self: &Arc<Core>, chat: i64, message: i64) {
        let Some(td) = self.td() else { return };
        let (core, ask) = (self.clone(), td.clone());
        self.message(&td, chat, message, move |v| {
            let key = format!("{chat}_{message}");
            match v {
                Err(e) => core.download_ended(&key, Err(e)),
                Ok(v) => {
                    let file = v.file;
                    core.wanted.lock().insert(file, Download { video: v, ..Default::default() });
                    let after = core.clone();
                    ask.then(download_request(file), move |a| match a {
                        // A file already whole sends no update.
                        Ok(f) => {
                            after.file(&f);
                        }
                        Err(e) => {
                            after.wanted.lock().remove(&file);
                            after.download_ended(&key, Err(e.message));
                        }
                    });
                }
            }
        });
    }

    fn download_ended(&self, key: &str, r: Result<PathBuf, String>) {
        let title = self.store.edit(|d| {
            let x = d.downloads.iter_mut().find(|x| x.video.key() == key)?;
            match &r {
                Ok(p) => x.saved = Some(p.clone()),
                Err(e) => x.error = Some(e.clone()),
            }
            Some(x.video.title.clone())
        });
        if let Some(title) = title {
            self.note(match r {
                Ok(_) => Note::Done(format!("Downloaded \"{title}\"")),
                Err(e) => Note::Problem(format!("\"{title}\" was not downloaded: {e}")),
            });
        }
    }

    pub fn download_progress(&self, key: &str) -> Option<f32> {
        let file = *self.wanted.lock().iter().find(|(_, d)| d.video.key() == key)?.0;
        let s = self.hub.get(file)?;
        Some(if s.size == 0 { 0.0 } else { (s.downloaded as f64 / s.size as f64) as f32 })
    }

    pub fn forget_download(&self, key: &str) {
        let file = self.wanted.lock().iter().find(|(_, d)| d.video.key() == key).map(|(f, _)| *f);
        if let (Some(file), Some(td)) = (file, self.td()) {
            self.wanted.lock().remove(&file);
            td.send(json!({"@type": "cancelDownloadFile", "file_id": file, "only_if_pending": false}));
        }
        self.store.edit(|d| d.downloads.retain(|x| x.video.key() != key));
    }

    fn file(self: &Arc<Core>, f: &Value) -> bool {
        let id = f["id"].as_i64().unwrap_or(0) as i32;
        let whole = f["local"]["is_downloading_completed"] == true;
        let path = f["local"]["path"].as_str().unwrap_or("").to_string();
        if self.asked_pictures.lock().contains(&id) {
            if whole {
                let _ = self.pictures.0.send((id, path));
            }
            return false;
        }
        self.hub.absorb(f);
        if !whole {
            return self.wanted.lock().contains_key(&id);
        }
        let Some(d) = self.wanted.lock().remove(&id) else { return false };
        let core = self.clone();
        let _ = std::thread::Builder::new().name("save".into()).spawn(move || {
            let r = save(Path::new(&path), &core.download_folder(), &d.video);
            core.download_ended(&d.video.key(), r.map_err(|e| e.to_string()));
        });
        true
    }

    pub fn want_picture(self: &Arc<Core>, file: i32) {
        if file == 0 {
            return;
        }
        self.asked_pictures.lock().insert(file);
        let Some(td) = self.td() else { return };
        let core = self.clone();
        td.then(json!({"@type": "downloadFile", "file_id": file, "priority": 8, "offset": 0, "limit": 0, "synchronous": false}), move |a| {
            if let Ok(f) = a {
                core.file(&f);
            }
        });
    }

    pub fn sign_out(&self) {
        if let Some(td) = self.td() {
            td.send(json!({"@type": "logOut"}));
            self.store.edit(|d| {
                d.settings.chats = Default::default();
                d.sending = None;
            });
        }
    }

    pub fn send_on(&self, job: Job) {
        self.store.edit(|d| d.sending = Some(job));
        self.poke();
    }

    pub fn sending(&self) -> Option<Progress> {
        let online = self.model().online;
        self.store.get().sending.as_ref().map(|j| j.progress(online, now()))
    }

    pub fn set_sending(&self, to: State) {
        self.store.edit(|d| {
            if let Some(j) = &mut d.sending {
                j.state = to;
            }
        });
        self.poke();
    }

    pub fn forget_sending(&self) -> Option<Job> {
        self.store.edit(|d| d.sending.take())
    }

    fn poke(&self) {
        let _ = self.sender.0.send(Heard::Poke);
        (self.wake)();
    }

    pub fn ask_slow(self: &Arc<Core>, chat: i64) {
        let (Some(td), Some(Peer::Super(id))) = (self.td(), self.model().chats.get(&chat).map(|c| c.peer)) else { return };
        let core = self.clone();
        td.then(json!({"@type": "getSupergroupFullInfo", "supergroup_id": id}), move |a| {
            let n = a.map_or(60, |a| int(&a["slow_mode_delay"]).clamp(0, 24 * 3600) as u64);
            core.model().slow.insert(chat, n.max(1));
            (core.wake)();
        });
    }

    /// Lets TDLib write everything down. Without this the other app would find a session in use.
    pub fn close(self: &Arc<Core>) {
        if self.closing.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.sender.0.send(Heard::Poke);
        // What is on its way is written down first, if that does not take long.
        drop(self.sends.try_lock_for(Duration::from_millis(1500)));
        self.store.flush();
        let Some(td) = self.td() else { return };
        if self.model().auth == Auth::Ready {
            self.trim();
        }
        let _ = td.call(json!({"@type": "close"}), Duration::from_secs(3));
        let begun = std::time::Instant::now();
        while begun.elapsed() < WAIT / 6 && !matches!(self.model().auth, Auth::Closed | Auth::Busy | Auth::Failed(_)) {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.store.flush();
    }
}

struct Post(Arc<Core>);

impl Post {
    fn go_on(&self) {
        let mut next = Instant::now();
        while !self.closing() {
            let active = self.0.store.get().sending.as_ref().is_some_and(|j| j.state == State::Sending);
            let wait = if active { next.saturating_duration_since(Instant::now()) } else { Duration::from_secs(3600) };
            if !wait.is_zero() {
                self.heard(wait);
                continue;
            }
            let rest = {
                let _busy = self.0.sends.lock();
                send::turn(self, &self.0.store)
            };
            next = Instant::now() + rest;
            (self.0.wake)();
        }
    }
}

impl Wire for Post {
    fn ask(&self, request: Value) -> Answer {
        match self.0.td() {
            Some(td) => td.call(request, WAIT),
            None => Err(TdError { code: 500, message: "TDLib is closed".into() }),
        }
    }

    fn heard(&self, wait: Duration) -> Option<Heard> {
        self.0.sender.1.recv_timeout(wait).ok()
    }

    fn online(&self) -> bool {
        let m = self.0.model();
        m.online && m.auth == Auth::Ready
    }

    fn closing(&self) -> bool {
        self.0.closing.load(Ordering::Acquire)
    }
}

fn download_request(file: i32) -> Value {
    json!({"@type": "downloadFile", "file_id": file, "priority": 16, "offset": 0, "limit": 0, "synchronous": false})
}

fn photo(p: &Value) -> Picture {
    Picture {
        file: p["small"]["id"].as_i64().unwrap_or(0) as i32,
        mini: p["minithumbnail"]["data"].as_str().unwrap_or("").into(),
    }
}

fn safe_name(v: &Video) -> String {
    let given = if v.file_name.is_empty() { format!("{}.mp4", v.title) } else { v.file_name.clone() };
    let clean: String = given.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    let (stem, ending) = match clean.rsplit_once('.') {
        Some((s, e)) if e.len() <= 5 => (s.to_string(), format!(".{e}")),
        _ => (clean.clone(), String::new()),
    };
    let stem: String = stem.trim_matches(['.', ' ']).chars().take(150).collect();
    const DEVICES: &[&str] = &["con", "prn", "aux", "nul"];
    let low = stem.to_lowercase();
    let device = DEVICES.contains(&low.as_str()) || (low.len() == 4 && (low.starts_with("com") || low.starts_with("lpt")));
    if stem.is_empty() || device { format!("video {}{ending}", v.message) } else { format!("{stem}{ending}") }
}

fn save(from: &Path, folder: &Path, v: &Video) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let name = safe_name(v);
    let (stem, ending) = name.rsplit_once('.').map_or((name.as_str(), String::new()), |(s, e)| (s, format!(".{e}")));
    let size = std::fs::metadata(from)?.len();
    let mut to = folder.join(&name);
    for n in 2..1000 {
        if !to.exists() {
            break;
        }
        to = folder.join(format!("{stem} ({n}){ending}"));
    }
    let part = to.with_extension("part");
    let copied = std::fs::copy(from, &part)?;
    if copied != size {
        let _ = std::fs::remove_file(&part);
        return Err(std::io::Error::other("the copy is not complete"));
    }
    std::fs::rename(&part, &to)?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(ids: &[i64], next: i64) -> Answer {
        let messages: Vec<Value> = ids.iter().map(|i| json!({"id": i, "chat_id": 1, "date": i, "content": {"@type": "messageVideo", "video": {"video": {"id": 1}}}})).collect();
        Ok(json!({"messages": messages, "next_from_message_id": next}))
    }

    fn ids(f: &Feed) -> Vec<i64> {
        f.videos().iter().map(|v| v.message).collect()
    }

    #[test]
    fn two_kinds_of_message_come_out_as_one_list() {
        let mut f = Feed::new();
        f.waiting = 2;
        f.take(0, false, page(&[90, 80, 70], 70));
        assert_eq!(ids(&f), [] as [i64; 0], "nothing until both have been heard");
        f.take(1, false, page(&[85, 20], 20));
        assert_eq!(ids(&f), [90, 85, 80, 70], "20 waits: an older video may come before it");
        f.waiting = 1;
        f.take(0, false, page(&[60, 10], 0));
        assert_eq!(ids(&f), [90, 85, 80, 70, 60, 20]);
        f.waiting = 1;
        f.take(1, false, page(&[], 0));
        assert!(f.done());
        assert_eq!(ids(&f), [90, 85, 80, 70, 60, 20, 10]);
    }

    fn message(chat: i64, id: i64, name: &str) -> Value {
        json!({"id": id, "chat_id": chat, "date": id, "content": {"@type": "messageDocument", "document": {"file_name": name, "document": {"id": 1}}}})
    }

    fn listing(keys: &[FeedKey]) -> Model {
        let mut m = Model::default();
        for (id, secret) in [(1, false), (2, false), (3, true)] {
            m.chats.insert(id, Chat { id, secret, ..Default::default() });
        }
        for k in keys {
            let mut f = Feed::new();
            f.waiting = 2;
            f.take(0, true, page(&[50, 40], 0));
            f.take(1, true, page(&[], 0));
            m.feeds.insert(k.clone(), f);
        }
        m
    }

    #[test]
    fn every_chat_has_one_of_seven_colours() {
        let newer = accents(&json!([{"id": 12, "built_in_accent_color_id": 3}, {"id": 13, "built_in_accent_color_id": 99}, {"id": "x"}, null, 7]));
        assert_eq!(newer, HashMap::from([(12, 3)]));
        assert!(accents(&json!("garbage")).is_empty());
        assert_eq!((colour(6, 1, &newer), colour(12, 1, &newer), colour(13, 15, &newer)), (6, 3, 1));
        assert!([i64::MIN, -1, 7, i64::MAX].iter().all(|&n| colour(n, n, &newer) < 7));
    }

    #[test]
    fn a_new_video_is_put_on_the_lists_it_belongs_to() {
        let all = [FeedKey::Everywhere(String::new()), FeedKey::Everywhere("Some Harbour".into()), FeedKey::Everywhere("lantern".into()), FeedKey::Chat(2, String::new()), FeedKey::Chat(1, String::new())];
        let mut m = listing(&all);
        let new = message(2, 60, "Some.Harbour.S01E05.1080p.mkv");
        assert!(m.arrived(&new));
        assert!(!m.arrived(&new), "told twice, listed once");
        let first: Vec<i64> = all.iter().map(|k| ids(&m.feeds[k])[0]).collect();
        assert_eq!(first, [60, 60, 50, 60, 50]);
        assert!(m.arrived(&message(2, 45, "Other.mkv")));
        assert_eq!(ids(&m.feeds[&all[0]]), [60, 50, 45, 40]);
    }

    #[test]
    fn a_video_that_comes_before_the_first_page_waits_for_it() {
        let mut m = listing(&[]);
        let key = FeedKey::Everywhere(String::new());
        let mut f = Feed::new();
        f.waiting = 2;
        m.feeds.insert(key.clone(), f);
        assert!(m.arrived(&message(1, 60, "New.mkv")));
        let f = m.feeds.get_mut(&key).unwrap();
        assert_eq!(ids(f), [] as [i64; 0]);
        f.take(0, true, page(&[60, 50], 0));
        f.take(1, true, page(&[], 0));
        assert_eq!(ids(f), [60, 50]);
    }

    #[test]
    fn what_is_no_new_video_changes_no_list() {
        let key = FeedKey::Everywhere(String::new());
        let mut m = listing(std::slice::from_ref(&key));
        let mut sending = message(1, 70, "Mine.mkv");
        sending["sending_state"] = json!({"@type": "messageSendingStatePending"});
        for v in [Value::Null, json!([]), json!({"id": "x", "content": 5}), json!({"content": {"@type": "messageText"}}), message(3, 70, "Secret.mkv"), message(9, 70, "Unknown.mkv"), message(1, 70, "notes.txt"), sending] {
            assert!(!m.arrived(&v), "{v}");
        }
        assert_eq!(ids(&m.feeds[&key]), [50, 40]);
    }

    #[test]
    fn a_deleted_video_leaves_the_lists() {
        let key = FeedKey::Everywhere(String::new());
        let mut m = listing(std::slice::from_ref(&key));
        let told = |permanent: bool, cache: bool, chat: i64| json!({"chat_id": chat, "message_ids": [50, 7, "x", null], "is_permanent": permanent, "from_cache": cache});
        for v in [told(false, false, 1), told(true, true, 1), told(true, false, 2), Value::Null, json!({"is_permanent": true, "message_ids": 5})] {
            assert!(m.deleted(&v).is_empty(), "{v}");
        }
        assert_eq!(ids(&m.feeds[&key]), [50, 40]);
        assert!(m.deleted(&told(true, false, 1)).contains(&(1, 50)));
        assert_eq!(ids(&m.feeds[&key]), [40]);
        assert!(!m.arrived(&message(1, 50, "Gone.mkv")), "and does not come back");
    }

    #[test]
    fn a_chat_off_the_main_list_is_found_when_wanted() {
        let mut m = listing(&[]);
        m.chats.get_mut(&1).unwrap().order = 5;
        m.order_stale = true;
        assert_eq!(m.chats().iter().map(|c| c.id).collect::<Vec<_>>(), [1]);
        assert_eq!(m.chats_beside(|_| true).iter().map(|c| c.id).collect::<Vec<_>>(), [2], "neither the one on it nor the secret one");
        assert!(m.chats_beside(|id| id == 9).is_empty());
        assert!(m.knows(2) && !m.knows(9));
    }

    #[test]
    fn only_chats_one_can_write_in_are_offered() {
        let mut m = Model::default();
        let mut add = |id: i64, peer: Peer, allows: bool| {
            m.chats.insert(id, Chat { id, order: id, peer, allows, title: id.to_string(), ..Default::default() });
        };
        for (id, p, allows) in [(1, Peer::User(1), true), (2, Peer::User(2), true), (3, Peer::Basic(3), true), (4, Peer::Super(4), false), (5, Peer::Super(5), false), (6, Peer::Super(6), false), (7, Peer::User(777_000), true), (8, Peer::Unknown, true), (9, Peer::User(9), false), (10, Peer::Super(99), true)] {
            add(id, p, allows);
        }
        m.order_stale = true;
        m.people = HashMap::from([(1, true), (2, false), (777_000, true), (9, true)]);
        let seat = |may, channel, public| Seat { may, channel, public, ..Default::default() };
        m.seats = HashMap::from([(Peer::Basic(3), seat(May::Member, false, false)), (Peer::Super(4), seat(May::Member, false, false)), (Peer::Super(5), seat(May::Yes, true, false)), (Peer::Super(6), seat(May::Yes, true, true))]);
        assert_eq!(m.rooms().iter().map(|r| r.chat.id).filter(|i| *i != crate::shelf::saved()).collect::<Vec<_>>(), [5, 3, 1]);
    }

    #[test]
    fn a_cursor_that_stands_still_ends() {
        let mut f = Feed::new();
        for _ in 0..2 {
            f.waiting = 1;
            f.take(0, false, page(&[5], 5));
        }
        assert!(f.cursors[0].done);
        f.waiting = 1;
        f.take(1, false, Err(crate::td::TdError { code: 400, message: "no".into() }));
        assert_eq!(f.error.as_deref(), Some("no"));
        assert_eq!(ids(&f), [5]);
    }

    #[test]
    fn a_strangers_file_name_stays_in_the_folder() {
        let n = |s: &str| safe_name(&Video { file_name: s.into(), title: "T".into(), message: 9, ..Default::default() });
        assert_eq!(n("..\\..\\evil.mkv"), "_.._evil.mkv");
        assert_eq!(n("C:/a?.mp4"), "C__a_.mp4");
        assert_eq!(n("con.mp4"), "video 9.mp4");
        assert_eq!(n("...mkv"), "video 9.mkv");
        assert_eq!(n(""), "T.mp4");
        assert!(n(&"x".repeat(400)).len() < 160);
    }

    /// TDLib's lock is of the other kind there is on a Mac.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_session_tdlib_has_open_is_seen() {
        use std::os::fd::AsRawFd;
        let path = std::env::temp_dir().join(format!("tmplayer-held-{}", std::process::id()));
        let f = std::fs::File::create(&path).unwrap();
        let mut lock: libc::flock = unsafe { std::mem::zeroed() };
        (lock.l_type, lock.l_whence) = (libc::F_WRLCK as _, libc::SEEK_SET as _);
        assert_eq!(unsafe { libc::fcntl(f.as_raw_fd(), libc::F_SETLK, &lock) }, 0);
        let seen = in_use(&path);
        let _ = std::fs::remove_file(&path);
        assert!(seen);
    }

    #[test]
    fn a_session_in_use_is_seen() {
        let path = std::env::temp_dir().join(format!("tmplayer-test-lock-{}", std::process::id()));
        assert!(!in_use(&path));
        let held = std::fs::File::create(&path).unwrap();
        assert!(!in_use(&path));
        held.lock().unwrap();
        assert!(in_use(&path));
        drop(held);
        assert!(!in_use(&path));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_other_apps_cache_folder_is_found() {
        #[cfg(windows)]
        {
            assert_eq!(chosen_root("volume=1\nstorage_root=E\\:\\\\Video\ncache_root=\n"), Some(PathBuf::from("E:\\Video")));
            assert_eq!(chosen_root("cache_root=D\\:\\\\C\nstorage_root=E\\:\\\\V"), Some(PathBuf::from("D:\\C")));
        }
        #[cfg(unix)]
        {
            assert_eq!(chosen_root("volume=1\nstorage_root=/Volumes/My\\ Disk\ncache_root=\n"), Some(PathBuf::from("/Volumes/My Disk")));
            assert_eq!(chosen_root("cache_root=/c\nstorage_root=/v"), Some(PathBuf::from("/c")));
        }
        assert_eq!(chosen_root("storage_root=\n"), None);
        assert_eq!(chosen_root("storage_root=somewhere"), None);
    }

    #[test]
    fn saving_never_replaces_a_file() {
        let dir = std::env::temp_dir().join(format!("tmplayer-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let from = dir.join("source");
        std::fs::write(&from, b"abc").unwrap();
        let v = Video { file_name: "a.mp4".into(), ..Default::default() };
        assert_eq!(save(&from, &dir, &v).unwrap(), dir.join("a.mp4"));
        assert_eq!(save(&from, &dir, &v).unwrap(), dir.join("a (2).mp4"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

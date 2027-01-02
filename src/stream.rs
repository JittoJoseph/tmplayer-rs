//! Plays a Telegram video while it downloads.
//!
//! mpv reads through callbacks. TDLib fills the file from whatever byte it is pointed at, one
//! stretch at a time, and says how far it got. [`Hub`] remembers every stretch seen, so a jump to
//! the index at the end of a file and back costs nothing twice, and [`Stream`] points TDLib at the
//! next gap, a bounded distance ahead: a paused or abandoned video does not pull in its whole file.
//!
//! The pictures over the seek bar read the same file somewhere else. TDLib writes at one place
//! only, so they get what is on disk, and borrow the download for a moment when playback has
//! enough in reserve. A reader that runs dry takes it back at once.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::fs::File;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use serde_json::{json, Value};

use crate::mpv::StreamInfo;
use crate::td::{int, Td};

const MB: u64 = 1024 * 1024;
/// How much playing time is kept ahead on disk, within [`AHEAD_MIN`] and [`AHEAD_MAX`].
const AHEAD_SECONDS: u64 = 180;
const AHEAD_MIN: u64 = 48 * MB;
const AHEAD_MAX: u64 = 512 * MB;
/// For a video sent as a file, whose length Telegram does not know.
const AHEAD_UNKNOWN: u64 = 96 * MB;
/// A read this close behind the download waits for it instead of asking for a new one.
const NEAR: u64 = MB;
/// A request that got nothing is repeated after this long.
const ASK_AGAIN: Duration = Duration::from_secs(4);
const PRIORITY: i32 = 32;
/// When nothing at all came for this long, the connections to Telegram are opened anew: TDLib can
/// wait on one that quietly died, and calls that downloading.
const SILENT: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 8000 });
/// But not again this soon: on a slow account it would throw away what is on its way.
const REOPEN_AGAIN: Duration = Duration::from_secs(300);
/// What a look elsewhere asks for at a time: about one keyframe of a large video.
const LOOK: u64 = 2 * MB;
/// The longest it may keep the download.
const LENT: Duration = Duration::from_secs(6);
/// The share of the distance ahead that playback must have on disk for that: eleven seconds.
const RESERVE: u64 = 16;

/// The stretches of a file that are on disk, in order and never touching.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ranges(Vec<(u64, u64)>);

impl Ranges {
    pub fn add(&mut self, start: u64, end: u64) {
        if end <= start {
            return;
        }
        let (mut start, mut end) = (start, end);
        self.0.retain(|&(s, e)| {
            let apart = e < start || s > end;
            if !apart {
                start = start.min(s);
                end = end.max(e);
            }
            apart
        });
        let at = self.0.partition_point(|r| r.0 < start);
        self.0.insert(at, (start, end));
    }

    /// Where the stretch that holds `at` ends, or `at` itself when it is not on disk.
    pub fn end_from(&self, at: u64) -> u64 {
        self.0.iter().find(|&&(s, e)| s <= at && at < e).map_or(at, |r| r.1)
    }
}

#[derive(Clone, Debug, Default)]
pub struct FileState {
    pub size: u64,
    pub path: String,
    pub complete: bool,
    pub active: bool,
    /// Where TDLib is writing now: the stretch `[offset, offset + prefix)` is done.
    pub offset: u64,
    pub prefix: u64,
    pub downloaded: u64,
    pub ranges: Ranges,
    /// Why the last request for this file failed, cleared by the next good news.
    pub error: Option<String>,
}

impl FileState {
    fn absorb(&mut self, file: &Value) {
        let local = &file["local"];
        let size = int(&file["size"]).max(0) as u64;
        self.size = if size > 0 { size } else { int(&file["expected_size"]).max(0) as u64 };
        let path = local["path"].as_str().unwrap_or("");
        self.complete = local["is_downloading_completed"] == true;
        self.active = local["is_downloading_active"] == true;
        self.offset = int(&local["download_offset"]).max(0) as u64;
        self.prefix = int(&local["downloaded_prefix_size"]).max(0) as u64;
        self.downloaded = int(&local["downloaded_size"]).max(0) as u64;
        // A file deleted or started over keeps nothing of what was known. One that was finished
        // is only moved to its final place.
        if path.is_empty() || (path != self.path && !self.path.is_empty() && !self.complete) {
            self.ranges = Ranges::default();
        }
        self.path = path.to_string();
        if self.complete {
            self.ranges.add(0, self.size);
        } else if !path.is_empty() {
            self.ranges.add(self.offset, self.offset + self.prefix);
        }
        if self.active || self.complete {
            self.error = None;
        }
    }
}

/// What streaming asks of Telegram; the tests answer in its place.
pub trait Source: Send + Sync {
    fn download(&self, file: i32, offset: u64, limit: u64, failed: Box<dyn FnOnce(String) + Send>);
    /// How many bytes from `offset` are already on disk. Waits for the answer.
    fn on_disk(&self, file: i32, offset: u64) -> u64;
    /// Opens the connections anew and lets go of a download that brings nothing.
    fn reopen(&self, _file: i32) {}
}

impl Source for Td {
    fn download(&self, file: i32, offset: u64, limit: u64, failed: Box<dyn FnOnce(String) + Send>) {
        let request = json!({"@type": "downloadFile", "file_id": file, "priority": PRIORITY, "offset": offset, "limit": limit, "synchronous": log::log_enabled!(log::Level::Debug)});
        let asked = Instant::now();
        self.then(request, move |a| {
            if let Err(e) = a {
                log::debug!("file {file} from {} MB ended after {:.1} s: {} {}", offset >> 20, asked.elapsed().as_secs_f32(), e.code, e.message);
                // Told later, it is how a whole download ended, which asking again takes care of.
                if asked.elapsed() < Duration::from_secs(1) {
                    failed(e.message);
                }
            }
        });
    }

    fn on_disk(&self, file: i32, offset: u64) -> u64 {
        let request = json!({"@type": "getFileDownloadedPrefixSize", "file_id": file, "offset": offset});
        self.call(request, Duration::from_secs(3)).map_or(0, |v| int(&v["size"]).max(0) as u64)
    }

    fn reopen(&self, file: i32) {
        // Told of a network, TDLib drops every connection it has, also when it is the same one.
        self.send(json!({"@type": "setNetworkType", "type": {"@type": "networkTypeOther"}}));
        self.send(json!({"@type": "cancelDownloadFile", "file_id": file, "only_if_pending": false}));
    }
}

/// The state of every file something here is interested in.
#[derive(Default)]
pub struct Hub {
    files: Mutex<HashMap<i32, FileState>>,
    news: Condvar,
    /// Counts the news, so a reader that looked just before some arrived does not sleep on it.
    count: AtomicU64,
    source: Mutex<Option<Arc<dyn Source>>>,
    /// The only file streaming may ask for. Locked while it asks.
    playing: Mutex<Option<i32>>,
    /// When the connections were last opened anew for a video.
    reopened: Mutex<Option<Instant>>,
    /// Since when the video that plays waits without a single new byte.
    dry: Mutex<Option<Instant>>,
    /// The video that plays: its file, where it is read, and how far ahead it is kept.
    reading: Mutex<Option<(i32, u64, u64)>>,
    /// Until when its download is lent to a look elsewhere.
    lent: Mutex<Option<Instant>>,
    /// Counts the places looked at, so a read for one that nobody wants any more gives up.
    look: AtomicU64,
    /// Whether the last of them was looked at for long enough to fetch something for it.
    earnest: AtomicBool,
    /// Whether a read for a look was turned away, so what it shows may be of somewhere else.
    missed: AtomicBool,
}

impl Hub {
    pub fn connect(&self, source: Arc<dyn Source>) {
        *self.source.lock() = Some(source);
    }

    fn source(&self) -> Option<Arc<dyn Source>> {
        self.source.lock().clone()
    }

    /// From now on this is the video that plays.
    pub fn start(&self, id: i32) {
        *self.playing.lock() = Some(id);
    }

    /// Nothing is asked for any more once this returns. mpv reads on for a moment after it was
    /// told to stop, and a look may end later still: each would bring back a download that was just
    /// cancelled, and TDLib lets the next video wait behind it.
    pub fn stop(&self) {
        *self.playing.lock() = None;
        *self.dry.lock() = None;
        *self.reading.lock() = None;
        *self.lent.lock() = None;
    }

    /// Whether what plays comes from Telegram.
    pub fn streams(&self) -> bool {
        self.playing.lock().is_some()
    }

    /// How long the video that plays has waited without a single new byte.
    pub fn silence(&self) -> Duration {
        self.dry.lock().map_or(Duration::ZERO, |t| t.elapsed())
    }

    /// Returns whether it was time to.
    fn reopen(&self, source: &Arc<dyn Source>, id: i32) -> bool {
        let playing = self.playing.lock();
        let mut last = self.reopened.lock();
        if *playing != Some(id) || last.is_some_and(|t| t.elapsed() < REOPEN_AGAIN) {
            return false;
        }
        *last = Some(Instant::now());
        log::info!("nothing comes from Telegram: its connections are opened anew");
        source.reopen(id);
        true
    }

    fn fetch(self: &Arc<Self>, source: &Arc<dyn Source>, id: i32, from: u64, limit: u64) {
        let playing = self.playing.lock();
        if *playing != Some(id) {
            log::debug!("nothing more is asked for file {id}: it is closed");
            return;
        }
        let hub = self.clone();
        source.download(id, from, limit, Box::new(move |e| hub.fail(id, e)));
    }

    /// Takes a TDLib `file` object, from an update or inside an answer.
    pub fn absorb(&self, file: &Value) {
        let Some(id) = file["id"].as_i64() else { return };
        let mut files = self.files.lock();
        files.entry(id as i32).or_default().absorb(file);
        self.tell();
    }

    pub fn get(&self, id: i32) -> Option<FileState> {
        self.files.lock().get(&id).cloned()
    }

    pub fn fail(&self, id: i32, message: String) {
        let mut files = self.files.lock();
        files.entry(id).or_default().error = Some(message);
        self.tell();
    }

    /// Called with the files locked.
    fn tell(&self) {
        self.count.fetch_add(1, Ordering::Release);
        self.news.notify_all();
    }

    /// Another place is to be looked at: reads for the last one end.
    pub fn look(&self) {
        self.earnest.store(false, Ordering::Release);
        self.look.fetch_add(1, Ordering::AcqRel);
        let _files = self.files.lock();
        self.tell();
    }

    /// Whether a read for a look came back empty since this was last asked.
    pub fn missed(&self) -> bool {
        self.missed.swap(false, Ordering::AcqRel)
    }

    pub fn look_in_earnest(&self) {
        self.earnest.store(true, Ordering::Release);
        let _files = self.files.lock();
        self.tell();
    }

    /// Whether playback can do without the download for a moment.
    fn spare(&self, id: i32, state: &FileState) -> bool {
        let Some((_, pos, ahead)) = self.reading.lock().filter(|r| r.0 == id) else { return true };
        let end = state.ranges.end_from(pos);
        end >= state.size || end - pos >= ahead / RESERVE
    }

    fn is_lent(&self) -> bool {
        self.lent.lock().is_some_and(|until| until > Instant::now())
    }

    /// The look is over: the download goes back to where playback needs it.
    pub fn give_back(self: &Arc<Self>, id: i32) {
        if self.lent.lock().take().is_none() {
            return;
        }
        let Some((_, pos, ahead)) = self.reading.lock().filter(|r| r.0 == id) else { return };
        let (Some(state), Some(source)) = (self.get(id), self.source()) else { return };
        let end = state.ranges.end_from(pos);
        if !state.complete && end < state.size && end - pos < ahead {
            self.fetch(&source, id, end, ahead.min(state.size - end));
        }
    }

    pub fn forget(&self) {
        self.files.lock().clear();
        *self.source.lock() = None;
        self.news.notify_all();
    }
}

pub struct Stream {
    hub: Arc<Hub>,
    source: Arc<dyn Source>,
    id: i32,
    size: u64,
    ahead: u64,
    cancelled: AtomicBool,
    /// It looks elsewhere in a video that plays, and must not get in its way.
    aside: bool,
    at: Mutex<Cursor>,
}

#[derive(Default)]
struct Cursor {
    pos: u64,
    file: Option<(String, File)>,
    asked: Option<(u64, Instant)>,
    looked: Option<(u64, Instant)>,
    failures: u32,
    /// A file TDLib counts on that is not there: emptied by hand, or by the other app.
    gone: Option<String>,
}

impl Stream {
    pub fn open(hub: &Arc<Hub>, id: i32, seconds: u64, aside: bool) -> Option<Stream> {
        let size = hub.get(id)?.size;
        let source = hub.source()?;
        if size == 0 {
            return None;
        }
        let ahead = match seconds {
            0 => AHEAD_UNKNOWN,
            s => (size / s).saturating_mul(AHEAD_SECONDS).clamp(AHEAD_MIN, AHEAD_MAX),
        };
        if !aside {
            *hub.reading.lock() = Some((id, 0, ahead));
            *hub.lent.lock() = None;
        }
        Some(Stream { hub: hub.clone(), source, id, size, ahead, cancelled: AtomicBool::new(false), aside, at: Default::default() })
    }

    pub fn seek(&self, to: i64) -> i64 {
        if to < 0 || to as u64 > self.size {
            return -1;
        }
        self.at.lock().pos = to as u64;
        to
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        // Under the lock, so a reader between its check and its wait still hears it.
        let _files = self.hub.files.lock();
        self.hub.news.notify_all();
    }

    /// Fills `buf` from the current place: bytes read, 0 at the end, -1 when it cannot go on.
    pub fn read(&self, buf: &mut [u8]) -> i64 {
        let mut at = self.at.lock();
        if at.pos >= self.size || buf.is_empty() {
            return 0;
        }
        let look = self.hub.look.load(Ordering::Acquire);
        let mut since = None;
        let mut dry: Option<(u64, Instant)> = None;
        loop {
            if self.cancelled.load(Ordering::Acquire) || self.aside && look != self.hub.look.load(Ordering::Acquire) {
                self.hub.missed.fetch_or(self.aside, Ordering::AcqRel);
                return -1;
            }
            let seen = self.hub.count.load(Ordering::Acquire);
            let Some(state) = self.hub.get(self.id) else { return -1 };
            let end = state.ranges.end_from(at.pos).min(self.size);
            if end > at.pos {
                match self.read_disk(&mut at, &state, end, buf) {
                    Ok(n) if n > 0 => {
                        at.failures = 0;
                        at.pos += n as u64;
                        let pos = at.pos;
                        if !self.aside && *self.hub.playing.lock() == Some(self.id) {
                            *self.hub.dry.lock() = None;
                            *self.hub.reading.lock() = Some((self.id, pos, self.ahead));
                            self.look_ahead(&mut at, &state, pos, end);
                        }
                        return n as i64;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        if at.gone.as_ref() != Some(&state.path) {
                            log::warn!("a file with {} MB of this video is gone: fetching it again", state.ranges.end_from(0) >> 20);
                            at.gone = Some(state.path.clone());
                        }
                        at.failures += 1;
                        if at.failures > 40 {
                            return -1;
                        }
                        if let Some(f) = self.hub.files.lock().get_mut(&self.id) {
                            f.ranges = Ranges::default();
                        }
                        // Asked for it, TDLib sees for itself and starts over.
                        if at.asked.is_none_or(|(_, t)| t.elapsed() > ASK_AGAIN) {
                            let pos = at.pos;
                            self.ask(&mut at, pos);
                        }
                        self.pause(Some(self.hub.count.load(Ordering::Acquire)), Duration::from_millis(250));
                        continue;
                    }
                    // The disk has less than TDLib said, or the file was moved as it finished.
                    _ => {
                        at.file = None;
                        at.failures += 1;
                        if at.failures > 20 {
                            return -1;
                        }
                        self.pause(None, Duration::from_millis(50));
                        continue;
                    }
                }
            }
            // Bytes from an earlier session are on disk without an update ever naming them.
            let pos = at.pos;
            if at.looked.is_none_or(|(p, t)| p != pos || t.elapsed() > Duration::from_secs(2)) && !state.path.is_empty() && at.gone.as_ref() != Some(&state.path) {
                at.looked = Some((pos, Instant::now()));
                let n = self.source.on_disk(self.id, pos);
                if n > 0 {
                    if let Some(f) = self.hub.files.lock().get_mut(&self.id) {
                        f.ranges.add(pos, pos + n);
                    }
                    continue;
                }
            }
            if self.aside {
                if !self.borrow(&state, pos, &mut since) {
                    self.hub.missed.store(true, Ordering::Release);
                    return -1;
                }
                self.pause(Some(seen), Duration::from_millis(100));
                continue;
            }
            if state.error.is_some() && at.asked.is_some_and(|(p, t)| p == pos && t.elapsed() < ASK_AGAIN) {
                at.failures += 1;
                if at.failures > 5 {
                    return -1;
                }
                self.pause(None, Duration::from_secs(1));
                at.asked = None;
            }
            if dry.is_none_or(|(had, _)| had != state.downloaded) {
                dry = Some((state.downloaded, Instant::now()));
                if *self.hub.playing.lock() == Some(self.id) {
                    *self.hub.dry.lock() = Some(Instant::now());
                }
            }
            if dry.is_some_and(|(_, t)| t.elapsed() > SILENT) && self.hub.reopen(&self.source, self.id) {
                at.asked = None;
            }
            self.want(&mut at, &state, pos);
            self.pause(Some(seen), Duration::from_millis(400));
        }
    }

    /// Waits for news of any file since `seen`, or for `longest`.
    fn pause(&self, seen: Option<u64>, longest: Duration) {
        let mut files = self.hub.files.lock();
        if seen.is_some_and(|n| n != self.hub.count.load(Ordering::Acquire)) {
            return;
        }
        if !self.cancelled.load(Ordering::Acquire) {
            self.hub.news.wait_for(&mut files, longest);
        }
    }

    fn read_disk(&self, at: &mut Cursor, state: &FileState, end: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        if at.file.as_ref().is_none_or(|(p, _)| *p != state.path) {
            at.file = Some((state.path.clone(), File::open(&state.path)?));
        }
        let n = buf.len().min((end - at.pos) as usize);
        crate::os::read_at(&at.file.as_ref().expect("just opened").1, &mut buf[..n], at.pos)
    }

    /// Has the download come to `pos` for a look, if playback can spare it. Returns whether to
    /// go on waiting.
    fn borrow(&self, state: &FileState, pos: u64, since: &mut Option<Instant>) -> bool {
        // A pointer on its way along the bar fetches nothing.
        if !self.hub.earnest.load(Ordering::Acquire) {
            return true;
        }
        let Some(begun) = *since else {
            if !self.hub.spare(self.id, state) {
                log::debug!("no look at {} MB: playback needs the download", pos >> 20);
                return false;
            }
            log::debug!("a look at {} MB", pos >> 20);
            *since = Some(Instant::now());
            *self.hub.lent.lock() = Some(Instant::now() + LENT);
            let coming = state.active && state.offset <= pos && pos <= state.offset + state.prefix + NEAR;
            if !coming {
                self.hub.fetch(&self.source, self.id, pos, LOOK.min(self.size - pos));
            }
            return true;
        };
        let refused = state.error.is_some() && begun.elapsed() > Duration::from_millis(300);
        // Not lent any more: playback took it back, or it was long enough.
        let on = !refused && self.hub.is_lent();
        if !on {
            log::debug!("the look at {} MB ends after {} ms: {:?}", pos >> 20, begun.elapsed().as_millis(), state.error);
        }
        on
    }

    /// Points TDLib at `pos`, unless it is about to get there by itself.
    fn want(&self, at: &mut Cursor, state: &FileState, pos: u64) {
        let front = state.offset + state.prefix;
        let coming = state.active && state.offset <= pos && pos <= front + NEAR;
        let waiting = at.asked.is_some_and(|(p, t)| p == pos && t.elapsed() < ASK_AGAIN);
        if state.complete || coming || waiting && !self.hub.is_lent() {
            return;
        }
        // Running dry goes before any look elsewhere.
        *self.hub.lent.lock() = None;
        self.ask(at, pos);
    }

    /// With less than half the distance ahead left, asks for the next stretch.
    fn look_ahead(&self, at: &mut Cursor, state: &FileState, pos: u64, end: u64) {
        if state.complete || end >= self.size || end - pos >= self.ahead / 2 || self.hub.is_lent() {
            return;
        }
        let front = state.offset + state.prefix;
        let coming = state.active && state.offset <= end && end <= front + NEAR;
        let waiting = at.asked.is_some_and(|(p, t)| p <= end && end <= p + self.ahead && t.elapsed() < ASK_AGAIN);
        if !coming && !waiting {
            self.ask(at, end);
        }
    }

    fn ask(&self, at: &mut Cursor, from: u64) {
        at.asked = Some((from, Instant::now()));
        log::debug!("ask from {} MB for {} MB, reading at {} MB", from >> 20, self.ahead >> 20, at.pos >> 20);
        self.hub.fetch(&self.source, self.id, from, self.ahead.min(self.size - from));
    }
}

/// The address mpv opens a video by.
pub fn url(id: i32, seconds: i64) -> String {
    format!("tg://{id}/{}", seconds.max(0))
}

unsafe extern "C" fn cb_read(s: *mut c_void, buf: *mut c_char, n: u64) -> i64 {
    unsafe { (*(s as *const Stream)).read(std::slice::from_raw_parts_mut(buf as *mut u8, n as usize)) }
}
unsafe extern "C" fn cb_seek(s: *mut c_void, to: i64) -> i64 {
    unsafe { (*(s as *const Stream)).seek(to) }
}
unsafe extern "C" fn cb_size(s: *mut c_void) -> i64 {
    unsafe { (*(s as *const Stream)).size as i64 }
}
unsafe extern "C" fn cb_cancel(s: *mut c_void) {
    unsafe { (*(s as *const Stream)).cancel() }
}
unsafe extern "C" fn cb_close(s: *mut c_void) {
    drop(unsafe { Box::from_raw(s as *mut Stream) })
}

/// mpv's way in. `user` is the [`Hub`], alive for as long as the player is.
pub unsafe extern "C" fn cb_open(user: *mut c_void, uri: *mut c_char, info: *mut StreamInfo) -> c_int {
    unsafe { open(user, uri, info, false) }
}

/// The same for a look elsewhere in it.
pub unsafe extern "C" fn cb_open_aside(user: *mut c_void, uri: *mut c_char, info: *mut StreamInfo) -> c_int {
    unsafe { open(user, uri, info, true) }
}

unsafe fn open(user: *mut c_void, uri: *mut c_char, info: *mut StreamInfo, aside: bool) -> c_int {
    const LOADING_FAILED: c_int = -13;
    let hub = unsafe {
        Arc::increment_strong_count(user as *const Hub);
        Arc::from_raw(user as *const Hub)
    };
    let uri = unsafe { CStr::from_ptr(uri) }.to_string_lossy().into_owned();
    let mut parts = uri.trim_start_matches("tg://").split('/');
    let id = parts.next().and_then(|p| p.parse().ok());
    let seconds = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    match id.and_then(|id| Stream::open(&hub, id, seconds, aside)) {
        Some(stream) => {
            let info = unsafe { &mut *info };
            info.cookie = Box::into_raw(Box::new(stream)) as *mut c_void;
            info.read = Some(cb_read);
            info.seek = Some(cb_seek);
            info.size = Some(cb_size);
            info.close = Some(cb_close);
            info.cancel = Some(cb_cancel);
            0
        }
        None => LOADING_FAILED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};
    use std::path::PathBuf;
    use std::sync::Weak;

    fn byte(i: u64) -> u8 {
        (i * 31 % 251) as u8
    }

    /// A Telegram that downloads in steps, on its own thread, into a real file.
    struct Fake {
        /// Weak, because the hub holds this: otherwise neither goes, and the file stays for good.
        hub: Weak<Hub>,
        path: PathBuf,
        size: u64,
        asks: Mutex<Vec<(u64, u64)>>,
        job: Arc<Mutex<u64>>,
        refuse: bool,
        /// It says that it downloads, and sends nothing.
        silent: AtomicBool,
    }

    impl Fake {
        fn new(name: &str, size: u64, refuse: bool) -> (Arc<Hub>, Arc<Fake>) {
            let path = std::env::temp_dir().join(format!("tmplayer-test-{}-{name}", std::process::id()));
            File::create(&path).unwrap().set_len(size).unwrap();
            let hub = Arc::new(Hub::default());
            let fake = Arc::new(Fake { hub: Arc::downgrade(&hub), path, size, asks: Default::default(), job: Default::default(), refuse, silent: Default::default() });
            hub.connect(fake.clone());
            hub.absorb(&fake.file(0, 0, false));
            hub.start(7);
            (hub, fake)
        }

        fn file(&self, offset: u64, prefix: u64, active: bool) -> Value {
            json!({"id": 7, "size": self.size, "local": {"path": self.path.to_string_lossy(), "download_offset": offset,
                "downloaded_prefix_size": prefix, "is_downloading_active": active, "is_downloading_completed": false}})
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            // With the job locked, so a download that is only starting does not bring it back.
            let mut job = self.job.lock();
            *job += 1;
            let _ = std::fs::remove_file(&self.path);
        }
    }

    impl Source for Fake {
        fn download(&self, _: i32, offset: u64, limit: u64, failed: Box<dyn FnOnce(String) + Send>) {
            self.asks.lock().push((offset, limit));
            if self.refuse {
                return failed("FILE_REFERENCE_EXPIRED".into());
            }
            if self.silent.load(Ordering::Acquire) {
                if let Some(hub) = self.hub.upgrade() {
                    hub.absorb(&self.file(offset, 0, true));
                }
                return;
            }
            let mine = {
                let mut j = self.job.lock();
                *j += 1;
                *j
            };
            let (hub, job, path) = (self.hub.clone(), self.job.clone(), self.path.clone());
            let updates: Vec<Value> = (1..=8).map(|i| self.file(offset, limit * i / 8, i < 8)).collect();
            std::thread::spawn(move || {
                let mut f = {
                    let now = job.lock();
                    if *now != mine {
                        return;
                    }
                    File::options().write(true).create(true).truncate(false).open(path).unwrap()
                };
                for (i, update) in updates.iter().enumerate() {
                    std::thread::sleep(Duration::from_millis(3));
                    if *job.lock() != mine {
                        return;
                    }
                    let (a, b) = (offset + limit * i as u64 / 8, offset + limit * (i as u64 + 1) / 8);
                    f.seek(SeekFrom::Start(a)).unwrap();
                    f.write_all(&(a..b).map(byte).collect::<Vec<_>>()).unwrap();
                    let Some(hub) = hub.upgrade() else { return };
                    hub.absorb(update);
                }
            });
        }
        fn on_disk(&self, _: i32, _: u64) -> u64 {
            // TDLib goes by what it wrote down, also when the file is gone.
            if self.path.exists() { 0 } else { 1000 }
        }
        fn reopen(&self, _: i32) {
            self.silent.store(false, Ordering::Release);
            if let Some(hub) = self.hub.upgrade() {
                hub.absorb(&self.file(0, 0, false));
            }
        }
    }

    fn read_exactly(s: &Stream, n: usize) -> Vec<u8> {
        let mut out = vec![];
        let mut buf = vec![0; 64 * 1024];
        while out.len() < n {
            let want = buf.len().min(n - out.len());
            let got = s.read(&mut buf[..want]);
            assert!(got > 0, "read gave {got} at {}", out.len());
            out.extend_from_slice(&buf[..got as usize]);
        }
        out
    }

    #[test]
    fn stretches_join_and_stay_in_order() {
        let mut r = Ranges::default();
        r.add(100, 200);
        r.add(0, 50);
        r.add(300, 300);
        assert_eq!(r.0, [(0, 50), (100, 200)]);
        r.add(50, 100);
        assert_eq!(r.0, [(0, 200)]);
        assert_eq!((r.end_from(10), r.end_from(200), r.end_from(999)), (200, 200, 999));
    }

    #[test]
    fn reads_from_the_start_the_end_and_back() {
        let size = 3 * MB;
        let (hub, fake) = Fake::new("seek", size, false);
        let s = Stream::open(&hub, 7, 60, false).unwrap();
        assert_eq!(read_exactly(&s, 1000), (0..1000).map(byte).collect::<Vec<_>>());
        assert_eq!(s.seek((size - 500) as i64), (size - 500) as i64);
        assert_eq!(read_exactly(&s, 500), (size - 500..size).map(byte).collect::<Vec<_>>());
        assert_eq!(s.read(&mut [0; 10]), 0, "the end is the end");
        s.seek(1000);
        let rest = read_exactly(&s, (size - 1000) as usize);
        assert!(rest.iter().zip(1000..size).all(|(a, i)| *a == byte(i)));
        assert!(fake.asks.lock().len() < 12, "asked {} times", fake.asks.lock().len());
    }

    #[test]
    fn a_file_someone_else_deleted_is_fetched_again() {
        let (hub, fake) = Fake::new("gone", MB, false);
        std::fs::remove_file(&fake.path).unwrap();
        hub.absorb(&fake.file(0, MB / 2, false));
        let s = Stream::open(&hub, 7, 60, false).unwrap();
        let got = read_exactly(&s, MB as usize);
        assert!(got.iter().zip(0..).all(|(a, i)| *a == byte(i)));
        assert!(fake.asks.lock().len() < 4, "asked {} times", fake.asks.lock().len());
    }

    #[test]
    fn only_a_bounded_stretch_is_asked_for() {
        let (hub, fake) = Fake::new("ahead", 200 * MB, true);
        let s = Stream::open(&hub, 7, 7200, false).unwrap();
        std::thread::scope(|t| {
            t.spawn(|| s.read(&mut [0; 16]));
            let begun = Instant::now();
            while fake.asks.lock().is_empty() && begun.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(5));
            }
            s.cancel();
        });
        assert_eq!(fake.asks.lock()[0], (0, AHEAD_MIN));
    }

    #[test]
    fn a_waiting_read_can_be_cancelled() {
        let (hub, _fake) = Fake::new("cancel", 10 * MB, true);
        let s = Stream::open(&hub, 7, 60, false).unwrap();
        let begun = Instant::now();
        std::thread::scope(|t| {
            let r = t.spawn(|| s.read(&mut [0; 16]));
            std::thread::sleep(Duration::from_millis(30));
            s.cancel();
            assert_eq!(r.join().unwrap(), -1);
        });
        assert!(begun.elapsed() < Duration::from_millis(1500), "took {:?}", begun.elapsed());
    }

    #[test]
    fn a_closed_video_asks_for_nothing_more() {
        let (hub, fake) = Fake::new("closed", 200 * MB, true);
        let s = Stream::open(&hub, 7, 7200, false).unwrap();
        hub.stop();
        hub.start(8);
        // mpv has not heard yet that it is over, and reads on.
        std::thread::scope(|t| {
            let r = t.spawn(|| s.read(&mut [0; 16]));
            std::thread::sleep(Duration::from_millis(600));
            s.cancel();
            assert_eq!(r.join().unwrap(), -1);
        });
        // A look that ends only now gives the download back.
        *hub.reading.lock() = Some((7, 0, AHEAD_MIN));
        *hub.lent.lock() = Some(Instant::now() + LENT);
        hub.give_back(7);
        assert_eq!(*fake.asks.lock(), [], "the next video would wait behind these");
        hub.start(7);
        *hub.lent.lock() = Some(Instant::now() + LENT);
        hub.give_back(7);
        assert_eq!(*fake.asks.lock(), [(0, AHEAD_MIN)], "opened again, it may");
    }

    #[test]
    fn a_connection_that_went_quiet_is_opened_anew() {
        let (hub, fake) = Fake::new("quiet", MB, false);
        fake.silent.store(true, Ordering::Release);
        let s = Stream::open(&hub, 7, 60, false).unwrap();
        assert_eq!(read_exactly(&s, 1000), (0..1000).map(byte).collect::<Vec<_>>());
        assert_eq!(fake.asks.lock().len(), 2, "once into the silence, and once after it");
        assert!(!hub.reopen(&(fake.clone() as Arc<dyn Source>), 7), "not again so soon");
    }

    #[test]
    fn it_is_known_how_long_nothing_came() {
        let (hub, fake) = Fake::new("dry", MB, false);
        fake.silent.store(true, Ordering::Release);
        *hub.reopened.lock() = Some(Instant::now());
        let s = Stream::open(&hub, 7, 60, false).unwrap();
        std::thread::scope(|t| {
            let read = t.spawn(|| read_exactly(&s, 1000).len());
            std::thread::sleep(Duration::from_millis(700));
            assert!(hub.silence() > Duration::from_millis(400), "{:?}", hub.silence());
            fake.reopen(7);
            assert_eq!(read.join().unwrap(), 1000);
        });
        assert_eq!(hub.silence(), Duration::ZERO);
    }

    #[test]
    fn garbage_from_outside_is_survived() {
        let hub = Arc::new(Hub::default());
        for v in [json!(null), json!({}), json!({"id": "x"}), json!({"id": 1, "size": -5, "local": 3}), json!({"id": 1, "local": {"path": 9, "download_offset": "z"}})] {
            hub.absorb(&v);
        }
        assert!(Stream::open(&hub, 1, 60, false).is_none());
        assert!(Stream::open(&hub, 2, 60, false).is_none());
    }

    #[test]
    fn a_deleted_file_forgets_what_was_on_disk() {
        let (hub, fake) = Fake::new("deleted", MB, false);
        hub.absorb(&fake.file(0, 1000, true));
        assert_eq!(hub.get(7).unwrap().ranges.end_from(0), 1000);
        hub.absorb(&json!({"id": 7, "size": MB, "local": {"path": ""}}));
        assert_eq!(hub.get(7).unwrap().ranges.end_from(0), 0);
    }

    #[test]
    fn a_look_elsewhere_borrows_the_download_and_gives_it_back() {
        // Not much beyond the reserve: Windows fills what is skipped with zeros, which takes
        // longer than a look may when the disk is busy.
        let far = AHEAD_MIN + 16 * MB;
        let (hub, fake) = Fake::new("aside", 200 * MB, false);
        let main = Stream::open(&hub, 7, 7200, false).unwrap();
        read_exactly(&main, 1000);
        let aside = Stream::open(&hub, 7, 7200, true).unwrap();
        hub.look();
        aside.seek(far as i64);
        // Nothing is fetched for a place the pointer only passed.
        std::thread::scope(|t| {
            let r = t.spawn(|| aside.read(&mut [0; 16]));
            std::thread::sleep(Duration::from_millis(30));
            assert!(fake.asks.lock().iter().all(|a| a.0 < far));
            // Again and again: on a busy PC the read may only begin after the first.
            while !r.is_finished() {
                hub.look();
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(r.join().unwrap(), -1, "and the next place ends the wait for it");
        });
        // With enough in reserve it is, and after that the download goes on where it was.
        let from = Instant::now();
        while hub.get(7).unwrap().ranges.end_from(0) < AHEAD_MIN && from.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(5));
        }
        hub.look_in_earnest();
        // A busy disk can take longer than a look may. The app looks again then, and so does this.
        while aside.read(&mut [0; 16]) < 0 && from.elapsed() < Duration::from_secs(30) {}
        aside.seek(far as i64);
        assert_eq!(read_exactly(&aside, 1000), (far..far + 1000).map(byte).collect::<Vec<_>>());
        assert!(fake.asks.lock().contains(&(far, LOOK)));
        main.seek((AHEAD_MIN * 3 / 4) as i64);
        read_exactly(&main, 1000);
        let asked = fake.asks.lock().len();
        hub.give_back(7);
        assert_eq!(fake.asks.lock()[asked], (AHEAD_MIN, AHEAD_MIN));
        hub.give_back(7);
        assert_eq!(fake.asks.lock().len(), asked + 1, "only once");
    }

    #[test]
    fn a_look_elsewhere_never_starves_playback() {
        let (hub, fake) = Fake::new("dry", 200 * MB, true);
        let _main = Stream::open(&hub, 7, 7200, false).unwrap();
        let aside = Stream::open(&hub, 7, 7200, true).unwrap();
        hub.look();
        hub.look_in_earnest();
        aside.seek((150 * MB) as i64);
        assert_eq!(aside.read(&mut [0; 16]), -1, "nothing is in reserve");
        assert!(fake.asks.lock().is_empty());
    }
}

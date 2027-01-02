//! Updates from GitHub: looked for and fetched in the background, put in place when the app starts
//! or when the viewer says so.
//!
//! A release has a list of its files with their hashes, signed with a key that is not on GitHub's
//! pages. Nothing is fetched, kept or put in place that the list does not name. Both systems let a
//! running program be renamed, so no helper and no installer is needed: what is there moves to
//! `old`, and back again when the new version does not get as far as its window.
//!
//! What a release is made of, and how it goes in, is [`files`] on Windows and [`bundle`] on macOS.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;
use aws_lc_rs::digest::{Context, SHA256};
use aws_lc_rs::signature::{UnparsedPublicKey, ED25519};
use serde::Deserialize;

use crate::web::{Answer, Web};

#[cfg(target_os = "macos")]
mod bundle;
#[cfg(windows)]
mod files;
#[cfg(target_os = "macos")]
use bundle::{prepare, sensible, LIST};
#[cfg(windows)]
use files::{prepare, sensible, LIST};

/// Said of a copy that did not come from a release.
const NOT_INSTALLED: &str = "A build of your own, which does not update itself.";
const RELEASES: &str = "https://github.com/JittoJoseph/tmplayer-rs/releases";
const KEY: &str = include_str!("../assets/update.pub");
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Between two looks, and after one that failed.
const EVERY: Duration = Duration::from_secs(6 * 3600);
const AGAIN: Duration = Duration::from_secs(20 * 60);
/// A new version that ran this long is a good one.
const SETTLED: Duration = Duration::from_secs(8);
/// How often a new version may fail to get that far.
const TRIES: u32 = 2;
/// No file of a release is larger.
const LARGEST: u64 = 300 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Why this copy does not update itself.
    Off(&'static str),
    Checking,
    Latest,
    Coming(String, f32),
    Ready(String),
    Failed(String),
}

#[derive(Deserialize)]
struct Signed {
    signed: String,
    signature: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Entry {
    path: String,
    size: u64,
    sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
struct List {
    version: String,
    zip: Entry,
    #[serde(default)]
    files: Vec<Entry>,
}

fn number(v: &str) -> Option<[u32; 3]> {
    let mut parts = v.split('.').map(|p| p.bytes().all(|b| b.is_ascii_digit()).then(|| p.parse().ok())?);
    let n = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(n)
}

fn newer(v: &str, than: &str) -> bool {
    number(v).is_some_and(|v| number(than).is_some_and(|t| v > t))
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    (s.len() % 2 == 0 && s.is_ascii()).then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect())?
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// A plain file name, which leads nowhere else.
fn plain(name: &str) -> bool {
    !name.is_empty() && name.len() < 100 && !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
}

/// The list of a release, if it is signed and makes sense.
fn read(bytes: &[u8], key: &str) -> Result<List, String> {
    let s: Signed = serde_json::from_slice(bytes).map_err(|_| "the list of the release cannot be read")?;
    let (key, signature) = unhex(key).zip(unhex(&s.signature)).ok_or("the signature cannot be read")?;
    UnparsedPublicKey::new(&ED25519, key).verify(s.signed.as_bytes(), &signature).map_err(|_| "the release is not signed by TMPlayer")?;
    let list: List = serde_json::from_str(&s.signed).map_err(|_| "the list of the release cannot be read")?;
    let good = |e: &Entry| e.size > 0 && e.size <= LARGEST && e.sha256.len() == 64;
    let fine = number(&list.version).is_some() && plain(&list.zip.path) && good(&list.zip) && list.files.iter().all(good) && sensible(&list);
    fine.then_some(list).ok_or_else(|| "the list of the release makes no sense".into())
}

/// Copies what `e` describes and nothing else.
fn copy(from: &mut dyn Read, to: &mut dyn Write, e: &Entry, mut done: impl FnMut(u64)) -> Result<(), String> {
    let mut hash = Context::new(&SHA256);
    let mut block = vec![0; 1 << 18];
    let mut n = 0;
    loop {
        let got = from.read(&mut block).map_err(|e| e.to_string())?;
        if got == 0 {
            break;
        }
        n += got as u64;
        if n > e.size {
            break;
        }
        hash.update(&block[..got]);
        to.write_all(&block[..got]).map_err(|e| e.to_string())?;
        done(n);
    }
    let whole = n == e.size && hex(hash.finish().as_ref()).eq_ignore_ascii_case(&e.sha256);
    whole.then_some(()).ok_or_else(|| "the download is damaged".into())
}

/// Something may look at a new file for a moment, a virus scanner above all.
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(d) = to.parent() {
        fs::create_dir_all(d)?;
    }
    let mut left = 10;
    loop {
        match fs::rename(from, to) {
            Err(_) if left > 0 && from.exists() => {
                left -= 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            r => return r,
        }
    }
}

fn clear(folder: &Path) -> Result<(), String> {
    match fs::remove_dir_all(folder) {
        Err(e) if folder.exists() => Err(format!("{}: {e}", folder.display())),
        _ => Ok(()),
    }
}

/// Where TMPlayer is installed, and the folder where updates wait.
#[derive(Clone)]
struct Place {
    root: PathBuf,
    work: PathBuf,
}

impl Place {
    fn work(&self, name: &str) -> PathBuf {
        self.work.join(name)
    }

    fn note(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.work(name)).ok().map(|s| s.trim().to_string())
    }

    /// Counts a start of a version that has yet to prove itself. Puts the one before it back, and
    /// says so, once it has failed too often.
    fn try_out(&self) -> bool {
        let Some(note) = self.note("trying") else { return false };
        let (n, version) = note.split_once(' ').unwrap_or(("0", ""));
        let n: u32 = n.parse().unwrap_or(0);
        if n < TRIES {
            let _ = fs::write(self.work("trying"), format!("{} {version}", n + 1));
            return false;
        }
        let _ = fs::write(self.work("bad"), version);
        let _ = fs::remove_file(self.work("trying"));
        self.go_back()
    }

    /// This version works: what it replaced can go.
    fn settle(&self) {
        let _ = fs::remove_file(self.work("trying"));
        for d in ["old", "broken"] {
            if let Err(e) = clear(&self.work(d)) {
                log::info!("left for the next start: {e}");
            }
        }
        // Only when nothing is in it.
        let _ = fs::remove_dir(&self.work);
        crate::os::say_version(&self.root, VERSION);
    }
}

/// Before anything else is opened: puts an update in place that is ready. Returns whether the new
/// version has been started and this one is to end.
pub fn at_start(args: &[String]) -> bool {
    let Ok(place) = Place::here() else { return false };
    if place.try_out() {
        return place.start(args);
    }
    matches!(place.install(KEY, VERSION), Ok(Some(_))) && place.start(args)
}

/// After everything is closed: the same, and starts again in any case.
pub fn restart(args: &[String]) {
    let Ok(place) = Place::here() else { return };
    if let Err(e) = place.install(KEY, VERSION) {
        log::warn!("the update could not be put in place: {e}");
    }
    // A video named on the command line has been seen.
    let args: Vec<String> = args.iter().enumerate().filter(|(i, a)| *i > 0 || a.starts_with("--")).map(|(_, a)| a.clone()).collect();
    place.start(&args);
}

/// After a run that ended as it should.
pub fn ended_well() {
    if let Ok(p) = Place::here() {
        let _ = fs::remove_file(p.work("trying"));
    }
}

/// Where releases are: on GitHub, or in a folder to test with.
enum Source {
    GitHub(Web),
    Folder(PathBuf),
}

impl Source {
    /// The list of the latest release, if there is any.
    fn list(&self) -> Result<Option<Vec<u8>>, String> {
        match self {
            Source::Folder(d) => fs::read(d.join(LIST)).map(Some).map_err(|e| e.to_string()),
            Source::GitHub(web) => match web.get(&format!("{RELEASES}/latest/download/{LIST}"), &[], 1 << 20) {
                Answer::Body(b) => Ok(Some(b)),
                Answer::Nothing => Ok(None),
                Answer::Later(_) => Err("GitHub could not be reached".into()),
            },
        }
    }

    fn fetch(&self, version: &str, e: &Entry, to: &Path, done: impl FnMut(u64)) -> Result<(), String> {
        let mut from: Box<dyn Read> = match self {
            Source::Folder(d) => Box::new(File::open(d.join(&e.path)).map_err(|e| e.to_string())?),
            Source::GitHub(web) => web.open(&format!("{RELEASES}/download/v{version}/{}", e.path), e.size + 1)?,
        };
        let mut file = File::create(to).map_err(|e| e.to_string())?;
        copy(&mut from, &mut file, e, done)
    }
}

pub struct Updates {
    state: Mutex<State>,
    /// A video plays: the connection is its own.
    pub busy: AtomicBool,
    ask: Sender<()>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Updates {
    /// `from` is a folder to take releases from in place of GitHub.
    pub fn start(off: bool, from: Option<PathBuf>, wake: impl Fn() + Send + Sync + 'static) -> Arc<Updates> {
        let (ask, asked) = crossbeam_channel::bounded(1);
        let place = Place::here();
        let (on, first) = match place {
            _ if off => (None, State::Off("Updates are off for this run.")),
            Ok(p) => (Some(p), State::Checking),
            Err(why) => (None, State::Off(why)),
        };
        let u = Arc::new(Updates { state: Mutex::new(first), busy: AtomicBool::new(false), ask, wake: Box::new(wake) });
        if let Some(place) = on {
            let u = u.clone();
            let source = from.map_or_else(|| Source::GitHub(Web::patient()), Source::Folder);
            let _ = std::thread::Builder::new().name("updates".into()).spawn(move || u.run(&place, &source, &asked));
        }
        u
    }

    pub fn state(&self) -> State {
        self.state.lock().clone()
    }

    /// Looks now.
    pub fn look(&self) {
        let _ = self.ask.try_send(());
    }

    fn show(&self, s: State) {
        *self.state.lock() = s;
        (self.wake)();
    }

    fn run(&self, place: &Place, source: &Source, asked: &Receiver<()>) {
        // The first seconds belong to the window and to Telegram.
        std::thread::sleep(SETTLED);
        place.settle();
        loop {
            let wait = match self.round(place, source) {
                Ok(s) => {
                    self.show(s);
                    EVERY
                }
                Err(e) => {
                    log::info!("updates: {e}");
                    if !matches!(self.state(), State::Ready(_)) {
                        self.show(State::Failed(e));
                    }
                    AGAIN
                }
            };
            if asked.recv_timeout(wait).is_err_and(|e| e.is_disconnected()) {
                return;
            }
        }
    }

    fn round(&self, place: &Place, source: &Source) -> Result<State, String> {
        let ready = match self.state() {
            State::Ready(v) => Some(v),
            _ => {
                self.show(State::Checking);
                None
            }
        };
        let Some(bytes) = source.list()? else { return Ok(State::Latest) };
        let list = read(&bytes, KEY)?;
        if ready.as_ref() == Some(&list.version) {
            return Ok(State::Ready(list.version));
        }
        if !newer(&list.version, VERSION) || place.note("bad").as_ref() == Some(&list.version) {
            return Ok(State::Latest);
        }
        if place.waiting(KEY, VERSION).is_some_and(|(_, w)| w.version == list.version) {
            return Ok(State::Ready(list.version));
        }
        while self.busy.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_secs(2));
        }
        let got = prepare(place, source, &bytes, &list, |part| {
            let s = State::Coming(list.version.clone(), part);
            if *self.state.lock() != s {
                self.show(s);
            }
        })?;
        log::info!("version {} is {}", list.version, if got { "ready" } else { "what is here" });
        Ok(if got { State::Ready(list.version) } else { State::Latest })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(newer("0.10.0", "0.9.9") && newer("1.0.0", "0.99.99"));
        assert!(!newer("0.4.0", "0.4.0") && !newer("0.3.9", "0.4.0"));
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.x", "v1.2.3", "1.-2.3", "+1.2.3", "99999999999.0.0", "1..3"] {
            assert!(number(bad).is_none(), "{bad}");
        }
    }
}

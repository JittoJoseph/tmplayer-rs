//! Updates from GitHub: looked for and fetched in the background, put in place when the app starts
//! or when the viewer says so.
//!
//! A release has a list of its files with their hashes, signed with a key that is not on GitHub's
//! pages. Nothing is fetched, kept or put in place that the list does not name. Windows lets the
//! files of a running program be renamed, so no helper and no installer is needed: what is there
//! moves to `.update\old`, and back again when the new version does not get as far as its window.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;
use ring::digest::{Context, SHA256};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::Deserialize;

use crate::web::{Answer, Web};

const RELEASES: &str = "https://github.com/JittoJoseph/tmplayer-rs/releases";
const KEY: &str = include_str!("../assets/update.pub");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const EXE: &str = "TMPlayer.exe";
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
    let known = |p: &str| p == EXE || p.strip_prefix("natives/").is_some_and(|n| plain(n) && n.to_ascii_lowercase().ends_with(".dll"));
    let fine = number(&list.version).is_some()
        && plain(&list.zip.path)
        && good(&list.zip)
        && list.files.len() < 200
        && list.files.iter().filter(|e| e.path == EXE).count() == 1
        && list.files.iter().all(|e| good(e) && known(&e.path));
    fine.then_some(list).ok_or_else(|| "the list of the release makes no sense".into())
}

fn same(file: &Path, e: &Entry) -> bool {
    let Ok(mut f) = File::open(file) else { return false };
    f.metadata().is_ok_and(|m| m.len() == e.size) && copy(&mut f, &mut std::io::sink(), e, |_| ()).is_ok()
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

/// The folder TMPlayer is installed in, and in it what updates need.
#[derive(Clone)]
struct Place {
    root: PathBuf,
}

impl Place {
    /// None for a build that runs from the repository.
    fn here() -> Option<Place> {
        let exe = std::env::current_exe().ok()?;
        let root = exe.parent()?;
        let installed = exe.file_name()?.eq_ignore_ascii_case(EXE) && root.join("natives").is_dir();
        installed.then(|| Place { root: root.into() })
    }

    fn work(&self, name: &str) -> PathBuf {
        self.root.join(".update").join(name)
    }

    fn note(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.work(name)).ok().map(|s| s.trim().to_string())
    }

    /// The list of the version that is ready, with every file of it there and right.
    fn waiting(&self, key: &str, now: &str) -> Option<(Vec<u8>, List)> {
        let bytes = fs::read(self.work("ready.json")).ok()?;
        let list = read(&bytes, key).ok().filter(|l| newer(&l.version, now))?;
        let all = list.files.iter().all(|e| same(&self.work("new").join(&e.path), e) || same(&self.root.join(&e.path), e));
        all.then_some((bytes, list))
    }

    /// Puts the version that is ready in place. Says which, or that there is none.
    fn install(&self, key: &str, now: &str) -> Result<Option<String>, String> {
        if !self.work("ready.json").exists() {
            return Ok(None);
        }
        let Some((_, list)) = self.waiting(key, now) else {
            let _ = fs::remove_file(self.work("ready.json"));
            return clear(&self.work("new")).map(|()| None);
        };
        // Still in use when another TMPlayer is open from before the last update.
        let old = self.work("old");
        clear(&old)?;
        let mut files: Vec<&Entry> = list.files.iter().filter(|e| self.work("new").join(&e.path).exists()).collect();
        // The program last: until then the folder starts as what it was.
        files.sort_by_key(|e| e.path == EXE);
        let mut moved: Vec<(&str, bool)> = vec![];
        for e in files {
            let (at, kept) = (self.root.join(&e.path), old.join(&e.path));
            let had = at.exists();
            let r = if had { rename(&at, &kept) } else { Ok(()) };
            let r = r.and_then(|()| {
                moved.push((&e.path, had));
                rename(&self.work("new").join(&e.path), &at)
            });
            if let Err(e) = r {
                for (p, had) in moved.iter().rev() {
                    let _ = fs::remove_file(self.root.join(p));
                    if *had {
                        let _ = rename(&old.join(p), &self.root.join(p));
                    }
                }
                let _ = fs::remove_file(self.work("ready.json"));
                return Err(e.to_string());
            }
        }
        let _ = fs::write(self.work("trying"), format!("0 {}", list.version));
        let _ = fs::remove_file(self.work("ready.json"));
        let _ = clear(&self.work("new"));
        Ok(Some(list.version))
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

    fn go_back(&self) -> bool {
        let (old, broken) = (self.work("old"), self.work("broken"));
        let _ = clear(&broken);
        if !old.join(EXE).is_file() {
            return false;
        }
        let dlls = fs::read_dir(old.join("natives")).into_iter().flatten().flatten().map(|e| format!("natives/{}", e.file_name().to_string_lossy()));
        for p in dlls.chain([EXE.to_string()]) {
            let _ = rename(&self.root.join(&p), &broken.join(&p));
            if rename(&old.join(&p), &self.root.join(&p)).is_err() {
                let _ = rename(&broken.join(&p), &self.root.join(&p));
            }
        }
        true
    }

    /// This version works: what it replaced can go.
    fn settle(&self) {
        let _ = fs::remove_file(self.work("trying"));
        for d in ["old", "broken"] {
            if let Err(e) = clear(&self.work(d)) {
                log::info!("left for the next start: {e}");
            }
        }
    }

    fn start(&self, args: &[String]) -> bool {
        Command::new(self.root.join(EXE)).args(args).spawn().is_ok()
    }
}

/// Before anything else is opened: puts an update in place that is ready. Returns whether the new
/// version has been started and this one is to end.
pub fn at_start(args: &[String]) -> bool {
    let Some(place) = Place::here() else { return false };
    if place.try_out() {
        return place.start(args);
    }
    matches!(place.install(KEY, VERSION), Ok(Some(_))) && place.start(args)
}

/// After everything is closed: the same, and starts again in any case.
pub fn restart(args: &[String]) {
    let Some(place) = Place::here() else { return };
    if let Err(e) = place.install(KEY, VERSION) {
        log::warn!("the update could not be put in place: {e}");
    }
    // A video named on the command line has been seen.
    let args: Vec<String> = args.iter().enumerate().filter(|(i, a)| *i > 0 || a.starts_with("--")).map(|(_, a)| a.clone()).collect();
    place.start(&args);
}

/// After a run that ended as it should.
pub fn ended_well() {
    if let Some(p) = Place::here() {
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
            Source::Folder(d) => fs::read(d.join("update.json")).map(Some).map_err(|e| e.to_string()),
            Source::GitHub(web) => match web.get(&format!("{RELEASES}/latest/download/update.json"), &[], 1 << 20) {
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
        let why = if place.is_none() { "Not for a build of your own" } else { "Not now" };
        let on = place.filter(|_| !off);
        let first = if on.is_some() { State::Checking } else { State::Off(why) };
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

/// Fetches what differs from what is installed: mostly the program alone, and the whole package
/// when a library changed. Says whether anything does.
fn prepare(place: &Place, source: &Source, bytes: &[u8], list: &List, mut part: impl FnMut(f32)) -> Result<bool, String> {
    let changed: Vec<&Entry> = list.files.iter().filter(|e| !same(&place.root.join(&e.path), e)).collect();
    if changed.is_empty() {
        return Ok(false);
    }
    let new = place.work("new");
    let _ = fs::remove_file(place.work("ready.json"));
    clear(&new)?;
    fs::create_dir_all(new.join("natives")).map_err(|e| format!("TMPlayer's folder cannot be written to: {e}"))?;
    let mut done = |e: &Entry, n: u64| part((n as f32 / e.size as f32 * 100.0).floor() / 100.0);
    if changed.iter().all(|e| e.path == EXE) {
        source.fetch(&list.version, changed[0], &new.join(EXE), |n| done(changed[0], n))?;
    } else {
        let (zip, open) = (new.join("package.zip"), new.join("package"));
        source.fetch(&list.version, &list.zip, &zip, |n| done(&list.zip, n))?;
        fs::create_dir_all(&open).map_err(|e| e.to_string())?;
        unpack(&zip, &open)?;
        for e in &changed {
            let from = open.join("TMPlayer").join(&e.path);
            if !same(&from, e) {
                return Err("the package is not what its list says".into());
            }
            rename(&from, &new.join(&e.path)).map_err(|e| e.to_string())?;
        }
        let _ = fs::remove_file(&zip);
        let _ = clear(&open);
    }
    fs::write(place.work("ready.json"), bytes).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Windows has had a tar that opens zip files since 2018.
fn unpack(zip: &Path, to: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let tar = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("System32\\tar.exe");
    let r = Command::new(tar).arg("-xf").arg(zip).arg("-C").arg(to).creation_flags(NO_WINDOW).status();
    r.is_ok_and(|s| s.success()).then_some(()).ok_or_else(|| "the package could not be opened".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

    struct Test {
        place: Place,
        source: Source,
        shelf: PathBuf,
        key: Ed25519KeyPair,
        public: String,
    }

    impl Drop for Test {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.shelf.parent().expect("a folder"));
        }
    }

    fn entry(name: &str, b: &[u8]) -> serde_json::Value {
        json!({"path": name, "size": b.len(), "sha256": hex(ring::digest::digest(&SHA256, b).as_ref())})
    }

    impl Test {
        /// Version 1.0.0, installed.
        fn new(name: &str) -> Test {
            let d = std::env::temp_dir().join(format!("tmplayer-update-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            let (root, shelf) = (d.join("app"), d.join("shelf"));
            fs::create_dir_all(root.join("natives")).unwrap();
            fs::create_dir_all(&shelf).unwrap();
            fs::write(root.join(EXE), "program 1").unwrap();
            fs::write(root.join("natives/a.dll"), "library 1").unwrap();
            let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
            let public = hex(key.public_key().as_ref());
            Test { place: Place { root }, source: Source::Folder(shelf.clone()), shelf, key, public }
        }

        fn sign(&self, signed: &str) -> Vec<u8> {
            json!({"signed": signed, "signature": hex(self.key.sign(signed.as_bytes()).as_ref())}).to_string().into_bytes()
        }

        fn release(&self, version: &str, exe: &str, dll: &str) -> Vec<u8> {
            let t = self.shelf.join("TMPlayer");
            fs::create_dir_all(t.join("natives")).unwrap();
            fs::write(t.join(EXE), exe).unwrap();
            fs::write(t.join("natives/a.dll"), dll).unwrap();
            let tar = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32\\tar.exe");
            assert!(Command::new(tar).current_dir(&self.shelf).args(["-a", "-cf", "p.zip", "TMPlayer"]).status().unwrap().success());
            fs::write(self.shelf.join(EXE), exe).unwrap();
            let zip = fs::read(self.shelf.join("p.zip")).unwrap();
            let files = [entry(EXE, exe.as_bytes()), entry("natives/a.dll", dll.as_bytes())];
            self.sign(&json!({"version": version, "zip": entry("p.zip", &zip), "files": files}).to_string())
        }

        fn prepare(&self, bytes: &[u8]) -> Result<bool, String> {
            prepare(&self.place, &self.source, bytes, &read(bytes, &self.public)?, |_| ())
        }

        fn has(&self) -> (String, String) {
            let r = |p: &str| fs::read_to_string(self.place.root.join(p)).unwrap_or_default();
            (r(EXE), r("natives/a.dll"))
        }
    }

    fn two(a: &str, b: &str) -> (String, String) {
        (a.into(), b.into())
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(newer("0.10.0", "0.9.9") && newer("1.0.0", "0.99.99"));
        assert!(!newer("0.4.0", "0.4.0") && !newer("0.3.9", "0.4.0"));
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.x", "v1.2.3", "1.-2.3", "+1.2.3", "99999999999.0.0", "1..3"] {
            assert!(number(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn only_a_signed_list_that_makes_sense_is_read() {
        let t = Test::new("read");
        let good = t.release("1.1.0", "program 2", "library 1");
        assert!(read(&good, &t.public).is_ok());
        assert!(read(&good, KEY).is_err(), "signed by someone else");
        let changed = String::from_utf8(good.clone()).unwrap().replace("1.1.0", "9.1.0");
        assert!(read(changed.as_bytes(), &t.public).is_err(), "changed after it was signed");
        for junk in [&b""[..], b"null", b"{}", b"\xff\xfe", b"{\"signed\":\"{}\",\"signature\":\"zz\"}", b"{\"signed\":\"{}\",\"signature\":\"\"}", &good[..good.len() / 2]] {
            assert!(read(junk, &t.public).is_err());
        }
        let e = entry("p.zip", b"zip");
        let list = |v: &str, files: serde_json::Value| t.sign(&json!({"version": v, "zip": e, "files": files}).to_string());
        assert!(read(&list("1.1.0", json!([entry(EXE, b"x")])), &t.public).is_ok());
        assert!(read(&list("new", json!([entry(EXE, b"x")])), &t.public).is_err());
        assert!(read(&list("1.1.0", json!([])), &t.public).is_err(), "no program in it");
        for p in ["../evil.dll", "natives/../../evil.dll", "natives/a.exe", "C:/a.dll", "natives/sub/a.dll", "natives/.dll", "natives/a.dll:b.dll", "natives\\a.dll"] {
            assert!(read(&list("1.1.0", json!([entry(EXE, b"x"), entry(p, b"x")])), &t.public).is_err(), "{p}");
        }
    }

    #[test]
    fn an_update_is_fetched_and_put_in_place() {
        let t = Test::new("whole");
        // The program alone: the package is not even looked at.
        let r = t.release("1.1.0", "program 2", "library 1");
        fs::remove_file(t.shelf.join("p.zip")).unwrap();
        assert_eq!(t.prepare(&r), Ok(true));
        assert_eq!(t.has(), two("program 1", "library 1"));
        assert_eq!(t.place.install(&t.public, "1.0.0"), Ok(Some("1.1.0".into())));
        assert_eq!(t.has(), two("program 2", "library 1"));
        assert_eq!(t.place.install(&t.public, "1.1.0"), Ok(None));
        assert_eq!(t.prepare(&r), Ok(false), "nothing more to fetch");
        t.place.settle();
        // A library too: from the package.
        let r = t.release("1.2.0", "program 3", "library 3");
        assert_eq!(t.prepare(&r), Ok(true));
        assert_eq!(t.place.install(&t.public, "1.1.0"), Ok(Some("1.2.0".into())));
        assert_eq!(t.has(), two("program 3", "library 3"));
    }

    #[test]
    fn what_was_changed_on_the_way_is_refused() {
        let t = Test::new("damaged");
        let r = t.release("1.1.0", "program 2", "library 1");
        fs::write(t.shelf.join(EXE), "program X").unwrap();
        assert!(t.prepare(&r).is_err());
        fs::write(t.shelf.join(EXE), "program 2 and more").unwrap();
        assert!(t.prepare(&r).is_err());
        assert_eq!(t.place.install(&t.public, "1.0.0"), Ok(None));
        // Changed on this PC, after it was fetched.
        let r = t.release("1.1.0", "program 2", "library 1");
        assert_eq!(t.prepare(&r), Ok(true));
        fs::write(t.place.work("new").join(EXE), "program Y").unwrap();
        assert_eq!(t.place.install(&t.public, "1.0.0"), Ok(None));
        // An older one never replaces a newer one.
        let r = t.release("1.1.0", "program 2", "library 1");
        assert_eq!(t.prepare(&r), Ok(true));
        assert_eq!(t.place.install(&t.public, "1.1.0"), Ok(None));
        assert_eq!(t.has(), two("program 1", "library 1"));
    }

    #[test]
    fn a_version_that_does_not_start_is_taken_back() {
        let t = Test::new("back");
        let r = t.release("1.1.0", "program 2", "library 2");
        assert_eq!(t.prepare(&r), Ok(true));
        assert_eq!(t.place.install(&t.public, "1.0.0"), Ok(Some("1.1.0".into())));
        assert!(!t.place.try_out() && !t.place.try_out());
        assert!(t.place.try_out());
        assert_eq!(t.has(), two("program 1", "library 1"));
        assert_eq!(t.place.note("bad").as_deref(), Some("1.1.0"));
        assert!(!t.place.try_out());
    }

    #[test]
    fn a_library_in_use_stops_nothing() {
        let t = Test::new("used");
        let r = t.release("1.1.0", "program 2", "library 2");
        assert_eq!(t.prepare(&r), Ok(true));
        // Open without leave to rename: the whole update is undone.
        use std::os::windows::fs::OpenOptionsExt;
        let hold = fs::OpenOptions::new().read(true).share_mode(1).open(t.place.root.join(EXE)).unwrap();
        assert!(t.place.install(&t.public, "1.0.0").is_err());
        drop(hold);
        assert_eq!(t.has(), two("program 1", "library 1"));
    }
}

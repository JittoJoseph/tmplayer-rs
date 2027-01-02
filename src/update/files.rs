//! Windows: a folder with the program and its libraries, each of which is replaced by itself.
//!
//! A release has the program alone beside the whole package, since most versions change nothing else.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{clear, copy, newer, plain, read, rename, Entry, List, Place, Source, NOT_INSTALLED};

pub const LIST: &str = "update.json";
pub const EXE: &str = "TMPlayer.exe";

/// One program, and libraries beside it. Nothing with a name that leads elsewhere.
pub fn sensible(list: &List) -> bool {
    let known = |p: &str| p == EXE || p.strip_prefix("natives/").is_some_and(|n| plain(n) && n.to_ascii_lowercase().ends_with(".dll"));
    list.files.len() < 200 && list.files.iter().filter(|e| e.path == EXE).count() == 1 && list.files.iter().all(|e| known(&e.path))
}

fn same(file: &Path, e: &Entry) -> bool {
    let Ok(mut f) = File::open(file) else { return false };
    f.metadata().is_ok_and(|m| m.len() == e.size) && copy(&mut f, &mut std::io::sink(), e, |_| ()).is_ok()
}

impl Place {
    /// Or why this copy does not update itself.
    pub fn here() -> Result<Place, &'static str> {
        let exe = std::env::current_exe().unwrap_or_default();
        let root = exe.parent().unwrap_or(Path::new(""));
        let installed = exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case(EXE)) && root.join("natives").is_dir();
        installed.then(|| Place { root: root.into(), work: root.join(".update") }).ok_or(NOT_INSTALLED)
    }

    /// The list of the version that is ready, with every file of it there and right.
    pub fn waiting(&self, key: &str, now: &str) -> Option<(Vec<u8>, List)> {
        let bytes = fs::read(self.work("ready.json")).ok()?;
        let list = read(&bytes, key).ok().filter(|l| newer(&l.version, now))?;
        let all = list.files.iter().all(|e| same(&self.work("new").join(&e.path), e) || same(&self.root.join(&e.path), e));
        all.then_some((bytes, list))
    }

    /// Puts the version that is ready in place. Says which, or that there is none.
    pub fn install(&self, key: &str, now: &str) -> Result<Option<String>, String> {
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

    pub fn go_back(&self) -> bool {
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

    pub fn start(&self, args: &[String]) -> bool {
        Command::new(self.root.join(EXE)).args(args).spawn().is_ok()
    }
}

/// Fetches what differs from what is installed: mostly the program alone, and the whole package
/// when a library changed. Says whether anything does.
pub fn prepare(place: &Place, source: &Source, bytes: &[u8], list: &List, mut part: impl FnMut(f32)) -> Result<bool, String> {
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
    use super::super::{hex, KEY};
    use super::*;
    use aws_lc_rs::digest::SHA256;
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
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
        json!({"path": name, "size": b.len(), "sha256": hex(aws_lc_rs::digest::digest(&SHA256, b).as_ref())})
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
            Test { place: Place { work: root.join(".update"), root }, source: Source::Folder(shelf.clone()), shelf, key, public }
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

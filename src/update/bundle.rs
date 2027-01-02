//! macOS: `TMPlayer.app`, which is replaced whole. Its signature covers everything in it, so there
//! is no changing a part. A release has it as a zip, beside the disk image that people download.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{clear, copy, newer, read, rename, List, Place, Source, NOT_INSTALLED};

pub const LIST: &str = "update-macos-arm64.json";
const APP: &str = "TMPlayer.app";

/// The package is the one file there is.
pub fn sensible(list: &List) -> bool {
    list.files.is_empty() && list.zip.path.ends_with(".zip")
}

fn run(program: &str, args: &[&str], path: &[&Path]) -> bool {
    let r = Command::new(program).args(args).args(path).stdout(Stdio::null()).stderr(Stdio::null()).status();
    r.is_ok_and(|s| s.success())
}

/// Whether an app is whole: nothing in it missing or changed since it was signed.
fn whole(app: &Path) -> bool {
    app.join("Contents/MacOS/TMPlayer").is_file() && run("/usr/bin/codesign", &["--verify", "--deep", "--strict"], &[app])
}

impl Place {
    /// Or why this copy does not update itself.
    pub fn here() -> Result<Place, &'static str> {
        let exe = std::env::current_exe().unwrap_or_default();
        let root = exe.ancestors().nth(3).unwrap_or(Path::new(""));
        if root.extension().is_none_or(|e| e != "app") {
            return Err(NOT_INSTALLED);
        }
        let folder = root.parent().unwrap_or(Path::new(""));
        // macOS runs an app that was never moved from a place it cannot be changed in.
        if root.components().any(|c| c.as_os_str() == "AppTranslocation") || !crate::os::writable(folder) {
            return Err("Move TMPlayer to your Applications folder, and it keeps itself up to date.");
        }
        Ok(Place::at(root))
    }

    /// Beside the app, so that it can be moved in one go. Gone when there is nothing in it.
    fn at(root: &Path) -> Place {
        Place { root: root.into(), work: root.with_file_name(".TMPlayer-rs-update") }
    }

    /// The list of the version that is ready, with the app there and whole.
    pub fn waiting(&self, key: &str, now: &str) -> Option<(Vec<u8>, List)> {
        let bytes = fs::read(self.work("ready.json")).ok()?;
        let list = read(&bytes, key).ok().filter(|l| newer(&l.version, now))?;
        whole(&self.work("new").join(APP)).then_some((bytes, list))
    }

    /// Puts the version that is ready in place. Says which, or that there is none.
    pub fn install(&self, key: &str, now: &str) -> Result<Option<String>, String> {
        if !self.work("ready.json").exists() {
            return Ok(None);
        }
        let ready = self.waiting(key, now);
        let _ = fs::remove_file(self.work("ready.json"));
        let Some((_, list)) = ready else {
            return clear(&self.work("new")).map(|()| None);
        };
        let old = self.work("old");
        clear(&old)?;
        rename(&self.root, &old.join(APP)).map_err(|e| e.to_string())?;
        if let Err(e) = rename(&self.work("new").join(APP), &self.root) {
            let _ = rename(&old.join(APP), &self.root);
            return Err(e.to_string());
        }
        let _ = fs::write(self.work("trying"), format!("0 {}", list.version));
        let _ = clear(&self.work("new"));
        Ok(Some(list.version))
    }

    pub fn go_back(&self) -> bool {
        let (old, broken) = (self.work("old").join(APP), self.work("broken"));
        let _ = clear(&broken);
        if !old.is_dir() || rename(&self.root, &broken.join(APP)).is_err() {
            return false;
        }
        if rename(&old, &self.root).is_err() {
            let _ = rename(&broken.join(APP), &self.root);
            return false;
        }
        true
    }

    pub fn start(&self, args: &[String]) -> bool {
        // By way of macOS, as from Finder: the window comes to the front, and the old process may end.
        Command::new("/usr/bin/open").arg("-n").arg(&self.root).arg("--args").args(args).status().is_ok_and(|s| s.success())
    }
}

/// Fetches the package, and keeps the app in it when it is whole.
pub fn prepare(place: &Place, source: &Source, bytes: &[u8], list: &List, mut part: impl FnMut(f32)) -> Result<bool, String> {
    let new = place.work("new");
    let _ = fs::remove_file(place.work("ready.json"));
    clear(&new)?;
    fs::create_dir_all(&new).map_err(|e| format!("TMPlayer's folder cannot be written to: {e}"))?;
    let zip: PathBuf = new.join("package.zip");
    source.fetch(&list.version, &list.zip, &zip, |n| part((n as f32 / list.zip.size as f32 * 100.0).floor() / 100.0))?;
    // Once more from the disk, since it is the disk that is unpacked.
    copy(&mut File::open(&zip).map_err(|e| e.to_string())?, &mut std::io::sink(), &list.zip, |_| ())?;
    if !run("/usr/bin/ditto", &["-x", "-k"], &[&zip, &new]) {
        return Err("the package could not be opened".into());
    }
    let _ = fs::remove_file(&zip);
    if !whole(&new.join(APP)) {
        return Err("the package is not what it should be".into());
    }
    fs::write(place.work("ready.json"), bytes).map_err(|e| e.to_string())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::super::{hex, KEY};
    use super::*;
    use aws_lc_rs::digest::{digest, SHA256};
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::{json, Value};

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

    /// A signed app that says what it is in a file.
    fn app(at: &Path, says: &str) {
        fs::create_dir_all(at.join("Contents/MacOS")).unwrap();
        fs::create_dir_all(at.join("Contents/Resources")).unwrap();
        fs::copy("/bin/ls", at.join("Contents/MacOS/TMPlayer")).unwrap();
        fs::write(at.join("Contents/Resources/says"), says).unwrap();
        fs::write(
            at.join("Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>TMPlayer</string><key>CFBundleIdentifier</key><string>test.tmplayer</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>"#,
        )
        .unwrap();
        assert!(run("/usr/bin/codesign", &["--force", "--sign", "-"], &[at]));
    }

    impl Test {
        /// Version 1.0.0, installed.
        fn new(name: &str) -> Test {
            let d = std::env::temp_dir().join(format!("tmplayer-update-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            let (root, shelf) = (d.join("Applications").join(APP), d.join("shelf"));
            fs::create_dir_all(&shelf).unwrap();
            app(&root, "1");
            let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
            let public = hex(key.public_key().as_ref());
            Test { place: Place::at(&root), source: Source::Folder(shelf.clone()), shelf, key, public }
        }

        fn sign(&self, signed: &Value) -> Vec<u8> {
            let signed = signed.to_string();
            json!({"signed": signed, "signature": hex(self.key.sign(signed.as_bytes()).as_ref())}).to_string().into_bytes()
        }

        fn release(&self, version: &str, says: &str) -> Vec<u8> {
            let made = self.shelf.join(APP);
            let _ = fs::remove_dir_all(&made);
            app(&made, says);
            let zip = self.shelf.join("p.zip");
            assert!(run("/usr/bin/ditto", &["-c", "-k", "--keepParent"], &[&made, &zip]));
            let b = fs::read(&zip).unwrap();
            self.sign(&json!({"version": version, "zip": {"path": "p.zip", "size": b.len(), "sha256": hex(digest(&SHA256, &b).as_ref())}}))
        }

        fn prepare(&self, bytes: &[u8]) -> Result<bool, String> {
            prepare(&self.place, &self.source, bytes, &read(bytes, &self.public)?, |_| ())
        }

        fn says(&self) -> String {
            fs::read_to_string(self.place.root.join("Contents/Resources/says")).unwrap_or_default()
        }
    }

    #[test]
    fn only_a_signed_list_that_makes_sense_is_read() {
        let t = Test::new("read");
        let good = t.release("1.1.0", "2");
        assert!(read(&good, &t.public).is_ok());
        assert!(read(&good, KEY).is_err(), "signed by someone else");
        for junk in [&b""[..], b"null", b"{}", b"\xff\xfe", b"{\"signed\":\"{}\",\"signature\":\"zz\"}", &good[..good.len() / 2]] {
            assert!(read(junk, &t.public).is_err());
        }
        let e = |p: &str| json!({"path": p, "size": 3, "sha256": "0".repeat(64)});
        assert!(read(&t.sign(&json!({"version": "1.1.0", "zip": e("p.zip")})), &t.public).is_ok());
        for (version, path) in [("new", "p.zip"), ("1.1.0", "../p.zip"), ("1.1.0", "a/p.zip"), ("1.1.0", ".zip"), ("1.1.0", "p.dmg")] {
            assert!(read(&t.sign(&json!({"version": version, "zip": e(path)})), &t.public).is_err(), "{version} {path}");
        }
        // Windows' list, with files in it, is not for a Mac.
        assert!(read(&t.sign(&json!({"version": "1.1.0", "zip": e("p.zip"), "files": [e("TMPlayer.exe")]})), &t.public).is_err());
    }

    #[test]
    fn an_update_is_fetched_and_put_in_place() {
        let t = Test::new("whole");
        let r = t.release("1.1.0", "2");
        assert_eq!(t.prepare(&r), Ok(true));
        assert_eq!(t.says(), "1");
        assert_eq!(t.place.install(&t.public, "1.0.0"), Ok(Some("1.1.0".into())));
        assert_eq!(t.says(), "2");
        assert!(whole(&t.place.root));
        assert_eq!(t.place.install(&t.public, "1.1.0"), Ok(None));
        t.place.settle();
        assert!(!t.place.work.exists(), "nothing is left beside the app");
    }

    #[test]
    fn what_was_changed_on_the_way_is_refused() {
        let t = Test::new("damaged");
        let r = t.release("1.1.0", "2");
        let zip = t.shelf.join("p.zip");
        let good = fs::read(&zip).unwrap();
        fs::write(&zip, [&good[..good.len() - 1], b"X"].concat()).unwrap();
        assert!(t.prepare(&r).is_err());
        fs::write(&zip, [&good[..], b"more"].concat()).unwrap();
        assert!(t.prepare(&r).is_err());
        assert_eq!(t.place.install(&t.public, "1.0.0"), Ok(None));
        // Changed on this Mac, after it was fetched.
        fs::write(&zip, &good).unwrap();
        assert_eq!(t.prepare(&r), Ok(true));
        fs::write(t.place.work("new").join(APP).join("Contents/Resources/says"), "Y").unwrap();
        assert_eq!(t.place.install(&t.public, "1.0.0"), Ok(None));
        // An older one never replaces a newer one.
        assert_eq!(t.prepare(&r), Ok(true));
        assert_eq!(t.place.install(&t.public, "1.1.0"), Ok(None));
        assert_eq!(t.says(), "1");
    }

    #[test]
    fn a_version_that_does_not_start_is_taken_back() {
        let t = Test::new("back");
        let r = t.release("1.1.0", "2");
        assert_eq!(t.prepare(&r), Ok(true));
        assert_eq!(t.place.install(&t.public, "1.0.0"), Ok(Some("1.1.0".into())));
        assert!(!t.place.try_out() && !t.place.try_out());
        assert!(t.place.try_out());
        assert_eq!(t.says(), "1");
        assert!(whole(&t.place.root));
        assert_eq!(t.place.note("bad").as_deref(), Some("1.1.0"));
        assert!(!t.place.try_out());
    }
}

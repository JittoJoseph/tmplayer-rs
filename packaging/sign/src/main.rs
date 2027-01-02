//! Signs a release, so that the app takes updates from nobody else.
//!
//!   sign new <key file>                    makes a key and prints its public half for assets/update.pub
//!   sign <folder> <zip> <version> <out>    Windows: lists what is in the folder and signs the list
//!   sign app <zip> <version> <out>         macOS: signs the package alone, which goes in whole
//!
//! The key comes from UPDATE_KEY, or from the git-ignored release.key.

use std::path::{Path, PathBuf};

use ring::digest::{digest, SHA256};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{json, Value};

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    (s.len() % 2 == 0 && s.is_ascii()).then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect())?
}

fn entry(path: &Path, name: &str) -> Value {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    json!({"path": name, "size": b.len(), "sha256": hex(digest(&SHA256, &b).as_ref())})
}

fn sign(zip: &str, version: &str, out: &str, files: Vec<Value>) {
    let text = std::env::var("UPDATE_KEY").ok().filter(|k| !k.is_empty()).or_else(|| std::fs::read_to_string("release.key").ok());
    let key = unhex(&text.expect("UPDATE_KEY or release.key")).expect("a key in hex");
    let key = Ed25519KeyPair::from_pkcs8(&key).expect("a key");
    assert_eq!(hex(key.public_key().as_ref()), include_str!("../../../assets/update.pub").trim(), "this key is not the one the app knows");
    let name = Path::new(zip).file_name().and_then(|n| n.to_str()).expect("a name");
    let mut list = json!({"version": version, "zip": entry(Path::new(zip), name)});
    if !files.is_empty() {
        list["files"] = files.into();
    }
    let signed = list.to_string();
    let signature = hex(key.sign(signed.as_bytes()).as_ref());
    std::fs::write(out, json!({"signed": signed, "signature": signature}).to_string()).expect("the list");
    println!("signed {name}");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match &args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["new", file] => {
            assert!(!Path::new(file).exists(), "{file} is there already, and is not written over");
            let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).expect("a key");
            std::fs::write(file, hex(key.as_ref())).expect("the key file");
            println!("{}", hex(Ed25519KeyPair::from_pkcs8(key.as_ref()).expect("the key").public_key().as_ref()));
        }
        ["app", zip, version, out] => sign(zip, version, out, vec![]),
        [folder, zip, version, out] => {
            let folder = PathBuf::from(folder);
            let mut dlls: Vec<String> = std::fs::read_dir(folder.join("natives")).expect("natives").map(|e| e.expect("a file").file_name().into_string().expect("a name")).collect();
            dlls.sort();
            let mut files = vec![entry(&folder.join("TMPlayer.exe"), "TMPlayer.exe")];
            files.extend(dlls.iter().map(|d| entry(&folder.join("natives").join(d), &format!("natives/{d}"))));
            sign(zip, version, out, files);
        }
        _ => panic!("sign new <key file> | sign <folder> <zip> <version> <out> | sign app <zip> <version> <out>"),
    }
}

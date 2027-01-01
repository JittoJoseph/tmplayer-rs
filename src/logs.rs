//! A log file that starts over when it gets big. Names of chats and videos are not written to it.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;

use parking_lot::Mutex;

struct Logs(Mutex<File>);

static LOGS: OnceLock<Logs> = OnceLock::new();

impl log::Log for Logs {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::max_level() && (m.target().starts_with("tmplayer") || m.level() <= log::Level::Warn)
    }

    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            let _ = writeln!(self.0.lock(), "{} {} {}", crate::store::now(), r.level(), r.args());
        }
    }

    fn flush(&self) {}
}

pub fn start(path: &Path) {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 1_000_000) {
        let _ = std::fs::rename(path, path.with_extension("old.log"));
    }
    let Ok(file) = OpenOptions::new().create(true).append(true).open(path) else { return };
    if log::set_logger(LOGS.get_or_init(|| Logs(Mutex::new(file)))).is_ok() {
        // TMPLAYER_LOG=debug says more, about streaming above all.
        let more = std::env::var("TMPLAYER_LOG").ok().and_then(|l| l.parse().ok());
        log::set_max_level(more.unwrap_or(log::LevelFilter::Info));
    }
    std::panic::set_hook(Box::new(|p| {
        log::error!("{p}");
        let _ = writeln!(std::io::stderr(), "{p}");
    }));
}

//! macOS: folders, the window's frame, power and Finder.

use std::ffi::{c_char, c_void};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use libloading::os::unix::{RTLD_LOCAL, RTLD_NOW};
use objc2_app_kit::{NSAnimatablePropertyContainer, NSView, NSWindowButton, NSWorkspace};
use objc2_core_foundation::CFString;
use winit::platform::macos::WindowAttributesExtMacOS;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowAttributes};

pub use libloading::os::unix::Library;

pub const SYSTEM: &str = "macOS";
pub const MPV: &str = "libmpv.2.dylib";
pub const TDLIB: &str = "libtdjson.dylib";

pub fn load_library(path: &Path) -> Result<Library, String> {
    unsafe { Library::open(Some(path), RTLD_NOW | RTLD_LOCAL) }.map_err(|e| format!("{} could not be loaded: {e}", path.display()))
}

pub fn natives(exe: &Path) -> Option<PathBuf> {
    Some(exe.parent()?.parent()?.join("Frameworks"))
}

fn library(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library").join(name)
}

pub fn home() -> PathBuf {
    library("Application Support").join("TMPlayer-rs")
}

pub fn cache() -> PathBuf {
    library("Caches").join("TMPlayer-rs")
}

pub fn other_app() -> (PathBuf, PathBuf, PathBuf) {
    let old = library("Application Support").join("TMPlayer");
    (old.clone(), library("Caches").join("TMPlayer").join("cache"), old)
}

pub fn downloads() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Downloads")
}

pub fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, at)
}

pub fn is_held(_: &io::Error) -> bool {
    false
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(kind: *const c_void, level: u32, name: *const c_void, id: *mut u32) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

pub fn keep_screen_on(on: bool) {
    static HELD: AtomicU32 = AtomicU32::new(0);
    let old = HELD.swap(0, Ordering::Relaxed);
    if old != 0 {
        unsafe { IOPMAssertionRelease(old) };
    }
    if on {
        let (kind, name) = (CFString::from_static_str("PreventUserIdleDisplaySleep"), CFString::from_static_str("TMPlayer plays a video"));
        let mut id = 0;
        let r = unsafe { IOPMAssertionCreateWithName((&raw const *kind).cast(), 255, (&raw const *name).cast(), &mut id) };
        if r == 0 {
            HELD.store(id, Ordering::Relaxed);
        } else {
            log::warn!("the screen may go dark: {r:#x}");
        }
    }
}

pub fn reveal(path: &Path, select: bool) {
    let mut c = std::process::Command::new("/usr/bin/open");
    if select {
        c.arg("-R");
    } else {
        let _ = std::fs::create_dir_all(path);
    }
    if let Err(e) = c.arg(path).spawn() {
        log::warn!("open: {e}");
    }
}

pub fn cpu_seconds() -> f64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let s = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    s(u.ru_utime) + s(u.ru_stime)
}

pub fn writable(folder: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else { return false };
    unsafe { libc::access(path.as_ptr() as *const c_char, libc::W_OK) == 0 }
}

pub const OWN_FRAME: bool = false;

/// Whether going back from a video ends fullscreen too. macOS takes its time to shrink the window, and
/// would do it with the dark picture a video ends in. So the pages come up in fullscreen.
pub const VIDEO_LEAVES_FULL: bool = false;

const MIDDLE: f64 = 32.0;
const LEFT: f64 = 22.0;

pub fn going_full(_: bool) {}

pub fn frame(look: WindowAttributes, _aside: bool) -> WindowAttributes {
    look.with_titlebar_transparent(true).with_title_hidden(true).with_fullsize_content_view(true)
}

pub fn framed(_: &Window) {}

pub fn view(window: &Window) -> Option<&NSView> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::AppKit(h) => Some(unsafe { h.ns_view.cast::<NSView>().as_ref() }),
        _ => None,
    }
}

pub fn calm() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// Shows or hides the three buttons, and holds them in the middle of the bar: macOS puts them
/// back in the corner whenever it lays the window out again.
pub fn show_buttons(window: &Window, shown: bool) {
    let Some(w) = view(window).and_then(|v| v.window()) else { return };
    let all = [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton].map(|b| w.standardWindowButton(b));
    let [Some(close), Some(small), Some(zoom)] = all else { return };
    let full = window.fullscreen().is_some();
    static SHOWN: AtomicBool = AtomicBool::new(true);
    let shown = shown || full;
    if SHOWN.swap(shown, Ordering::Relaxed) != shown {
        for b in [&close, &small, &zoom] {
            b.animator().setAlphaValue(if shown { 1.0 } else { 0.0 });
        }
    }
    if full {
        return;
    }
    let Some(strip) = (unsafe { close.superview().and_then(|v| v.superview()) }) else { return };
    let mut r = strip.frame();
    let top = w.frame().size.height - MIDDLE * 2.0;
    if r.size.height != MIDDLE * 2.0 || r.origin.y != top {
        r.size.height = MIDDLE * 2.0;
        r.origin.y = top;
        strip.setFrame(r);
    }
    let apart = small.frame().origin.x - close.frame().origin.x;
    for (i, b) in [&close, &small, &zoom].into_iter().enumerate() {
        let mut r = b.frame();
        let to = (LEFT + apart * i as f64, MIDDLE - r.size.height / 2.0);
        if (r.origin.x, r.origin.y) != to {
            (r.origin.x, r.origin.y) = to;
            b.setFrameOrigin(r.origin);
        }
    }
}

pub fn say_open() {}

pub fn say_version(_: &Path, _: &str) {}

pub fn fonts() -> PathBuf {
    PathBuf::from("/System/Library/Fonts")
}

pub const TEXT_FONT: &str = "SFNS.ttf";
pub const ICON_FONTS: &[&str] = &[];
pub const OTHER_FONTS: &[(&str, &str)] = &[
    ("wide", "Supplemental/Arial Unicode.ttf"),
    ("malayalam", "Supplemental/Malayalam Sangam MN.ttc"),
    ("telugu", "KohinoorTelugu.ttc"),
    ("bangla", "KohinoorBangla.ttc"),
    ("sinhala", "Supplemental/Sinhala Sangam MN.ttc"),
    ("symbols", "Apple Symbols.ttf"),
];

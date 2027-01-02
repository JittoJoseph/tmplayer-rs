//! Windows: folders, the window's frame, power, Explorer, and what Setup left in the registry.

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use libloading::os::windows::LOAD_WITH_ALTERED_SEARCH_PATH;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_SUCCESS, FILETIME, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
use windows::Win32::System::Registry::{RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, GetProcessTimes};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, WM_NCCALCSIZE};
use winit::platform::windows::{CornerPreference, IconExtWindows, WindowAttributesExtWindows, WindowExtWindows};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Icon, Window, WindowAttributes};

pub use libloading::os::windows::Library;

/// What Telegram is told.
pub const SYSTEM: &str = "Windows";
pub const MPV: &str = "libmpv-2.dll";
pub const TDLIB: &str = "tdjson.dll";

/// Opens a library by full path, looking for what it needs beside it and not in the PATH.
pub fn load_library(path: &Path) -> Result<Library, String> {
    unsafe { Library::load_with_flags(path, LOAD_WITH_ALTERED_SEARCH_PATH) }.map_err(|e| format!("{} could not be loaded: {e}", path.display()))
}

/// Where an installed copy has its libraries.
pub fn natives(exe: &Path) -> Option<PathBuf> {
    Some(exe.parent()?.join("natives"))
}

fn folder(variable: &str) -> PathBuf {
    std::env::var_os(variable).unwrap_or_default().into()
}

/// Settings, history and the session.
pub fn home() -> PathBuf {
    folder("LOCALAPPDATA").join("TMPlayer-rs")
}

/// What may be fetched again. On Windows that is in [`home`] with the rest.
pub fn cache() -> PathBuf {
    home().join("cache")
}

/// The other TMPlayer's folder, the one its files are in, and where else its settings may be.
pub fn other_app() -> (PathBuf, PathBuf, PathBuf) {
    let old = folder("LOCALAPPDATA").join("TMPlayer");
    let cache = old.join("Cache").join("cache");
    (old, cache, folder("APPDATA").join("TMPlayer"))
}

pub fn downloads() -> PathBuf {
    folder("USERPROFILE").join("Downloads")
}

pub fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buf, at)
}

/// A sharing or lock violation: another program has the file.
pub fn is_held(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(32 | 33))
}

pub fn keep_screen_on(on: bool) {
    unsafe { SetThreadExecutionState(if on { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS }) };
}

/// Shows a folder, or a file in its folder, in Explorer.
pub fn reveal(path: &Path, select: bool) {
    use std::os::windows::process::CommandExt;
    let mut c = std::process::Command::new("explorer.exe");
    if select {
        c.raw_arg(format!("/select,\"{}\"", path.display()));
    } else {
        let _ = std::fs::create_dir_all(path);
        c.arg(path);
    }
    if let Err(e) = c.spawn() {
        log::warn!("explorer: {e}");
    }
}

/// The processor time this program has had, for the benchmark.
pub fn cpu_seconds() -> f64 {
    let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    let s = |f: FILETIME| (((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64) as f64 / 1e7;
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u).ok() };
    s(k) + s(u)
}

// The window.

/// Whether the app draws the window's buttons and its edges to pull at.
pub const OWN_FRAME: bool = true;

/// Whether going back from a video ends fullscreen too. Here that takes no time.
pub const VIDEO_LEAVES_FULL: bool = true;

/// Whether the window is fullscreen or about to be.
static FULL: AtomicBool = AtomicBool::new(false);

pub fn going_full(full: bool) {
    FULL.store(full, Ordering::Relaxed);
}

/// The artwork goes up to the edge. Windows still does its shadow, corners and snapping.
pub fn frame(look: WindowAttributes, aside: bool) -> WindowAttributes {
    look.with_window_icon(Icon::from_resource(1, None).ok())
        .with_decorations(false)
        .with_undecorated_shadow(true)
        .with_corner_preference(CornerPreference::Round)
        .with_no_redirection_bitmap(true)
        .with_skip_taskbar(aside)
}

pub fn framed(window: &Window) {
    // A line in any colour would stand out against the artwork.
    window.set_border_color(None);
    whole_when_full(window);
}

/// Whether "Animation effects" is off in Windows' settings.
pub fn calm() -> bool {
    let mut on = 1i32;
    let asked = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut on).cast()), Default::default()) };
    asked.is_ok() && on == 0
}

/// The app's own, drawn with the rest of the UI.
pub fn show_buttons(_: &Window, _: bool) {}

/// A maximised window that goes fullscreen still counts as maximised, and winit then leaves the
/// room of the taskbar empty. In fullscreen the picture is to have the whole window.
fn whole_when_full(window: &Window) {
    unsafe extern "system" fn answer(h: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
        if message == WM_NCCALCSIZE && w.0 != 0 && FULL.load(Ordering::Relaxed) {
            return LRESULT(0);
        }
        unsafe { DefSubclassProc(h, message, w, l) }
    }
    if let Ok(RawWindowHandle::Win32(h)) = window.window_handle().map(|h| h.as_raw()) {
        let set = unsafe { SetWindowSubclass(HWND(h.hwnd.get() as *mut c_void), Some(answer), 1, 0) };
        if !set.as_bool() {
            log::warn!("the window could not be subclassed");
        }
    }
}

// Setup.

/// Where Setup wrote itself down. The number is its AppId, in packaging/windows/setup.iss.
const INSTALLED: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{7B0D2C57-5A0E-4C0B-9B1E-2F6C41D7A3E8}_is1");

/// Says that TMPlayer is open, to an uninstaller that asks. Windows forgets it when the program ends.
pub fn say_open() {
    // Kept on purpose: it is to last as long as the program.
    let _ = unsafe { CreateMutexW(None, false, w!("TMPlayer-rs-is-open")) };
}

/// After an update: tells Windows' list of apps which version this is now, if Setup put this copy here.
pub fn say_version(root: &Path, version: &str) {
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, INSTALLED, w!("Inno Setup: App Path"), RRF_RT_REG_SZ, None, Some(text.as_mut_ptr().cast()), Some(&mut size)) };
    let there = String::from_utf16_lossy(&text[..(size as usize / 2).min(text.len())]);
    if r != ERROR_SUCCESS || !Path::new(there.trim_end_matches('\0')).as_os_str().eq_ignore_ascii_case(root.as_os_str()) {
        return;
    }
    let value = HSTRING::from(version);
    let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, INSTALLED, w!("DisplayVersion"), REG_SZ.0, Some(value.as_ptr().cast()), (value.len() as u32 + 1) * 2) };
    if r != ERROR_SUCCESS {
        log::warn!("Windows could not be told the version: {r:?}");
    }
}

// Fonts.

pub fn fonts() -> PathBuf {
    PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into())).join("Fonts")
}

pub const TEXT_FONT: &str = "segoeui.ttf";
pub const ICON_FONTS: &[&str] = &["SegoeIcons.ttf", "segmdl2.ttf"];
/// By a name of ours, for what the first font lacks.
pub const OTHER_FONTS: &[(&str, &str)] =
    &[("indic", "Nirmala.ttc"), ("indic2", "Nirmala.ttf"), ("cjk", "msyh.ttc"), ("korean", "malgun.ttf"), ("emoji", "seguiemj.ttf"), ("symbols", "seguisym.ttf")];

/// The keys for playing and pausing, which are not followed here.
pub struct Media;

impl Media {
    pub fn new(_: impl Fn() + Send + Sync + 'static) -> Media {
        Media
    }

    pub fn pressed(&self) -> Option<super::Press> {
        None
    }

    pub fn tell(&mut self, _: Option<&super::Playing>) {}
}

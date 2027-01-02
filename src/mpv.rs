//! libmpv, loaded at run time, and the one thread that listens to it.
//!
//! The UI never waits for mpv: every command and property change is sent asynchronously, and what
//! mpv reports back lands in [`State`], which the UI reads a copy of when it draws.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;

use parking_lot::Mutex;
use serde::Deserialize;

use crate::os::{self, Library};

pub type Handle = *mut c_void;

pub const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
pub const FORMAT_INT64: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;

pub const EVENT_NONE: c_int = 0;
const EVENT_SHUTDOWN: c_int = 1;
const EVENT_LOG_MESSAGE: c_int = 2;
const EVENT_START_FILE: c_int = 6;
pub const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
pub const EVENT_PLAYBACK_RESTART: c_int = 21;
pub const EVENT_PROPERTY_CHANGE: c_int = 22;

#[repr(C)]
pub struct Event {
    pub id: c_int,
    error: c_int,
    reply: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct EventProperty {
    pub name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct EventLog {
    prefix: *const c_char,
    level: *const c_char,
    text: *const c_char,
    log_level: c_int,
}

#[repr(C)]
struct EventEndFile {
    reason: c_int,
    error: c_int,
}

/// `mpv_render_param`.
#[repr(C)]
pub struct RenderParam {
    pub kind: c_int,
    pub data: *mut c_void,
}

/// `mpv_stream_cb_info`.
#[repr(C)]
pub struct StreamInfo {
    pub cookie: *mut c_void,
    pub read: Option<unsafe extern "C" fn(*mut c_void, *mut c_char, u64) -> i64>,
    pub seek: Option<unsafe extern "C" fn(*mut c_void, i64) -> i64>,
    pub size: Option<unsafe extern "C" fn(*mut c_void) -> i64>,
    pub close: Option<unsafe extern "C" fn(*mut c_void)>,
    pub cancel: Option<unsafe extern "C" fn(*mut c_void)>,
}

pub type StreamOpen = unsafe extern "C" fn(*mut c_void, *mut c_char, *mut StreamInfo) -> c_int;

macro_rules! api {
    ($($field:ident = $name:literal : fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        pub struct Api { _lib: Library, $(#[allow(dead_code)] pub $field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl Api {
            pub unsafe fn load(lib: Library) -> Result<Api, libloading::Error> {
                unsafe { Ok(Api { $($field: *lib.get($name)?,)* _lib: lib }) }
            }
        }
    };
}

api! {
    create = b"mpv_create\0": fn() -> Handle;
    initialize = b"mpv_initialize\0": fn(Handle) -> c_int;
    destroy = b"mpv_terminate_destroy\0": fn(Handle);
    set_option_string = b"mpv_set_option_string\0": fn(Handle, *const c_char, *const c_char) -> c_int;
    set_property_async = b"mpv_set_property_async\0": fn(Handle, u64, *const c_char, c_int, *mut c_void) -> c_int;
    get_property_string = b"mpv_get_property_string\0": fn(Handle, *const c_char) -> *mut c_char;
    command_async = b"mpv_command_async\0": fn(Handle, u64, *const *const c_char) -> c_int;
    observe = b"mpv_observe_property\0": fn(Handle, u64, *const c_char, c_int) -> c_int;
    wait_event = b"mpv_wait_event\0": fn(Handle, f64) -> *mut Event;
    wakeup = b"mpv_wakeup\0": fn(Handle);
    request_log = b"mpv_request_log_messages\0": fn(Handle, *const c_char) -> c_int;
    error_string = b"mpv_error_string\0": fn(c_int) -> *const c_char;
    free = b"mpv_free\0": fn(*mut c_void);
    set_wakeup = b"mpv_set_wakeup_callback\0": fn(Handle, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
    render_create = b"mpv_render_context_create\0": fn(*mut Handle, Handle, *const RenderParam) -> c_int;
    render_set_update = b"mpv_render_context_set_update_callback\0": fn(Handle, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
    render_update = b"mpv_render_context_update\0": fn(Handle) -> u64;
    render = b"mpv_render_context_render\0": fn(Handle, *const RenderParam) -> c_int;
    render_free = b"mpv_render_context_free\0": fn(Handle);
    render_report_swap = b"mpv_render_context_report_swap\0": fn(Handle);
    stream_add = b"mpv_stream_cb_add_ro\0": fn(Handle, *const c_char, *mut c_void, StreamOpen) -> c_int;
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "kebab-case")]
pub struct Track {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub selected: bool,
    pub external: bool,
    pub albumart: bool,
    pub demux_channel_count: Option<i64>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Chapter {
    pub title: Option<String>,
    pub time: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum End {
    Finished,
    Stopped,
    Failed(String),
}

#[derive(Clone, Debug, Default)]
pub struct State {
    /// Counts files opened, so an answer about the last one is not taken for this one.
    pub generation: u64,
    pub loaded: bool,
    pub ended: Option<End>,
    pub time: f64,
    pub duration: f64,
    pub cache_time: f64,
    pub paused: bool,
    pub buffering: bool,
    pub seeking: bool,
    pub volume: f64,
    pub muted: bool,
    pub speed: f64,
    pub swapchain: i64,
    pub hwdec: String,
    pub tracks: Arc<Vec<Track>>,
    pub chapters: Arc<Vec<Chapter>>,
    pub sub_delay: f64,
    pub stats: std::collections::BTreeMap<String, String>,
}

pub struct Inner {
    pub api: Api,
    pub handle: Handle,
}
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

impl Inner {
    fn error(&self, code: c_int) -> String {
        unsafe { CStr::from_ptr((self.api.error_string)(code)).to_string_lossy().into_owned() }
    }

    pub fn set(&self, name: &str, value: &str) {
        let (name, value) = (c(name), c(value));
        let mut p = value.as_ptr();
        unsafe {
            (self.api.set_property_async)(
                self.handle,
                0,
                name.as_ptr(),
                FORMAT_STRING,
                &mut p as *mut _ as *mut c_void,
            );
        }
    }
}

pub struct Mpv {
    inner: Arc<Inner>,
    state: Arc<Mutex<State>>,
    events: Option<JoinHandle<()>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    natives: std::path::PathBuf,
}

pub fn c(s: &str) -> CString {
    CString::new(s.replace('\0', "")).expect("no zero bytes")
}

/// What is watched, and how mpv hands it over.
const WATCHED: &[(&str, c_int)] = &[
    ("time-pos", FORMAT_DOUBLE),
    ("duration", FORMAT_DOUBLE),
    ("demuxer-cache-time", FORMAT_DOUBLE),
    ("pause", FORMAT_FLAG),
    ("paused-for-cache", FORMAT_FLAG),
    ("seeking", FORMAT_FLAG),
    ("volume", FORMAT_DOUBLE),
    ("mute", FORMAT_FLAG),
    ("speed", FORMAT_DOUBLE),
    ("sub-delay", FORMAT_DOUBLE),
    ("display-swapchain", FORMAT_INT64),
    ("hwdec-current", FORMAT_STRING),
    ("track-list", FORMAT_STRING),
    ("chapter-list", FORMAT_STRING),
];

/// Only for the numbers a viewer can ask to see; they never wake the UI.
const STATS: &[&str] = &["video-format", "width", "height", "container-fps", "frame-drop-count", "decoder-frame-drop-count"];

impl Mpv {
    /// `wake` is called from mpv's thread when something the UI shows has changed. Its argument is
    /// true for the clock alone, which ticks with every frame and need not redraw a hidden UI.
    pub fn new(
        natives: &Path,
        options: &[(&str, String)],
        wake: impl Fn(bool) + Send + 'static,
    ) -> Result<Mpv, String> {
        let lib = os::load_library(&natives.join(os::MPV))?;
        let api = unsafe { Api::load(lib) }.map_err(|e| format!("libmpv is not the version this app needs: {e}"))?;
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err("libmpv could not start".into());
        }
        let inner = Arc::new(Inner { api, handle });
        for (name, value) in options {
            let r = unsafe { (inner.api.set_option_string)(handle, c(name).as_ptr(), c(value).as_ptr()) };
            if r < 0 {
                log::warn!("mpv option {name}={value}: {}", inner.error(r));
            }
        }
        let r = unsafe { (inner.api.initialize)(handle) };
        if r < 0 {
            let e = inner.error(r);
            unsafe { (inner.api.destroy)(handle) };
            return Err(format!("libmpv could not start: {e}"));
        }
        unsafe {
            (inner.api.request_log)(handle, c"warn".as_ptr());
            for (name, format) in WATCHED {
                (inner.api.observe)(handle, 0, c(name).as_ptr(), *format);
            }
        }
        for name in STATS {
            unsafe { (inner.api.observe)(handle, 0, c(name).as_ptr(), FORMAT_STRING) };
        }
        let state = Arc::new(Mutex::new(State { speed: 1.0, volume: 100.0, ..Default::default() }));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let events = {
            let (inner, state, stop) = (inner.clone(), state.clone(), stop.clone());
            std::thread::Builder::new()
                .name("mpv events".into())
                .spawn(move || listen(&inner, &state, &stop, wake))
                .map_err(|e| e.to_string())?
        };
        Ok(Mpv { inner, state, events: Some(events), stop, natives: natives.into() })
    }

    /// For a part that draws with mpv. It has to be gone before this is.
    #[cfg(target_os = "macos")]
    pub fn inner(&self) -> Arc<Inner> {
        self.inner.clone()
    }

    /// The folder libmpv is in.
    pub fn natives(&self) -> &Path {
        &self.natives
    }

    pub fn state(&self) -> State {
        self.state.lock().clone()
    }

    /// Shows `time` as the place already, until mpv reports its own after a seek.
    pub fn expect(&self, time: f64) {
        self.state.lock().time = time;
    }

    pub fn command(&self, args: &[&str]) {
        let owned: Vec<CString> = args.iter().map(|a| c(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        let r = unsafe { (self.inner.api.command_async)(self.inner.handle, 0, ptrs.as_ptr()) };
        if r < 0 {
            log::warn!("mpv {}: {}", args.first().unwrap_or(&""), self.inner.error(r));
        }
    }

    pub fn set(&self, name: &str, value: &str) {
        self.inner.set(name, value);
    }

    /// Asks mpv and waits for the answer. For tests and reports only, never for the UI.
    pub fn get(&self, name: &str) -> Option<String> {
        unsafe {
            let p = (self.inner.api.get_property_string)(self.inner.handle, c(name).as_ptr());
            if p.is_null() {
                return None;
            }
            let s = CStr::from_ptr(p).to_string_lossy().into_owned();
            (self.inner.api.free)(p as *mut c_void);
            Some(s)
        }
    }

    /// Lets mpv open `protocol://` addresses through `open`.
    ///
    /// # Safety
    /// `user` must stay valid for as long as this player lives.
    pub unsafe fn add_protocol(&self, protocol: &str, user: *mut c_void, open: StreamOpen) -> Result<(), String> {
        let r = unsafe { (self.inner.api.stream_add)(self.inner.handle, c(protocol).as_ptr(), user, open) };
        if r < 0 { Err(self.inner.error(r)) } else { Ok(()) }
    }

    pub fn open(&self, url: &str, start: f64) -> u64 {
        let generation = {
            let mut s = self.state.lock();
            s.generation += 1;
            s.loaded = false;
            s.ended = None;
            (s.time, s.duration, s.cache_time) = (start, 0.0, 0.0);
            s.tracks = Default::default();
            s.chapters = Default::default();
            s.generation
        };
        self.set("start", &format!("{start:.3}"));
        self.set("pause", "no");
        self.command(&["loadfile", url, "replace"]);
        generation
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        unsafe { (self.inner.api.wakeup)(self.inner.handle) };
        if let Some(t) = self.events.take() {
            let _ = t.join();
        }
        unsafe { (self.inner.api.destroy)(self.inner.handle) };
    }
}

fn listen(inner: &Inner, state: &Mutex<State>, stop: &std::sync::atomic::AtomicBool, wake: impl Fn(bool)) {
    loop {
        let event = unsafe { &*(inner.api.wait_event)(inner.handle, -1.0) };
        if stop.load(std::sync::atomic::Ordering::Acquire) || event.id == EVENT_SHUTDOWN {
            return;
        }
        match event.id {
            EVENT_LOG_MESSAGE => unsafe {
                let m = &*(event.data as *const EventLog);
                let text = |p| CStr::from_ptr(p).to_string_lossy();
                log::warn!("mpv/{}: {}", text(m.prefix), text(m.text).trim_end());
            },
            EVENT_START_FILE => {
                let mut s = state.lock();
                s.loaded = false;
                s.ended = None;
                drop(s);
                wake(false);
            }
            EVENT_FILE_LOADED => {
                state.lock().loaded = true;
                wake(false);
            }
            EVENT_END_FILE => {
                let e = unsafe { &*(event.data as *const EventEndFile) };
                // 0 end of file, 2 stopped, 3 quit, 4 error, 5 redirect to another entry.
                let end = match e.reason {
                    0 => End::Finished,
                    4 => End::Failed(inner.error(e.error)),
                    _ => End::Stopped,
                };
                let mut s = state.lock();
                s.loaded = false;
                s.ended = Some(end);
                drop(s);
                wake(false);
            }
            EVENT_PROPERTY_CHANGE => {
                let p = unsafe { &*(event.data as *const EventProperty) };
                let clock_only = unsafe { property(&mut state.lock(), p) };
                wake(clock_only);
            }
            _ => {}
        }
    }
}

impl EventProperty {
    /// A property watched as a number, or as text.
    pub unsafe fn number(&self) -> Option<i64> {
        (!self.data.is_null() && self.format == FORMAT_INT64).then(|| unsafe { *(self.data as *const i64) })
    }

    pub unsafe fn text(&self) -> Option<String> {
        (!self.data.is_null() && self.format == FORMAT_STRING).then(|| unsafe { CStr::from_ptr(*(self.data as *const *const c_char)).to_string_lossy().into_owned() })
    }
}

/// Takes one reported value. An absent one (format 0) falls back to what "nothing" means for it.
unsafe fn property(s: &mut State, p: &EventProperty) -> bool {
    let name = unsafe { CStr::from_ptr(p.name) }.to_str().unwrap_or("");
    let has = !p.data.is_null();
    let number = || if has && p.format == FORMAT_DOUBLE { Some(unsafe { *(p.data as *const f64) }) } else { None };
    let flag = || has && p.format == FORMAT_FLAG && unsafe { *(p.data as *const c_int) } != 0;
    let text = || {
        if has && p.format == FORMAT_STRING {
            unsafe { CStr::from_ptr(*(p.data as *const *const c_char)).to_string_lossy().into_owned() }
        } else {
            String::new()
        }
    };
    match name {
        "time-pos" => {
            if let Some(t) = number() {
                s.time = t;
            }
            return true;
        }
        "demuxer-cache-time" => {
            s.cache_time = number().unwrap_or(0.0);
            return true;
        }
        "duration" => s.duration = number().unwrap_or(0.0),
        "pause" => s.paused = flag(),
        "paused-for-cache" => s.buffering = flag(),
        "seeking" => s.seeking = flag(),
        "volume" => s.volume = number().unwrap_or(s.volume),
        "mute" => s.muted = flag(),
        "speed" => s.speed = number().unwrap_or(1.0),
        "sub-delay" => s.sub_delay = number().unwrap_or(0.0),
        "display-swapchain" => {
            s.swapchain = if has && p.format == FORMAT_INT64 { unsafe { *(p.data as *const i64) } } else { 0 }
        }
        "hwdec-current" => s.hwdec = text(),
        "track-list" => s.tracks = Arc::new(serde_json::from_str(&text()).unwrap_or_default()),
        "chapter-list" => s.chapters = Arc::new(serde_json::from_str(&text()).unwrap_or_default()),
        other if STATS.contains(&other) => {
            s.stats.insert(other.into(), text());
            return true;
        }
        _ => {}
    }
    false
}

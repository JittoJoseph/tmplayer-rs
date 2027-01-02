//! mpv's picture on macOS, where it has no surface of its own to give away.
//!
//! mpv draws with OpenGL into an [IOSurface], memory of the graphics chip that macOS' compositor can
//! show as it is. VideoToolbox decodes into the same kind of memory, so a frame is never copied
//! through the processor. There are a few surfaces: one on screen, and one to draw the next into.
//!
//! All of it happens on one thread. It sleeps until mpv says there is a frame, and mpv then holds
//! it until the frame is due. What waits for nobody is the UI.
//!
//! mpv paces the picture by the screen, of whose every refresh it is told. That wakes the processor
//! up to 120 times a second, so it ends soon after the last frame, as it does in IINA. While nobody
//! sees the window, frames are taken from mpv and not drawn.
//!
//! [IOSurface]: https://developer.apple.com/documentation/iosurface

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString};
use objc2_core_graphics::{kCGColorSpaceSRGB, CGColorSpace};
use objc2_io_surface::{kIOSurfaceBytesPerElement, kIOSurfaceColorSpace, kIOSurfaceHeight, kIOSurfacePixelFormat, kIOSurfaceWidth, IOSurfaceRef};
use objc2_quartz_core::{CALayer, CATransaction};
use parking_lot::{Condvar, Mutex};

use crate::gfx::at_once;
use crate::mpv::{Handle, Inner, Mpv, RenderParam};

type Gl = *mut c_void;

#[repr(C)]
struct GlInit {
    get: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    user: *mut c_void,
}

/// `mpv_opengl_fbo`.
#[repr(C)]
struct Target {
    fbo: c_int,
    w: c_int,
    h: c_int,
    format: c_int,
}

const API_TYPE: c_int = 1;
const GL_INIT: c_int = 2;
const GL_TARGET: c_int = 3;
const WAIT_TILL_DUE: c_int = 12;
const DO_NOT_DRAW: c_int = 13;
/// What `mpv_render_context_update` says when there is something to draw.
const FRAME: u64 = 1;
/// After so long without a frame mpv is no longer told of the screen's refreshes.
const REST: Duration = Duration::from_secs(3);

const RENDERER: u32 = 0x1F01;
const RECTANGLE: u32 = 0x84F5;
const FRAMEBUFFER: u32 = 0x8D40;
const COLOR: u32 = 0x8CE0;
const COMPLETE: u32 = 0x8CD5;
const RGBA: u32 = 0x1908;
const RGBA8: u32 = 0x8058;
const BGRA: u32 = 0x80E1;
const PACKED: u32 = 0x8367;

#[link(name = "OpenGL", kind = "framework")]
unsafe extern "C" {
    fn CGLChoosePixelFormat(wanted: *const c_int, out: *mut Gl, count: *mut c_int) -> c_int;
    fn CGLDestroyPixelFormat(format: Gl) -> c_int;
    fn CGLCreateContext(format: Gl, share: Gl, out: *mut Gl) -> c_int;
    fn CGLDestroyContext(context: Gl) -> c_int;
    fn CGLSetCurrentContext(context: Gl) -> c_int;
    fn CGLTexImageIOSurface2D(context: Gl, target: u32, internal: u32, w: i32, h: i32, format: u32, kind: u32, surface: *const c_void, plane: u32) -> c_int;
    fn glGenTextures(n: i32, out: *mut u32);
    fn glDeleteTextures(n: i32, all: *const u32);
    fn glBindTexture(target: u32, texture: u32);
    fn glGenFramebuffers(n: i32, out: *mut u32);
    fn glDeleteFramebuffers(n: i32, all: *const u32);
    fn glBindFramebuffer(target: u32, fbo: u32);
    fn glFramebufferTexture2D(target: u32, at: u32, kind: u32, texture: u32, level: i32);
    fn glCheckFramebufferStatus(target: u32) -> u32;
    fn glFlush();
    fn glGetString(name: u32) -> *const c_char;
}

#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    fn IOSurfaceIsInUse(surface: *const c_void) -> u8;
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVDisplayLinkCreateWithActiveCGDisplays(out: *mut *mut c_void) -> i32;
    fn CVDisplayLinkSetOutputCallback(link: *mut c_void, call: unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void, u64, *mut u64, *mut c_void) -> i32, user: *mut c_void) -> i32;
    fn CVDisplayLinkSetCurrentCGDisplay(link: *mut c_void, display: u32) -> i32;
    fn CVDisplayLinkStart(link: *mut c_void) -> i32;
    fn CVDisplayLinkStop(link: *mut c_void) -> i32;
    fn CVDisplayLinkRelease(link: *mut c_void);
    fn CVDisplayLinkGetNominalOutputVideoRefreshPeriod(link: *mut c_void) -> Period;
}

/// `CVTime`.
#[repr(C)]
struct Period {
    value: i64,
    scale: i32,
    flags: i32,
}

/// The beginning of `CVTimeStamp`.
#[repr(C)]
struct Stamp {
    version: u32,
    scale: i32,
    time: i64,
    host: u64,
    rate: f64,
    period: i64,
}

/// How often a screen shows a new picture, as mpv's own window on a Mac has it: 60 where nobody
/// knows, as in a virtual machine.
fn hertz(p: &Period) -> f64 {
    const UNKNOWN: i32 = 1;
    let hz = p.scale as f64 / p.value as f64;
    if p.flags & UNKNOWN == 0 && (1.0..=1000.0).contains(&hz) { hz } else { 60.0 }
}

#[derive(Default)]
struct Wish {
    /// mpv has something to say.
    news: bool,
    size: (u32, u32),
    resized: bool,
    screen: Option<u32>,
    /// The screen has another rhythm now.
    rhythm: bool,
    hidden: bool,
    end: bool,
}

#[derive(Default)]
struct Shared {
    wish: Mutex<Wish>,
    bell: Condvar,
}

impl Shared {
    fn ask(&self, what: impl FnOnce(&mut Wish)) {
        what(&mut self.wish.lock());
        self.bell.notify_one();
    }
}

pub struct Video {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

/// A layer may be changed from any thread within a transaction; it is only not marked so.
struct Layer(Retained<CALayer>);
unsafe impl Send for Layer {}

impl Video {
    pub fn start(mpv: &Mpv, layer: &Retained<CALayer>, size: (u32, u32)) -> Result<Video, String> {
        let shared = Arc::new(Shared::default());
        shared.wish.lock().size = size;
        let (say, hear) = crossbeam_channel::bounded(1);
        let (inner, layer, with) = (mpv.inner(), Layer(layer.clone()), shared.clone());
        let thread = std::thread::Builder::new()
            .name("video".into())
            .spawn(move || {
                let layer = layer;
                match autoreleasepool(|_| Painter::new(inner, &with)) {
                    Ok(mut p) => {
                        let _ = say.send(Ok(()));
                        p.run(&with, &layer.0);
                    }
                    Err(e) => drop(say.send(Err(e))),
                }
            })
            .map_err(|e| e.to_string())?;
        let v = Video { shared, thread: Some(thread) };
        hear.recv().unwrap_or_else(|_| Err("the video thread ended".into()))?;
        Ok(v)
    }

    pub fn resize(&self, size: (u32, u32)) {
        self.shared.ask(|w| (w.size, w.resized) = (size, true));
    }

    pub fn on_screen(&self, display: u32) {
        self.shared.ask(|w| w.screen = Some(display));
    }
}

impl Video {
    /// What it has not drawn in the meantime it draws when the window is back.
    pub fn hidden(&self, hidden: bool) {
        self.shared.ask(|w| (w.hidden, w.resized) = (hidden, w.resized || w.hidden && !hidden));
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        self.shared.ask(|w| w.end = true);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A surface, and the way for OpenGL to draw into it.
struct Surface {
    surface: CFRetained<IOSurfaceRef>,
    texture: u32,
    fbo: u32,
    size: (u32, u32),
}

impl Surface {
    fn new(gl: Gl, size: (u32, u32)) -> Result<Surface, String> {
        let number = |n: i64| CFNumber::new_i64(n);
        let (w, h, four, format) = (number(size.0 as i64), number(size.1 as i64), number(4), number(u32::from_be_bytes(*b"BGRA") as i64));
        let wanted = unsafe {
            CFDictionary::<CFString, CFNumber>::from_slices(
                &[kIOSurfaceWidth, kIOSurfaceHeight, kIOSurfaceBytesPerElement, kIOSurfacePixelFormat],
                &[&*w, &*h, &*four, &*format],
            )
        };
        let surface = unsafe { IOSurfaceRef::new(wanted.as_opaque()) }.ok_or("there is no room for the video")?;
        // Without it the colours would be taken for the screen's own, and come out too strong.
        if let Some(space) = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).and_then(|s| s.property_list()) {
            unsafe { surface.set_value(kIOSurfaceColorSpace, &space) };
        }
        let mut s = Surface { surface, texture: 0, fbo: 0, size };
        unsafe {
            glGenTextures(1, &mut s.texture);
            glBindTexture(RECTANGLE, s.texture);
            let r = CGLTexImageIOSurface2D(gl, RECTANGLE, RGBA, size.0 as i32, size.1 as i32, BGRA, PACKED, s.at(), 0);
            glBindTexture(RECTANGLE, 0);
            if r != 0 {
                return Err(format!("OpenGL takes no surface: {r}"));
            }
            glGenFramebuffers(1, &mut s.fbo);
            glBindFramebuffer(FRAMEBUFFER, s.fbo);
            glFramebufferTexture2D(FRAMEBUFFER, COLOR, RECTANGLE, s.texture, 0);
            let state = glCheckFramebufferStatus(FRAMEBUFFER);
            glBindFramebuffer(FRAMEBUFFER, 0);
            if state != COMPLETE {
                return Err(format!("OpenGL cannot draw into a surface: {state:#x}"));
            }
        }
        Ok(s)
    }

    fn at(&self) -> *const c_void {
        (&raw const *self.surface).cast()
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            glDeleteFramebuffers(1, &self.fbo);
            glDeleteTextures(1, &self.texture);
        }
    }
}

struct Painter {
    mpv: Arc<Inner>,
    gl: Gl,
    render: Handle,
    /// Tells mpv of every refresh of the screen, by which it paces the picture.
    link: *mut c_void,
    beating: bool,
    /// What mpv was last told of the screen.
    hz: f64,
    beat: *mut Beat,
    shared: *const Shared,
    surfaces: Vec<Surface>,
    shown: usize,
    /// For the log: how many frames were drawn, and how many nobody would have seen.
    drawn: u64,
    unseen: u64,
}

/// What the display link is given.
struct Beat {
    call: unsafe extern "C" fn(Handle),
    render: Handle,
    shared: *const Shared,
    period: AtomicI64,
    count: AtomicU64,
}

unsafe extern "C" fn on_news(user: *mut c_void) {
    unsafe { &*(user as *const Shared) }.ask(|w| w.news = true);
}

unsafe extern "C" fn on_beat(_: *mut c_void, _: *const c_void, next: *const c_void, _: u64, _: *mut u64, user: *mut c_void) -> i32 {
    let b = unsafe { &*(user as *const Beat) };
    unsafe { (b.call)(b.render) };
    b.count.fetch_add(1, Ordering::Relaxed);
    // The same screen may be set to another rate at any time.
    if let Some(t) = unsafe { (next as *const Stamp).as_ref() } {
        if b.period.swap(t.period, Ordering::Relaxed) != t.period {
            unsafe { &*b.shared }.ask(|w| w.rhythm = true);
        }
    }
    0
}

unsafe extern "C" fn find(_: *mut c_void, name: *const c_char) -> *mut c_void {
    unsafe { libc::dlsym(libc::RTLD_DEFAULT, name) }
}

fn gl_context() -> Result<Gl, String> {
    // OpenGL 3.2, on the graphics chip, or else whatever there is: a virtual machine may have none.
    const PROFILE: [c_int; 2] = [99, 0x3200];
    const ACCELERATED: c_int = 73;
    const DOUBLE: c_int = 5;
    for more in [&[ACCELERATED, DOUBLE][..], &[DOUBLE][..], &[][..]] {
        let wanted: Vec<c_int> = PROFILE.iter().chain(more).copied().chain([0]).collect();
        let (mut format, mut n, mut gl) = (std::ptr::null_mut(), 0, std::ptr::null_mut());
        unsafe {
            if CGLChoosePixelFormat(wanted.as_ptr(), &mut format, &mut n) != 0 || format.is_null() {
                continue;
            }
            let r = CGLCreateContext(format, std::ptr::null_mut(), &mut gl);
            CGLDestroyPixelFormat(format);
            if r == 0 && !gl.is_null() {
                return Ok(gl);
            }
        }
    }
    Err("OpenGL could not start".into())
}

impl Painter {
    fn new(mpv: Arc<Inner>, shared: &Arc<Shared>) -> Result<Painter, String> {
        let gl = gl_context()?;
        unsafe { CGLSetCurrentContext(gl) };
        let name = unsafe { glGetString(RENDERER) };
        if !name.is_null() {
            let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
            log::info!("the video is drawn by {name}");
            // Without a graphics chip, as in a virtual machine, macOS draws with the processor. mpv's
            // usual shaders are slow there, and leave out parts of the picture or all of it.
            if name.contains("Software") {
                let r = unsafe { (mpv.api.set_option_string)(mpv.handle, c"gpu-dumb-mode".as_ptr(), c"yes".as_ptr()) };
                if r < 0 {
                    log::warn!("mpv does not take the simple way to draw: {r}");
                }
            }
        }
        // From here on what was made goes with it.
        let mut p = Painter { mpv, gl, render: std::ptr::null_mut(), link: std::ptr::null_mut(), beating: false, hz: 0.0, beat: std::ptr::null_mut(), shared: std::ptr::null(), surfaces: vec![], shown: 0, drawn: 0, unseen: 0 };
        let api = &p.mpv.api;
        let mut init = GlInit { get: find, user: std::ptr::null_mut() };
        let wanted = [
            RenderParam { kind: API_TYPE, data: c"opengl".as_ptr() as *mut c_void },
            RenderParam { kind: GL_INIT, data: (&raw mut init).cast() },
            RenderParam { kind: 0, data: std::ptr::null_mut() },
        ];
        let mut render = std::ptr::null_mut();
        let r = unsafe { (api.render_create)(&mut render, p.mpv.handle, wanted.as_ptr()) };
        if r < 0 {
            return Err(format!("mpv cannot draw: {}", unsafe { CStr::from_ptr((api.error_string)(r)) }.to_string_lossy()));
        }
        p.render = render;
        p.shared = Arc::into_raw(shared.clone());
        unsafe { (p.mpv.api.render_set_update)(render, Some(on_news), p.shared as *mut c_void) };
        p.beat = Box::into_raw(Box::new(Beat { call: p.mpv.api.render_report_swap, render, shared: p.shared, period: AtomicI64::new(0), count: AtomicU64::new(0) }));
        unsafe {
            if CVDisplayLinkCreateWithActiveCGDisplays(&mut p.link) == 0 && !p.link.is_null() {
                CVDisplayLinkSetOutputCallback(p.link, on_beat, p.beat.cast());
            } else {
                log::warn!("the screen's refresh cannot be followed");
            }
        }
        p.follow();
        Ok(p)
    }

    /// Has mpv told of every refresh. Once it was told of one, it waits for the next with each frame.
    fn follow(&mut self) {
        if !self.beating && !self.link.is_null() {
            self.beating = unsafe { CVDisplayLinkStart(self.link) } == 0;
        }
    }

    /// Not with the wish held: this waits for a call under way, which may want it.
    fn rest(&mut self) {
        if std::mem::take(&mut self.beating) {
            unsafe { CVDisplayLinkStop(self.link) };
            log::debug!("the screen is not followed while nothing moves");
        }
    }

    fn tell_rhythm(&mut self) {
        if self.link.is_null() {
            return;
        }
        let hz = hertz(&unsafe { CVDisplayLinkGetNominalOutputVideoRefreshPeriod(self.link) });
        if (hz - self.hz).abs() > 0.01 {
            self.hz = hz;
            log::info!("the screen shows {hz:.3} pictures a second");
            self.mpv.set("display-fps-override", &format!("{hz:.3}"));
        }
    }

    fn run(&mut self, shared: &Shared, layer: &CALayer) {
        loop {
            let (news, size, resized, screen, rhythm, hidden) = {
                let mut w = shared.wish.lock();
                let mut still = false;
                while !still && !(w.news || w.resized || w.end || w.rhythm || w.screen.is_some()) {
                    if self.beating {
                        still = shared.bell.wait_for(&mut w, REST).timed_out();
                    } else {
                        shared.bell.wait(&mut w);
                    }
                }
                if w.end {
                    return;
                }
                if still {
                    drop(w);
                    self.rest();
                    continue;
                }
                (std::mem::take(&mut w.news), w.size, std::mem::take(&mut w.resized), w.screen.take(), std::mem::take(&mut w.rhythm), w.hidden)
            };
            if let Some(s) = screen.filter(|_| !self.link.is_null()) {
                unsafe { CVDisplayLinkSetCurrentCGDisplay(self.link, s) };
            }
            if screen.is_some() || rhythm {
                self.tell_rhythm();
            }
            let frame = news && unsafe { (self.mpv.api.render_update)(self.render) } & FRAME != 0;
            if frame {
                self.follow();
            }
            if hidden {
                if frame {
                    self.pass();
                }
                continue;
            }
            if !(frame || resized) || size.0 == 0 || size.1 == 0 {
                continue;
            }
            autoreleasepool(|_| {
                if let Err(e) = self.paint(size, layer) {
                    log::error!("video: {e}");
                }
            });
        }
    }

    /// A surface of this size that nobody looks at.
    fn free(&mut self, size: (u32, u32)) -> Result<usize, String> {
        if self.surfaces.first().is_some_and(|s| s.size != size) {
            // The compositor keeps the one it shows for as long as it needs it.
            self.surfaces.clear();
            self.shown = usize::MAX;
        }
        let n = self.surfaces.len();
        let idle = (1..=n).map(|i| self.shown.wrapping_add(i) % n).find(|i| *i != self.shown && unsafe { IOSurfaceIsInUse(self.surfaces[*i].at()) } == 0);
        match idle {
            Some(i) => Ok(i),
            None if n < 5 => {
                self.surfaces.push(Surface::new(self.gl, size)?);
                Ok(n)
            }
            None => Ok(self.shown.wrapping_add(1) % n),
        }
    }

    /// Takes a frame from mpv that nobody would see. Its clock and its sound go on.
    fn pass(&mut self) {
        let (mut yes, mut no): (c_int, c_int) = (1, 0);
        let how = [
            RenderParam { kind: DO_NOT_DRAW, data: (&raw mut yes).cast() },
            RenderParam { kind: WAIT_TILL_DUE, data: (&raw mut no).cast() },
            RenderParam { kind: 0, data: std::ptr::null_mut() },
        ];
        unsafe { (self.mpv.api.render)(self.render, how.as_ptr()) };
        self.unseen += 1;
    }

    fn paint(&mut self, size: (u32, u32), layer: &CALayer) -> Result<(), String> {
        let i = self.free(size)?;
        let s = &self.surfaces[i];
        let mut target = Target { fbo: s.fbo as c_int, w: size.0 as c_int, h: size.1 as c_int, format: RGBA8 as c_int };
        // A surface begins at the top, as mpv draws when it is not told to turn the picture over.
        let how = [RenderParam { kind: GL_TARGET, data: (&raw mut target).cast() }, RenderParam { kind: 0, data: std::ptr::null_mut() }];
        let r = unsafe { (self.mpv.api.render)(self.render, how.as_ptr()) };
        if r < 0 {
            return Err(format!("mpv did not draw: {r}"));
        }
        unsafe { glFlush() };
        let object: &AnyObject = unsafe { &*(s.at() as *const AnyObject) };
        at_once(|| unsafe { layer.setContents(Some(object)) });
        // This thread has no event loop that would send it on its way.
        CATransaction::flush();
        self.shown = i;
        self.drawn += 1;
        Ok(())
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        unsafe {
            if !self.link.is_null() {
                // Waits for a call that is under way.
                CVDisplayLinkStop(self.link);
                CVDisplayLinkRelease(self.link);
            }
            if let Some(b) = self.beat.as_ref() {
                log::debug!("video: {} frames drawn, {} unseen, {} refreshes followed", self.drawn, self.unseen, b.count.load(Ordering::Relaxed));
            }
            CGLSetCurrentContext(self.gl);
            if !self.render.is_null() {
                (self.mpv.api.render_free)(self.render);
            }
            if !self.beat.is_null() {
                drop(Box::from_raw(self.beat));
            }
            if !self.shared.is_null() {
                drop(Arc::from_raw(self.shared));
            }
            self.surfaces.clear();
            CGLSetCurrentContext(std::ptr::null_mut());
            CGLDestroyContext(self.gl);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_says_how_often_it_shows_a_picture() {
        let of = |value, scale, flags| hertz(&Period { value, scale, flags });
        assert_eq!(of(1, 120, 0), 120.0);
        assert!((of(1001, 24_000, 0) - 23.976).abs() < 0.001);
        // One that does not know, and nonsense.
        for (value, scale, flags) in [(0, 0, 1), (1, 50, 1), (0, 60, 0), (-1, 60, 0), (1, i32::MAX, 0), (i64::MAX, 1, 0)] {
            assert_eq!(of(value, scale, flags), 60.0);
        }
    }
}

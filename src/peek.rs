//! Small pictures of other places in the video that plays, for the pointer over the seek bar.
//!
//! A second libmpv makes them, one at a time and only when asked: no sound, no subtitles, nothing
//! read ahead, the nearest keyframe and no other, drawn small into memory. It starts with the
//! first look and goes when nobody has looked for a while. The player that plays knows nothing
//! of it. (thumbfast does the same for mpv's own window, with a second process.)

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};

use crate::mpv::{self, c, Api, EventProperty, Handle, RenderParam};
use crate::os;
use crate::stream::{self, Hub};

/// The most a picture measures, in pixels. A row is a whole number of 64 bytes, as mpv wants it.
const WIDE: usize = 448;
const TALL: usize = 256;
/// How many are kept, at under half a megabyte each.
const KEPT: usize = 90;
/// A pointer that rests this long means the place it is at.
const REST: Duration = Duration::from_millis(140);
const IDLE: Duration = Duration::from_secs(20);
/// The longest one picture may take, its download included.
const LONGEST: Duration = Duration::from_secs(9);
/// A place that gave nothing is tried again after this.
const AGAIN: Duration = Duration::from_secs(5);

pub enum Glimpse {
    Picture(TextureHandle),
    /// On its way, with its width over its height.
    Coming(f32),
    Nothing,
}

enum Made {
    Picture(ColorImage),
    Nothing,
}

enum Say {
    /// A picture of this place, by its number and its time.
    Want(u32, f64),
    /// The pointer left.
    Rest,
    /// mpv has something to tell, or to draw.
    Events,
    Draw,
    Stop,
}

struct Kept {
    picture: Option<TextureHandle>,
    at: Instant,
    used: u64,
}

pub struct Peek {
    say: Sender<Say>,
    made: Receiver<(u32, Made)>,
    kept: HashMap<u32, Kept>,
    hub: Arc<Hub>,
    /// Seconds from one place to the next: a picture stands for all of that.
    step: f64,
    /// The place the pointer was at last.
    at: u32,
    asked: Option<u32>,
    seen: Instant,
    shape: f32,
    count: u64,
}

impl Peek {
    pub fn new(natives: &Path, hub: Arc<Hub>, file: i32, address: &str, duration: f64, wake: impl Fn() + Send + 'static) -> Peek {
        let (say, heard) = crossbeam_channel::unbounded();
        let (tell, made) = crossbeam_channel::unbounded();
        let worker = Worker { natives: natives.into(), hub: hub.clone(), file, address: address.into(), say: say.clone(), heard, mpv: None, next: None };
        let started = std::thread::Builder::new().name("previews".into()).spawn(move || {
            worker.run(|slot, m| {
                let _ = tell.send((slot, m));
                wake();
            })
        });
        if let Err(e) = started {
            log::warn!("previews: {e}");
        }
        Peek { say, made, kept: HashMap::new(), hub, step: step(duration), at: 0, asked: None, seen: Instant::now(), shape: 16.0 / 9.0, count: 0 }
    }

    /// What there is of `time` now. What is missing is asked for.
    pub fn look(&mut self, ctx: &Context, time: f64) -> Glimpse {
        self.seen = Instant::now();
        self.count += 1;
        for (slot, m) in self.made.try_iter() {
            let picture = match m {
                Made::Picture(i) => {
                    self.shape = i.width() as f32 / i.height().max(1) as f32;
                    Some(ctx.load_texture("preview", i, TextureOptions::LINEAR))
                }
                Made::Nothing => None,
            };
            if self.asked == Some(slot) {
                self.asked = None;
            }
            self.kept.insert(slot, Kept { picture, at: Instant::now(), used: self.count });
        }
        while self.kept.len() > KEPT {
            let Some(old) = self.kept.iter().min_by_key(|(_, k)| k.used).map(|(s, _)| *s) else { break };
            self.kept.remove(&old);
        }
        self.at = stay(self.at, time / self.step);
        let slot = self.at;
        if let Some(k) = self.kept.get_mut(&slot) {
            k.used = self.count;
            match &k.picture {
                Some(t) => {
                    let t = t.clone();
                    // One asked for on the way here is not waited for any more.
                    if self.asked.take().is_some() {
                        self.hub.look();
                        let _ = self.say.send(Say::Rest);
                    }
                    return Glimpse::Picture(t);
                }
                None if k.at.elapsed() < AGAIN => return Glimpse::Nothing,
                None => {}
            }
        }
        if self.asked != Some(slot) {
            self.asked = Some(slot);
            self.hub.look();
            let _ = self.say.send(Say::Want(slot, slot as f64 * self.step));
        }
        // Until it is here, its neighbour is closer to the truth than an empty frame.
        let near = [1, -1, 2, -2].into_iter().filter_map(|by| slot.checked_add_signed(by)).find_map(|s| self.kept.get(&s)?.picture.clone());
        near.map_or(Glimpse::Coming(self.shape), Glimpse::Picture)
    }

    /// Called while the pointer is not on the bar: what was asked for is not wanted any more.
    pub fn away(&mut self) {
        if self.asked.is_some() && self.seen.elapsed() > Duration::from_millis(60) {
            self.asked = None;
            self.hub.look();
            let _ = self.say.send(Say::Rest);
        }
    }
}

impl Drop for Peek {
    fn drop(&mut self) {
        // A read that waits for its bytes ends, and the thread after it. Nobody waits for that.
        self.hub.look();
        let _ = self.say.send(Say::Stop);
    }
}

/// The place a pointer at `x` is at. It keeps the one it has until it is well past the border, since
/// a hand trembles and every change starts a new picture.
fn stay(now: u32, x: f64) -> u32 {
    if (x - now as f64).abs() < 0.65 { now } else { x.round().max(0.0) as u32 }
}

/// Close enough to tell scenes apart, and far enough that most of a bar is soon known.
fn step(duration: f64) -> f64 {
    (duration / 600.0).clamp(1.0, 15.0)
}

struct Worker {
    natives: PathBuf,
    hub: Arc<Hub>,
    file: i32,
    address: String,
    say: Sender<Say>,
    heard: Receiver<Say>,
    mpv: Option<Small>,
    next: Option<(u32, f64)>,
}

impl Worker {
    fn run(mut self, tell: impl Fn(u32, Made)) {
        loop {
            let Some((slot, time)) = self.next.take() else {
                match self.heard.recv_timeout(IDLE) {
                    Ok(Say::Want(slot, time)) => self.next = Some((slot, time)),
                    Ok(Say::Rest) => {}
                    Ok(Say::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                    Ok(Say::Events) => {
                        if let Some(m) = &mut self.mpv {
                            m.events();
                        }
                    }
                    Ok(Say::Draw) => {
                        if let Some(m) = &mut self.mpv {
                            m.draw();
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => self.mpv = None,
                }
                continue;
            };
            let begun = Instant::now();
            let got = self.make(time);
            log::debug!("a picture at {time:.0} s: {} after {} ms", if matches!(got, Ok(Some(_))) { "made" } else { "none" }, begun.elapsed().as_millis());
            self.hub.give_back(self.file);
            match got {
                Ok(Some(i)) => tell(slot, Made::Picture(i)),
                // Turned away from before it was there.
                Ok(None) => {}
                Err(e) => {
                    log::debug!("no preview at {time:.0} s: {e}");
                    tell(slot, Made::Nothing);
                }
            }
        }
    }

    /// The picture at `time`, or nothing when something else is wanted meanwhile.
    fn make(&mut self, time: f64) -> Result<Option<ColorImage>, String> {
        let begun = Instant::now();
        let mut earnest = false;
        let mut left: Option<Instant> = None;
        let mut doubt: Option<Instant> = None;
        self.hub.missed();
        match &mut self.mpv {
            Some(m) if m.open => m.seek(time),
            _ => {
                self.mpv = None;
                self.mpv = Some(Small::start(&self.natives, &self.hub, &self.address, time, &self.say)?);
            }
        }
        loop {
            let m = self.mpv.as_mut().expect("just made");
            if m.arrived {
                // A read cut short because something else is wanted: word of that is on its way.
                let missed = self.hub.missed() || doubt.is_some();
                if missed && left.is_none() && doubt.get_or_insert_with(Instant::now).elapsed() < Duration::from_millis(80) {
                    self.listen(&mut left, Duration::from_millis(20))?;
                    continue;
                }
                let m = self.mpv.as_mut().expect("just made");
                m.arrived = false;
                // Without its bytes mpv shows what it had before. One that came although the
                // pointer has moved on is good for the next time it passes.
                let near = !missed && m.time().is_some_and(|t| (t - time).abs() < 30.0);
                return match m.picture() {
                    Some(i) if near => Ok(Some(i)),
                    _ if left.is_some() => Ok(None),
                    _ => Err("nothing to draw".into()),
                };
            }
            if m.ended {
                self.mpv = None;
                return if left.is_some() { Ok(None) } else { Err("it did not open".into()) };
            }
            if !earnest && left.is_none() && begun.elapsed() >= REST {
                earnest = true;
                self.hub.look_in_earnest();
            }
            if begun.elapsed() > LONGEST || left.is_some_and(|l| l.elapsed() > Duration::from_secs(1)) {
                // Stuck in something: the next one starts afresh.
                self.mpv = None;
                return if left.is_some() { Ok(None) } else { Err("it took too long".into()) };
            }
            self.listen(&mut left, Duration::from_millis(50))?;
        }
    }

    /// Takes what there is to hear while a picture is being made. `left` is since when it is not
    /// wanted any more.
    fn listen(&mut self, left: &mut Option<Instant>, longest: Duration) -> Result<(), String> {
        match self.heard.recv_timeout(longest) {
            Ok(Say::Events) => self.mpv.iter_mut().for_each(Small::events),
            Ok(Say::Draw) => self.mpv.iter_mut().for_each(Small::draw),
            Ok(Say::Want(slot, time)) => {
                self.next = Some((slot, time));
                left.get_or_insert_with(Instant::now);
            }
            Ok(Say::Rest) => {
                self.next = None;
                left.get_or_insert_with(Instant::now);
            }
            Ok(Say::Stop) | Err(RecvTimeoutError::Disconnected) => {
                // Heard again by the loop that ends this thread.
                let _ = self.say.send(Say::Stop);
                self.next = None;
                return Err("closing".into());
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        Ok(())
    }
}

#[repr(C, align(64))]
#[derive(Clone, Copy)]
struct Line([u8; 64]);

/// The second mpv. Only the thread that made it uses it.
struct Small {
    api: Api,
    handle: Handle,
    render: Handle,
    /// Where its callbacks leave word. Alive until mpv is gone.
    say: *mut Sender<Say>,
    _hub: Arc<Hub>,
    open: bool,
    ended: bool,
    arrived: bool,
    drawn: bool,
    shape: (i64, i64),
    wide_range: Option<Curve>,
    /// How far the picture has to be turned to stand upright, in quarters.
    turned: u8,
    pixels: Vec<Line>,
    size: (usize, usize),
}

// It is made on the thread that uses it, and never leaves that; only its empty place moves there.
unsafe impl Send for Small {}

/// How the brightness of an HDR video is written down.
#[derive(Clone, Copy, PartialEq)]
enum Curve {
    Pq,
    Hlg,
}

unsafe extern "C" fn on_events(user: *mut c_void) {
    let _ = unsafe { &*(user as *const Sender<Say>) }.send(Say::Events);
}
unsafe extern "C" fn on_draw(user: *mut c_void) {
    let _ = unsafe { &*(user as *const Sender<Say>) }.send(Say::Draw);
}

impl Small {
    fn start(natives: &Path, hub: &Arc<Hub>, address: &str, time: f64, say: &Sender<Say>) -> Result<Small, String> {
        let api = unsafe { Api::load(os::load_library(&natives.join(os::MPV))?) }.map_err(|e| e.to_string())?;
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err("libmpv could not start".into());
        }
        let mut s = Small {
            api,
            handle,
            render: std::ptr::null_mut(),
            say: Box::into_raw(Box::new(say.clone())),
            _hub: hub.clone(),
            open: false,
            ended: false,
            arrived: false,
            drawn: false,
            shape: (0, 0),
            wide_range: None,
            turned: 0,
            pixels: vec![],
            size: (0, 0),
        };
        let start = format!("{time:.3}");
        for (name, value) in [
            ("vo", "libmpv"),
            ("config", "no"),
            ("terminal", "no"),
            ("load-scripts", "no"),
            ("ytdl", "no"),
            ("idle", "yes"),
            ("pause", "yes"),
            ("keep-open", "always"),
            ("osd-level", "0"),
            ("aid", "no"),
            ("sid", "no"),
            ("audio-display", "no"),
            ("sub-auto", "no"),
            ("audio-file-auto", "no"),
            ("cover-art-auto", "no"),
            ("start", &start),
            // The keyframe before the place, and nothing after it.
            ("hr-seek", "no"),
            // mpv cannot turn a picture it draws into memory: it would end the whole program.
            ("video-rotate", "no"),
            ("cache", "no"),
            ("demuxer-readahead-secs", "0"),
            ("demuxer-max-bytes", "128KiB"),
            ("demuxer-max-back-bytes", "0"),
            // The graphics chip is busy with the video itself, and slower to start than one frame is to decode.
            ("hwdec", "no"),
            ("vd-lavc-threads", "2"),
            ("vd-lavc-o", ""),
            ("vd-lavc-fast", "yes"),
            ("vd-lavc-skiploopfilter", "all"),
            ("sws-fast", "yes"),
            ("sws-scaler", "fast-bilinear"),
        ] {
            #[cfg(test)]
            let value = &std::env::var(format!("TRY_{name}")).unwrap_or(value.into());
            unsafe { (s.api.set_option_string)(handle, c(name).as_ptr(), c(value).as_ptr()) };
        }
        unsafe {
            let ok = |r: i32, what: &str| if r < 0 { Err(format!("{what}: {r}")) } else { Ok(()) };
            ok((s.api.initialize)(handle), "start")?;
            (s.api.set_wakeup)(handle, Some(on_events), s.say as *mut c_void);
            for (name, format) in [("video-out-params/dw", mpv::FORMAT_INT64), ("video-out-params/dh", mpv::FORMAT_INT64), ("video-params/gamma", mpv::FORMAT_STRING), ("current-tracks/video/demux-rotation", mpv::FORMAT_INT64)] {
                (s.api.observe)(handle, 0, c(name).as_ptr(), format);
            }
            let kind = c"sw";
            let with = [RenderParam { kind: 1, data: kind.as_ptr() as *mut c_void }, RenderParam { kind: 0, data: std::ptr::null_mut() }];
            ok((s.api.render_create)(&mut s.render, handle, with.as_ptr()), "draw")?;
            (s.api.render_set_update)(s.render, Some(on_draw), s.say as *mut c_void);
            if address.starts_with("tg://") {
                ok((s.api.stream_add)(handle, c"tg".as_ptr(), Arc::as_ptr(hub) as *mut c_void, stream::cb_open_aside), "stream")?;
            }
        }
        s.command(&["loadfile", address]);
        Ok(s)
    }

    fn command(&self, args: &[&str]) {
        let owned: Vec<_> = args.iter().map(|a| c(a)).collect();
        let mut all: Vec<_> = owned.iter().map(|a| a.as_ptr()).collect();
        all.push(std::ptr::null());
        unsafe { (self.api.command_async)(self.handle, 0, all.as_ptr()) };
    }

    fn seek(&mut self, time: f64) {
        self.events();
        (self.arrived, self.drawn) = (false, false);
        self.command(&["seek", &format!("{time:.3}"), "absolute+keyframes"]);
    }

    /// Where it stands. Asked only when a seek is over, when mpv answers at once.
    fn time(&self) -> Option<f64> {
        unsafe {
            let p = (self.api.get_property_string)(self.handle, c"time-pos".as_ptr());
            if p.is_null() {
                return None;
            }
            let t = std::ffi::CStr::from_ptr(p).to_str().ok().and_then(|t| t.parse().ok());
            (self.api.free)(p as *mut c_void);
            t
        }
    }

    fn events(&mut self) {
        loop {
            let e = unsafe { &*(self.api.wait_event)(self.handle, 0.0) };
            match e.id {
                mpv::EVENT_NONE => return,
                mpv::EVENT_PLAYBACK_RESTART => (self.open, self.arrived) = (true, true),
                mpv::EVENT_END_FILE => self.ended = true,
                mpv::EVENT_PROPERTY_CHANGE => unsafe {
                    let p = &*(e.data as *const EventProperty);
                    match std::ffi::CStr::from_ptr(p.name).to_bytes() {
                        b"video-out-params/dw" => self.shape.0 = p.number().unwrap_or(0),
                        b"video-out-params/dh" => self.shape.1 = p.number().unwrap_or(0),
                        b"current-tracks/video/demux-rotation" => self.turned = (p.number().unwrap_or(0).rem_euclid(360) / 90) as u8,
                        _ => {
                            self.wide_range = match p.text().as_deref() {
                                Some("pq") => Some(Curve::Pq),
                                Some("hlg") => Some(Curve::Hlg),
                                _ => None,
                            }
                        }
                    }
                },
                _ => {}
            }
        }
    }

    /// mpv waits for a new frame to be taken before it says that it has arrived.
    fn draw(&mut self) {
        if unsafe { (self.api.render_update)(self.render) } & 1 != 0 {
            self.events();
            self.take();
        }
    }

    fn take(&mut self) {
        let (w, h) = fit(self.shape);
        self.size = (w, h);
        self.pixels.resize(w * h / 16, Line([0; 64]));
        let (mut size, mut stride) = ([w as i32, h as i32], w * 4);
        let (format, mut wait) = (c"rgb0", 0i32);
        let with = [
            RenderParam { kind: 17, data: size.as_mut_ptr() as *mut c_void },
            RenderParam { kind: 18, data: format.as_ptr() as *mut c_void },
            RenderParam { kind: 19, data: &mut stride as *mut usize as *mut c_void },
            RenderParam { kind: 20, data: self.pixels.as_mut_ptr() as *mut c_void },
            RenderParam { kind: 12, data: &mut wait as *mut i32 as *mut c_void },
            RenderParam { kind: 0, data: std::ptr::null_mut() },
        ];
        self.drawn = unsafe { (self.api.render)(self.render, with.as_ptr()) } >= 0;
    }

    fn picture(&mut self) -> Option<ColorImage> {
        // The first frame can come before word of its size does.
        if self.drawn && self.size != fit(self.shape) {
            self.take();
        }
        if !self.drawn || self.shape.0 == 0 {
            return None;
        }
        let bytes = self.pixels.iter().flat_map(|l| l.0.as_chunks::<4>().0);
        let curve = self.wide_range.map(tone);
        let pixels = bytes.map(|p| match &curve {
            Some(t) => narrow(t, [p[0], p[1], p[2]]),
            None => Color32::from_rgb(p[0], p[1], p[2]),
        });
        Some(turn([self.size.0, self.size.1], pixels.collect(), self.turned))
    }
}

impl Drop for Small {
    fn drop(&mut self) {
        unsafe {
            if !self.render.is_null() {
                (self.api.render_set_update)(self.render, None, std::ptr::null_mut());
                (self.api.render_free)(self.render);
            }
            (self.api.set_wakeup)(self.handle, None, std::ptr::null_mut());
            (self.api.destroy)(self.handle);
            drop(Box::from_raw(self.say));
        }
    }
}

/// The size a picture of a video this shape has: inside the most, its width a multiple of 16.
fn fit((w, h): (i64, i64)) -> (usize, usize) {
    if w <= 0 || h <= 0 {
        return (WIDE, WIDE * 9 / 16);
    }
    let shape = (w as f64 / h as f64).clamp(0.2, 8.0);
    let wide = (TALL as f64 * shape).min(WIDE as f64);
    let wide = ((wide / 16.0).round() as usize * 16).max(16);
    (wide, ((wide as f64 / shape).round() as usize).clamp(16, TALL + 8))
}

/// A picture turned clockwise by so many quarters.
fn turn([w, h]: [usize; 2], from: Vec<Color32>, quarters: u8) -> ColorImage {
    let at = |x: usize, y: usize| from[y * w + x];
    match quarters {
        1 => ColorImage::new([h, w], (0..w).flat_map(|y| (0..h).map(move |x| (y, h - 1 - x))).map(|(x, y)| at(x, y)).collect()),
        2 => ColorImage::new([w, h], from.into_iter().rev().collect()),
        3 => ColorImage::new([h, w], (0..w).flat_map(|y| (0..h).map(move |x| (w - 1 - y, x))).map(|(x, y)| at(x, y)).collect()),
        _ => ColorImage::new([w, h], from),
    }
}

/// From a byte of an HDR picture to its light, where 1 is the white of a page.
#[allow(clippy::excessive_precision)]
fn tone(curve: Curve) -> [f32; 256] {
    std::array::from_fn(|i| {
        let v = i as f32 / 255.0;
        match curve {
            Curve::Pq => {
                let p = v.powf(1.0 / 78.84375);
                let nits = ((p - 0.8359375).max(0.0) / (18.8515625 - 18.6875 * p)).powf(1.0 / 0.1593017578125) * 10_000.0;
                nits / 203.0
            }
            Curve::Hlg => {
                let light = if v <= 0.5 { v * v / 3.0 } else { (((v - 0.55991073) / 0.17883277).exp() + 0.28466892) / 12.0 };
                light.powf(1.2) * 1000.0 / 203.0
            }
        }
    })
}

/// An HDR pixel for a small picture on an ordinary screen: colours brought into its range, the
/// brightest light folded in under white.
fn narrow(light: &[f32; 256], p: [u8; 3]) -> Color32 {
    let [r, g, b] = p.map(|v| light[v as usize]);
    let c = [1.6605 * r - 0.5876 * g - 0.0728 * b, -0.1246 * r + 1.1329 * g - 0.0083 * b, -0.0182 * r - 0.1006 * g + 1.1187 * b];
    let most = c[0].max(c[1]).max(c[2]).max(1e-4);
    const WHITE: f32 = 5.0;
    let f = (1.0 + most / (WHITE * WHITE)) / (1.0 + most);
    let out = c.map(|v| ((v.max(0.0) * f).min(1.0).powf(1.0 / 2.2) * 255.0).round() as u8);
    Color32::from_rgb(out[0], out[1], out[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_fit_and_keep_their_shape() {
        assert_eq!(fit((1920, 1080)), (448, 252));
        assert_eq!(fit((0, 0)), (448, 252));
        assert_eq!(fit((1080, 1920)), (144, 256));
        for shape in [(1, 9000), (9000, 1), (-4, 3), (1920, 800), (640, 480), (i64::MAX, 1)] {
            let (w, h) = fit(shape);
            assert!(w % 16 == 0 && w <= WIDE && h <= TALL + 8 && w > 0 && h > 0, "{shape:?} gave {w}x{h}");
        }
    }

    #[test]
    fn a_picture_taken_sideways_is_turned_upright() {
        let c = |n: u8| Color32::from_gray(n);
        let from = || [1, 2, 3, 4, 5, 6].map(c).to_vec();
        let turned = |q| {
            let i = turn([3, 2], from(), q);
            (i.resolution(), i.pixels().iter().map(|p| p.r()).collect::<Vec<_>>())
        };
        assert_eq!(turned(0), ([3, 2], vec![1, 2, 3, 4, 5, 6]));
        assert_eq!(turned(1), ([2, 3], vec![4, 1, 5, 2, 6, 3]));
        assert_eq!(turned(2), ([3, 2], vec![6, 5, 4, 3, 2, 1]));
        assert_eq!(turned(3), ([2, 3], vec![3, 6, 2, 5, 1, 4]));
    }

    #[test]
    fn a_trembling_hand_stays_at_one_place() {
        assert_eq!((stay(4, 4.55), stay(5, 4.45)), (4, 5));
        assert_eq!((stay(4, 4.7), stay(4, 90.2), stay(4, -3.0), stay(4, f64::NAN)), (5, 90, 0, 0));
    }

    #[test]
    fn places_are_as_far_apart_as_the_video_is_long() {
        assert_eq!((step(0.0), step(60.0), step(3600.0), step(36_000.0)), (1.0, 1.0, 6.0, 15.0));
    }

    #[test]
    fn hdr_comes_out_neither_grey_nor_burnt() {
        let t = tone(Curve::Pq);
        assert!(t.windows(2).all(|w| w[0] <= w[1]) && t[0] < 0.001);
        assert_eq!(narrow(&t, [0, 0, 0]), Color32::from_rgb(0, 0, 0));
        // The white of a page is at 58% of the curve.
        let page = narrow(&t, [148, 148, 148]);
        assert!((150..225).contains(&page.r()) && page.r().abs_diff(page.b()) < 6, "{page:?}");
        assert!(narrow(&t, [255, 255, 255]).r() == 255);
        let h = tone(Curve::Hlg);
        assert!(h.windows(2).all(|w| w[0] <= w[1]) && (0.8..1.2).contains(&h[191]), "{}", h[191]);
    }

    /// Needs the natives folder and a video: `TMPLAYER_CLIP=... cargo test -- --ignored previews`.
    #[test]
    #[ignore]
    fn previews_of_a_real_file() {
        let clip = std::env::var("TMPLAYER_CLIP").expect("a video");
        let long: f64 = std::env::var("TMPLAYER_LONG").ok().and_then(|s| s.parse().ok()).unwrap_or(60.0);
        let natives = Path::new(env!("CARGO_MANIFEST_DIR")).join("natives");
        let ctx = Context::default();
        let mut p = Peek::new(&natives, Arc::new(Hub::default()), 0, &clip, long, || {});
        let out = std::env::temp_dir().join("tmplayer-previews");
        std::fs::create_dir_all(&out).unwrap();
        for i in [0, 3, 1, 2, 4] {
            let (time, begun) = (long * (0.1 + 0.19 * i as f64), Instant::now());
            let slot = (time / p.step).round() as u32;
            p.asked = Some(slot);
            p.say.send(Say::Want(slot, time)).unwrap();
            let (_, m) = p.made.recv_timeout(Duration::from_secs(10)).expect("an answer");
            let Made::Picture(picture) = m else { panic!("nothing at {time}") };
            println!("{time:>7.1} s in {:>4} ms, {:?}", begun.elapsed().as_millis(), picture.resolution());
            let raw: Vec<u8> = picture.pixels().iter().flat_map(|c| [c.r(), c.g(), c.b()]).collect();
            image::save_buffer(out.join(format!("{i}.png")), &raw, picture.width() as u32, picture.height() as u32, image::ColorType::Rgb8).unwrap();
        }
        // Racing along the bar ends at the last place, and soon.
        let begun = Instant::now();
        for i in 0..40 {
            p.look(&ctx, long * i as f64 / 50.0);
            std::thread::sleep(Duration::from_millis(8));
        }
        let last = long * 39.0 / 50.0;
        while p.asked.is_some() && begun.elapsed() < Duration::from_secs(5) {
            p.look(&ctx, last);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(p.asked.is_none() && matches!(p.look(&ctx, last), Glimpse::Picture(_)));
        println!("a race over 40 places: {} ms, {} made", begun.elapsed().as_millis(), p.kept.len());
    }

    /// Hands a real file over at a steady speed, from one place at a time as Telegram does.
    struct Slow {
        hub: Arc<Hub>,
        from: PathBuf,
        to: PathBuf,
        size: u64,
        speed: u64,
        job: Arc<std::sync::atomic::AtomicU64>,
        asks: parking_lot::Mutex<Vec<(u64, u64)>>,
    }

    fn told(to: &Path, size: u64, offset: u64, prefix: u64, active: bool) -> serde_json::Value {
        serde_json::json!({"id": 7, "size": size, "local": {"path": to.to_string_lossy(), "download_offset": offset,
            "downloaded_prefix_size": prefix, "is_downloading_active": active, "is_downloading_completed": false}})
    }

    impl stream::Source for Slow {
        fn download(&self, _: i32, offset: u64, limit: u64, _: Box<dyn FnOnce(String) + Send>) {
            use std::io::{Read, Seek, SeekFrom, Write};
            use std::sync::atomic::Ordering::SeqCst;
            self.asks.lock().push((offset, limit));
            let (mine, job) = (self.job.fetch_add(1, SeqCst) + 1, self.job.clone());
            let (hub, from, to, size, speed) = (self.hub.clone(), self.from.clone(), self.to.clone(), self.size, self.speed);
            std::thread::spawn(move || {
                let (mut a, mut b) = (std::fs::File::open(from).unwrap(), std::fs::File::options().write(true).open(&to).unwrap());
                a.seek(SeekFrom::Start(offset)).unwrap();
                b.seek(SeekFrom::Start(offset)).unwrap();
                // The way there and back.
                std::thread::sleep(Duration::from_millis(120));
                let (mut done, mut part) = (0, vec![0; 256 * 1024]);
                while job.load(SeqCst) == mine && done < limit && offset + done < size {
                    let n = a.read(&mut part).unwrap();
                    b.write_all(&part[..n]).unwrap();
                    done += n as u64;
                    std::thread::sleep(Duration::from_secs_f64(n as f64 / speed as f64));
                    if job.load(SeqCst) == mine {
                        hub.absorb(&told(&to, size, offset, done, done < limit && offset + done < size));
                    }
                }
            });
        }

        fn on_disk(&self, _: i32, _: u64) -> u64 {
            0
        }
    }

    /// Plays at the speed the file needs while previews are asked for all over it.
    #[test]
    #[ignore]
    fn previews_of_a_file_still_downloading() {
        let clip = PathBuf::from(std::env::var("TMPLAYER_CLIP").expect("a video"));
        let long: f64 = std::env::var("TMPLAYER_LONG").ok().and_then(|s| s.parse().ok()).unwrap_or(60.0);
        let megabytes: u64 = std::env::var("TMPLAYER_SPEED").ok().and_then(|s| s.parse().ok()).unwrap_or(10);
        let size = clip.metadata().unwrap().len();
        let to = std::env::temp_dir().join(format!("tmplayer-slow-{}", std::process::id()));
        std::fs::File::create(&to).unwrap().set_len(size).unwrap();
        let hub = Arc::new(Hub::default());
        let slow = Arc::new(Slow { hub: hub.clone(), from: clip, to: to.clone(), size, speed: megabytes << 20, job: Default::default(), asks: Default::default() });
        hub.connect(slow.clone());
        hub.start(7);
        hub.absorb(&told(&to, size, 0, 0, false));
        let playing = stream::Stream::open(&hub, 7, long as u64, false).unwrap();
        let stop = std::sync::atomic::AtomicBool::new(false);
        let natives = Path::new(env!("CARGO_MANIFEST_DIR")).join("natives");
        // The same places in the whole file: what the pictures have to look like.
        let whole = Peek::new(&natives, hub.clone(), 0, &slow.from.to_string_lossy(), long, || {});
        let truth = |slot: u32, time: f64| {
            whole.say.send(Say::Want(slot, time)).unwrap();
            match whole.made.recv_timeout(Duration::from_secs(10)).expect("an answer").1 {
                Made::Picture(i) => i,
                Made::Nothing => panic!("nothing at {time}"),
            }
        };
        let worst = std::thread::scope(|t| {
            let player = t.spawn(|| {
                let (mut buf, mut worst, begun, mut read) = (vec![0; 64 * 1024], Duration::ZERO, Instant::now(), 0u64);
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    let asked = Instant::now();
                    let n = playing.read(&mut buf);
                    if read > 0 {
                        worst = worst.max(asked.elapsed());
                    }
                    if n <= 0 {
                        break;
                    }
                    read += n as u64;
                    let due = read as f64 / size as f64 * long;
                    std::thread::sleep(Duration::from_secs_f64((due - begun.elapsed().as_secs_f64()).clamp(0.0, 1.0)));
                }
                worst
            });
            std::thread::sleep(Duration::from_secs(4));
            let address = stream::url(7, long as i64);
            let p = Peek::new(&natives, hub.clone(), 7, &address, long, || {});
            for part in [0.9, 0.3, 0.7, 0.5, 0.95, 0.3] {
                let begun = Instant::now();
                let slot = (long * part / p.step).round() as u32;
                let time = slot as f64 * p.step;
                hub.look();
                p.say.send(Say::Want(slot, time)).unwrap();
                let (_, m) = p.made.recv_timeout(Duration::from_secs(12)).expect("an answer");
                let took = begun.elapsed().as_millis();
                let what = match m {
                    Made::Nothing => "nothing",
                    Made::Picture(i) => {
                        let want = truth(slot, time);
                        let off: u64 = i.pixels().iter().zip(want.pixels()).map(|(a, b)| a.r().abs_diff(b.r()) as u64 + a.g().abs_diff(b.g()) as u64).sum();
                        assert!(off as usize / i.pixels().len() < 3, "the picture at {time} is of somewhere else");
                        "the right picture"
                    }
                };
                println!("{:>3.0}%: {what} in {took:>4} ms", part * 100.0);
            }
            drop(p);
            std::thread::sleep(Duration::from_secs(1));
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
            player.join().unwrap()
        });
        println!("playback waited {} ms at most; asked for {:?}", worst.as_millis(), slow.asks.lock().iter().map(|a| (a.0 >> 20, a.1 >> 20)).collect::<Vec<_>>());
        slow.job.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(200));
        let _ = std::fs::remove_file(to);
        assert!(worst < Duration::from_millis(200));
    }
}

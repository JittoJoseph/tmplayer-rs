//! The controls over the video. They live in a layer of their own (see `gfx`), and when they hide
//! that layer goes away with them: a playing video costs the UI nothing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Color32, CursorIcon, Key, Pos2, Rect, Sense, Stroke, Ui};

use super::motion;
use super::parts::{self, action, disc, option, words};
use super::theme::{self, icon};
use crate::cast::{self, Device, Session, Show};
use crate::core::Core;
use crate::media::{clock, Video};
use crate::names::{self, language};
use crate::mpv::{End, Mpv, State, Track};
use crate::os::{Playing, Press};
use crate::peek::{Glimpse, Peek};
use crate::stream;
use crate::subs::{self, Found, Want};

/// What a thread is looking for on behalf of the player, and what it found.
#[derive(Clone, Default)]
enum Search<T> {
    #[default]
    Idle,
    Going,
    Found(Vec<T>),
    Failed(String),
}

type Shared<T> = Arc<parking_lot::Mutex<Search<T>>>;

const HIDE_AFTER: Duration = Duration::from_millis(2600);
const SPEEDS: &[f64] = &[0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

#[derive(Clone, Copy, PartialEq)]
enum Menu {
    /// Sound tracks and subtitles, side by side.
    Tracks,
    /// Subtitles from OpenSubtitles.
    Online,
    More,
    Cast,
    /// Drawn by the screens, which know the series.
    Episodes,
}

pub struct Player {
    pub video: Video,
    /// Its title, and what goes under that.
    heading: (String, String),
    /// What plays after it, and its heading.
    next: Option<(Arc<Video>, (String, String))>,
    /// The viewer does not want to hear about the next one.
    stay: bool,
    filled: bool,
    /// A part of the video with a chapter of its own that can be skipped, and where it ends.
    skip: Option<(&'static str, f64)>,
    /// What to look for at OpenSubtitles.
    want: Want,
    online: Shared<Found>,
    /// Subtitles on their way, and what went wrong with the last ones.
    fetched: Shared<std::path::PathBuf>,
    devices: Shared<Device>,
    /// The video is on a television, and waits here.
    cast: Option<Session>,
    /// What plays after what.
    queue: Vec<Arc<Video>>,
    /// Another one of them, asked for from outside the window.
    wanted: Option<Arc<Video>>,
    generation: u64,
    begun: bool,
    resume: (Option<i64>, Option<i64>),
    moved: Instant,
    menu: Option<(Menu, Rect)>,
    scrub: Option<f64>,
    /// Where on the seek bar the pointer was last.
    over: f32,
    /// How much of the controls is there, from 0 to 1.
    here: f32,
    /// Where the subtitles stand, as mpv was last told.
    low: f32,
    /// It was paused or not, and since when, for the sign in the middle.
    was: Option<bool>,
    sign: Option<(bool, Instant)>,
    /// A double click pauses and goes on again, which is no news.
    hush: Instant,
    /// What was offered last, while it goes.
    offer: (f64, &'static str, f64),
    osd: Option<(String, Instant)>,
    saved: Instant,
    failed: Option<String>,
    shown: bool,
    stats: bool,
    /// Keeps the controls up, for the benchmark.
    pub pinned: bool,
    /// It is an episode of a series.
    pub series: bool,
    /// The episodes were asked for with the keys.
    call: bool,
    /// What mpv opened it by, for the pictures over the seek bar, which start with the first look.
    address: String,
    peek: Option<Peek>,
}

pub enum Ask {
    Nothing,
    Close,
    Open(Arc<Video>),
    ToggleFullscreen,
    DragWindow,
}

/// Where the way back is. On a Mac the window's own buttons come first.
fn back(full: Rect, x: f32, fullscreen: bool) -> Pos2 {
    full.min + if fullscreen || crate::os::OWN_FRAME { vec2(x, 44.0) } else { vec2(x.max(118.0), 32.0) }
}

impl Player {
    pub fn open(core: &Arc<Core>, mpv: &Mpv, video: Video, queue: Vec<Arc<Video>>, heading: (String, String), next: Option<(Arc<Video>, (String, String))>, want: Want) -> Player {
        let (start, resume, length) = {
            let d = core.store.get();
            d.watch.get(&video.key()).map_or((0.0, (None, None), 0), |w| (if w.finished { 0.0 } else { w.position }, (w.audio, w.subtitle), w.duration as i64))
        };
        core.stream_opened(&video);
        let url = stream::url(video.file, if video.seconds > 0 { video.seconds } else { length });
        let mut p = Player::start(core, mpv, video, queue, &url, start, resume);
        (p.heading, p.next, p.want) = (heading, next, want);
        p
    }

    /// What comes after `v` in a queue.
    pub fn after(queue: &[Arc<Video>], v: &Video) -> Option<Arc<Video>> {
        let at = queue.iter().position(|q| q.key() == v.key())?;
        queue.get(at + 1).cloned()
    }

    /// Whether there is a picture of it yet.
    pub fn ready(&self, mpv: &Mpv) -> bool {
        let s = mpv.state();
        s.generation == self.generation && s.loaded
    }

    /// Whether the viewer waits for it with nothing else to look at.
    pub fn waits(&self) -> bool {
        self.cast.is_none() && self.failed.is_none()
    }

    pub fn controls(&self) -> bool {
        self.shown
    }

    /// A file on the disk, which has no message, no history and no neighbours.
    pub fn local(core: &Arc<Core>, mpv: &Mpv, path: &str) -> Player {
        let title = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Player::start(core, mpv, Video { title, ..Default::default() }, vec![], path, 0.0, (None, None))
    }

    fn start(core: &Core, mpv: &Mpv, video: Video, queue: Vec<Arc<Video>>, url: &str, start: f64, resume: (Option<i64>, Option<i64>)) -> Player {
        crate::app::configure(mpv, &core.store.get().settings);
        let generation = mpv.open(url, start);
        mpv.set("speed", "1");
        mpv.set("panscan", "0");
        let now = Instant::now();
        Player {
            heading: (names::parse(&video.title, "", 0, 0).title, String::new()),
            next: None,
            stay: false,
            filled: false,
            skip: None,
            want: Want::default(),
            online: Default::default(),
            fetched: Default::default(),
            devices: Default::default(),
            cast: None,
            video,
            queue,
            wanted: None,
            generation,
            begun: false,
            resume,
            moved: now,
            menu: None,
            scrub: None,
            over: 0.0,
            here: 0.0,
            low: f32::NAN,
            was: None,
            sign: None,
            hush: now,
            offer: (0.0, "", 0.0),
            osd: (start > 0.0).then(|| (format!("Resumed at {}", clock(start)), now)),
            saved: now,
            failed: None,
            shown: true,
            stats: false,
            pinned: false,
            series: false,
            call: false,
            address: url.into(),
            peek: None,
        }
    }

    pub fn close(&mut self, core: &Arc<Core>, mpv: &Mpv) {
        self.peek = None;
        if let Some(c) = self.cast.take() {
            self.save_cast(core, &c.now());
        } else {
            self.save(core, &mpv.state());
        }
        mpv.command(&["stop"]);
        core.stream_closed();
    }

    fn save(&mut self, core: &Arc<Core>, s: &State) {
        self.saved = Instant::now();
        if s.generation != self.generation || !self.begun || self.video.message == 0 {
            return;
        }
        let picked = |kind: &str| s.tracks.iter().find(|t| t.kind == kind && t.selected).map_or(0, |t| t.id);
        let (audio, subtitle) = (picked("audio"), picked("sub"));
        core.store.edit(|d| {
            d.note_position(&self.video, s.time, s.duration);
            if let (Some(w), true) = (d.watch.get_mut(&self.video.key()), s.loaded) {
                (w.audio, w.subtitle) = (Some(audio), Some(subtitle));
            }
        });
    }

    fn save_cast(&self, core: &Arc<Core>, n: &cast::Now) {
        if n.begun && self.video.message != 0 {
            let time = if n.over && n.duration - n.time < 60.0 { n.duration } else { n.time };
            core.store.edit(|d| d.note_position(&self.video, time, n.duration));
        }
    }

    fn start_cast(&mut self, ui: &Ui, core: &Arc<Core>, mpv: &Mpv, s: &State, d: &Device) {
        let show = Show {
            hub: core.hub.clone(),
            file: self.video.file,
            size: self.video.size,
            seconds: if self.video.seconds > 0 { self.video.seconds } else { s.duration as i64 },
            title: self.heading.0.clone(),
            file_name: self.video.file_name.clone(),
            from: s.time,
        };
        mpv.set("pause", "yes");
        let ctx = ui.ctx().clone();
        match Session::start(d, show, move || ctx.request_repaint()) {
            Ok(c) => self.cast = Some(c),
            Err(e) => self.say(e),
        }
        self.menu = None;
    }

    /// Takes the video back from the television, to where that was.
    fn end_cast(&mut self, core: &Arc<Core>, mpv: &Mpv, play: bool) {
        let Some(c) = self.cast.take() else { return };
        let n = c.now();
        self.save_cast(core, &n);
        if n.begun {
            mpv.command(&["seek", &format!("{:.3}", n.time), "absolute+exact"]);
            mpv.expect(n.time);
        }
        if play {
            mpv.set("pause", "no");
        }
    }

    /// The controls of a video that is on a television.
    fn casting(&mut self, ui: &mut Ui, core: &Arc<Core>, mpv: &Mpv, full: Rect) -> Ask {
        let Some(c) = &self.cast else { return Ask::Nothing };
        let (n, device) = (c.now(), c.device.clone());
        let p = ui.painter().clone();
        p.rect_filled(full, 0.0, Color32::from_black_alpha(215));
        let m = full.center();
        let room = (full.width() - 80.0).min(620.0);
        let line = |y: f32, text: &str, font: egui::FontId, ink: Color32| {
            let g = words(&p, text, font, ink, room, 2);
            p.galley(pos2(m.x - g.size().x / 2.0, m.y + y), g, ink);
        };
        line(-170.0, &self.heading.0, theme::display(32.0), theme::TEXT);
        line(-118.0, &self.heading.1, theme::body(15.0), theme::SOFT);
        let what = match &n.error {
            Some(e) => e.clone(),
            None if n.over => format!("Ended on {device}"),
            None if !n.begun => format!("Starting on {device}"),
            None => format!("Playing on {device}"),
        };
        line(-78.0, &what, theme::strong(15.0), if n.error.is_some() { theme::BAD } else { theme::ACCENT });
        let mut to = None;
        let mut toggle = false;
        if n.error.is_none() && !n.over {
            toggle = disc(ui, m + vec2(0.0, 10.0), 84.0, if n.playing { icon::PAUSE } else { icon::PLAY }, "Play or pause (Space)", false, false).clicked();
            if disc(ui, m + vec2(-112.0, 10.0), 58.0, icon::BACK_10, "Back 10 seconds (Left)", false, false).clicked() {
                to = Some(n.time - 10.0);
            }
            if disc(ui, m + vec2(112.0, 10.0), 58.0, icon::FORWARD_30, "Forward 30 seconds (Right)", false, false).clicked() {
                to = Some(n.time + 30.0);
            }
            let bar = Rect::from_center_size(m + vec2(0.0, 96.0), vec2(room, 5.0));
            let r = ui.interact(bar.expand2(vec2(0.0, 12.0)), ui.scope_id().with("cast seek"), Sense::click_and_drag());
            if let Some(h) = r.interact_pointer_pos() {
                let t = ((h.x - bar.left()) / bar.width()).clamp(0.0, 1.0) as f64 * n.duration;
                self.scrub = Some(t);
                if r.drag_stopped() || r.clicked() {
                    (to, self.scrub) = (Some(t), None);
                }
            } else {
                self.scrub = None;
            }
            let time = self.scrub.unwrap_or(n.time);
            parts::progress(&p, bar, (time / n.duration.max(1.0)) as f32);
            p.text(bar.left_bottom() + vec2(0.0, 10.0), Align2::LEFT_TOP, clock(time), theme::strong(13.5), theme::TEXT);
            p.text(bar.right_bottom() + vec2(0.0, 10.0), Align2::RIGHT_TOP, format!("-{}", clock((n.duration - time).max(0.0))), theme::strong(13.5), theme::SOFT);
        }
        let keys = ui.input(|i| (i.key_pressed(Key::Space), i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight), i.key_pressed(Key::Escape) || i.key_pressed(Key::Backspace)));
        toggle |= keys.0;
        if keys.1 || keys.2 {
            to = Some(n.time + if keys.1 { -10.0 } else { 30.0 });
        }
        if let Some(c) = &self.cast {
            if toggle {
                c.pause(n.playing);
            }
            if let Some(t) = to {
                c.seek(t.clamp(0.0, (n.duration - 1.0).max(0.0)));
            }
        }
        if parts::pill(ui, pos2(m.x - 92.0, m.y + 150.0), "", "Watch it here again", false, false).clicked() {
            self.end_cast(core, mpv, true);
        }
        if keys.3 || disc(ui, back(full, 50.0, false), 42.0, icon::BACK, "Stop and go back (Esc)", false, false).clicked() {
            return Ask::Close;
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        Ask::Nothing
    }

    fn find_subtitles(&self, ui: &Ui, core: &Core) {
        let s = core.store.get().settings.clone();
        let (key, languages, want) = (subtitles_key(&s), s.subtitle_languages, self.want.clone());
        look(ui, &self.online, move || subs::search(&key, &want, &languages));
    }

    fn fetch_subtitles(&self, ui: &Ui, core: &Core, f: &Found) {
        let key = subtitles_key(&core.store.get().settings);
        let (folder, file) = (core.places.home.join("subtitles"), f.file);
        // mpv shows a file's name, and reads its language out of it.
        let language: String = f.language.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        look(ui, &self.fetched, move || {
            let path = folder.join(format!("{file}.{language}.srt"));
            if !path.is_file() {
                let text = subs::fetch(&key, file)?;
                std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&path, text)).map_err(|e| e.to_string())?;
            }
            Ok(vec![path])
        });
    }

    /// Whether the episodes are open.
    pub fn episodes(&self) -> bool {
        self.menu.is_some_and(|(m, _)| m == Menu::Episodes)
    }

    pub fn coming_up(&self) -> Option<Arc<Video>> {
        self.next.as_ref().map(|(v, _)| v.clone())
    }

    /// Other words for what plays and for what comes after it.
    pub fn rename(&mut self, now: (String, String), then: Option<(String, String)>) {
        self.heading = now;
        if let (Some((_, h)), Some(to)) = (&mut self.next, then) {
            *h = to;
        }
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
    }

    pub fn queue(&self) -> Vec<Arc<Video>> {
        self.queue.clone()
    }

    fn neighbour(&self, by: isize) -> Option<Arc<Video>> {
        let at = self.queue.iter().position(|v| v.key() == self.video.key())?;
        self.queue.get(at.checked_add_signed(by)?).cloned()
    }

    /// What the system is told about it. Nothing while it is on a television.
    pub fn playing(&self, mpv: &Mpv) -> Option<Playing> {
        let s = mpv.state();
        (s.generation == self.generation && s.loaded && self.cast.is_none()).then(|| Playing {
            title: self.heading.0.clone(),
            time: s.time.max(0.0),
            duration: s.duration.max(0.0),
            rate: if s.paused || s.buffering || s.seeking { 0.0 } else { s.speed },
            next: self.neighbour(1).is_some(),
            previous: self.neighbour(-1).is_some(),
        })
    }

    pub fn wanted(&mut self) -> Option<Arc<Video>> {
        self.wanted.take()
    }

    /// Does what was asked for from outside the window.
    pub fn press(&mut self, mpv: &Mpv, press: Press) {
        if self.cast.is_some() {
            return;
        }
        match press {
            Press::Play => mpv.set("pause", "no"),
            Press::Pause => mpv.set("pause", "yes"),
            Press::Toggle => mpv.command(&["cycle", "pause"]),
            Press::By(s) => self.seek_by(mpv, &mpv.state(), s),
            Press::To(t) => mpv.command(&["seek", &format!("{t:.3}"), "absolute+exact"]),
            Press::Next => self.wanted = self.neighbour(1),
            Press::Previous => self.wanted = self.neighbour(-1),
        }
    }

    fn say(&mut self, text: impl Into<String>) {
        self.osd = Some((text.into(), Instant::now()));
    }

    /// Once a second from the app, drawn or not. Returns whether there is something new to draw.
    pub fn tick(&mut self, core: &Arc<Core>, mpv: &Mpv) -> bool {
        let s = mpv.state();
        if self.saved.elapsed() > Duration::from_secs(5) && s.loaded && !s.paused {
            self.save(core, &s);
        }
        if let Some(c) = &self.cast {
            let n = c.now();
            if self.saved.elapsed() > Duration::from_secs(10) {
                self.saved = Instant::now();
                self.save_cast(core, &n);
            }
            return false;
        }
        let skip = skippable(&s);
        let news = skip != self.skip || self.coming(&s).is_some();
        self.skip = skip;
        news
    }

    /// How many seconds until the next one starts, when it is time to say so.
    fn coming(&self, s: &State) -> Option<f64> {
        let left = s.duration - s.time;
        (self.next.is_some() && !self.stay && s.loaded && s.duration > 300.0 && left < 30.0 && left > 0.0).then_some(left)
    }

    fn fill(&mut self, mpv: &Mpv) {
        self.filled = !self.filled;
        mpv.set("panscan", if self.filled { "1" } else { "0" });
        self.say(if self.filled { "Filling the screen" } else { "Showing all of the picture" });
    }

    fn seek_by(&mut self, mpv: &Mpv, s: &State, by: f64) {
        mpv.command(&["seek", &by.to_string(), "relative+exact"]);
        self.say(format!("{}{}  {}", if by < 0.0 { "-" } else { "+" }, by.abs(), clock((s.time + by).clamp(0.0, s.duration.max(0.0)))));
    }

    fn volume(&mut self, core: &Core, mpv: &Mpv, to: f64) {
        let to = to.clamp(0.0, 130.0).round();
        mpv.set("volume", &to.to_string());
        mpv.set("mute", "no");
        core.store.edit(|d| d.settings.volume = to);
        self.say(format!("Volume {to}%"));
    }

    fn speed(&mut self, mpv: &Mpv, to: f64) {
        mpv.set("speed", &to.to_string());
        self.say(format!("Speed {to}x"));
    }

    fn keys(&mut self, ui: &Ui, core: &Core, mpv: &Mpv, s: &State, fullscreen: bool) -> Ask {
        let mut ask = Ask::Nothing;
        let pressed: Vec<(Key, egui::Modifiers)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    // With Cmd they are the system's.
                    egui::Event::Key { key, pressed: true, modifiers, .. } if !modifiers.mac_cmd => Some((*key, *modifiers)),
                    _ => None,
                })
                .collect()
        });
        for (key, with) in pressed {
            match key {
                Key::E if self.episodes() => self.menu = None,
                Key::E => self.call = self.series,
                // These go about in the episodes while they are open.
                Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home if self.episodes() => {}
                Key::Space | Key::K => mpv.command(&["cycle", "pause"]),
                Key::ArrowLeft => self.seek_by(mpv, s, if with.shift { -60.0 } else { -10.0 }),
                Key::ArrowRight => self.seek_by(mpv, s, if with.shift { 60.0 } else { 10.0 }),
                Key::ArrowUp => self.volume(core, mpv, s.volume + 5.0),
                Key::ArrowDown => self.volume(core, mpv, s.volume - 5.0),
                Key::M => mpv.command(&["cycle", "mute"]),
                Key::F | Key::F11 => ask = Ask::ToggleFullscreen,
                Key::Z => self.fill(mpv),
                Key::I => self.stats = !self.stats,
                Key::S | Key::C => mpv.command(&["cycle", "sub"]),
                Key::A => mpv.command(&["cycle", "audio"]),
                Key::OpenBracket => self.speed(mpv, step(s.speed, -1)),
                Key::CloseBracket => self.speed(mpv, step(s.speed, 1)),
                Key::Home => mpv.command(&["seek", "0", "absolute"]),
                Key::N => ask = self.neighbour(1).map_or(Ask::Nothing, Ask::Open),
                Key::P => ask = self.neighbour(-1).map_or(Ask::Nothing, Ask::Open),
                Key::Escape if self.menu.is_some() => self.menu = None,
                Key::Escape if fullscreen => ask = Ask::ToggleFullscreen,
                Key::Escape | Key::Backspace => ask = Ask::Close,
                _ => continue,
            }
            if matches!(key, Key::S | Key::C | Key::A) {
                self.moved = Instant::now();
            }
        }
        ask
    }

    /// Draws the controls. Returns what the viewer wants and whether anything shows.
    pub fn show(&mut self, ui: &mut Ui, core: &Arc<Core>, mpv: &Mpv, fullscreen: bool) -> (Ask, bool) {
        let s = mpv.state();
        let ours = s.generation == self.generation;
        if ours && s.loaded && !self.begun {
            self.begun = true;
            if let Some(a) = self.resume.0.filter(|a| *a > 0) {
                mpv.set("aid", &a.to_string());
            }
            if let Some(t) = self.resume.1 {
                mpv.set("sid", &if t == 0 { "no".into() } else { t.to_string() });
            }
        }
        // The keys belong to the video here, not to a button that was clicked last.
        if let Some(id) = ui.memory(|m| m.focused()) {
            ui.memory_mut(|m| m.surrender_focus(id));
        }
        if self.cast.is_some() {
            self.shown = true;
            let full = ui.max_rect();
            let (t, _) = parts::arrive(ui, egui::Id::unique("casting"));
            ui.set_opacity(t);
            let ask = self.casting(ui, core, mpv, full);
            ui.set_opacity(1.0);
            return (ask, true);
        }
        let got = {
            let mut f = self.fetched.lock();
            if matches!(*f, Search::Going) { Search::Idle } else { std::mem::take(&mut *f) }
        };
        match got {
            Search::Found(f) => {
                if let Some(f) = f.first() {
                    mpv.command(&["sub-add", &f.to_string_lossy(), "select"]);
                    self.say("Subtitles added");
                }
            }
            Search::Failed(e) => self.say(e),
            _ => {}
        }
        let mut ask = self.keys(ui, core, mpv, &s, fullscreen);
        if ours && matches!(ask, Ask::Nothing) {
            match &s.ended {
                Some(End::Finished) => {
                    if self.video.message != 0 {
                        core.store.edit(|d| d.note_position(&self.video, self.video.seconds.max(1) as f64, self.video.seconds.max(1) as f64));
                    }
                    self.begun = false;
                    let next = core.store.get().settings.autoplay_next.then(|| self.neighbour(1)).flatten();
                    return (next.map_or(Ask::Close, Ask::Open), true);
                }
                Some(End::Failed(e)) if self.failed.is_none() => {
                    let why = core.hub.get(self.video.file).and_then(|f| f.error);
                    self.failed = Some(why.unwrap_or_else(|| e.clone()));
                }
                _ => {}
            }
        }

        let ctx = ui.ctx().clone();
        let full = ui.max_rect();
        let now = Instant::now();
        if ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_down()) {
            self.moved = now;
        }
        let waiting = !s.loaded || s.buffering || s.seeking;
        let inside = ui.input(|i| i.pointer.has_pointer());
        let fresh = now - self.moved < HIDE_AFTER && inside || self.pinned;
        let coming = self.coming(&s);
        let bars = fresh || s.paused && s.loaded || self.menu.is_some() || self.call || self.scrub.is_some() || self.failed.is_some() || !s.loaded;
        self.shown = bars;
        self.here = motion::ease(&ctx, egui::Id::unique("controls"), bars, 0.24, 0.34);
        // Subtitles step up out of the controls' way, as these come.
        let low = ((100.0 - 14.0 * self.here) * 2.0).round() / 2.0;
        if low != self.low {
            self.low = low;
            mpv.set("sub-pos", &low.to_string());
        }
        if ours && s.loaded && self.was != Some(s.paused) {
            if self.was.is_some() && now > self.hush {
                self.sign = Some((s.paused, now));
            }
            self.was = Some(s.paused);
        }

        let surface = ui.interact(full, ui.scope_id().with("surface"), Sense::click_and_drag());
        if surface.drag_started_by(egui::PointerButton::Primary) && !fullscreen {
            ask = Ask::DragWindow;
        }
        if surface.double_clicked() {
            // The first click of the two paused it.
            mpv.command(&["cycle", "pause"]);
            self.hush = now + Duration::from_millis(400);
            ask = Ask::ToggleFullscreen;
        } else if surface.clicked() {
            if self.menu.take().is_none() {
                mpv.command(&["cycle", "pause"]);
            }
        }
        let wheel = ui.input(|i| i.smooth_scroll_delta().y);
        if wheel.abs() > 1.0 && self.menu.is_none() {
            self.volume(core, mpv, s.volume + if wheel > 0.0 { 2.0 } else { -2.0 });
        }

        let p = ui.painter().clone();
        if let Some(e) = self.failed.clone() {
            p.rect_filled(full, 0.0, Color32::BLACK);
            p.text(full.center() - vec2(0.0, 30.0), Align2::CENTER_CENTER, "This video could not be played", theme::strong(20.0), theme::TEXT);
            p.text(full.center(), Align2::CENTER_CENTER, e, theme::body(14.0), theme::SOFT);
            let b = Rect::from_center_size(full.center() + vec2(0.0, 44.0), vec2(120.0, 48.0));
            if parts::pill(ui, b.min, "", "Try again", true, false).clicked() {
                ask = Ask::Open(Arc::new(self.video.clone()));
            }
        }
        // A jump to what is on disk is over before the wheel would be seen.
        let wheel = motion::travel(&ctx, egui::Id::unique("waiting"), waiting && self.waits() && ours && s.loaded, 0.6, 0.15);
        let wheel = motion::both((wheel - 0.45) / 0.55);
        if wheel > 0.0 {
            egui::Spinner::new().size(46.0).color(theme::TEXT.gamma_multiply(wheel)).paint_at(ui, Rect::from_center_size(full.center(), vec2(46.0, 46.0)));
        }

        if self.here > 0.0 {
            ui.set_opacity(self.here);
            if let Some(a) = self.bars(ui, core, mpv, &s, full, fullscreen) {
                ask = a;
            }
            ui.set_opacity(1.0);
        }
        if !bars {
            ctx.set_cursor_icon(CursorIcon::None);
        }
        let mut drawn = self.here > 0.0 || waiting;
        let (a, offered) = self.offers(ui, mpv, coming, full);
        if let Some(a) = a {
            ask = a;
        }
        drawn |= offered | self.signal(ui, full);
        if let Some((text, at)) = &self.osd {
            let left = 1.2 - at.elapsed().as_secs_f32();
            let t = motion::ease(&ctx, egui::Id::unique("said"), left > 0.0, 0.16, 0.25);
            if t > 0.0 {
                let mut p = p.clone();
                p.set_opacity(t);
                let g = p.layout_no_wrap(text.clone(), theme::strong(18.0), theme::TEXT);
                let r = Rect::from_center_size(pos2(full.center().x, full.top() + 82.0 + 8.0 * t), g.size() + vec2(40.0, 20.0));
                p.rect_filled(r, r.height() / 2.0, theme::glass(0.86));
                p.galley(r.center() - g.size() / 2.0, g, theme::TEXT);
                ctx.request_repaint_after(Duration::from_secs_f32(left.max(0.0) + 0.01));
                drawn = true;
            } else {
                self.osd = None;
            }
        }
        if self.stats {
            self.stats(ui, core, &s, full);
            ctx.request_repaint_after(Duration::from_millis(500));
            drawn = true;
        }
        if drawn && bars {
            // The clock moves four times a second, which is all the eye gets from it.
            let wait = if s.paused && s.loaded { HIDE_AFTER } else { Duration::from_millis(250) };
            ctx.request_repaint_after(wait);
        }
        (ask, drawn)
    }

    /// Skipping a part, and what comes next: both may stand there without the controls.
    /// The sign for paused or not in the middle, for a moment after it changed. Returns whether it
    /// is to be seen.
    fn signal(&mut self, ui: &Ui, full: Rect) -> bool {
        const LONG: f32 = 0.6;
        let Some((paused, since)) = self.sign else { return false };
        let t = since.elapsed().as_secs_f32() / LONG;
        if t >= 1.0 {
            self.sign = None;
            return true;
        }
        let mut p = ui.painter().clone();
        p.set_opacity((t * 8.0).min(1.0) * (1.0 - motion::both((t - 0.35) / 0.65)));
        let size = 0.82 + 0.26 * motion::out(t);
        p.circle_filled(full.center(), 42.0 * size, theme::glass(0.66));
        motion::mark(&p, full.center(), if paused { icon::PAUSE } else { icon::PLAY }, theme::icons(32.0), theme::TEXT, size);
        ui.ctx().request_repaint();
        true
    }

    /// Returns what was chosen, and whether anything is to be seen.
    fn offers(&mut self, ui: &mut Ui, mpv: &Mpv, coming: Option<f64>, full: Rect) -> (Option<Ask>, bool) {
        let edge = (full.width() * 0.03).clamp(20.0, 56.0);
        let low = full.bottom() - 56.0 - 112.0 * self.here;
        let next = coming.is_some() && self.next.is_some();
        let card = motion::ease(ui.ctx(), egui::Id::unique("up next"), next, 0.35, 0.2);
        let skip = motion::ease(ui.ctx(), egui::Id::unique("skip"), !next && self.skip.is_some(), 0.35, 0.2);
        if let Some(left) = coming {
            self.offer.0 = left;
        }
        if let Some((what, to)) = self.skip {
            (self.offer.1, self.offer.2) = (what, to);
        }
        let seen = card > 0.0 || skip > 0.0;
        // They come up into their place. What is on its way out is only to be looked at.
        let ask = if let Some((v, heading)) = self.next.clone().filter(|_| card > 0.0) {
            ui.set_opacity(card);
            self.up_next(ui, v, heading, pos2(full.right() - edge, low + 16.0 * (1.0 - card)), next)
        } else {
            if skip > 0.0 {
                ui.set_opacity(skip);
                self.skip_pill(ui, mpv, pos2(full.right() - edge, low + 16.0 * (1.0 - skip)));
            }
            None
        };
        ui.set_opacity(1.0);
        (ask, seen)
    }

    fn skip_pill(&mut self, ui: &mut Ui, mpv: &Mpv, end: egui::Pos2) {
        let (_, what, to) = self.offer;
        let w = ui.painter().layout_no_wrap(what.into(), theme::strong(15.5), theme::INK).size().x + 74.0;
        if parts::pill(ui, end - vec2(w, 48.0), icon::NEXT, what, true, false).clicked() && self.skip.is_some() {
            mpv.command(&["seek", &format!("{to:.3}"), "absolute+exact"]);
            mpv.expect(to);
            self.skip = None;
        }
    }

    fn up_next(&mut self, ui: &mut Ui, v: Arc<Video>, heading: (String, String), end: egui::Pos2, on: bool) -> Option<Ask> {
        let left = self.offer.0;
        {
            let p = ui.painter().clone();
            let r = Rect::from_min_size(end - vec2(380.0, 150.0), vec2(380.0, 150.0));
            ui.interact(r, ui.scope_id().with("next card"), Sense::click());
            p.rect_filled(r, 18.0, theme::glass(0.94));
            p.rect_stroke(r, 18.0, Stroke::new(1.0, Color32::from_white_alpha(26)), egui::StrokeKind::Inside);
            p.text(r.min + vec2(22.0, 18.0), Align2::LEFT_TOP, format!("Up next in {left:.0} s"), theme::strong(12.5), theme::SOFT);
            let g = words(&p, &heading.0, theme::strong(17.0), theme::TEXT, 336.0, 1);
            p.galley(r.min + vec2(22.0, 38.0), g, theme::TEXT);
            let g = words(&p, &heading.1, theme::body(13.0), theme::SOFT, 336.0, 1);
            p.galley(r.min + vec2(22.0, 62.0), g, theme::SOFT);
            let b = parts::pill(ui, pos2(r.left() + 18.0, r.bottom() - 62.0), icon::PLAY, "Play now", true, false);
            if b.clicked() && on {
                return Some(Ask::Open(v));
            }
            if parts::pill(ui, pos2(b.rect.right() + 10.0, r.bottom() - 62.0), "", "Not now", false, false).clicked() && on {
                self.stay = true;
            }
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
        None
    }

    fn bars(&mut self, ui: &mut Ui, core: &Arc<Core>, mpv: &Mpv, s: &State, full: Rect, fullscreen: bool) -> Option<Ask> {
        let p = ui.painter().clone();
        let mut ask = None;
        let edge = (full.width() * 0.03).clamp(20.0, 56.0);
        parts::fade(&p, Rect::from_min_size(full.min, vec2(full.width(), 130.0)), Color32::from_black_alpha(150), Align2::CENTER_TOP);
        parts::fade(&p, Rect::from_min_max(pos2(full.left(), full.bottom() - 290.0), full.max), Color32::from_black_alpha(215), Align2::CENTER_BOTTOM);

        // They come from their edges, and go back to them. What darkens the picture behind them stays.
        let away = 16.0 * (1.0 - self.here);
        let window = full;
        let full = full.translate(vec2(0.0, away));

        // The bars swallow clicks, so a near miss does not pause.
        let low = Rect::from_min_max(pos2(full.left(), full.bottom() - 108.0), full.max);
        ui.interact(low, ui.scope_id().with("low"), Sense::click());

        if disc(ui, back(window, edge + 20.0, fullscreen) - vec2(0.0, away), 42.0, icon::BACK, "Back (Esc)", false, false).clicked() {
            ask = Some(Ask::Close);
        }

        // What is playing, over the seek bar.
        let wide = full.width() - edge * 2.0;
        let mut y = full.bottom() - 104.0;
        if !self.heading.1.is_empty() {
            let g = words(&p, &self.heading.1, theme::body(15.0), theme::SOFT, wide * 0.7, 1);
            y -= g.size().y;
            p.galley(pos2(full.left() + edge, y), g, theme::SOFT);
            y -= 2.0;
        }
        let g = words(&p, &self.heading.0, theme::display((full.width() * 0.02).clamp(21.0, 32.0)), theme::TEXT, wide * 0.7, 1);
        y -= g.size().y;
        p.galley(pos2(full.left() + edge, y), g, theme::TEXT);

        let time = self.seek_bar(ui, core, mpv, s, Rect::from_min_max(pos2(full.left() + edge, full.bottom() - 98.0), pos2(full.right() - edge, full.bottom() - 74.0)));

        // The row of buttons: playing at the left, choosing at the right.
        let y = full.bottom() - 42.0;
        let on = s.loaded && self.failed.is_none();
        let mut x = full.left() + edge + 10.0;
        if button(ui, pos2(x, y), "", 23.0, "Play or pause (Space)", on).clicked() {
            mpv.command(&["cycle", "pause"]);
        }
        // One sign turns into the other.
        let still = motion::ease(ui.ctx(), egui::Id::unique("play or pause"), s.paused, 0.2, 0.2);
        let ink = if on { theme::TEXT } else { Color32::from_white_alpha(80) };
        for (sign, t) in [(icon::PLAY, still), (icon::PAUSE, 1.0 - still)] {
            motion::mark(&p, pos2(x, y), sign, theme::icons(23.0), ink.gamma_multiply(t), 0.6 + 0.4 * t);
        }
        for (by, i, tip) in [(-10.0, icon::BACK_10, "Back 10 seconds (Left)"), (30.0, icon::FORWARD_30, "Forward 30 seconds")] {
            x += 50.0;
            if button(ui, pos2(x, y), i, 21.0, tip, on).clicked() {
                self.seek_by(mpv, s, by);
            }
        }
        if let Some(to) = self.neighbour(1) {
            x += 50.0;
            let tip = match &self.next {
                Some((_, h)) => format!("Next (N)\n{}", if h.1.is_empty() { &h.0 } else { &h.1 }),
                None => "Next (N)".into(),
            };
            if button(ui, pos2(x, y), icon::NEXT, 18.0, &tip, true).clicked() {
                ask = Some(Ask::Open(to));
            }
        }
        x += 50.0;
        x = self.volume_control(ui, core, mpv, s, pos2(x, y)) + 14.0;
        if s.duration > 0.0 {
            let r = p.text(pos2(x, y), Align2::LEFT_CENTER, clock(time), theme::strong(14.0), theme::TEXT);
            p.text(pos2(r.right() + 7.0, y), Align2::LEFT_CENTER, format!("/  {}", clock(s.duration)), theme::body(14.0), theme::SOFT);
        }

        let mut x = full.right() - edge - 10.0;
        let (i, tip) = if fullscreen { (icon::WINDOW, "Leave fullscreen (F)") } else { (icon::FULL, "Fullscreen (F)") };
        if button(ui, pos2(x, y), i, 19.0, tip, true).clicked() {
            ask = Some(Ask::ToggleFullscreen);
        }
        let sounds = s.tracks.iter().filter(|t| t.kind == "audio").count();
        for (menu, i, tip) in [(Menu::More, icon::MORE, "More"), (Menu::Tracks, icon::CAPTIONS, "Audio and subtitles (A, S)"), (Menu::Episodes, icon::EPISODES, "Episodes (E)")] {
            // A file of one's own may have nothing to choose here.
            let none = self.video.message == 0 && sounds < 2 && !s.tracks.iter().any(|t| t.kind == "sub");
            if menu == Menu::Tracks && none || menu == Menu::Episodes && !self.series {
                continue;
            }
            x -= 48.0;
            let r = button(ui, pos2(x, y), i, 20.0, tip, s.loaded || menu == Menu::Episodes);
            if r.clicked() || menu == Menu::Episodes && std::mem::take(&mut self.call) {
                let same = self.menu.is_some_and(|(_, by)| by == r.rect);
                self.menu = (!same).then_some((menu, r.rect));
            }
        }
        // One can still be on its way out while the next comes in.
        for menu in [Menu::Tracks, Menu::Online, Menu::More, Menu::Cast] {
            let by = self.menu.filter(|(m, _)| *m == menu).map(|(_, by)| by);
            let t = motion::ease(ui.ctx(), ui.scope_id().with(("menu comes", menu as u8)), by.is_some(), 0.22, 0.14);
            if t > 0.0 {
                self.menu(ui, core, mpv, s, menu, by, window, t);
            }
        }
        ask
    }

    /// The line the video is a place on. Returns the time to show: where it plays, or where the
    /// viewer is dragging it to.
    fn seek_bar(&mut self, ui: &mut Ui, core: &Core, mpv: &Mpv, s: &State, area: Rect) -> f64 {
        let p = ui.painter().clone();
        let (left, right, y) = (area.left(), area.right(), area.center().y);
        let r = ui.interact(area, ui.scope_id().with("seek"), Sense::click_and_drag());
        let span = s.duration.max(0.001);
        let at = |x: f32| ((x - left) / (right - left)).clamp(0.0, 1.0) as f64 * span;
        let x = |t: f64| left + (right - left) * (t / span).clamp(0.0, 1.0) as f32;
        let up = ui.ctx().animate_bool_with_time(r.id, r.hovered() || r.dragged(), 0.12);
        let half = 1.75 + 1.25 * up;
        let bar = |a: f32, b: f32| Rect::from_min_max(pos2(a, y - half), pos2(b.max(a), y + half));
        p.rect_filled(bar(left, right), half, Color32::from_white_alpha(56));
        let time = self.scrub.unwrap_or(s.time);
        // How far it could play on from here. What else is on disk would be specks along the line.
        if let Some(f) = core.hub.get(self.video.file).filter(|f| f.size > 0) {
            let size = f.size as f64;
            let here = (s.time / span * size) as u64;
            let end = f.ranges.end_from(here) as f64 / size * span;
            p.rect_filled(bar(left, x(end.max(s.cache_time))), half, Color32::from_white_alpha(64));
        }
        p.rect_filled(bar(left, x(time)), half, theme::TEXT);
        if up > 0.0 {
            p.circle_filled(pos2(x(time), y), 7.5 * up, theme::TEXT);
        }
        if s.duration <= 0.0 {
            return time;
        }
        let over = r.hover_pos().or_else(|| r.interact_pointer_pos());
        if let Some(h) = over {
            self.over = h.x;
        }
        let t = motion::ease(ui.ctx(), r.id.with("preview"), over.is_some(), 0.18, 0.16);
        if t > 0.0 {
            let whole = ui.opacity();
            ui.set_opacity(whole * t);
            self.preview(ui, mpv, core, s, at(self.over), self.over, area.translate(vec2(0.0, 8.0 * (1.0 - t))));
            ui.set_opacity(whole);
        } else if let Some(p) = &mut self.peek {
            p.away();
        }
        if r.dragged() || r.is_pointer_button_down_on() {
            self.scrub = r.interact_pointer_pos().map(|h| at(h.x));
        } else if let Some(t) = self.scrub.take().or_else(|| r.interact_pointer_pos().filter(|_| r.clicked()).map(|h| at(h.x))) {
            // A quick click is over within one frame, and was never seen held down.
            mpv.command(&["seek", &format!("{t:.3}"), "absolute+exact"]);
            // The bar stays where it was let go until mpv has moved.
            mpv.expect(t);
        }
        time
    }

    /// What there is to see at a place on the seek bar, over it.
    #[allow(clippy::too_many_arguments)]
    fn preview(&mut self, ui: &Ui, mpv: &Mpv, core: &Core, s: &State, t: f64, x: f32, area: Rect) {
        let p = ui.painter();
        let peek = self.peek.get_or_insert_with(|| {
            let ctx = ui.ctx().clone();
            Peek::new(mpv.natives(), core.hub.clone(), self.video.file, &self.address, s.duration, move || ctx.request_repaint())
        });
        let text = p.layout_no_wrap(clock(t), theme::strong(14.0), theme::TEXT);
        let wide = (area.width() * 0.19).clamp(150.0, 320.0);
        let most = vec2(wide, wide * 0.5625);
        let (size, picture) = match peek.look(ui.ctx(), t) {
            Glimpse::Picture(tex) => (most.min(vec2(most.y, most.x) * ratio(tex.resolution_vec2())), Some(tex)),
            Glimpse::Coming(shape) => (most.min(vec2(most.y, most.x) * ratio(vec2(shape, 1.0))), None),
            // Nothing to be had there now: the time alone.
            Glimpse::Nothing => (vec2(text.size().x, 0.0), None),
        };
        let middle = x.clamp(area.left() + size.x / 2.0, (area.right() - size.x / 2.0).max(area.left() + size.x / 2.0));
        // Under the picture, so it covers none of it, and in the same place without one.
        p.galley(pos2(middle - text.size().x / 2.0, area.top() - 4.0 - text.size().y), text.clone(), theme::TEXT);
        if size.y < 1.0 {
            return;
        }
        let r = Rect::from_min_size(pos2(middle - size.x / 2.0, area.top() - 12.0 - text.size().y - size.y), size);
        let shadow = egui::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(150) };
        p.add(shadow.as_shape(r, theme::ROUND));
        p.rect_filled(r, theme::ROUND, theme::PANEL);
        match picture {
            Some(tex) => _ = egui::Image::new(&tex).corner_radius(theme::ROUND).paint_at(ui, r),
            None => parts::hole(ui, r),
        }
        p.rect_stroke(r, theme::ROUND, Stroke::new(1.0, Color32::from_white_alpha(46)), egui::StrokeKind::Inside);
    }

    /// The loudspeaker, whose slider comes out while the pointer is there. Returns where it ends.
    fn volume_control(&mut self, ui: &mut Ui, core: &Core, mpv: &Mpv, s: &State, at: egui::Pos2) -> f32 {
        const LONG: f32 = 92.0;
        let quiet = s.muted || s.volume < 0.5;
        let id = ui.scope_id().with("volume");
        let was = ui.ctx().animate_bool_with_time(id.with("out"), ui.data(|d| d.get_temp(id).unwrap_or(false)), 0.16);
        let mark = button(ui, at, if quiet { icon::MUTE } else { icon::VOLUME }, 20.0, "Mute (M)", true);
        if mark.clicked() {
            mpv.command(&["cycle", "mute"]);
        }
        let left = at.x + 26.0;
        let track = Rect::from_min_size(pos2(left, at.y - 16.0), vec2(LONG * was, 32.0));
        let mut out = mark.hovered();
        if was > 0.0 {
            let r = ui.interact(track.expand2(vec2(6.0, 4.0)), id, Sense::click_and_drag());
            out |= r.hovered() || r.dragged();
            let level = if quiet { 0.0 } else { (s.volume / 100.0).min(1.0) as f32 };
            let p = ui.painter().with_clip_rect(track.expand2(vec2(8.0, 0.0)));
            let line = |w: f32| Rect::from_min_max(pos2(left, at.y - 1.75), pos2(left + w, at.y + 1.75));
            p.rect_filled(line(track.width()), 1.75, Color32::from_white_alpha(70));
            p.rect_filled(line(track.width() * level), 1.75, theme::TEXT);
            p.circle_filled(pos2(left + track.width() * level, at.y), 5.5 * was, theme::TEXT);
            if let Some(h) = r.interact_pointer_pos().filter(|_| r.is_pointer_button_down_on() || r.clicked()) {
                self.volume(core, mpv, ((h.x - left) / LONG).clamp(0.0, 1.0) as f64 * 100.0);
            }
        }
        ui.data_mut(|d| d.insert_temp(id, out));
        left + (LONG + 8.0) * was
    }

    /// Where the corner of everything that opens is: over the end of the seek bar.
    pub fn corner(full: Rect) -> egui::Pos2 {
        full.right_bottom() - vec2((full.width() * 0.03).clamp(20.0, 56.0), 112.0)
    }

    #[allow(clippy::too_many_arguments)]
    fn menu(&mut self, ui: &mut Ui, core: &Arc<Core>, mpv: &Mpv, s: &State, menu: Menu, by: Option<Rect>, full: Rect, t: f32) {
        let mut close = false;
        let mut to = None;
        let mut chosen = None;
        let audio: Vec<&Track> = s.tracks.iter().filter(|t| t.kind == "audio").collect();
        let subs: Vec<&Track> = s.tracks.iter().filter(|t| t.kind == "sub").collect();
        let online = self.video.message != 0 && !subtitles_key(&core.store.get().settings).is_empty();
        // A single sound track is no choice.
        let sides = (audio.len() > 1, self.video.message != 0 || !subs.is_empty());
        let (heard, read) = (called(&audio), called(&subs));
        // As wide as their longest name asks for.
        let room = |names: &[String]| {
            let p = ui.painter();
            let most = names.iter().map(|n| p.layout_no_wrap(n.clone(), theme::strong(14.5), theme::TEXT).size().x).fold(0.0, f32::max);
            (most + 54.0).clamp(170.0, 280.0)
        };
        let halves = (room(&heard), room(&read));
        let wide = match menu {
            Menu::Tracks if sides.0 && sides.1 => halves.0 + halves.1,
            Menu::Tracks => 260.0,
            Menu::Online => 380.0,
            _ => 320.0,
        };
        let at = Player::corner(full) + vec2(0.0, 12.0 * (1.0 - t));
        let tall = (full.height() - 250.0).clamp(120.0, 460.0);
        egui::Area::new(ui.scope_id().with(("menu", menu as u8))).order(egui::Order::Foreground).pivot(Align2::RIGHT_BOTTOM).fixed_pos(at).interactable(by.is_some()).show(ui.ctx(), |ui| {
            ui.set_opacity(t);
            parts::surface().show(ui, |ui| {
                ui.set_width(wide);
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                match menu {
                    Menu::Tracks => {
                        let rows = if sides.0 { audio.len() } else { 0 }.max(if sides.1 { subs.len() + 1 } else { 0 });
                        let high = (rows as f32 * parts::ITEM).min(tall - parts::ITEM);
                        let (left, right) = if sides.0 && sides.1 { halves } else { (wide, wide) };
                        ui.horizontal_top(|ui| {
                            if sides.0 {
                                column(ui, "Audio", left, high, |ui| {
                                    for (t, name) in audio.iter().zip(&heard) {
                                        if option(ui, name, "", t.selected) {
                                            mpv.set("aid", &t.id.to_string());
                                        }
                                    }
                                });
                            }
                            if sides.1 {
                                column(ui, "Subtitles", right, high, |ui| {
                                    if option(ui, "Off", "", !subs.iter().any(|t| t.selected)) {
                                        mpv.set("sid", "no");
                                    }
                                    for (t, name) in subs.iter().zip(&read) {
                                        if option(ui, name, "", t.selected) {
                                            mpv.set("sid", &t.id.to_string());
                                        }
                                    }
                                });
                            }
                        });
                        if online {
                            parts::rule(ui);
                            if action(ui, icon::SEARCH, "Find subtitles online", "") {
                                to = Some(Menu::Online);
                                if matches!(*self.online.lock(), Search::Idle | Search::Failed(_)) {
                                    self.find_subtitles(ui, core);
                                }
                            }
                        }
                    }
                    Menu::Online => {
                        if parts::head(ui, "Subtitles online") {
                            to = Some(Menu::Tracks);
                        }
                        let now = self.online.lock().clone();
                        match now {
                            Search::Idle | Search::Going => soft(ui, "Looking at OpenSubtitles"),
                            Search::Failed(e) => {
                                soft(ui, &e);
                                if action(ui, icon::REFRESH, "Try again", "") {
                                    self.find_subtitles(ui, core);
                                }
                            }
                            Search::Found(f) if f.is_empty() => soft(ui, "OpenSubtitles has none for this video in your languages."),
                            Search::Found(f) => {
                                let high = (f.len() as f32 * parts::ITEM).min(tall - 50.0);
                                egui::ScrollArea::vertical().id_salt("online").max_height(high).min_scrolled_height(high).show(ui, |ui| for f in &f {
                                    let language = format!("{}{}", language(&f.language), if f.impaired { " (SDH)" } else { "" });
                                    if action(ui, "", &f.release, &language) {
                                        self.fetch_subtitles(ui, core, f);
                                        close = true;
                                    }
                                });
                            }
                        }
                    }
                    Menu::More => {
                        parts::title(ui, "Speed");
                        let names: Vec<String> = SPEEDS.iter().map(f64::to_string).collect();
                        if let Some(i) = parts::steps(ui, &names, SPEEDS.iter().position(|v| (s.speed - v).abs() < 0.01)) {
                            mpv.set("speed", &SPEEDS[i].to_string());
                        }
                        parts::rule(ui);
                        if subs.iter().any(|t| t.selected) {
                            let way = parts::nudge(ui, "Subtitle timing", &if s.sub_delay.abs() < 0.05 { "0.0 s".into() } else { format!("{:+.1} s", s.sub_delay) });
                            if way != 0.0 {
                                mpv.set("sub-delay", &format!("{:.1}", s.sub_delay + way * 0.1));
                            }
                        }
                        if action(ui, icon::FIT, if self.filled { "Show the whole picture" } else { "Fill the screen" }, "") {
                            self.fill(mpv);
                            close = true;
                        }
                        if self.video.message != 0 {
                            if action(ui, icon::CAST, "Play on a television", "") {
                                to = Some(Menu::Cast);
                                if !matches!(*self.devices.lock(), Search::Going) {
                                    look(ui, &self.devices, || Ok(cast::find()));
                                }
                            }
                            if !self.video.locked && action(ui, icon::DOWNLOAD, "Save on this computer", "") {
                                close = true;
                                if core.download(&self.video) {
                                    self.say("Saving to this computer");
                                }
                            }
                        }
                    }
                    Menu::Cast => {
                        if parts::head(ui, "Play on a television") {
                            to = Some(Menu::More);
                        }
                        let now = self.devices.lock().clone();
                        match now {
                            Search::Found(d) if !d.is_empty() => {
                                let high = (d.len() as f32 * parts::ITEM).min(tall - 50.0);
                                egui::ScrollArea::vertical().id_salt("devices").max_height(high).min_scrolled_height(high).show(ui, |ui| for d in d {
                                    if action(ui, icon::CAST, &d.name, "") {
                                        chosen = Some(d);
                                    }
                                });
                            }
                            Search::Found(_) | Search::Failed(_) => {
                                soft(ui, "No television answered. It must be on, and on the same network as this computer.");
                                if action(ui, icon::REFRESH, "Look again", "") {
                                    look(ui, &self.devices, || Ok(cast::find()));
                                }
                            }
                            _ => soft(ui, "Looking for televisions in your network"),
                        }
                    }
                    Menu::Episodes => {}
                }
            });
        });
        // One on its way out has no say any more.
        let Some(by) = by else { return };
        if let Some(d) = chosen {
            self.start_cast(ui, core, mpv, s, &d);
        }
        if close {
            self.menu = None;
        } else if let Some(m) = to {
            self.menu = Some((m, by));
        }
    }

    fn stats(&self, ui: &Ui, core: &Core, s: &State, full: Rect) {
        let stat = |k: &str| s.stats.get(k).cloned().unwrap_or_default();
        let file = core.hub.get(self.video.file).unwrap_or_default();
        let text = format!(
            "{} {}x{} at {} fps\nDecoder: {}\nDropped frames: {} shown late, {} not decoded\nAhead in memory: {:.0} s\nOn disk: {} of {}",
            stat("video-format"),
            stat("width"),
            stat("height"),
            stat("container-fps").chars().take(6).collect::<String>(),
            if s.hwdec.is_empty() || s.hwdec == "no" { "software" } else { &s.hwdec },
            stat("frame-drop-count"),
            stat("decoder-frame-drop-count"),
            (s.cache_time - s.time).max(0.0),
            crate::media::bytes(file.downloaded),
            crate::media::bytes(file.size),
        );
        let p = ui.painter();
        let g = p.layout_no_wrap(text, theme::body(13.0), theme::TEXT);
        let r = Rect::from_min_size(full.min + vec2(24.0, 84.0), g.size() + vec2(24.0, 20.0));
        p.rect_filled(r, 14.0, theme::glass(0.9));
        p.galley(r.min + vec2(12.0, 10.0), g, theme::TEXT);
    }
}

/// Runs `f` on a thread of its own and leaves what it found in `at`.
fn look<T: Send + 'static>(ui: &Ui, at: &Shared<T>, f: impl FnOnce() -> Result<Vec<T>, String> + Send + 'static) {
    *at.lock() = Search::Going;
    let (at, ctx) = (at.clone(), ui.ctx().clone());
    std::thread::spawn(move || {
        let found = f().map_or_else(Search::Failed, Search::Found);
        *at.lock() = found;
        ctx.request_repaint();
    });
}

fn subtitles_key(s: &crate::store::Settings) -> String {
    let own = s.subtitles_key.trim();
    if own.is_empty() { env!("OPENSUBTITLES_API_KEY").into() } else { own.into() }
}

fn step(now: f64, by: isize) -> f64 {
    let at = SPEEDS.iter().position(|v| *v >= now - 0.01).unwrap_or(SPEEDS.len() - 1);
    SPEEDS[at.saturating_add_signed(by).min(SPEEDS.len() - 1)]
}

/// A list with its name over it, next to another.
fn column(ui: &mut Ui, name: &str, wide: f32, high: f32, add: impl FnOnce(&mut Ui)) {
    ui.vertical(|ui| {
        ui.set_width(wide);
        parts::title(ui, name);
        egui::ScrollArea::vertical().id_salt(name).max_height(high).min_scrolled_height(high).show(ui, add);
    });
}

/// What tracks are called: the language alone, with more of what is known only where two would
/// otherwise read the same.
fn called(tracks: &[&Track]) -> Vec<String> {
    let mut names: Vec<String> = tracks.iter().map(|t| name(t, 0)).collect();
    for much in 1..=3 {
        let twice: Vec<bool> = names.iter().map(|n| names.iter().filter(|m| *m == n).count() > 1).collect();
        for (i, _) in twice.iter().enumerate().filter(|(_, t)| **t) {
            names[i] = name(tracks[i], much);
        }
    }
    names
}

fn name(t: &Track, much: usize) -> String {
    let said = t.title.as_deref().unwrap_or("").trim();
    let language = t.lang.as_deref().filter(|l| !l.is_empty() && *l != "und").map(language);
    let other = !said.is_empty() && language.as_ref().is_none_or(|l| !said.eq_ignore_ascii_case(l));
    let low = said.to_lowercase();
    let has = |w: &str| low.split(|c: char| !c.is_alphanumeric()).any(|x| x == w);
    let mut parts: Vec<String> = vec![];
    match &language {
        Some(l) => {
            let kind = [("commentary", "commentary"), ("sdh", "SDH"), ("cc", "SDH"), ("forced", "forced"), ("songs", "songs")];
            let kind = kind.iter().find(|(w, _)| has(w)).filter(|_| much == 0);
            parts.push(kind.map_or(l.clone(), |(_, k)| format!("{l} ({k})")));
            if other && much > 0 {
                parts.push(said.into());
            }
        }
        None if other => parts.push(said.into()),
        None => parts.push(format!("Track {}", t.id)),
    }
    if t.kind == "audio" && much > 1 {
        match t.demux_channel_count {
            Some(6) => parts.push("5.1".into()),
            Some(8) => parts.push("7.1".into()),
            _ => {}
        }
        if much > 2 {
            parts.extend(t.codec.as_ref().map(|c| c.to_uppercase()));
        }
    }
    parts.join(" \u{b7} ")
}

/// A few quiet words in a menu.
fn soft(ui: &mut Ui, text: &str) {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
        ui.add(egui::Label::new(egui::RichText::new(text).font(theme::body(13.5)).color(theme::SOFT)).wrap());
    });
}

/// Width over height and height over width.
fn ratio(size: egui::Vec2) -> egui::Vec2 {
    vec2(size.x / size.y.max(1.0), size.y / size.x.max(0.01))
}

pub fn button(ui: &mut Ui, at: egui::Pos2, icon: &str, size: f32, tip: &str, on: bool) -> egui::Response {
    let r = Rect::from_center_size(at, vec2(40.0, 40.0));
    // One that is off still takes the click, which would pause the video behind it.
    let resp = ui.interact(r, ui.scope_id().with((icon, at.x as i32, tip.len())), if on { Sense::click() } else { Sense::CLICK });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, on, tip));
    let t = motion::ease(ui.ctx(), resp.id.with("lit"), on && (resp.hovered() || resp.has_focus()), 0.14, 0.2);
    if t > 0.0 {
        ui.painter().circle_filled(r.center(), 15.0 + 5.0 * t, Color32::from_white_alpha(36).gamma_multiply(t));
    }
    let c = if on { theme::TEXT } else { Color32::from_white_alpha(80) };
    ui.painter().text(r.center(), Align2::CENTER_CENTER, icon, theme::icons(size), c);
    resp.on_hover_text(tip)
}

/// The chapter playing now, if it is one that many skip, and where it ends.
fn skippable(s: &State) -> Option<(&'static str, f64)> {
    let at = s.chapters.iter().rposition(|c| c.time <= s.time + 0.05)?;
    let end = s.chapters.get(at + 1)?.time;
    let name = s.chapters[at].title.as_deref()?.trim().to_lowercase();
    let is = |all: &[&str]| all.iter().any(|w| name == *w || name.strip_prefix(w).is_some_and(|r| r.starts_with([' ', ':'])));
    let what = if is(&["intro", "opening", "op", "main titles", "title sequence", "opening credits"]) {
        "Skip intro"
    } else if is(&["recap", "previously"]) {
        "Skip recap"
    } else if is(&["credits", "end credits", "ending", "ed", "outro"]) {
        "Skip credits"
    } else {
        return None;
    };
    // A "chapter" of half the video is no intro, and one about to end is not worth a button.
    (end - s.chapters[at].time < 400.0 && end - s.time > 2.0).then_some((what, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_goes_by_steps_and_stops_at_the_ends() {
        assert_eq!((step(1.0, 1), step(1.0, -1)), (1.25, 0.75));
        assert_eq!((step(2.0, 1), step(0.5, -1), step(9.0, 1)), (2.0, 0.5, 2.0));
    }

    #[test]
    fn tracks_say_no_more_than_it_takes_to_tell_them_apart() {
        let track = |id, kind: &str, lang: &str, title: &str, codec: &str, channels| Track {
            id,
            kind: kind.into(),
            lang: Some(lang.into()),
            title: Some(title.into()),
            codec: Some(codec.into()),
            demux_channel_count: Some(channels),
            ..Default::default()
        };
        let names = |all: &[Track]| called(&all.iter().collect::<Vec<_>>());
        assert_eq!(names(&[track(1, "audio", "eng", "@somebody AAC 192k", "aac", 2), track(2, "audio", "hin", "", "eac3", 6)]), ["English", "Hindi"]);
        assert_eq!(names(&[track(1, "audio", "eng", "", "aac", 2), track(2, "audio", "eng", "", "eac3", 6)]), ["English", "English \u{b7} 5.1"]);
        assert_eq!(names(&[track(1, "audio", "eng", "", "aac", 2), track(2, "audio", "eng", "", "opus", 2)]), ["English \u{b7} AAC", "English \u{b7} OPUS"]);
        assert_eq!(names(&[track(1, "sub", "eng", "", "", 0), track(2, "sub", "eng", "SDH", "", 0), track(3, "sub", "und", "", "", 0)]), ["English", "English (SDH)", "Track 3"]);
        assert_eq!(names(&[track(7, "sub", "", "\u{0}\u{fffd}", "", 0), track(8, "sub", "zz-?", "forcedly", "", 0)]).len(), 2);
        assert!(names(&[]).is_empty());
    }

    #[test]
    fn an_intro_can_be_skipped_and_little_else() {
        use crate::mpv::Chapter;
        let chapter = |time: f64, t: &str| Chapter { time, title: Some(t.into()), ..Default::default() };
        let chapters = Arc::new(vec![chapter(0.0, "Recap"), chapter(60.0, "Opening Credits"), chapter(150.0, "Opera night"), chapter(1200.0, "Credits")]);
        let at = |time: f64| skippable(&State { time, chapters: chapters.clone(), ..Default::default() });
        assert_eq!(at(10.0), Some(("Skip recap", 60.0)));
        assert_eq!(at(61.0), Some(("Skip intro", 150.0)));
        assert_eq!((at(149.0), at(200.0), at(1300.0)), (None, None, None));
        assert_eq!(skippable(&State::default()), None);
    }

    #[test]
    fn what_comes_after() {
        let v = |message| Arc::new(Video { chat: 1, message, ..Default::default() });
        let q = [v(1), v(2)];
        assert_eq!(Player::after(&q, &v(1)).map(|v| v.message), Some(2));
        assert!(Player::after(&q, &v(2)).is_none() && Player::after(&q, &v(7)).is_none());
    }

    #[test]
    fn a_track_always_has_a_name() {
        assert_eq!(name(&Track { id: 2, ..Default::default() }, 0), "Track 2");
        let t = Track { kind: "audio".into(), lang: Some("eng".into()), codec: Some("eac3".into()), demux_channel_count: Some(6), ..Default::default() };
        assert_eq!(name(&t, 3), "English \u{b7} 5.1 \u{b7} EAC3");
        let sub = |lang: &str, title: &str| name(&Track { kind: "sub".into(), lang: Some(lang.into()), title: Some(title.into()), ..Default::default() }, 1);
        assert_eq!([sub("en", "SDH"), sub("en", "english"), sub("pt-BR", "")], ["English \u{b7} SDH", "English", "Portuguese (BR)"]);
        assert_eq!([sub("und", "Signs"), sub("xx", "")], ["Signs", "xx"]);
    }
}

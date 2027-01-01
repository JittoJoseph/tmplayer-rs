//! The controls over the video. They live in a layer of their own (see `gfx`), and when they hide
//! that layer goes away with them: a playing video costs the UI nothing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Color32, CursorIcon, Key, Rect, Sense, Stroke, Ui};

use super::parts::{self, disc, words};
use super::theme::{self, icon};
use crate::cast::{self, Device, Session, Show};
use crate::core::Core;
use crate::media::{clock, Video};
use crate::names::{self, language};
use crate::mpv::{End, Mpv, State, Track};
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
    Audio,
    Subtitles,
    Speed,
    Cast,
}

pub struct Player {
    pub video: Video,
    /// Its title, and what goes under that.
    heading: (String, String),
    /// What plays after it, and its heading.
    next: Option<(Arc<Video>, (String, String))>,
    /// The viewer does not want to hear about the next one.
    stay: bool,
    opened: Instant,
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
    generation: u64,
    begun: bool,
    resume: (Option<i64>, Option<i64>),
    moved: Instant,
    menu: Option<(Menu, Rect)>,
    scrub: Option<f64>,
    osd: Option<(String, Instant)>,
    saved: Instant,
    failed: Option<String>,
    shown: bool,
    stats: bool,
    /// Keeps the controls up, for the benchmark.
    pub pinned: bool,
}

pub enum Ask {
    Nothing,
    Close,
    Open(Arc<Video>),
    ToggleFullscreen,
    DragWindow,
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

    pub fn since(&self) -> Instant {
        self.opened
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
            opened: now,
            filled: false,
            skip: None,
            want: Want::default(),
            online: Default::default(),
            fetched: Default::default(),
            devices: Default::default(),
            cast: None,
            video,
            queue,
            generation,
            begun: false,
            resume,
            moved: now,
            menu: None,
            scrub: None,
            osd: (start > 0.0).then(|| (format!("Resumed at {}", clock(start)), now)),
            saved: now,
            failed: None,
            shown: true,
            stats: false,
            pinned: false,
        }
    }

    pub fn close(&mut self, core: &Arc<Core>, mpv: &Mpv) {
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
        if keys.3 || disc(ui, full.min + vec2(50.0, 44.0), 42.0, icon::BACK, "Stop and go back (Esc)", false, false).clicked() {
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

    pub fn queue(&self) -> Vec<Arc<Video>> {
        self.queue.clone()
    }

    fn neighbour(&self, by: isize) -> Option<Arc<Video>> {
        let at = self.queue.iter().position(|v| v.key() == self.video.key())?;
        self.queue.get(at.checked_add_signed(by)?).cloned()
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
                    egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                    _ => None,
                })
                .collect()
        });
        for (key, with) in pressed {
            match key {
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
            return (self.casting(ui, core, mpv, full), true);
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
        let bars = fresh || s.paused && s.loaded || self.menu.is_some() || self.scrub.is_some() || self.failed.is_some() || !s.loaded;
        if bars != self.shown {
            self.shown = bars;
            // Subtitles step up out of the controls' way.
            mpv.set("sub-pos", if bars { "86" } else { "100" });
        }

        let surface = ui.interact(full, ui.scope_id().with("surface"), Sense::click_and_drag());
        if surface.drag_started_by(egui::PointerButton::Primary) && !fullscreen {
            ask = Ask::DragWindow;
        }
        if surface.double_clicked() {
            // The first click of the two paused it.
            mpv.command(&["cycle", "pause"]);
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
        } else if waiting {
            egui::Spinner::new().size(46.0).color(theme::TEXT).paint_at(ui, Rect::from_center_size(full.center(), vec2(46.0, 46.0)));
            if !s.loaded {
                if let Some(f) = core.hub.get(self.video.file).filter(|f| f.active) {
                    let text = format!("{} received", crate::media::bytes(f.downloaded));
                    p.text(full.center() + vec2(0.0, 52.0), Align2::CENTER_CENTER, text, theme::body(13.0), theme::SOFT);
                }
            }
        }

        if bars {
            if let Some(a) = self.bars(ui, core, mpv, &s, full, fullscreen) {
                ask = a;
            }
        } else {
            ctx.set_cursor_icon(CursorIcon::None);
        }
        let mut drawn = bars || waiting;
        if let Some(a) = self.offers(ui, mpv, coming, full, bars) {
            ask = a;
        }
        drawn |= coming.is_some() || self.skip.is_some();
        if let Some((text, at)) = &self.osd {
            let left = 1.2 - at.elapsed().as_secs_f32();
            if left > 0.0 {
                let g = p.layout_no_wrap(text.clone(), theme::strong(18.0), theme::TEXT);
                let r = Rect::from_center_size(pos2(full.center().x, full.top() + 90.0), g.size() + vec2(40.0, 20.0));
                p.rect_filled(r, r.height() / 2.0, theme::glass(0.86));
                p.galley(r.center() - g.size() / 2.0, g, theme::TEXT);
                ctx.request_repaint_after(Duration::from_secs_f32(left + 0.01));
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
    fn offers(&mut self, ui: &mut Ui, mpv: &Mpv, coming: Option<f64>, full: Rect, bars: bool) -> Option<Ask> {
        let edge = (full.width() * 0.03).clamp(20.0, 56.0);
        let low = full.bottom() - if bars { 176.0 } else { 56.0 };
        if let (Some(left), Some((v, heading))) = (coming, self.next.clone()) {
            let p = ui.painter().clone();
            let r = Rect::from_min_size(pos2(full.right() - edge - 380.0, low - 150.0), vec2(380.0, 150.0));
            ui.interact(r, ui.scope_id().with("next card"), Sense::click());
            p.rect_filled(r, 18.0, theme::glass(0.94));
            p.rect_stroke(r, 18.0, Stroke::new(1.0, Color32::from_white_alpha(26)), egui::StrokeKind::Inside);
            p.text(r.min + vec2(22.0, 18.0), Align2::LEFT_TOP, format!("Up next in {left:.0} s"), theme::strong(12.5), theme::SOFT);
            let g = words(&p, &heading.0, theme::strong(17.0), theme::TEXT, 336.0, 1);
            p.galley(r.min + vec2(22.0, 38.0), g, theme::TEXT);
            let g = words(&p, &heading.1, theme::body(13.0), theme::SOFT, 336.0, 1);
            p.galley(r.min + vec2(22.0, 62.0), g, theme::SOFT);
            let b = parts::pill(ui, pos2(r.left() + 18.0, r.bottom() - 62.0), icon::PLAY, "Play now", true, false);
            if b.clicked() {
                return Some(Ask::Open(v));
            }
            if parts::pill(ui, pos2(b.rect.right() + 10.0, r.bottom() - 62.0), "", "Not now", false, false).clicked() {
                self.stay = true;
            }
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        } else if let Some((what, to)) = self.skip {
            let w = ui.painter().layout_no_wrap(what.into(), theme::strong(15.5), theme::INK).size().x + 74.0;
            if parts::pill(ui, pos2(full.right() - edge - w, low - 48.0), icon::NEXT, what, true, false).clicked() {
                mpv.command(&["seek", &format!("{to:.3}"), "absolute+exact"]);
                mpv.expect(to);
                self.skip = None;
            }
        }
        None
    }

    fn bars(&mut self, ui: &mut Ui, core: &Arc<Core>, mpv: &Mpv, s: &State, full: Rect, fullscreen: bool) -> Option<Ask> {
        let p = ui.painter().clone();
        let mut ask = None;
        let edge = (full.width() * 0.03).clamp(20.0, 56.0);
        parts::fade(&p, Rect::from_min_size(full.min, vec2(full.width(), 130.0)), Color32::from_black_alpha(150), Align2::CENTER_TOP);
        parts::fade(&p, Rect::from_min_max(pos2(full.left(), full.bottom() - 330.0), full.max), Color32::from_black_alpha(225), Align2::CENTER_BOTTOM);

        // The bars swallow clicks, so a near miss does not pause.
        let low = Rect::from_min_max(pos2(full.left(), full.bottom() - 116.0), full.max);
        ui.interact(low, ui.scope_id().with("low"), Sense::click());

        if disc(ui, pos2(full.left() + edge + 20.0, full.top() + 44.0), 42.0, icon::BACK, "Back (Esc)", false, false).clicked() {
            ask = Some(Ask::Close);
        }

        // What is playing, over the seek bar.
        let wide = full.width() - edge * 2.0;
        let mut y = full.bottom() - 118.0;
        if !self.heading.1.is_empty() {
            let g = words(&p, &self.heading.1, theme::body(15.0), theme::SOFT, wide * 0.7, 1);
            y -= g.size().y;
            p.galley(pos2(full.left() + edge, y), g, theme::SOFT);
            y -= 4.0;
        }
        let g = words(&p, &self.heading.0, theme::display((full.width() * 0.021).clamp(22.0, 34.0)), theme::TEXT, wide * 0.7, 1);
        y -= g.size().y;
        p.galley(pos2(full.left() + edge, y), g, theme::TEXT);

        // The large buttons in the middle.
        if s.loaded && self.failed.is_none() {
            let c = full.center();
            // A white picture must not swallow them.
            for (x, r) in [(0.0, 42.0), (-112.0, 29.0), (112.0, 29.0)] {
                p.circle_filled(c + vec2(x, 0.0), r, Color32::from_black_alpha(105));
            }
            if !(s.buffering || s.seeking) && disc(ui, c, 84.0, if s.paused { icon::PLAY } else { icon::PAUSE }, "Play or pause (Space)", false, false).clicked() {
                mpv.command(&["cycle", "pause"]);
            }
            if disc(ui, c - vec2(112.0, 0.0), 58.0, icon::BACK_10, "Back 10 seconds (Left)", false, false).clicked() {
                self.seek_by(mpv, s, -10.0);
            }
            if disc(ui, c + vec2(112.0, 0.0), 58.0, icon::FORWARD_30, "Forward 30 seconds", false, false).clicked() {
                self.seek_by(mpv, s, 30.0);
            }
        }

        // The seek bar.
        let room = if s.duration >= 3600.0 { 76.0 } else { 62.0 };
        let (left, right) = (full.left() + edge + room, full.right() - edge - room);
        let y = full.bottom() - 92.0;
        let area = Rect::from_min_max(pos2(left, y - 12.0), pos2(right, y + 12.0));
        let r = ui.interact(area, ui.scope_id().with("seek"), Sense::click_and_drag());
        let span = s.duration.max(0.001);
        let at = |x: f32| ((x - left) / (right - left)).clamp(0.0, 1.0) as f64 * span;
        let x = |t: f64| left + (right - left) * (t / span).clamp(0.0, 1.0) as f32;
        let active = r.hovered() || r.dragged();
        let half = if active { 3.5 } else { 2.5 };
        let bar = |a: f32, b: f32| Rect::from_min_max(pos2(a, y - half), pos2(b.max(a), y + half));
        p.rect_filled(bar(left, right), half, Color32::from_white_alpha(50));
        if let Some(f) = core.hub.get(self.video.file).filter(|f| f.size > 0) {
            for (a, b) in f.ranges.iter() {
                let fx = |n: u64| left + (right - left) * (n as f64 / f.size as f64).min(1.0) as f32;
                p.rect_filled(bar(fx(*a), fx(*b)), half, Color32::from_white_alpha(70));
            }
        }
        let time = self.scrub.unwrap_or(s.time);
        p.rect_filled(bar(left, x(time)), half, theme::TEXT);
        for c in s.chapters.iter().filter(|c| c.time > 0.0) {
            p.rect_filled(Rect::from_center_size(pos2(x(c.time), y), vec2(2.0, half * 2.0)), 0.0, theme::BACK);
        }
        p.circle_filled(pos2(x(time), y), if active { 8.0 } else { 5.5 }, theme::TEXT);
        if s.duration > 0.0 {
            if let Some(h) = r.hover_pos().or_else(|| r.interact_pointer_pos()) {
                let t = at(h.x);
                let chapter = s.chapters.iter().rev().find(|c| c.time <= t).and_then(|c| c.title.clone());
                let text = chapter.map_or_else(|| clock(t), |c| format!("{}  {c}", clock(t)));
                let g = p.layout_no_wrap(text, theme::body(13.0), theme::TEXT);
                let w = g.size().x / 2.0 + 8.0;
                let c = pos2(h.x.clamp(left + w, (right - w).max(left + w)), y - 28.0);
                let b = Rect::from_center_size(c, g.size() + vec2(16.0, 8.0));
                p.rect_filled(b, 8.0, theme::glass(0.94));
                p.galley(b.min + vec2(8.0, 4.0), g, theme::TEXT);
            }
            if r.dragged() || r.is_pointer_button_down_on() {
                self.scrub = r.interact_pointer_pos().map(|h| at(h.x));
            } else if let Some(t) = self.scrub.take().or_else(|| r.interact_pointer_pos().filter(|_| r.clicked()).map(|h| at(h.x))) {
                // A quick click is over within one frame, and was never seen held down.
                mpv.command(&["seek", &format!("{t:.3}"), "absolute+exact"]);
                // The bar stays where it was let go until mpv has moved.
                mpv.expect(t);
            }
        }

        p.text(pos2(full.left() + edge, y), Align2::LEFT_CENTER, clock(time), theme::strong(14.0), theme::TEXT);
        // At the right what is left, which is what a viewer wants to know.
        if s.duration > 0.0 {
            p.text(pos2(full.right() - edge, y), Align2::RIGHT_CENTER, format!("-{}", clock((s.duration - time).max(0.0))), theme::strong(14.0), theme::SOFT);
        }

        // The row of buttons.
        let y = full.bottom() - 46.0;
        let mut x = full.left() + edge + 20.0;
        let quiet = s.muted || s.volume < 0.5;
        if button(ui, pos2(x, y), if quiet { icon::MUTE } else { icon::VOLUME }, 19.0, "Mute (M)", true).clicked() {
            mpv.command(&["cycle", "mute"]);
        }
        x += 28.0;
        let track = Rect::from_min_size(pos2(x, y - 14.0), vec2(100.0, 28.0));
        let r = ui.interact(track, ui.scope_id().with("volume"), Sense::click_and_drag());
        let level = if quiet { 0.0 } else { (s.volume / 100.0).min(1.0) as f32 };
        let line = |w: f32| Rect::from_min_max(pos2(track.left(), y - 2.0), pos2(track.left() + w, y + 2.0));
        p.rect_filled(line(100.0), 2.0, Color32::from_white_alpha(60));
        p.rect_filled(line(100.0 * level), 2.0, theme::TEXT);
        p.circle_filled(pos2(track.left() + 100.0 * level, y), if r.hovered() || r.dragged() { 7.0 } else { 5.0 }, theme::TEXT);
        if let Some(h) = r.interact_pointer_pos().filter(|_| r.is_pointer_button_down_on() || r.clicked()) {
            self.volume(core, mpv, ((h.x - track.left()) / 100.0).clamp(0.0, 1.0) as f64 * 100.0);
        }
        x += 112.0;
        if self.queue.len() > 1 {
            for (by, i, tip) in [(-1, icon::PREVIOUS, "Previous (P)"), (1, icon::NEXT, "Next (N)")] {
                x += 44.0;
                let to = self.neighbour(by);
                let tip = match (&to, &self.next) {
                    (Some(_), Some((_, h))) if by == 1 => format!("{tip}\n{}", if h.1.is_empty() { &h.0 } else { &h.1 }),
                    _ => tip.to_string(),
                };
                if button(ui, pos2(x, y), i, 17.0, &tip, to.is_some()).clicked() {
                    ask = to.map(Ask::Open);
                }
            }
        }

        let mut x = full.right() - edge - 20.0;
        let (i, tip) = if fullscreen { (icon::WINDOW, "Leave fullscreen (F)") } else { (icon::FULL, "Fullscreen (F)") };
        if button(ui, pos2(x, y), i, 18.0, tip, true).clicked() {
            ask = Some(Ask::ToggleFullscreen);
        }
        x -= 44.0;
        if button(ui, pos2(x, y), icon::FIT, 18.0, if self.filled { "Show all of the picture (Z)" } else { "Fill the screen (Z)" }, s.loaded).clicked() {
            self.fill(mpv);
        }
        if self.video.message != 0 && !self.video.locked {
            x -= 44.0;
            if button(ui, pos2(x, y), icon::DOWNLOAD, 18.0, "Save on this PC", true).clicked() && core.download(&self.video) {
                self.say("Saving to this PC. See Downloads.");
            }
        }
        if self.video.message != 0 {
            x -= 44.0;
            let r = button(ui, pos2(x, y), icon::CAST, 18.0, "Play on a television", s.loaded);
            if r.clicked() {
                let same = self.menu.is_some_and(|(m, _)| m == Menu::Cast);
                self.menu = (!same).then_some((Menu::Cast, r.rect));
                if !same && !matches!(*self.devices.lock(), Search::Going) {
                    look(ui, &self.devices, || Ok(cast::find()));
                }
            }
        }
        let count = |kind: &str| s.tracks.iter().filter(|t| t.kind == kind).count();
        for (menu, i, tip, on) in [
            (Menu::Speed, icon::SPEED, "Speed ([ and ])", true),
            (Menu::Subtitles, icon::CAPTIONS, "Subtitles (S)", s.loaded),
            (Menu::Audio, icon::AUDIO, "Sound track (A)", count("audio") > 1),
        ] {
            x -= 44.0;
            let r = button(ui, pos2(x, y), i, 20.0, tip, on);
            if r.clicked() {
                let same = self.menu.is_some_and(|(m, _)| m == menu);
                self.menu = (!same).then_some((menu, r.rect));
            }
        }
        if let Some((menu, by)) = self.menu {
            self.menu(ui, core, mpv, s, menu, by, full);
        }
        ask
    }

    fn menu(&mut self, ui: &mut Ui, core: &Arc<Core>, mpv: &Mpv, s: &State, menu: Menu, by: Rect, full: Rect) {
        let at = pos2((by.center().x + 150.0).min(full.right() - 16.0), by.top() - 64.0);
        let mut close = false;
        let mut chosen = None;
        egui::Area::new(ui.scope_id().with(("menu", menu as u8))).order(egui::Order::Foreground).pivot(Align2::RIGHT_BOTTOM).fixed_pos(at).show(ui.ctx(), |ui| {
            egui::Frame::new().fill(theme::glass(0.96)).corner_radius(16.0).inner_margin(10.0).stroke(Stroke::new(1.0, theme::LINE)).show(ui, |ui| {
                ui.set_width(300.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                let tracks = |kind: &'static str| s.tracks.iter().filter(move |t| t.kind == kind && !t.albumart);
                let tall = (full.height() - 240.0).max(120.0);
                // Without the least height it would keep the size of what it showed before.
                egui::ScrollArea::vertical().max_height(tall).min_scrolled_height(tall).show(ui, |ui| match menu {
                    Menu::Speed => {
                        for v in SPEEDS {
                            if choice(ui, &format!("{v}x"), (s.speed - v).abs() < 0.01) {
                                mpv.set("speed", &v.to_string());
                                close = true;
                            }
                        }
                    }
                    Menu::Audio => {
                        for t in tracks("audio") {
                            if choice(ui, &name(t), t.selected) {
                                mpv.set("aid", &t.id.to_string());
                                close = true;
                            }
                        }
                    }
                    Menu::Subtitles => {
                        if choice(ui, "Off", !tracks("sub").any(|t| t.selected)) {
                            mpv.set("sid", "no");
                            close = true;
                        }
                        // The rest stays in view under a long list.
                        let most = (tall - 190.0).max(104.0);
                        egui::ScrollArea::vertical().id_salt("tracks").max_height(most).min_scrolled_height(most).show(ui, |ui| {
                            for t in tracks("sub") {
                                if choice(ui, &name(t), t.selected) {
                                    mpv.set("sid", &t.id.to_string());
                                    close = true;
                                }
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new(format!("Delay {:+.1} s", s.sub_delay)).color(theme::SOFT));
                            for (t, by) in [("-0.1", -0.1), ("+0.1", 0.1)] {
                                if ui.small_button(t).clicked() {
                                    mpv.set("sub-delay", &format!("{:.1}", s.sub_delay + by));
                                }
                            }
                        });
                        ui.add_space(6.0);
                        ui.separator();
                        let soft = |ui: &mut Ui, t: &str| {
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.add_space(8.0);
                                ui.label(egui::RichText::new(t).font(theme::body(13.0)).color(theme::SOFT));
                            });
                        };
                        let now = self.online.lock().clone();
                        if self.video.message == 0 {
                        } else if subtitles_key(&core.store.get().settings).is_empty() {
                            soft(ui, "To look for subtitles online, add a free OpenSubtitles key in Settings.");
                        } else if matches!(*self.fetched.lock(), Search::Going) {
                            soft(ui, "Downloading");
                        } else {
                            match now {
                                Search::Idle => {
                                    if choice(ui, "Find subtitles online", false) {
                                        self.find_subtitles(ui, core);
                                    }
                                }
                                Search::Going => soft(ui, "Looking at OpenSubtitles"),
                                Search::Failed(e) => {
                                    soft(ui, &e);
                                    if choice(ui, "Try again", false) {
                                        self.find_subtitles(ui, core);
                                    }
                                }
                                Search::Found(f) if f.is_empty() => soft(ui, "OpenSubtitles has none for this video in your languages."),
                                Search::Found(f) => {
                                    egui::ScrollArea::vertical().id_salt("online").max_height(136.0).min_scrolled_height(136.0).show(ui, |ui| for f in &f {
                                        let text = format!("{}{}  {}", f.language.to_uppercase(), if f.impaired { " (SDH)" } else { "" }, f.release);
                                        if choice(ui, &text, false) {
                                            self.fetch_subtitles(ui, core, f);
                                        }
                                    });
                                }
                            }
                        }
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new("  Drop a subtitle file on the window to add it.").small().color(theme::FAINT));
                    }
                    Menu::Cast => {
                        ui.add_space(4.0);
                        let now = self.devices.lock().clone();
                        match now {
                            Search::Found(d) if !d.is_empty() => {
                                for d in d {
                                    if choice(ui, &d.name, false) {
                                        chosen = Some(d);
                                    }
                                }
                            }
                            Search::Found(_) | Search::Failed(_) => {
                                ui.label(egui::RichText::new("No television answered. It must be on, and on the same network as this PC.").color(theme::SOFT));
                                if choice(ui, "Look again", false) {
                                    look(ui, &self.devices, || Ok(cast::find()));
                                }
                            }
                            _ => {
                                ui.label(egui::RichText::new("Looking for televisions in your network").color(theme::SOFT));
                            }
                        }
                        ui.add_space(4.0);
                    }
                });
            });
        });
        if let Some(d) = chosen {
            self.start_cast(ui, core, mpv, s, &d);
        }
        if close {
            self.menu = None;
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

/// What a track is called: its language in words, and what else its maker said of it.
fn name(t: &Track) -> String {
    let said = t.title.as_deref().unwrap_or("").trim();
    let language = t.lang.as_deref().filter(|l| !l.is_empty() && *l != "und").map(language);
    let mut parts: Vec<String> = vec![];
    if let Some(l) = &language {
        parts.push(l.clone());
    }
    if !said.is_empty() && language.as_ref().is_none_or(|l| !said.eq_ignore_ascii_case(l)) {
        parts.push(said.into());
    }
    if parts.is_empty() {
        parts.push(format!("Track {}", t.id));
    }
    if t.kind == "audio" {
        parts.extend(t.codec.as_ref().map(|c| c.to_uppercase()));
        match t.demux_channel_count {
            Some(6) => parts.push("5.1".into()),
            Some(8) => parts.push("7.1".into()),
            _ => {}
        }
    }
    parts.join(" \u{b7} ")
}

fn choice(ui: &mut Ui, text: &str, on: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 6.0, theme::RAISED);
    }
    if on {
        ui.painter().text(r.left_center() + vec2(16.0, 0.0), Align2::CENTER_CENTER, icon::CHECK, theme::icons(13.0), theme::ACCENT);
    }
    ui.painter().with_clip_rect(r.shrink(4.0)).text(r.left_center() + vec2(34.0, 0.0), Align2::LEFT_CENTER, text, theme::body(14.0), theme::TEXT);
    resp.clicked()
}

pub fn button(ui: &mut Ui, at: egui::Pos2, icon: &str, size: f32, tip: &str, on: bool) -> egui::Response {
    let r = Rect::from_center_size(at, vec2(40.0, 40.0));
    // One that is off still takes the click, which would pause the video behind it.
    let resp = ui.interact(r, ui.scope_id().with((icon, at.x as i32, tip.len())), if on { Sense::click() } else { Sense::CLICK });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, on, tip));
    if on && (resp.hovered() || resp.has_focus()) {
        ui.painter().circle_filled(r.center(), 20.0, Color32::from_white_alpha(36));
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
        assert_eq!(name(&Track { id: 2, ..Default::default() }), "Track 2");
        let t = Track { kind: "audio".into(), lang: Some("eng".into()), codec: Some("eac3".into()), demux_channel_count: Some(6), ..Default::default() };
        assert_eq!(name(&t), "English \u{b7} EAC3 \u{b7} 5.1");
        let sub = |lang: &str, title: &str| name(&Track { kind: "sub".into(), lang: Some(lang.into()), title: Some(title.into()), ..Default::default() });
        assert_eq!([sub("en", "SDH"), sub("en", "english"), sub("pt-BR", "")], ["English \u{b7} SDH", "English", "Portuguese (BR)"]);
        assert_eq!([sub("und", "Signs"), sub("xx", "")], ["Signs", "xx"]);
    }
}

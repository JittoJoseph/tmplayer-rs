//! Every screen but the player's. The pages are in files of their own; here are what they share:
//! the frame around them, the cards, the rows and the way from one page to another.

mod episodes;
mod home;
mod library;
pub mod motion;
mod parts;
pub mod player;
mod settings;
mod sources;
pub mod theme;
mod title;
mod wheel;

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Color32, CornerRadius, Key, Rect, Response, RichText, Sense, Stroke, Ui, Vec2};
use serde_json::json;

use crate::core::{Auth, Chat, Core, FeedKey, Note};
use crate::images::Images;
use crate::media::{bytes, clock, Picture, Video};
use crate::meta::{Details, Look, Meta, Work};
use crate::mpv::Mpv;
use crate::names::Name;
use crate::os;
use crate::rows::{self, Entry, Pick};
use crate::shelf::{gather, wanted, Item, Names, Shelf, Title};
use crate::store::{now, Listed};
use crate::update::{State, Updates};
use parts::{disc, hole, lift, raised, ring, words, Flow};
use player::{Ask, Player};
use theme::icon;

#[derive(Clone, Debug, PartialEq)]
enum Page {
    Home,
    /// Every title, narrowed to a kind or a language.
    Browse,
    Chats,
    /// Which chats the library is made from.
    Sources,
    List,
    Search,
    Downloads,
    Settings,
    Chat(i64),
    Title(String),
}

/// How much of the library is here.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Far {
    Coming,
    /// As much as was asked for, and there is more.
    Enough,
    All,
}

/// What fills the window, and gives way to another with a movement.
#[derive(Clone, Debug, PartialEq)]
enum Scene {
    Page(Page),
    SignIn,
    /// A video, or the wait for one.
    Video,
}

struct Leaving {
    /// The next video, if there is one, and what comes after that.
    then: Option<(Arc<Video>, Vec<Arc<Video>>)>,
    /// The controls as they were.
    last: Vec<egui::epaint::ClippedShape>,
}

/// A video asked for and not here yet.
struct Opening {
    key: String,
    queue: Vec<Arc<Video>>,
}

pub struct Screens {
    core: Arc<Core>,
    images: Images,
    meta: Meta,
    names: Names,
    /// Every title seen in this run, with all of its videos seen so far.
    known: HashMap<String, Arc<Title>>,
    shelves: HashMap<FeedKey, (usize, Arc<Shelf>)>,
    /// What was latest when the app last ran, shown until Telegram has answered.
    before: Vec<Arc<Video>>,
    saved: usize,
    /// The way here: the last is the page on screen.
    pages: Vec<Page>,
    pub player: Option<Player>,
    opening: Option<Opening>,
    /// The picture to look at while a video opens, and since when it goes dark.
    art: String,
    dark: Instant,
    turn: motion::Turn,
    /// The video goes dark before what comes after it: another one or its page.
    leaving: Option<Leaving>,
    /// What the last frame showed.
    stood: Option<Scene>,
    /// Where the page is among the shapes of this frame, without the bar over it.
    page_shapes: (usize, usize),
    /// Where each row stands and where it is going.
    rows: HashMap<String, (f32, f32)>,
    home: home::State,
    seasons: HashMap<String, u32>,
    guide: episodes::Guide,
    clips: bool,
    ground: [f32; 3],
    tint: Color32,
    /// The arrow keys are in use, so the place they are at is shown.
    keys: bool,
    /// What the keys have just arrived at, for the view to follow. egui's own `gained_focus` is
    /// never true after an arrow, as the focus moves between two frames.
    came: Option<egui::Id>,
    was: Option<egui::Id>,
    /// The focus is in a row, which moves it sideways by itself.
    in_row: bool,
    /// Where the page is divided in two, side by side, and what left leads back to. Up and down
    /// stay within either.
    fence: Option<(f32, egui::Id)>,
    /// The part of Settings that is open.
    section: usize,
    /// What can have the focus in the bar over the page.
    bar: Vec<egui::Id>,
    chat_filter: String,
    query: String,
    asked: (String, Instant),
    toast: Option<(String, bool, Instant)>,
    form: String,
    sure: bool,
    updates: Arc<Updates>,
    /// The viewer wants the update now.
    restart: bool,
    entries: Option<(Instant, usize, Arc<Vec<Entry>>)>,
    /// What Browse is narrowed to.
    pick: Pick,
    /// The copy of a title the viewer chose to play, by the title.
    copies: HashMap<String, String>,
    /// How many of the latest videos are asked for.
    reach: usize,
    far: Far,
    folder: (crossbeam_channel::Sender<String>, crossbeam_channel::Receiver<String>),
}

/// The words of a wide card: its name, and a little more at the other end of the line.
struct Label<'a> {
    first: &'a str,
    second: &'a str,
    /// On the picture, in the title's own lettering where there is some, and not under it.
    over: Option<Option<&'a Details>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    Drag,
    Minimise,
    Maximise,
    Close,
    /// Closes and starts again, updated.
    Restart,
    Resize(winit::window::ResizeDirection),
}

pub struct Drawn {
    /// Whether any of the UI is on screen; only a playing video with its controls hidden has none.
    pub visible: bool,
    /// Whether the video shows through.
    pub video: bool,
    pub back: Color32,
    pub toggle_fullscreen: bool,
    pub leave_fullscreen: bool,
    /// Whether the window's own buttons show.
    pub buttons: bool,
    pub window: Option<Move>,
}

/// How many of the latest videos Home is made from. Browse asks for more at its end.
const LIBRARY: usize = 1000;
/// Up to so many chosen chats are each asked for their own videos, which goes further back.
const FEW: usize = 12;
const TOP: f32 = 68.0;
/// The middle of the bar.
const BAR: f32 = 32.0;

/// What stays free at either side of a page.
fn gutter(width: f32) -> f32 {
    (width * 0.045).clamp(24.0, 84.0)
}

fn key_for_art(core: &Core) -> String {
    let own = core.store.get().settings.tmdb_key.trim().to_string();
    if own.is_empty() { env!("TMDB_API_KEY").into() } else { own }
}

/// What was drawn so far and can have the focus.
fn focusable(ui: &Ui) -> Vec<(egui::Id, Rect)> {
    let layer = ui.layer_id();
    ui.ctx().viewport(|v| v.this_pass.widgets.get_layer(layer).filter(|w| w.enabled && w.sense.is_focusable() && w.rect.is_positive()).map(|w| (w.id, w.rect)).collect())
}

/// The one above or below `from`: of those in the nearest row, the one closest to being in line.
fn beside(from: Rect, all: &[(egui::Id, Rect)], down: bool) -> Option<egui::Id> {
    let gap = |r: &Rect| if down { r.top() - from.bottom() } else { from.top() - r.bottom() };
    let past: Vec<_> = all.iter().filter(|(_, r)| gap(r) > -2.0).collect();
    let near = past.iter().map(|(_, r)| gap(r)).min_by(f32::total_cmp)?;
    // A row's heading has a link, which must not win over a card that is right in line.
    let cost = |r: &Rect| gap(r) + (r.center().x - from.center().x).abs();
    past.into_iter().filter(|(_, r)| gap(r) < near + 110.0).min_by(|a, b| cost(&a.1).total_cmp(&cost(&b.1))).map(|s| s.0)
}

/// Both lists as one, each message once as the first has it, the newest first.
fn together(mut a: Vec<Arc<Video>>, b: Vec<Arc<Video>>) -> Vec<Arc<Video>> {
    let mut have: std::collections::HashSet<_> = a.iter().map(|v| (v.chat, v.message)).collect();
    a.extend(b.into_iter().filter(|v| have.insert((v.chat, v.message))));
    a.sort_by_key(|v| std::cmp::Reverse((v.date, v.message)));
    a
}

impl Screens {
    pub fn new(core: Arc<Core>, updates: Arc<Updates>, wake: impl Fn() + Clone + Send + Sync + 'static) -> Screens {
        let home = core.places.home.clone();
        let before = std::fs::read(home.join("latest.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Screens {
            images: Images::new(home.join("pictures"), wake.clone()),
            meta: Meta::start(home.join("artwork"), key_for_art(&core), wake),
            entries: None,
            pick: Pick::default(),
            copies: HashMap::new(),
            reach: LIBRARY,
            far: Far::Coming,
            core,
            names: Names::default(),
            known: HashMap::new(),
            shelves: HashMap::new(),
            before,
            saved: 0,
            pages: vec![Page::Home],
            player: None,
            opening: None,
            leaving: None,
            art: String::new(),
            dark: Instant::now(),
            turn: motion::Turn::new(),
            stood: None,
            page_shapes: (0, 0),
            rows: HashMap::new(),
            home: home::State::default(),
            seasons: HashMap::new(),
            guide: Default::default(),
            clips: false,
            ground: [theme::BACK.r() as f32, theme::BACK.g() as f32, theme::BACK.b() as f32],
            tint: theme::BACK,
            keys: false,
            came: None,
            was: None,
            in_row: false,
            fence: None,
            section: 0,
            bar: vec![],
            chat_filter: String::new(),
            query: String::new(),
            asked: (String::new(), Instant::now()),
            toast: None,
            form: String::new(),
            sure: false,
            updates,
            restart: false,
            folder: crossbeam_channel::unbounded(),
        }
    }

    pub fn reset_images(&mut self, wake: impl Fn() + Clone + Send + 'static) {
        self.images = Images::new(self.core.places.home.join("pictures"), wake);
    }

    /// Plays a file from the disk, given on the command line.
    pub fn play_file(&mut self, mpv: &Mpv, path: &str) {
        self.art.clear();
        self.dark = Instant::now();
        self.player = Some(Player::local(&self.core, mpv, path));
    }

    /// For the benchmark: the first long video of the latest ones.
    pub fn play_any(&mut self) {
        if self.player.is_some() || self.opening.is_some() {
            return;
        }
        let key = FeedKey::Everywhere(String::new());
        let found = self.core.model().feed(&key).and_then(|f| f.videos().iter().find(|v| v.seconds > 600).cloned());
        if let Some(v) = found {
            self.play(&v, vec![]);
        }
    }

    /// What the system is told about the video that plays.
    pub fn playing(&self, mpv: &Mpv) -> Option<crate::os::Playing> {
        self.player.as_ref().and_then(|p| p.playing(mpv))
    }

    pub fn press(&mut self, mpv: &Mpv, press: crate::os::Press) {
        if let Some(p) = &mut self.player {
            p.press(mpv, press);
        }
    }

    pub fn pin_controls(&mut self, on: bool) {
        if let Some(p) = &mut self.player {
            p.pinned = on;
        }
    }

    /// Once a second. Returns whether there is something new to draw.
    pub fn tick(&mut self, mpv: &Mpv) -> bool {
        self.player.as_mut().is_some_and(|p| p.tick(&self.core, mpv))
    }

    pub fn close(&mut self, mpv: &Mpv) {
        self.leaving = None;
        if let Some(mut p) = self.player.take() {
            p.close(&self.core, mpv);
            self.home.stale = true;
        }
    }

    pub fn frame(&mut self, ui: &mut Ui, mpv: &Mpv, fullscreen: bool, maximised: bool) -> Drawn {
        let core = self.core.clone();
        let ctx = ui.ctx().clone();
        self.images.begin(&ctx, &core);
        ui.input(|i| {
            for e in &i.events {
                match e {
                    egui::Event::Key { key: Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight | Key::Tab, pressed: true, .. } => self.keys = true,
                    egui::Event::PointerMoved(_) if i.pointer.delta().length() > 1.0 => self.keys = false,
                    egui::Event::PointerButton { .. } => self.keys = false,
                    _ => {}
                }
            }
        });
        parts::set_keys(&ctx, self.keys);
        let focus = ui.memory(|m| m.focused());
        self.came = focus.filter(|_| self.keys && focus != self.was);
        self.was = focus;
        for n in core.notes().try_iter() {
            match n {
                Note::Play(v) => {
                    // An answer to a video the viewer has since turned away from is dropped.
                    if self.opening.as_ref().is_some_and(|o| o.key == v.key()) {
                        let queue = self.opening.take().expect("just seen").queue;
                        self.close(mpv);
                        let heading = self.heading(&v);
                        let want = self.want(&v);
                        let next = Player::after(&queue, &v).map(|n| {
                            let h = self.heading(&n);
                            (n, h)
                        });
                        let series = self.names.of(&v).show();
                        let mut p = Player::open(&core, mpv, *v, queue, heading, next, want);
                        p.series = series;
                        self.player = Some(p);
                    }
                }
                Note::Problem(t) => {
                    self.opening = None;
                    self.toast = Some((t, false, Instant::now()));
                }
                Note::Done(t) => self.toast = Some((t, true, Instant::now())),
                Note::Gone(gone) => self.gone(&gone),
            }
        }
        if let Ok(f) = self.folder.1.try_recv() {
            core.store.edit(|d| d.settings.download_dir = f);
        }

        // What changed between two frames has nothing to fade from.
        let scene = self.standing();
        if self.stood.as_ref().is_some_and(|s| *s != scene) {
            self.turn.start(ui, None, self.stood == Some(Scene::Video));
        }
        self.turn.go_on(&ctx);
        motion::leavings(&ctx);

        let mut out = Drawn { visible: true, video: false, back: theme::BACK, toggle_fullscreen: false, leave_fullscreen: false, buttons: true, window: None };
        let mut buttons = !fullscreen;
        let gone = motion::travel(&ctx, egui::Id::unique("leaving"), self.leaving.is_some(), 0.17, 0.0);
        if let Some(l) = &self.leaving {
            out.video = true;
            buttons &= self.player.as_ref().is_some_and(|p| p.controls());
            ui.painter().rect_filled(ui.max_rect(), 0.0, Color32::from_black_alpha((motion::both(gone) * 255.0) as u8));
            motion::again(ui.painter(), &l.last, 1.0 - motion::both(gone));
            if gone >= 1.0 {
                let then = self.leaving.take().and_then(|l| l.then);
                self.close(mpv);
                match then {
                    Some((v, queue)) => self.play(&v, queue),
                    None => out.leave_fullscreen = true,
                }
                ctx.request_repaint();
            }
        } else if let Some(mut p) = self.player.take() {
            // It lifts from the video slowly.
            let curtain = motion::both(motion::travel(&ctx, egui::Id::unique("curtain"), !p.ready(mpv), 0.0, 0.5));
            if curtain > 0.0 {
                ui.set_opacity(curtain);
                self.curtain(ui, !p.ready(mpv) && p.waits());
                ui.set_opacity(1.0);
            }
            if p.series {
                // The names of the episodes may only get here while it plays.
                let now = self.heading(&p.video);
                let then = p.coming_up().map(|v| self.heading(&v));
                p.rename(now, then);
            }
            let (mut ask, drawn) = p.show(ui, &core, mpv, fullscreen);
            if let Some(v) = p.wanted() {
                ask = Ask::Open(v);
            }
            out.video = true;
            out.visible = drawn || curtain > 0.0;
            buttons &= p.controls();
            let other = if matches!(ask, Ask::Nothing) { self.guide(ui, &mut p) } else { None };
            let queue = p.queue();
            self.player = Some(p);
            let leave = |then| Some(Leaving { then, last: motion::picture(ui) });
            if other.is_some() {
                self.leaving = leave(other);
            }
            match ask {
                Ask::Nothing => {}
                Ask::ToggleFullscreen => out.toggle_fullscreen = true,
                Ask::DragWindow => out.window = Some(Move::Drag),
                Ask::Open(v) => self.leaving = leave(Some((v, queue))),
                Ask::Close => self.leaving = leave(None),
            }
            if self.leaving.is_some() {
                ctx.request_repaint();
            }
        } else if self.opening.is_some() {
            out.video = true;
            self.curtain(ui, true);
            self.turn.draw_old(ui);
            if ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Backspace)) {
                self.opening = None;
                out.leave_fullscreen = true;
            }
        } else {
            let auth = core.model().auth.clone();
            // While Telegram starts, what was here last time already is.
            if auth == Auth::Ready || auth == Auth::Starting && !self.before.is_empty() {
                self.shell(ui, &mut out, fullscreen);
            } else {
                self.turn.draw_old(ui);
                ui.set_opacity(self.turn.new_one());
                self.sign_in(ui, auth);
                ui.set_opacity(1.0);
            }
            if ui.input(|i| i.key_pressed(Key::F11)) {
                out.toggle_fullscreen = true;
            }
        }
        out.buttons = buttons;
        let shown = motion::ease(&ctx, egui::Id::unique("window buttons"), buttons, 0.2, 0.3);
        if shown > 0.0 && !fullscreen && os::OWN_FRAME {
            ui.set_opacity(shown);
            self.window_buttons(ui, &mut out, maximised);
            ui.set_opacity(1.0);
            out.visible = true;
        }
        // What every Mac app does on these.
        if !os::OWN_FRAME && ui.input(|i| i.modifiers.mac_cmd && i.key_pressed(Key::W)) {
            out.window = Some(Move::Close);
        }
        if !os::OWN_FRAME && ui.input(|i| i.modifiers.mac_cmd && i.modifiers.ctrl && i.key_pressed(Key::F)) {
            out.toggle_fullscreen = true;
        }
        self.updates.busy.store(self.player.is_some() || self.opening.is_some(), Ordering::Relaxed);
        if std::mem::take(&mut self.restart) {
            out.window = Some(Move::Restart);
        }
        let next = self.standing();
        if next != scene {
            let old = match (&scene, &next) {
                (Scene::Video, _) => None,
                // The bar stays, and only the page under it goes.
                (Scene::Page(_), Scene::Page(_)) => Some(self.page_shapes),
                _ => Some((0, usize::MAX)),
            };
            self.turn.start(ui, old, scene == Scene::Video);
        }
        self.stood = Some(next);
        self.toasts(ui, &mut out.visible);
        out
    }

    fn standing(&self) -> Scene {
        if self.player.is_some() || self.opening.is_some() {
            return Scene::Video;
        }
        let auth = &self.core.model().auth;
        if *auth == Auth::Ready || *auth == Auth::Starting && !self.before.is_empty() {
            Scene::Page(self.pages.last().cloned().unwrap_or(Page::Home))
        } else {
            Scene::SignIn
        }
    }

    /// What is looked at while a video opens: its own picture, which comes up and goes dark.
    fn curtain(&mut self, ui: &mut Ui, spin: bool) {
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, Color32::BLACK);
        let passed = self.dark.elapsed().as_secs_f32();
        let t = motion::both(passed / 0.7);
        let art = self.art.clone();
        if let Some(t2) = self.backdrop(&art, full.width() * ui.ctx().pixels_per_point()) {
            let light = (1.0 - 0.62 * t) * motion::out(passed / 0.3);
            parts::cover(ui, full, &t2.0, CornerRadius::ZERO, Color32::from_gray((255.0 * light) as u8));
        }
        if t < 1.0 {
            ui.ctx().request_repaint();
        }
        // Most are there before anybody would think of waiting.
        let wait = motion::both((passed - 0.35) / 0.3);
        if spin && wait > 0.0 {
            parts::wait(ui, full, wait, self.core.why_waiting());
        } else if spin {
            ui.ctx().request_repaint();
        }
    }

    /// The sharpest copy of a wide picture there is now, for a place this many pixels wide.
    fn backdrop(&mut self, name: &str, pixels: f32) -> Option<(egui::TextureHandle, Color32)> {
        let small = self.images.web(name, "w1280");
        if pixels > 1500.0 && small.is_some() {
            return self.images.web(name, "original").or(small);
        }
        small
    }

    fn play(&mut self, v: &Arc<Video>, queue: Vec<Arc<Video>>) {
        let n = self.names.of(v);
        self.art = match self.work(&n) {
            Look::Here(w) => w.backdrop.clone(),
            _ => String::new(),
        };
        self.opening = Some(Opening { key: v.key(), queue });
        self.dark = Instant::now();
        self.core.open(v);
    }

    fn play_title(&mut self, t: &Title) {
        let (item, _) = t.next(&self.core.store.get());
        self.play(&item.video, t.queue(&item));
    }

    /// What the player calls a video: its title, and for a series the episode. Where it came from and
    /// what its file is called are nothing to look at while watching.
    fn heading(&mut self, v: &Video) -> (String, String) {
        let n = self.names.of(v);
        if !n.known {
            return (n.title.clone(), String::new());
        }
        let work = self.work(&n).here();
        let title = work.as_ref().map_or_else(|| n.title.clone(), |w| w.title.clone());
        if !n.show() {
            return (title, String::new());
        }
        let name = self.episode(&n, work.as_deref()).map(|e| e.title).filter(|t| !t.is_empty()).unwrap_or_else(|| n.episode_title.clone());
        let second = if name.is_empty() { n.code() } else { format!("{}  \u{b7}  {name}", n.code()) };
        (title, second)
    }

    fn want(&mut self, v: &Video) -> crate::subs::Want {
        let n = self.names.of(v);
        let work = if n.known { self.work(&n).here() } else { None };
        crate::subs::Want {
            tmdb: work.as_ref().map_or(0, |w| w.id),
            title: work.as_ref().map_or_else(|| n.title.clone(), |w| w.title.clone()),
            episode: n.season.zip(n.episode),
        }
    }

    fn work(&mut self, n: &Name) -> Look<Arc<Work>> {
        if !self.core.store.get().settings.artwork { Look::Nothing } else { self.meta.work(n) }
    }

    fn episode(&mut self, n: &Name, w: Option<&Work>) -> Option<crate::meta::Episode> {
        let all = self.meta.season(w?, n.season?).here()?;
        all.iter().find(|e| Some(e.number) == n.episode).cloned()
    }

    // Titles.

    /// The videos of a feed put together into titles, done again only when there are more of them.
    fn shelf(&mut self, key: &FeedKey, videos: &[Arc<Video>]) -> Arc<Shelf> {
        let stamp = videos.len() ^ videos.first().map_or(0, |v| v.message as usize) ^ videos.last().map_or(0, |v| (v.message as usize) << 1) ^ crate::shelf::saved() as usize;
        if let Some((s, shelf)) = self.shelves.get(key) {
            if *s == stamp {
                return shelf.clone();
            }
        }
        if self.shelves.len() > 40 {
            self.shelves.clear();
        }
        let shelf = Arc::new(gather(&mut self.names, videos));
        for t in &shelf.titles {
            self.learn(t);
        }
        self.shelves.insert(key.clone(), (stamp, shelf.clone()));
        shelf
    }

    fn learn(&mut self, t: &Arc<Title>) {
        let mut items = t.items.clone();
        for i in self.known.get(&t.key).iter().flat_map(|had| &had.items) {
            match items.iter_mut().find(|j| (j.video.chat, j.video.message) == (i.video.chat, i.video.message)) {
                // The one that TDLib can still show a picture of.
                Some(j) if j.video.file == 0 => *j = i.clone(),
                Some(_) => {}
                None => items.push(i.clone()),
            }
        }
        items.sort_by_key(|i| std::cmp::Reverse((i.video.date, i.video.message)));
        wanted(&mut items, &self.core.store.get().settings.chats);
        self.known.insert(t.key.clone(), Arc::new(Title { key: t.key.clone(), name: t.name.clone(), items }));
    }

    /// Forgets messages that were deleted, and titles nothing is left of.
    fn gone(&mut self, gone: &std::collections::HashSet<(i64, i64)>) {
        let here = |v: &Video| !gone.contains(&(v.chat, v.message));
        self.before.retain(|v| here(v));
        self.known.retain(|_, t| {
            if !t.items.iter().all(|i| here(&i.video)) {
                Arc::make_mut(t).items.retain(|i| here(&i.video));
            }
            !t.items.is_empty()
        });
        self.shelves.clear();
        self.home.stale = true;
    }

    /// The title a single video belongs to, with everything else known of it.
    fn title_of(&mut self, v: &Arc<Video>) -> Option<Arc<Title>> {
        let n = self.names.of(v);
        if !n.known {
            return None;
        }
        let key = n.key();
        let had = self.known.get(&key);
        let has = had.is_some_and(|t| t.items.iter().any(|i| (i.video.chat, i.video.message) == (v.chat, v.message)));
        if let Some(t) = had.filter(|_| !has && !self.core.store.get().settings.chats.takes(v.chat)) {
            // Begun in a chat that is not wanted any more: it has its place, and is no version for others.
            let mut t = (**t).clone();
            t.items.push(Item { video: v.clone(), name: n });
            return Some(Arc::new(t));
        }
        if !has {
            self.learn(&Arc::new(Title { key: key.clone(), name: n.clone(), items: vec![Item { video: v.clone(), name: n }] }));
        }
        self.known.get(&key).cloned()
    }

    /// A title with its episodes and copies further back than Home goes, and whether more of them
    /// are on their way.
    fn gathered(&mut self, key: &str) -> Option<(Arc<Title>, bool)> {
        let t = self.known.get(key).cloned()?;
        let feed = FeedKey::Everywhere(t.name.title.clone());
        let (found, loading, done) = match self.core.model().feed(&feed) {
            Some(x) => (x.videos().to_vec(), x.loading(), x.done()),
            None => (vec![], false, false),
        };
        if !loading && !done && found.len() < 1000 {
            self.core.more(&feed);
        }
        // Each title leaves out what is not wanted, so one begun in such a chat has its episodes.
        if !found.is_empty() {
            self.shelf(&FeedKey::Everywhere(format!("\u{0}{}", t.name.title)), &found);
        }
        Some((self.known.get(key).cloned().unwrap_or(t), loading || !done))
    }

    /// Without what is from a chat that is not wanted.
    fn from_sources(&self, mut videos: Vec<Arc<Video>>) -> Vec<Arc<Video>> {
        let d = self.core.store.get();
        if !d.settings.chats.all() {
            videos.retain(|v| d.settings.chats.takes(v.chat));
        }
        videos
    }

    /// The same, and the rest is known of as well: what was begun there has a next episode.
    fn chosen(&mut self, videos: Vec<Arc<Video>>) -> Vec<Arc<Video>> {
        if !self.core.store.get().settings.chats.all() {
            self.shelf(&FeedKey::Everywhere("\u{0}all".into()), &videos);
        }
        self.from_sources(videos)
    }

    /// Other chats were chosen: everything is put together anew.
    fn sources_changed(&mut self) {
        let chats = self.core.store.get().settings.chats.clone();
        for t in self.known.values_mut() {
            if t.items.iter().any(|i| !chats.takes(i.video.chat)) {
                wanted(&mut Arc::make_mut(t).items, &chats);
            }
        }
        self.shelves.clear();
        self.home.stale = true;
        // Titles on the way back get the videos of a chat that is in again.
        self.latest();
    }

    /// The latest videos of the chosen chats, asked of each by itself, and how far that is.
    fn latest_of_few(&mut self, chats: &std::collections::BTreeSet<i64>) -> (Vec<Arc<Video>>, Far) {
        let share = (self.reach / chats.len().max(1)).max(200);
        let (mut all, mut far) = (vec![], Far::All);
        for chat in chats {
            let key = FeedKey::Chat(*chat, String::new());
            let (have, loading, done) = {
                let mut m = self.core.model();
                // One that was left is never heard of again.
                if !m.knows(*chat) {
                    continue;
                }
                m.keep(&key);
                let Some(f) = m.feed(&key) else {
                    drop(m);
                    self.core.more(&key);
                    far = Far::Coming;
                    continue;
                };
                all.extend_from_slice(f.videos());
                (f.videos().len(), f.loading(), f.done())
            };
            if done {
                continue;
            }
            if loading || have < share {
                far = Far::Coming;
                if !loading {
                    self.core.more(&key);
                }
            } else if far == Far::All {
                far = Far::Enough;
            }
        }
        (all, far)
    }

    /// The latest videos of every chat, or of those chosen, more of them coming in as they load.
    fn latest(&mut self) -> Arc<Shelf> {
        let key = FeedKey::Everywhere(String::new());
        let (videos, loading, done) = match self.core.model().feed(&key) {
            Some(f) => (f.videos().to_vec(), f.loading(), f.done()),
            None => (vec![], false, false),
        };
        let chats = self.core.store.get().settings.chats.clone();
        let few = chats.only && chats.chats.len() <= FEW;
        // Where much is left out, it takes more to have as much.
        let deep = if chats.all() || few { self.reach } else { self.reach * 3 };
        let here = if chats.all() { videos.len() } else { videos.iter().filter(|v| chats.takes(v.chat)).count() };
        let go = !done && here < self.reach && videos.len() < deep;
        if go && !loading {
            self.core.more(&key);
        }
        self.far = if go { Far::Coming } else if done { Far::All } else { Far::Enough };
        let own = if few {
            let (own, far) = self.latest_of_few(&chats.chats);
            self.far = far;
            own
        } else {
            vec![]
        };
        if !done && videos.len() < self.before.len() {
            // What was here last time stays until Telegram has sent as much.
            let before = self.before.clone();
            let both = self.chosen(together(videos, [own, before].concat()));
            return self.shelf(&FeedKey::Everywhere("\u{0}".into()), &both);
        }
        if videos.len() != self.saved {
            self.saved = videos.len();
            let (path, some) = (self.core.places.home.join("latest.json"), videos[..videos.len().min(LIBRARY)].to_vec());
            std::thread::spawn(move || {
                let tmp = path.with_extension("tmp");
                if serde_json::to_vec(&some).is_ok_and(|b| std::fs::write(&tmp, b).is_ok()) {
                    let _ = std::fs::rename(tmp, path);
                }
            });
        }
        let videos = self.chosen(if own.is_empty() { videos } else { together(videos, own) });
        self.shelf(&key, &videos)
    }

    /// The latest titles with what is known of each, at most a second old.
    fn entries(&mut self) -> Arc<Vec<Entry>> {
        let shelf = self.latest();
        let stamp = Arc::as_ptr(&shelf) as usize;
        if let Some((_, _, e)) = self.entries.as_ref().filter(|(at, s, _)| *s == stamp && at.elapsed() < Duration::from_secs(1)) {
            return e.clone();
        }
        let titles: Vec<Arc<Title>> = shelf.titles.iter().map(|t| self.known.get(&t.key).cloned().unwrap_or_else(|| t.clone())).collect();
        let works: Vec<_> = titles.iter().map(|t| self.work(&t.name).here()).collect();
        let d = self.core.store.get();
        let all: Vec<Entry> = titles.into_iter().zip(works).map(|(title, work)| Entry { watched: title.watched(&d).map_or(0, |w| w.1.updated), finished: title.finished(&d), title, work }).collect();
        drop(d);
        let all = Arc::new(all);
        self.entries = Some((Instant::now(), stamp, all.clone()));
        all
    }

    fn go(&mut self, to: Page) {
        self.turn.back = false;
        if self.pages.last() != Some(&to) {
            self.pages.push(to);
            if self.pages.len() > 40 {
                self.pages.remove(1);
            }
        }
        self.sure = false;
    }

    fn back(&mut self) -> bool {
        let more = self.pages.len() > 1;
        if more {
            self.turn.back = true;
            self.pages.pop();
        }
        more
    }

    fn say(&mut self, text: String) {
        self.toast = Some((text, true, Instant::now()));
    }

    fn toasts(&mut self, ui: &Ui, visible: &mut bool) {
        let Some((text, good, at)) = &self.toast else { return };
        let left = 5.0 - at.elapsed().as_secs_f32();
        let t = motion::ease(ui.ctx(), egui::Id::unique("toast"), left > 0.0, 0.25, 0.2);
        if t <= 0.0 {
            self.toast = None;
            return;
        }
        *visible = true;
        let mut p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("toast")));
        let g = p.layout(text.clone(), theme::body(14.0), theme::TEXT, 460.0);
        let full = ui.ctx().content_rect();
        let size = g.size() + vec2(44.0, 24.0);
        p.set_opacity(t);
        let r = Rect::from_min_size(pos2(full.center().x - size.x / 2.0, full.bottom() - size.y - 110.0 + 14.0 * (1.0 - t)), size);
        p.add(parts::surface().corner_radius(14.0).paint(r));
        p.circle_filled(pos2(r.left() + 18.0, r.top() + 21.0), 4.0, if *good { theme::ACCENT } else { theme::BAD });
        p.galley(r.min + vec2(32.0, 12.0), g, theme::TEXT);
        ui.ctx().request_repaint_after(Duration::from_secs_f32(left.max(0.0) + 0.01));
    }

    // Signing in.

    fn sign_in(&mut self, ui: &mut Ui, auth: Auth) {
        let core = self.core.clone();
        let (error, busy) = {
            let m = core.model();
            (m.auth_error.clone(), m.auth_busy)
        };
        let width = 380.0;
        let full = ui.max_rect();
        let area = Rect::from_min_size(pos2(full.center().x - width / 2.0, full.top() + (full.height() * 0.22).max(24.0)), vec2(width, full.height() * 0.75));
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            let heading = |ui: &mut Ui, title: &str, text: &str| {
                ui.label(RichText::new(title).font(theme::display(28.0)));
                ui.add_space(2.0);
                ui.label(RichText::new(text).color(theme::SOFT));
                ui.add_space(14.0);
            };
            let mut typed = |ui: &mut Ui, hint: &str, secret: bool, go: &str| -> Option<String> {
                let edit = egui::TextEdit::singleline(&mut self.form).hint_text(hint).password(secret).desired_width(f32::INFINITY).margin(vec2(12.0, 10.0));
                let r = ui.add(edit);
                if !r.has_focus() && !r.lost_focus() {
                    r.request_focus();
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(4.0);
                let click = primary(ui, if busy { "One moment" } else { go }, !busy && !self.form.trim().is_empty());
                (click || enter && !busy && !self.form.trim().is_empty()).then(|| std::mem::take(&mut self.form))
            };
            match auth {
                Auth::Starting => {
                    ui.vertical_centered(|ui| ui.add(egui::Spinner::new().size(36.0).color(theme::SOFT)));
                }
                Auth::Busy => {
                    heading(ui, "TMPlayer is already open", "Both apps use the same Telegram sign in, and only one can have it open. Close the other TMPlayer and this one goes on by itself.");
                    let every = Duration::from_secs(2);
                    if self.asked.1.elapsed() > every {
                        self.asked.1 = Instant::now();
                        core.connect();
                    }
                    ui.ctx().request_repaint_after(every);
                }
                Auth::Failed(e) => {
                    heading(ui, "Telegram could not start", &e);
                    if primary(ui, "Try again", true) {
                        core.connect();
                    }
                }
                Auth::Closed => {
                    heading(ui, "Signed out", "Sign in again to see your chats.");
                    if primary(ui, "Sign in", true) {
                        core.connect();
                    }
                }
                Auth::Phone => {
                    heading(ui, "Sign in to Telegram", "TMPlayer plays the videos in your own chats. Scan a code with your phone, or type your number.");
                    if primary(ui, "Show a QR code", !busy) {
                        core.sign_in(json!({"@type": "requestQrCodeAuthentication", "other_user_ids": []}));
                    }
                    ui.add_space(14.0);
                    if let Some(n) = typed(ui, "Phone number, with country code", false, "Send me a code") {
                        core.sign_in(json!({"@type": "setAuthenticationPhoneNumber", "phone_number": n.trim(), "settings": null}));
                    }
                }
                Auth::Qr(link) => {
                    heading(ui, "Scan with your phone", "In Telegram on your phone: Settings, Devices, Link Desktop Device.");
                    qr(ui, &link);
                    ui.add_space(14.0);
                    ui.label(RichText::new("Or type your number instead").color(theme::SOFT));
                    if let Some(n) = typed(ui, "Phone number, with country code", false, "Send me a code") {
                        core.sign_in(json!({"@type": "setAuthenticationPhoneNumber", "phone_number": n.trim(), "settings": null}));
                    }
                }
                Auth::Code(how) => {
                    heading(ui, "Enter the code", &how);
                    if let Some(c) = typed(ui, "Code", false, "Continue") {
                        core.sign_in(json!({"@type": "checkAuthenticationCode", "code": c.trim()}));
                    }
                }
                Auth::Password(hint) => {
                    let text = if hint.is_empty() { "This account has two step verification.".into() } else { format!("This account has two step verification. Your hint: {hint}") };
                    heading(ui, "Enter your password", &text);
                    if let Some(p) = typed(ui, "Password", true, "Continue") {
                        core.sign_in(json!({"@type": "checkAuthenticationPassword", "password": p}));
                    }
                }
                Auth::Ready => {}
            }
            if let Some(e) = error {
                ui.add_space(8.0);
                ui.label(RichText::new(e).color(theme::BAD));
            }
        });
    }

    // The frame around the pages.

    fn shell(&mut self, ui: &mut Ui, out: &mut Drawn, fullscreen: bool) {
        // Where the keys lead to is there with the next frame, and this one fades into it.
        let page = self.pages.last().cloned().unwrap_or(Page::Home);
        let typing = ui.ctx().text_edit_focused();
        let (find, leave) = ui.input(|i| {
            let find = i.modifiers.command && i.key_pressed(Key::F) || !typing && i.key_pressed(Key::Slash);
            (find, i.key_pressed(Key::Escape) || !typing && i.key_pressed(Key::Backspace) || i.pointer.button_pressed(egui::PointerButton::Extra1))
        });
        if find {
            self.go(Page::Search);
        }
        // With a menu open it only closes that.
        if leave && !egui::Popup::is_any_open(ui.ctx()) && !self.back() && fullscreen {
            out.leave_fullscreen = true;
        }
        // The arrows go from what has the focus to what is beside it, so something must have it.
        self.in_row = false;
        self.fence = None;
        let arrow = ui.input(|i| [Key::ArrowUp, Key::ArrowDown, Key::ArrowLeft, Key::ArrowRight].into_iter().any(|k| i.key_pressed(k)));
        if arrow && ui.memory(|m| m.focused().is_none()) {
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::Next));
        }

        // The page's colour follows its artwork, slowly.
        let want = parts::mix(theme::BACK, self.tint, 0.3);
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        let step = 1.0 - (-dt * 5.0).exp();
        let mut moving = false;
        for (c, w) in self.ground.iter_mut().zip([want.r(), want.g(), want.b()]) {
            let gap = w as f32 - *c;
            moving |= gap.abs() > 0.4;
            *c += if gap.abs() > 0.4 { gap * step } else { gap };
        }
        if moving {
            ui.ctx().request_repaint();
        }
        let ground = Color32::from_rgb(self.ground[0].round() as u8, self.ground[1].round() as u8, self.ground[2].round() as u8);
        let here = self.turn.new_one();
        out.back = if self.turn.dark { parts::mix(Color32::BLACK, ground, here) } else { ground };
        self.tint = theme::BACK;

        let full = ui.max_rect();
        let id = format!("{page:?}");
        let mut scrolled = 0.0;
        let mut stops = vec![];
        self.page_shapes.0 = motion::count(ui);
        let rise = self.turn.rise();
        egui::ScrollArea::vertical().id_salt(&id).auto_shrink(false).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show_viewport(ui, |ui, view| {
            let origin = ui.max_rect().min;
            scrolled = view.top();
            // Rows and some others say more exactly what is to be seen, and overrule this.
            if let Some(r) = self.came.filter(|id| !self.bar.contains(id)).and_then(|id| ui.ctx().viewport(|v| v.prev_pass.widgets.get(id).map(|w| w.rect))) {
                ui.scroll_to_rect(r.expand2(vec2(0.0, 90.0)), None);
            }
            ui.set_opacity(here);
            let mut f = Flow { origin: origin + vec2(0.0, rise), width: full.width(), gutter: gutter(full.width()), y: 0.0, screen: full, ground, rise };
            match &page {
                Page::Home => self.home(ui, &mut f),
                Page::Browse => self.browse(ui, &mut f),
                Page::Chats => self.chats(ui, &mut f),
                Page::Sources => self.sources(ui, &mut f),
                Page::List => self.list(ui, &mut f),
                Page::Search => self.search(ui, &mut f),
                Page::Downloads => self.downloads(ui, &mut f),
                Page::Settings => self.settings(ui, &mut f),
                Page::Chat(id) => self.chat(ui, &mut f, *id),
                Page::Title(key) => self.title_page(ui, &mut f, key),
            }
            stops = focusable(ui);
            ui.allocate_rect(Rect::from_min_size(origin, vec2(full.width(), f.y + 48.0)), Sense::hover());
        });
        // Over the new one, which would cut edges into it.
        self.turn.draw_old(ui);
        self.page_shapes.1 = motion::count(ui);
        if self.turn.dark {
            ui.set_opacity(here);
        }
        self.nav(ui, out, &page, scrolled, fullscreen);
        ui.set_opacity(1.0);
        let all = focusable(ui);
        self.bar = all.iter().skip(stops.len()).map(|s| s.0).collect();
        self.up_and_down(ui, &stops, &all);
    }

    /// Up and down go to the nearest row, and in it to what is closest. egui looks only within a
    /// quarter circle, where there may be nothing, and would take the bar for a row above.
    fn up_and_down(&self, ui: &Ui, page: &[(egui::Id, Rect)], all: &[(egui::Id, Rect)]) {
        let Some(at) = ui.memory(|m| m.focused()) else { return };
        let Some((_, from)) = all.iter().find(|s| s.0 == at).filter(|_| !egui::Popup::is_any_open(ui.ctx())) else { return };
        if !ui.ctx().text_edit_focused() {
            let horizontal_arrows = self.in_row || self.fence.is_some() && !self.bar.contains(&at);
            ui.memory_mut(|m| m.set_focus_lock_filter(at, egui::EventFilter { vertical_arrows: true, horizontal_arrows, ..Default::default() }));
        }
        if let Some((x, back)) = self.fence.filter(|_| !self.bar.contains(&at) && !ui.ctx().text_edit_focused()) {
            let (left, right) = ui.input(|i| (i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight)));
            let other = page.iter().filter(|s| s.1.left() >= x);
            let to = if right && from.left() < x {
                other.min_by(|a, b| (a.1.top(), a.1.left()).partial_cmp(&(b.1.top(), b.1.left())).unwrap_or(std::cmp::Ordering::Equal)).map(|s| s.0)
            } else if (left || right) && from.left() >= x {
                let past = other.filter(|s| s.1.y_range().contains(from.center().y) && if right { s.1.left() >= from.right() - 1.0 } else { s.1.right() <= from.left() + 1.0 });
                let near = past.min_by(|a, b| (a.1.center().x - from.center().x).abs().total_cmp(&(b.1.center().x - from.center().x).abs())).map(|s| s.0);
                near.or(left.then_some(back))
            } else {
                None
            };
            if let Some(to) = to {
                ui.memory_mut(|m| m.request_focus(to));
                ui.ctx().request_repaint();
                return;
            }
        }
        let count = page.len();
        let down = ui.input(|i| i.key_pressed(Key::ArrowDown));
        if !down && !ui.input(|i| i.key_pressed(Key::ArrowUp)) {
            return;
        }
        let side = |r: &Rect| self.fence.map(|(x, _)| r.left() < x);
        let same: Vec<_> = page.iter().filter(|s| self.fence.is_none() || self.bar.contains(&at) || side(&s.1) == side(from)).copied().collect();
        let page = &same[..];
        let bar: &[_] = if down || self.bar.contains(&at) { &[] } else { &all[count..] };
        if let Some(to) = beside(*from, page, down).or_else(|| beside(*from, bar, down)) {
            ui.memory_mut(|m| m.request_focus(to));
            ui.ctx().request_repaint();
        }
    }

    /// The way around: a few words over the artwork, and at the other end what is needed seldom.
    fn nav(&mut self, ui: &mut Ui, out: &mut Drawn, page: &Page, scrolled: f32, fullscreen: bool) {
        let full = ui.max_rect();
        let gutter = gutter(full.width());
        let strip = Rect::from_min_size(full.min, vec2(full.width(), TOP));
        // What is under the words darkens, and more so once the page moves under them.
        let dark = (scrolled / 120.0).clamp(0.0, 1.0);
        let ground = Color32::from_rgb(self.ground[0] as u8, self.ground[1] as u8, self.ground[2] as u8);
        parts::fade(ui.painter(), Rect::from_min_size(full.min, vec2(full.width(), TOP + 36.0)), ground.gamma_multiply(0.62 + 0.36 * dark), Align2::CENTER_TOP);
        if dark > 0.0 {
            parts::fade(ui.painter(), Rect::from_min_size(full.min, vec2(full.width(), TOP + 36.0)), ground.gamma_multiply(0.9 * dark), Align2::CENTER_TOP);
        }
        let hold = ui.interact(strip, ui.scope_id().with("hold"), Sense::CLICK | Sense::DRAG);
        if hold.double_clicked() {
            out.window = Some(Move::Maximise);
        } else if hold.drag_started_by(egui::PointerButton::Primary) {
            out.window = Some(Move::Drag);
        }
        let middle = full.top() + BAR;
        let at = match page {
            Page::Chat(_) | Page::Chats | Page::Sources | Page::Downloads => Page::Settings,
            Page::Title(_) => self.pages.iter().rev().find(|p| !matches!(p, Page::Title(_) | Page::Chat(_))).cloned().unwrap_or(Page::Home),
            p => p.clone(),
        };
        // The words lead back from their own places already.
        let inside = !matches!(page, Page::Home | Page::Browse | Page::List | Page::Search | Page::Settings);
        // On a Mac the window's buttons are on this side.
        let mut x = full.left() + if fullscreen || os::OWN_FRAME { gutter } else { gutter.max(104.0) };
        let way = motion::ease(ui.ctx(), ui.scope_id().with("way back"), inside && self.pages.len() > 1, 0.25, 0.2);
        if way > 0.0 {
            let whole = ui.opacity();
            ui.set_opacity(whole * way);
            // In the margin where there is one.
            let room = gutter >= 52.0 && (fullscreen || os::OWN_FRAME);
            let c = if room { full.left() + gutter - 30.0 } else { x + 12.0 };
            if disc(ui, pos2(c, middle), 36.0, icon::BACK, "Back (Esc)", false, self.keys).clicked() {
                self.back();
            }
            x += if room { 0.0 } else { 44.0 * way };
            ui.set_opacity(whole);
        }
        let p = ui.painter().clone();
        let mut to = None;
        for (place, name) in [(Page::Home, "Home"), (Page::Browse, "Browse"), (Page::List, "My List")] {
            let g = p.layout_no_wrap(name.into(), theme::strong(16.0), Color32::PLACEHOLDER);
            let r = Rect::from_min_size(pos2(x, middle - g.size().y / 2.0), g.size());
            x += g.size().x + 30.0;
            let resp = ui.interact(r.expand2(vec2(14.0, 12.0)), ui.scope_id().with(("nav", name)), Sense::click());
            let on = at == place;
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
            let t = motion::ease(ui.ctx(), resp.id.with("on"), on, 0.2, 0.25).max(lift(ui, &resp, self.keys));
            parts::halo(ui, &resp, r.expand2(vec2(9.0, 5.0)), 9.0);
            p.galley(r.min, g, Color32::from_white_alpha(150 + (105.0 * t) as u8));
            if resp.clicked() {
                to = Some(place);
            }
        }
        let mut x = full.right() - if fullscreen || !os::OWN_FRAME { gutter + 6.0 } else { 172.0 };
        for (place, mark, name) in [(Page::Settings, icon::SETTINGS, "Settings"), (Page::Search, icon::SEARCH, "Search (/)")] {
            let r = Rect::from_center_size(pos2(x, middle), vec2(38.0, 38.0));
            x -= 44.0;
            let resp = ui.interact(r, ui.scope_id().with(("nav", name)), Sense::click());
            let on = at == place;
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
            let on = motion::ease(ui.ctx(), resp.id.with("on"), on, 0.2, 0.25);
            let t = lift(ui, &resp, self.keys).max(on);
            p.circle_filled(r.center(), 19.0, Color32::from_white_alpha((30.0 * t + 6.0 * on) as u8));
            parts::halo(ui, &resp, r, 19.0);
            p.text(r.center(), Align2::CENTER_CENTER, mark, theme::icons(17.0), Color32::from_white_alpha(180 + (75.0 * t) as u8));
            if resp.on_hover_text(name).clicked() {
                to = Some(place);
            }
        }
        if let Some(to) = to {
            // A place in the bar is a fresh start, not one more step.
            self.pages.truncate(1);
            self.go(to);
        }
        self.update_button(ui, x + 18.0);
    }

    /// Beside the icons, and only when a new version is there to start.
    fn update_button(&mut self, ui: &mut Ui, right: f32) {
        let State::Ready(version) = self.updates.state() else { return };
        let full = ui.max_rect();
        let p = ui.painter().clone();
        let g = p.layout_no_wrap(if full.width() > 720.0 { "Update" } else { "" }.into(), theme::strong(13.5), theme::INK);
        let w = if g.size().x > 1.0 { g.size().x + 46.0 } else { 34.0 };
        let r = Rect::from_min_size(pos2(right - w - 6.0, full.top() + BAR - 16.0), vec2(w, 32.0));
        let resp = ui.interact(r, ui.scope_id().with("update"), Sense::click());
        let tip = format!("Restart as TMPlayer {version}");
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &tip));
        let t = lift(ui, &resp, self.keys);
        p.rect_filled(r, 16.0, parts::mix(theme::ACCENT, Color32::WHITE, 0.35 * t));
        parts::halo(ui, &resp, r, 16.0);
        p.text(pos2(r.left() + 17.0, r.center().y), Align2::CENTER_CENTER, icon::REFRESH, theme::icons(13.0), theme::INK);
        p.galley(pos2(r.left() + 31.0, r.center().y - g.size().y / 2.0), g, theme::INK);
        self.restart |= resp.on_hover_text(tip).clicked();
    }

    fn window_buttons(&mut self, ui: &mut Ui, out: &mut Drawn, maximised: bool) {
        let full = ui.max_rect();
        let middle = full.top() + BAR;
        let mut x = full.right() - 30.0;
        for (what, mark, tip) in [
            (Move::Close, icon::SHUT, "Close"),
            (Move::Maximise, if maximised { icon::RESTORE } else { icon::MAXIMISE }, if maximised { "Restore" } else { "Maximise" }),
            (Move::Minimise, icon::MINIMISE, "Minimise"),
        ] {
            let r = Rect::from_center_size(pos2(x, middle), vec2(36.0, 32.0));
            let resp = ui.interact(r, ui.scope_id().with(("window", tip.len(), x as i32)), Sense::CLICK);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
            let t = lift(ui, &resp, false);
            let fill = if what == Move::Close { Color32::from_rgb(210, 48, 56).gamma_multiply(t) } else { Color32::from_white_alpha((44.0 * t) as u8) };
            ui.painter().rect_filled(r, 9.0, fill);
            ui.painter().text(r.center(), Align2::CENTER_CENTER, mark, theme::icons(10.5), theme::TEXT);
            if resp.clicked() {
                out.window = Some(what);
            }
            x -= 42.0;
        }
        if maximised {
            return;
        }
        // The window has no border of its own to pull at.
        use winit::window::ResizeDirection::*;
        let Some(at) = ui.input(|i| i.pointer.hover_pos()) else { return };
        let e = 6.0;
        let (l, r, t, b) = (at.x < full.left() + e, at.x > full.right() - e, at.y < full.top() + e, at.y > full.bottom() - e);
        let (to, cursor) = match (l, r, t, b) {
            (true, _, true, _) => (NorthWest, egui::CursorIcon::ResizeNorthWest),
            (_, true, true, _) => (NorthEast, egui::CursorIcon::ResizeNorthEast),
            (true, _, _, true) => (SouthWest, egui::CursorIcon::ResizeSouthWest),
            (_, true, _, true) => (SouthEast, egui::CursorIcon::ResizeSouthEast),
            (true, ..) => (West, egui::CursorIcon::ResizeWest),
            (_, true, ..) => (East, egui::CursorIcon::ResizeEast),
            (_, _, true, _) => (North, egui::CursorIcon::ResizeNorth),
            (_, _, _, true) => (South, egui::CursorIcon::ResizeSouth),
            _ => return,
        };
        ui.ctx().set_cursor_icon(cursor);
        if ui.input(|i| i.pointer.primary_pressed()) {
            out.window = Some(Move::Resize(to));
        }
    }

    // Rows and cards.

    /// Left and right go along the cards and stop at either end, where egui would look for
    /// something further off. `cards` are those drawn, in order.
    fn along(&mut self, ui: &Ui, cards: &[egui::Id]) {
        let Some(at) = ui.memory(|m| m.focused()).and_then(|f| cards.iter().position(|c| *c == f)) else { return };
        self.in_row = true;
        let by = ui.input(|i| i.key_pressed(Key::ArrowRight) as isize - i.key_pressed(Key::ArrowLeft) as isize);
        if let Some(to) = at.checked_add_signed(by).filter(|_| by != 0).and_then(|i| cards.get(i)) {
            ui.memory_mut(|m| m.request_focus(*to));
            ui.ctx().request_repaint();
        }
    }

    /// A heading over what follows. Returns whether its "See all" was clicked.
    fn heading_line(&mut self, ui: &mut Ui, f: &mut Flow, text: &str, all: bool) -> bool {
        let at = f.at(f.gutter);
        let g = words(ui.painter(), text, theme::strong(20.0), theme::TEXT, f.inner() - 100.0, 1);
        let size = g.size();
        ui.painter().galley(at, g, theme::TEXT);
        f.y += 40.0;
        if !all {
            return false;
        }
        // The heading itself is the link, and says so once it is pointed at.
        let r = Rect::from_min_size(at - vec2(0.0, 3.0), size + vec2(86.0, 6.0));
        let resp = ui.interact(r, ui.scope_id().with(("all", text)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("See all: {text}")));
        if self.came == Some(resp.id) {
            ui.scroll_to_rect(r.expand2(vec2(0.0, 120.0)), None);
        }
        let t = lift(ui, &resp, self.keys);
        let x = at.x + size.x + 12.0;
        ui.painter().text(pos2(x, r.center().y + 1.5), Align2::LEFT_CENTER, "See all", theme::strong(13.5), theme::SOFT.gamma_multiply(t));
        ui.painter().text(pos2(x + 2.0 + 58.0 * t, r.center().y + 1.5), Align2::CENTER_CENTER, icon::RIGHT, theme::icons(11.0), parts::mix(theme::FAINT, theme::TEXT, t));
        resp.clicked()
    }

    /// Cards side by side, reaching past both margins, moved by the wheel, by its arrows or by
    /// the keys. Only the ones on screen are drawn.
    #[allow(clippy::too_many_arguments)]
    fn row(&mut self, ui: &mut Ui, f: &mut Flow, id: &str, n: usize, card: Vec2, gap: f32, start: usize, mut draw: impl FnMut(&mut Screens, &mut Ui, usize, Rect) -> Response) {
        let top = f.origin.y + f.y;
        let area = Rect::from_min_size(pos2(f.origin.x, top), vec2(f.width, card.y));
        f.y += card.y;
        if !area.expand2(vec2(0.0, 320.0)).intersects(f.screen) || n == 0 {
            return;
        }
        let step = card.x + gap;
        let most = (n as f32 * step - gap - f.inner()).max(0.0);
        let (mut now, mut to) = self.rows.get(id).copied().unwrap_or_else(|| {
            let x = (start as f32 * step).min(most);
            (x, x)
        });
        let over = ui.rect_contains_pointer(area);
        if over {
            to -= ui.input(|i| i.smooth_scroll_delta().x);
        }
        let old = ui.clip_rect();
        ui.set_clip_rect(area.expand2(vec2(0.0, 22.0)).intersect(old));
        let x0 = area.left() + f.gutter;
        let first = ((now - f.gutter) / step).floor().max(0.0) as usize;
        let last = (((now + f.width) / step).ceil() as usize + 1).min(n);
        let mut cards = vec![];
        for i in first.saturating_sub(1)..last {
            let r = Rect::from_min_size(pos2(x0 + i as f32 * step - now, top), card);
            let resp = draw(self, ui, i, r);
            cards.push(resp.id);
            if self.came == Some(resp.id) {
                let x = i as f32 * step;
                to = to.clamp(x + card.x - f.inner(), x.max(0.0));
                ui.scroll_to_rect(r.expand2(vec2(0.0, 90.0)), None);
            }
        }
        self.along(ui, &cards);
        to = to.clamp(0.0, most);
        // The arrows, under the pointer only.
        let page = (f.inner() / step).floor().max(1.0) * step;
        for (shown, x, by, mark, tip) in [(to > 1.0, area.left() + f.gutter * 0.5, -page, icon::LEFT, "Back"), (to < most - 1.0, area.right() - f.gutter * 0.5, page, icon::RIGHT, "More")] {
            let t = ui.ctx().animate_bool_with_time(ui.scope_id().with(("arrow", id, tip)), over && shown && !self.keys, 0.15);
            if t > 0.01 {
                let c = pos2(x, top + card.x.min(card.y) * 0.5);
                let r = Rect::from_center_size(c, vec2(42.0, 42.0));
                let resp = ui.interact(r, ui.scope_id().with(("arrow button", id, tip)), Sense::CLICK);
                let h = lift(ui, &resp, false);
                ui.painter().circle_filled(c, 21.0 + h, theme::glass(0.9 * t));
                ui.painter().circle_stroke(c, 21.0 + h, Stroke::new(1.0, Color32::from_white_alpha((50.0 * t) as u8)));
                ui.painter().text(c, Align2::CENTER_CENTER, mark, theme::icons(14.0), theme::TEXT.gamma_multiply(t));
                if resp.clicked() {
                    to = (to + by).clamp(0.0, most);
                }
            }
        }
        ui.set_clip_rect(old);
        let gap = to - now;
        if gap.abs() > 0.5 {
            let dt = ui.input(|i| i.stable_dt).min(0.05);
            now += gap * (1.0 - (-dt * 13.0).exp());
            ui.ctx().request_repaint();
        } else {
            now = to;
        }
        self.rows.insert(id.into(), (now, to));
    }

    /// Cards in as many columns as fit, only the rows on screen drawn.
    fn cells(&mut self, ui: &mut Ui, f: &mut Flow, n: usize, least: f32, tall: impl Fn(f32) -> f32, mut draw: impl FnMut(&mut Screens, &mut Ui, usize, Rect) -> Response) {
        let gap = 18.0;
        let columns = ((f.inner() + gap) / (least + gap)).floor().max(2.0) as usize;
        let w = (f.inner() - gap * (columns - 1) as f32) / columns as f32;
        let h = tall(w);
        let step = h + gap;
        let top = f.origin.y + f.y;
        let rows = n.div_ceil(columns);
        let from = ((f.screen.top() - top) / step - 1.0).floor().max(0.0) as usize;
        let to = (((f.screen.bottom() - top) / step + 1.0).ceil().max(0.0) as usize).min(rows);
        let mut cards = vec![];
        for row in from..to {
            for col in 0..columns {
                let i = row * columns + col;
                if i >= n {
                    break;
                }
                let r = Rect::from_min_size(pos2(f.origin.x + f.gutter + col as f32 * (w + gap), top + row as f32 * step), vec2(w, h));
                let resp = draw(self, ui, i, r);
                cards.push(resp.id);
                if self.came == Some(resp.id) {
                    ui.scroll_to_rect(r.expand2(vec2(0.0, 80.0)), None);
                }
            }
        }
        self.along(ui, &cards);
        f.y += rows as f32 * step;
    }

    fn poster_width(&self, f: &Flow) -> f32 {
        (f.width * 0.118).clamp(132.0, 226.0)
    }

    /// A title as its poster, which has its name on it already. A click opens its page.
    fn poster(&mut self, ui: &mut Ui, r: Rect, t: &Arc<Title>, row: &str) -> Response {
        let resp = ui.interact(r, ui.scope_id().with(("poster", row, &t.key)), Sense::click());
        let look = self.work(&t.name);
        let waiting = matches!(look, Look::Waiting);
        let work = look.here();
        let name = work.as_ref().map_or(t.name.title.as_str(), |w| w.title.as_str()).to_string();
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        if !ui.is_rect_visible(r) {
            return resp;
        }
        let pic = Rect::from_min_size(r.min, vec2(r.width(), r.width() * 1.5));
        let up = lift(ui, &resp, self.keys);
        let big = raised(ui, pic, up);
        let size = if pic.width() * ui.ctx().pixels_per_point() > 400.0 { "w500" } else { "w342" };
        let poster = work.as_ref().map_or("", |w| w.poster.as_str());
        let have = self.images.web(poster, size);
        let wait = have.is_none() && (waiting || !poster.is_empty());
        let there = parts::come(ui, resp.id, !wait);
        if there < 1.0 {
            hole(ui, big);
        }
        match have {
            Some((tex, _)) => parts::cover(ui, big, &tex, theme::ROUND, Color32::WHITE.gamma_multiply(there)),
            None if wait => {}
            None => self.plain_cover(ui, big, t),
        }
        ring(ui, big, up);

        let (place, finished) = {
            let d = self.core.store.get();
            let (_, place) = t.next(&d);
            (place, t.finished(&d))
        };
        let p = ui.painter().clone();
        if finished {
            p.circle_filled(big.right_top() + vec2(-18.0, 18.0), 12.0, theme::glass(0.86));
            p.text(big.right_top() + vec2(-18.0, 18.0), Align2::CENTER_CENTER, icon::CHECK, theme::icons(11.0), theme::ACCENT);
        }
        if place > 0.0 {
            parts::progress(&p, Rect::from_min_max(pos2(big.left() + 10.0, big.bottom() - 13.0), pos2(big.right() - 10.0, big.bottom() - 9.0)), place);
        }
        self.title_menu(&resp, t);
        if resp.clicked() {
            self.go(Page::Title(t.key.clone()));
        }
        resp
    }

    /// A poster for a title nobody drew one for: its thumbnail out of focus and its name.
    fn plain_cover(&mut self, ui: &Ui, r: Rect, t: &Title) {
        let hue = t.key.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
        const INKS: [Color32; 6] = [
            Color32::from_rgb(38, 56, 78), Color32::from_rgb(70, 46, 78), Color32::from_rgb(34, 70, 64), Color32::from_rgb(86, 54, 38), Color32::from_rgb(58, 52, 92), Color32::from_rgb(80, 42, 54),
        ];
        let ink = INKS[(hue % 6) as usize];
        ui.painter().rect_filled(r, theme::ROUND, ink);
        let thumb = t.items.iter().map(|i| &i.video.thumb).find(|t| t.file != 0 || !t.mini.is_empty()).cloned();
        if let Some((tex, _)) = thumb.and_then(|p| self.images.get(&self.core, &p)) {
            parts::cover(ui, r, &tex, theme::ROUND, Color32::from_gray(120));
        }
        let g = words(ui.painter(), &t.name.title, theme::display((r.width() * 0.115).clamp(15.0, 26.0)), theme::TEXT, r.width() - 24.0, 4);
        ui.painter().galley(pos2(r.left() + 12.0, r.bottom() - 16.0 - g.size().y), g, theme::TEXT);
    }

    /// The picture of a video: a still from TMDB, or else Telegram's own, or else a mark.
    fn still(&mut self, ui: &Ui, r: Rect, art: &str, size: &'static str, thumb: &Picture, round: CornerRadius) {
        let id = ui.scope_id().with(("still", art, thumb.file));
        let drawn = self.images.web(art, size);
        // What Telegram has of it meanwhile stays under the better one while that comes in.
        let there = parts::come(ui, id, drawn.is_some() || art.is_empty());
        if let Some((tex, _)) = drawn {
            if there < 1.0 {
                if let Some((tex, _)) = self.images.get(&self.core, thumb) {
                    parts::cover(ui, r, &tex, round, Color32::from_gray(165));
                }
            }
            parts::cover(ui, r, &tex, round, Color32::WHITE.gamma_multiply(there));
        } else if let Some((tex, sharp)) = self.images.get(&self.core, thumb) {
            let t = parts::come(ui, id.with("sharp"), sharp);
            parts::cover(ui, r, &tex, round, Color32::from_gray(165 + (90.0 * t) as u8));
        } else if art.is_empty() {
            ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::PLAY, theme::icons(r.height().min(104.0) * 0.25), Color32::from_white_alpha(60));
        } else {
            hole(ui, r);
        }
    }

    /// A wide card: a picture, and what it is called under it or on it.
    #[allow(clippy::too_many_arguments)]
    fn wide(&mut self, ui: &mut Ui, r: Rect, id: egui::Id, art: &str, size: &'static str, thumb: &Picture, label: Label, place: f32, corner: &str) -> Response {
        let resp = ui.interact(r, id, Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{} {}", label.first, label.second)));
        if !ui.is_rect_visible(r) {
            return resp;
        }
        let pic = Rect::from_min_size(r.min, vec2(r.width(), r.width() * 9.0 / 16.0));
        let up = lift(ui, &resp, self.keys);
        let big = raised(ui, pic, up);
        ui.painter().rect_filled(big, theme::ROUND, theme::PANEL);
        self.still(ui, big, art, size, thumb, theme::ROUND);
        ring(ui, big, up);
        let p = ui.painter().clone();
        if up > 0.01 {
            p.circle_filled(big.center(), 25.0, theme::glass(0.78 * up));
            p.text(big.center() + vec2(1.5, 0.0), Align2::CENTER_CENTER, icon::PLAY, theme::icons(19.0), theme::TEXT.gamma_multiply(up));
        }
        let low = if place > 0.0 { 42.0 } else { 30.0 };
        if !corner.is_empty() {
            parts::badge(&p, corner, theme::strong(11.5), big.right_bottom() - vec2(8.0, low), true, theme::glass(0.82), theme::TEXT);
        }
        if label.over.is_some() {
            let shade = self.images.shade(ui.ctx());
            egui::Image::new(&shade).corner_radius(theme::ROUND).paint_at(ui, big);
        }
        if place > 0.0 {
            parts::progress(&p, Rect::from_min_max(pos2(big.left() + 14.0, big.bottom() - 14.0), pos2(big.right() - 14.0, big.bottom() - 10.0)), place);
        }
        if let Some(logo) = label.over {
            let foot = big.left_bottom() + vec2(14.0, if place > 0.0 { -24.0 } else { -14.0 });
            let mut room = big.width() - 28.0;
            if !label.second.is_empty() {
                let g = p.layout_no_wrap(label.second.into(), theme::strong(12.5), theme::TEXT);
                room -= g.size().x + 12.0;
                p.galley(pos2(big.right() - 14.0 - g.size().x, foot.y - g.size().y), g, theme::TEXT);
            }
            let lettering = logo.filter(|d| !d.logo.is_empty()).and_then(|d| Some((self.images.web(&d.logo, "w500")?.0, d.logo_shape)));
            if let Some((tex, shape)) = lettering {
                // The same area for every shape, as on the stage.
                let h = (big.area() * 0.085 / shape).sqrt().min(big.height() * 0.4).min(room.min(big.width() * 0.62) / shape);
                egui::Image::new(&tex).paint_at(ui, Rect::from_min_size(foot - vec2(0.0, h), vec2(h * shape, h)));
            } else {
                let g = words(&p, label.first, theme::display(17.0), theme::TEXT, room, 2);
                p.galley(foot - vec2(0.0, g.size().y), g, theme::TEXT);
            }
            return resp;
        }
        let g = p.layout_no_wrap(label.second.into(), theme::body(12.5), theme::FAINT);
        let room = r.width() - if label.second.is_empty() { 0.0 } else { g.size().x + 14.0 };
        p.galley(pos2(pic.right() - g.size().x, pic.bottom() + 12.0), g, theme::FAINT);
        let g = words(&p, label.first, theme::strong(14.0), theme::TEXT, room, 1);
        p.galley(pos2(pic.left(), pic.bottom() + 10.0), g, theme::TEXT);
        resp
    }

    /// A video that is no title. A click plays it.
    fn clip(&mut self, ui: &mut Ui, r: Rect, v: &Arc<Video>, row: &str, queue: &[Arc<Video>]) -> Response {
        let n = self.names.of(v);
        let (place, finished, length) = self.watched(v);
        let corner = if length > 1.0 { clock(length) } else { String::new() };
        let id = ui.scope_id().with(("clip", row, v.chat, v.message));
        let resp = self.wide(ui, r, id, "", "w300", &v.thumb, Label { first: &n.title, second: &parts::ago(now() as i64 - v.date), over: None }, place, &corner);
        if finished && ui.is_rect_visible(r) {
            let c = pos2(r.right() - 18.0, r.top() + 18.0);
            ui.painter().circle_filled(c, 12.0, theme::glass(0.86));
            ui.painter().text(c, Align2::CENTER_CENTER, icon::CHECK, theme::icons(11.0), theme::ACCENT);
        }
        self.video_menu(&resp, v, queue);
        if resp.clicked() {
            self.play(v, queue.to_vec());
        }
        resp
    }

    /// How far a video was watched, 0 to 1, whether to its end, and how long it is.
    fn watched(&self, v: &Video) -> (f32, bool, f64) {
        let d = self.core.store.get();
        let w = d.seen(v).filter(|w| w.duration > 0.0);
        let length = if v.seconds > 0 { v.seconds as f64 } else { w.map_or(0.0, |w| w.duration) };
        (w.map_or(0.0, |w| (w.position / w.duration) as f32), w.is_some_and(|w| w.finished), length)
    }

    fn mark(&mut self, v: &Video, seen: bool) {
        self.core.store.edit(|d| {
            if seen {
                d.note_position(v, 1.0, 1.0);
            } else {
                d.forget(v);
            }
        });
        self.home.stale = true;
    }

    fn listed(&self, t: &Title) -> bool {
        self.core.store.get().list.contains_key(&t.key)
    }

    fn list_or_not(&mut self, t: &Title) {
        let on = !self.listed(t);
        self.core.store.edit(|d| {
            if on {
                d.list.insert(t.key.clone(), Listed { video: (*t.newest().video).clone(), added: now() });
            } else {
                d.list.remove(&t.key);
            }
        });
        self.say(if on { "Added to My List".into() } else { "Taken off My List".into() });
    }

    fn save(&mut self, v: &Video) {
        if self.core.download(v) {
            let name = self.heading(v).0;
            self.say(format!("Downloading \"{name}\""));
        }
    }

    fn title_menu(&mut self, resp: &Response, t: &Arc<Title>) {
        parts::context(resp, |ui| {
            if parts::action(ui, icon::PLAY, "Play", "") {
                self.play_title(t);
            }
            let on = self.listed(t);
            if parts::action(ui, if on { icon::CLOSE } else { icon::ADD }, if on { "Take off My List" } else { "Add to My List" }, "") {
                self.list_or_not(t);
            }
            let seen = t.finished(&self.core.store.get());
            if parts::action(ui, icon::SEEN, if seen { "Mark as not watched" } else { "Mark as watched" }, "") {
                let all: Vec<Arc<Video>> = if t.show() { t.episodes().values().map(|c| c[0].video.clone()).collect() } else { vec![t.copies()[0].video.clone()] };
                if seen {
                    for i in &t.items {
                        self.mark(&i.video, false);
                    }
                } else {
                    for v in all {
                        self.mark(&v, true);
                    }
                }
            }
            if !t.show() && parts::action(ui, icon::DOWNLOAD, "Save on this computer", "") {
                self.save(&t.copies()[0].video.clone());
            }
        });
    }

    fn video_menu(&mut self, resp: &Response, v: &Arc<Video>, queue: &[Arc<Video>]) {
        parts::context(resp, |ui| self.video_menu_lines(ui, v, queue));
    }

    fn video_menu_lines(&mut self, ui: &mut Ui, v: &Arc<Video>, queue: &[Arc<Video>]) {
        let (place, finished, _) = self.watched(v);
        if parts::action(ui, icon::PLAY, if place > 0.0 { "Resume" } else { "Play" }, "") {
            self.play(v, queue.to_vec());
        }
        if place > 0.0 && parts::action(ui, icon::REFRESH, "Start from the beginning", "") {
            self.mark(v, false);
            self.play(v, queue.to_vec());
        }
        if parts::action(ui, icon::SEEN, if finished { "Mark as not watched" } else { "Mark as watched" }, "") {
            self.mark(v, !finished);
        }
        if place > 0.0 && parts::action(ui, icon::CLOSE, "Take off Continue watching", "") {
            self.mark(v, false);
        }
        if parts::action(ui, icon::DOWNLOAD, "Save on this computer", "") {
            self.save(v);
        }
    }

    /// The round picture of a chat, or its first letter.
    fn face(&mut self, ui: &Ui, r: Rect, c: &Chat) {
        if let Some((t, _)) = self.images.get(&self.core, &c.photo) {
            egui::Image::new(&t).corner_radius(CornerRadius::same((r.width() / 2.0).min(255.0) as u8)).paint_at(ui, r);
            return;
        }
        const INKS: [Color32; 6] = [
            Color32::from_rgb(58, 92, 128), Color32::from_rgb(112, 76, 120), Color32::from_rgb(52, 110, 98), Color32::from_rgb(132, 86, 62), Color32::from_rgb(92, 84, 140), Color32::from_rgb(120, 70, 84),
        ];
        ui.painter().circle_filled(r.center(), r.width() / 2.0, INKS[(c.id.unsigned_abs() % 6) as usize]);
        let first = c.title.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_default();
        ui.painter().text(r.center(), Align2::CENTER_CENTER, first, theme::display(r.width() * 0.4), theme::TEXT);
    }
}

fn primary(ui: &mut Ui, text: &str, on: bool) -> bool {
    let ink = if on { theme::INK } else { theme::FAINT };
    let b = egui::Button::new(RichText::new(text).font(theme::strong(15.0)).color(ink)).fill(if on { Color32::from_gray(240) } else { theme::PANEL }).corner_radius(23.0);
    let size = vec2(ui.available_width(), 46.0);
    ui.add_enabled_ui(on, |ui| ui.add_sized(size, b).clicked()).inner
}

fn qr(ui: &mut Ui, text: &str) {
    let Ok(code) = qrcode::QrCode::new(text.as_bytes()) else { return };
    let n = code.width();
    let (r, _) = ui.allocate_exact_size(vec2(236.0, 236.0), Sense::hover());
    ui.painter().rect_filled(r, 12.0, Color32::WHITE);
    let cell = (r.width() - 32.0) / n as f32;
    for (i, c) in code.to_colors().into_iter().enumerate() {
        if c == qrcode::Color::Dark {
            let at = r.min + vec2(16.0 + (i % n) as f32 * cell, 16.0 + (i / n) as f32 * cell);
            ui.painter().rect_filled(Rect::from_min_size(at, vec2(cell + 0.3, cell + 0.3)), 0.0, Color32::BLACK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_lists_make_one() {
        let v = |chat, message, date, file| Arc::new(Video { chat, message, date, file, ..Default::default() });
        let all = together(vec![v(1, 9, 90, 7), v(2, 5, 50, 7)], vec![v(1, 9, 90, 0), v(1, 7, 70, 7), v(1, 7, 70, 7), v(2, 1, 10, 7)]);
        assert_eq!(all.iter().map(|v| (v.date, v.file)).collect::<Vec<_>>(), [(90, 7), (70, 7), (50, 7), (10, 7)]);
    }

    #[test]
    fn up_and_down_find_the_nearest_row() {
        let id = |n: u8| egui::Id::unique(n);
        let at = |n: u8, x: f32, y: f32, w: f32, h: f32| (id(n), Rect::from_min_size(pos2(x, y), vec2(w, h)));
        // One wide card, a link beside the next heading, and a row of four.
        let all = [at(1, 0.0, 0.0, 200.0, 100.0), at(2, 120.0, 150.0, 60.0, 20.0), at(3, 0.0, 190.0, 100.0, 150.0), at(4, 110.0, 190.0, 100.0, 150.0), at(5, 900.0, 190.0, 100.0, 150.0)];
        let more = [&all[..], &[at(6, 900.0, 0.0, 100.0, 100.0)]].concat();
        assert_eq!(beside(all[4].1, &all, false), Some(id(2)), "nothing is right above, and still it goes up");
        assert_eq!(beside(all[2].1, &all, false), Some(id(2)));
        assert_eq!(beside(all[1].1, &all, false), Some(id(1)));
        assert_eq!(beside(all[4].1, &more, false), Some(id(6)), "the card in line, not the link that is nearer");
        assert_eq!(beside(all[0].1, &all, true), Some(id(2)));
        assert_eq!(beside(all[3].1, &all, true), None);
        assert_eq!(beside(all[0].1, &[], true), None);
    }
}

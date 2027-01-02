//! The first minutes: signing in to Telegram, and which chats the library is made from. One thing
//! is asked at a time, in the middle of a wall of posters that stands still.

use std::collections::BTreeSet;
use std::ops::AddAssign;

use egui::epaint::RectShape;

use super::*;
use crate::store::Sources;

/// What is typed in and picked from lies on this, hardly lighter than the black around it.
const FILL: Color32 = Color32::from_gray(19);
const SOFT: Color32 = Color32::from_gray(176);
const FAINT: Color32 = Color32::from_gray(140);
/// The wall is measured in a window of 1280 by 800, and grows with it.
const POSTER: Vec2 = vec2(131.4, 197.1);
const GAP: f32 = 16.0;
const COLUMNS: usize = 13;
const ROWS: usize = 8;
const TILT: f32 = -0.2269;
/// How far up each column begins.
const SHIFT: [f32; 8] = [60.0, 190.0, 20.0, 140.0, 90.0, 210.0, 40.0, 160.0];
/// One chat in the list.
const ITEM: f32 = 60.0;
/// How much of the last one in sight is, of a list that goes on.
const PEEK: f32 = 0.7;
/// The line to search in, over the list.
const FIND: f32 = 52.0;
/// Chats and videos coming in are looked at this often.
const LOOK: Duration = Duration::from_millis(300);
/// The chats may still change places for so long, as Telegram sends them.
const SETTLE: Duration = Duration::from_millis(1500);

/// The wall: popular posters by their names at TMDB, which change for nobody.
const POSTERS: [&str; 48] = [
    "yQvGrMoipbRoddT0ZR8tPoR7NfX.jpg", "anFx9aTOOYqgS3v7x3R84Kz67ly.jpg", "6izwz7rsy95ARzTR3poZ8H6c5pp.jpg", "9cqNxx0GxF0bflZmeSMuL5tnGzr.jpg",
    "87C0wecB8bHb1PsrKBI4kJiEkgV.jpg", "ljsZTbVsrQSqZgWeep2B1QiDKuh.jpg", "jUo8cNmU400WtZiJss45HNXlQ2e.jpg", "1XS1oqL89opfnbLl8WnZY1O1uJx.jpg",
    "qJ2tW6WMUDux911r6m7haRef0WH.jpg", "wE0I6efAW4cDDmZQWtwZMOW44EJ.jpg", "7IiTTgloJzvGI1TAYymCfbfl3vT.jpg", "uOOtwVbSr4QDjAGIifLDwpb2Pdl.jpg",
    "iiZZdoQBEYBv6id8su7ImL0oCbD.jpg", "3bhkrj58Vtu7enYsRolD1fZdja1.jpg", "dmo6TYuuJgaYinXBPjrgG9mB5od.jpg", "n0YuM4f5lvGAP6MAW2kBIzugXnc.jpg",
    "vfJFJPepRKapMd5G2ro7klIRysq.jpg", "dXNAPwY7VrqMAo51EKhhCJfaGb5.jpg", "vUUqzWa2LnHIVqkaKVlVGkVcZIW.jpg", "8Gxv8gSFCU0XGDykEGv7zR1n2ua.jpg",
    "sKCr78MXSLixwmZ8DyJLrpMsd15.jpg", "7O4iVfOMQmdCSxhOg1WnzG1AgYT.jpg", "ulcAi4dKpAjHwYGS08vNyx9H6I9.jpg", "vQWk5YBFWF4bZaofAbv0tShwBvQ.jpg",
    "uDO8zWDhfWwoFdKS4fzkUJt0Rf0.jpg", "pPHpeI2X1qEd1CS1SeyrdhZ4qnT.jpg", "udDclJoHjfjb8Ekgsd4FDteOkCU.jpg", "6oom5QYQ2yQTMJIbnvbkBL9cHo6.jpg",
    "hlLXt2tOPT6RRnjiUmoxyG1LTFi.jpg", "66A9MqXOyVFCssoloscw79z8Tew.jpg", "oU7Oq2kFAAlGqbU4VoAE36g4hoI.jpg", "jSziioSwPVrOy9Yow3XhWIBDjq1.jpg",
    "wiiyc3m6HKaQhFBYeuM7ySCNQsG.jpg", "iuFNMS8U5cb6xfzi51Dbkovj7vM.jpg", "gajva2L0rPYkEWjzgFlBXCAVBE5.jpg", "fai0rspsNeJCS69wHNjOdWxcI7P.jpg",
    "dg9e5fPRRId8PoBE0F6jl5y85Eu.jpg", "eWdyYQreja6JGCzqHWXpWHDrrPo.jpg", "9xjZS2rlVxm8SFx8kPC3aIGCOYQ.jpg", "xUfRZu2mi8jH6SzQEJGP6tjBuYj.jpg",
    "7fn624j5lj3xTme2SgiLCeuedmO.jpg", "Cw4hIUIAmSYfK9QfaUW5igp9La.jpg", "9PFonBhy4cQy7Jz20NpMygczOkv.jpg", "afZ4oNAxV2LYql0pcH0sza3DVnj.jpg",
    "uXDfjJbdP4ijW5hWSBrPrlKpxab.jpg", "eKfVzzEazSIjJMrw9ADa2x8ksLz.jpg", "jtDv3lCnST0fZRvdYFwR5CVwK2x.jpg", "lxM6kqilAdpdhqUl2biYp5frUxE.jpg",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Step {
    #[default]
    Wait,
    Start,
    Scan,
    Phone,
    Code,
    Password,
    Trouble,
    Chats,
}

/// How the viewer wants to sign in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Way {
    #[default]
    Open,
    Scan,
    Phone,
}

#[derive(Default)]
pub struct State {
    step: Step,
    /// Counts the steps, as each comes in anew.
    nth: u64,
    auth: Auth,
    way: Way,
    /// Back at the start, though Telegram waits for something further on.
    again: bool,
    /// A QR code was asked for.
    asked: bool,
    /// A number was sent, and what Telegram says to it is waited for.
    called: bool,
    /// The code that was sent last, to clear it when it was wrong.
    sent: String,
    /// The QR code of a link, drawn this many pixels wide.
    code: Option<(String, usize, egui::TextureHandle)>,
    /// Only some chats, and not all.
    some: bool,
    picked: BTreeSet<i64>,
    chats: Vec<Chat>,
    looked: Option<Instant>,
    /// When the first chats were there.
    since: Option<Instant>,
}

/// Which of them it is time for.
fn step(auth: &Auth, way: Way, again: bool) -> Step {
    let start = match way {
        Way::Open => Step::Start,
        Way::Scan => Step::Scan,
        Way::Phone => Step::Phone,
    };
    match auth {
        Auth::Starting => Step::Wait,
        Auth::Phone | Auth::Qr(_) => start,
        Auth::Code(..) | Auth::Password(_) if again => start,
        Auth::Code(..) => Step::Code,
        Auth::Password(_) => Step::Password,
        Auth::Busy | Auth::Failed(_) | Auth::Closed => Step::Trouble,
        Auth::Ready => Step::Chats,
    }
}

/// Which poster is in this column and row.
fn poster(column: usize, row: usize) -> usize {
    (column % 8 * 6 + (row + column / 8 * 3) % 6) * 19 % POSTERS.len()
}

/// How much of the list is in sight in so much room: always a part of one chat more, which says that
/// it goes on.
fn in_sight(room: f32) -> f32 {
    ((room / ITEM - PEEK + 1e-3).floor().max(1.0) + PEEK) * ITEM
}

/// The chats as they are shown: those already there keep their places, so none moves from under
/// the pointer.
fn in_place(shown: &[Chat], now: Vec<Chat>) -> Vec<Chat> {
    let mut left: HashMap<i64, Chat> = now.iter().map(|c| (c.id, c.clone())).collect();
    let mut all: Vec<Chat> = shown.iter().filter_map(|c| left.remove(&c.id)).collect();
    all.extend(now.into_iter().filter(|c| left.contains_key(&c.id)));
    all
}

/// Where the next thing goes, in the middle of the window, and how large everything is.
#[derive(Clone, Copy)]
struct Pen {
    x: f32,
    y: f32,
    k: f32,
}

impl Pen {
    fn row(&self, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(self.x - w * self.k / 2.0, self.y), vec2(w, h) * self.k)
    }
}

/// Further down by so much.
impl AddAssign<f32> for Pen {
    fn add_assign(&mut self, by: f32) {
        self.y += by * self.k;
    }
}

impl Screens {
    /// Whether something is to be asked before the pages can be shown.
    pub(super) fn asks(&self, auth: &Auth) -> bool {
        let choose = self.core.store.get().settings.choose;
        match auth {
            Auth::Ready => choose,
            // While Telegram starts, what was here last time already is.
            Auth::Starting => choose || self.before.is_empty(),
            _ => true,
        }
    }
    pub(super) fn welcome(&mut self, ui: &mut Ui, auth: Auth, out: &mut Drawn) {
        let full = ui.max_rect();
        let hold = ui.interact(Rect::from_min_size(full.min, vec2(full.width(), TOP)), ui.scope_id().with("hold"), Sense::CLICK | Sense::DRAG);
        if hold.double_clicked() {
            out.window = Some(Move::Maximise);
        } else if hold.drag_started_by(egui::PointerButton::Primary) {
            out.window = Some(Move::Drag);
        }
        out.back = Color32::BLACK;
        self.wall(ui);

        let w = &mut self.welcome;
        if std::mem::discriminant(&w.auth) != std::mem::discriminant(&auth) {
            let start = |a: &Auth| matches!(a, Auth::Phone | Auth::Qr(_));
            // The QR code may come while a number is being typed.
            if !(start(&w.auth) && start(&auth)) {
                self.form.clear();
                w.again = false;
            }
            w.asked = false;
            w.sent.clear();
        }
        w.auth = auth.clone();
        let now = step(&auth, w.way, w.again);
        let fresh = now != w.step;
        if fresh {
            w.step = now;
            w.nth += 1;
        }
        let (error, busy) = {
            let m = self.core.model();
            (m.auth_error.clone(), m.auth_busy)
        };
        if self.welcome.called && !busy {
            self.welcome.called = false;
            // Another number leads to the same question for a code.
            if error.is_none() && self.welcome.again {
                self.welcome.again = false;
                self.form.clear();
                ui.ctx().request_repaint();
            }
        }
        let error = error.as_deref();
        // All of it gets smaller in a window that is too small for it.
        // In a narrow one it also keeps clear of the window's buttons.
        let free = if full.width() < 720.0 { full.with_min_y(full.top() + 46.0) } else { full };
        let k = (free.width() / 520.0).min(free.height() / 510.0).min(1.0);
        let t = motion::ease(ui.ctx(), egui::Id::unique(("welcome", self.welcome.nth)), true, 0.32, 0.0);
        let pen = |tall: f32| Pen { x: free.center().x, y: free.center().y - tall * k / 2.0 + 6.0 * (1.0 - t), k };
        ui.scope_builder(egui::UiBuilder::new().max_rect(full).id_salt(self.welcome.nth), |ui| {
            ui.multiply_opacity(t);
            // A line to type in is as high as its words, or they would sit too low in a small window.
            ui.spacing_mut().interact_size.y = 0.0;
            match now {
                Step::Wait => {
                    let t = motion::travel(ui.ctx(), egui::Id::unique(("welcome waits", self.welcome.nth)), true, 1.2, 0.0);
                    let t = motion::both((t - 0.5) * 2.0);
                    if t > 0.0 {
                        egui::Spinner::new().size(40.0).color(Color32::WHITE.gamma_multiply(t)).paint_at(ui, Rect::from_center_size(full.center(), Vec2::splat(40.0)));
                    }
                }
                Step::Start => self.start(ui, full, pen(0.0)),
                Step::Scan => self.scan(ui, pen(452.0), &auth, error, busy),
                Step::Phone => self.phone(ui, pen(452.0), fresh, error, busy),
                Step::Code => {
                    if let Auth::Code(how, digits) = &auth {
                        self.code(ui, pen(452.0), fresh, how, *digits, error, busy);
                    }
                }
                Step::Password => {
                    if let Auth::Password(hint) = &auth {
                        self.password(ui, pen(452.0), fresh, hint, error, busy);
                    }
                }
                Step::Trouble => self.trouble(ui, pen(240.0), &auth),
                Step::Chats => {
                    self.look_around(ui.ctx());
                    let list = in_sight((free.height() / k - 240.0 - FIND - 24.0).min((4.0 + PEEK) * ITEM));
                    self.which(ui, pen(240.0 + FIND + list), FIND + list);
                }
            }
        });
    }

    /// Posters in leaning columns, nearly as dark behind the words as at the edges.
    fn wall(&mut self, ui: &Ui) {
        let full = ui.max_rect();
        let p = ui.painter();
        p.rect_filled(full, 0.0, Color32::BLACK);
        let web = self.core.store.get().settings.artwork;
        let k = (full.width() / 1280.0).max(full.height() / 800.0);
        let turn = egui::emath::Rot2::from_angle(TILT);
        let seen = full.expand(POSTER.length() * k / 2.0);
        let round = CornerRadius::same((8.0 * k).min(60.0) as u8);
        for c in 0..COLUMNS {
            for row in 0..ROWS {
                let from = vec2(c as f32 * (POSTER.x + GAP) - 950.0, row as f32 * (POSTER.y + GAP) - 750.0 - SHIFT[c % 8]);
                let at = full.center() + turn * (from + POSTER / 2.0) * k;
                if !seen.contains(at) {
                    continue;
                }
                let n = poster(c, row);
                let tile = |fill| RectShape::filled(Rect::from_center_size(at, POSTER * k), round, fill).with_round_to_pixels(false).with_angle(TILT);
                let here = if web { self.images.web(POSTERS[n], "w342") } else { None };
                let t = parts::come(ui, egui::Id::unique(("wall", n)), here.is_some());
                if t < 1.0 {
                    p.add(tile(Color32::from_gray(12).gamma_multiply(1.0 - t)));
                }
                if let Some((pic, _)) = here {
                    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    p.add(tile(Color32::from_gray(77).gamma_multiply(t)).with_texture(pic.id(), whole));
                }
            }
        }
        // A little darker in the middle.
        let dark = Color32::from_black_alpha(158);
        let mut m = egui::Mesh::default();
        m.colored_vertex(full.center(), dark);
        const ROUND: u32 = 64;
        for i in 0..ROUND {
            let (sin, cos) = (i as f32 / ROUND as f32 * std::f32::consts::TAU).sin_cos();
            let out = vec2(cos * full.width() * 0.62, sin * full.height() * 0.8);
            m.colored_vertex(full.center() + out * 0.34, dark);
            m.colored_vertex(full.center() + out, Color32::TRANSPARENT);
            let (a, b) = (1 + i * 2, 1 + (i + 1) % ROUND * 2);
            m.add_triangle(0, a, b);
            m.add_triangle(a, a + 1, b);
            m.add_triangle(b, a + 1, b + 1);
        }
        p.add(m);
    }

    fn start(&mut self, ui: &mut Ui, full: Rect, mut at: Pen) {
        let size = (full.width() / at.k * 0.056).clamp(44.0, 68.0);
        let g = title(ui, "Your Telegram videos,\nready to watch", size * at.k, -0.045);
        at.y -= (g.size().y + (34.0 + 48.0) * at.k) / 2.0;
        ui.painter().galley(pos2(at.x, at.y), g.clone(), Color32::WHITE);
        at.y += g.size().y;
        at += 34.0;
        let (a, b) = ("Sign in with QR code", "Use phone number");
        let (wa, wb) = (pill_width(ui, a, 26.0) + 30.0, pill_width(ui, b, 22.0));
        let row = at.row(wa + 10.0 + wb, 48.0);
        let (ra, rb) = row.split_left_right_at_x(row.left() + wa * at.k);
        if pill(ui, ra, a, true, Some(at.k)) {
            self.to(Way::Scan);
        }
        if dim(ui, rb.with_min_x(rb.left() + 10.0 * at.k), b) {
            self.to(Way::Phone);
        }
    }

    fn to(&mut self, way: Way) {
        self.form.clear();
        self.welcome.way = way;
        self.welcome.asked = false;
        self.core.model().auth_error = None;
    }

    fn scan(&mut self, ui: &mut Ui, mut at: Pen, auth: &Auth, error: Option<&str>, busy: bool) {
        let w = &mut self.welcome;
        let link = if let Auth::Qr(l) = auth { Some(l) } else { None };
        if link.is_none() && !w.asked && !busy {
            w.asked = true;
            self.core.sign_in(json!({"@type": "requestQrCodeAuthentication", "other_user_ids": []}));
        }
        head(ui, &mut at, "Scan with Telegram");
        note(ui, &mut at, "Settings  ›  Devices  ›  Link Desktop Device", SOFT);
        at += 18.0;
        let r = at.row(260.0, 260.0);
        let t = parts::come(ui, egui::Id::unique(("welcome qr", w.nth)), link.is_some());
        ui.painter().rect_filled(r, 28.0 * at.k, parts::mix(FILL, Color32::WHITE, t));
        if let Some(link) = link {
            let scale = ui.ctx().pixels_per_point();
            let wide = ((r.width() - 40.0 * at.k) * scale) as usize;
            if w.code.as_ref().is_none_or(|c| c.0 != *link || c.1 != wide) {
                w.code = qr(ui.ctx(), link, wide).map(|t| (link.clone(), wide, t));
            }
            if let Some((_, _, pic)) = &w.code {
                let size = pic.resolution_vec2() / scale;
                let corner = ((r.center() - size / 2.0).to_vec2() * scale).round() / scale;
                egui::Image::new(pic).tint(Color32::WHITE.gamma_multiply(t)).paint_at(ui, Rect::from_min_size(corner.to_pos2(), size));
            }
        } else if let Some(e) = error {
            let g = ui.painter().layout(e.into(), theme::body(15.0 * at.k), theme::BAD, r.width() - 40.0 * at.k);
            ui.painter().galley(r.center() - g.size() / 2.0, g, theme::BAD);
        } else {
            egui::Spinner::new().size(30.0).color(SOFT).paint_at(ui, Rect::from_center_size(r.center(), Vec2::splat(30.0)));
        }
        at += 260.0 + 18.0;
        if error.is_some() && link.is_none() && quiet(ui, &mut at, "Try again") {
            self.to(Way::Scan);
        }
        if quiet(ui, &mut at, "Use phone number") {
            self.to(Way::Phone);
        }
    }

    fn phone(&mut self, ui: &mut Ui, mut at: Pen, fresh: bool, error: Option<&str>, busy: bool) {
        head(ui, &mut at, "Your phone number");
        note(ui, &mut at, "With + and the country code", SOFT);
        at += 18.0;
        let on = self.form.chars().any(|c| c.is_ascii_digit());
        if typed(ui, &mut at, &mut self.form, "+00 00000 00000", false, fresh, on, busy) {
            self.welcome.called = true;
            self.core.sign_in(json!({"@type": "setAuthenticationPhoneNumber", "phone_number": self.form.trim(), "settings": null}));
        }
        wrong(ui, &mut at, error);
        if quiet(ui, &mut at, "Scan a QR code") {
            self.to(Way::Scan);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn code(&mut self, ui: &mut Ui, mut at: Pen, fresh: bool, how: &str, digits: usize, error: Option<&str>, busy: bool) {
        head(ui, &mut at, "Enter the code");
        note(ui, &mut at, how, SOFT);
        at += 18.0;
        if error.is_some() && !self.welcome.sent.is_empty() {
            self.welcome.sent.clear();
            self.form.clear();
        }
        let send = if digits == 0 {
            let on = !self.form.trim().is_empty();
            typed(ui, &mut at, &mut self.form, "Code", false, fresh, on, busy)
        } else {
            boxes(ui, &mut at, &mut self.form, digits, fresh);
            // It goes off by itself, once.
            !busy && self.form.len() == digits && self.form != self.welcome.sent
        };
        if send {
            self.welcome.sent = self.form.trim().into();
            self.core.sign_in(json!({"@type": "checkAuthenticationCode", "code": self.welcome.sent}));
        }
        wrong(ui, &mut at, error);
        if quiet(ui, &mut at, "Change number") {
            self.to(Way::Phone);
            self.welcome.again = true;
        }
    }

    fn password(&mut self, ui: &mut Ui, mut at: Pen, fresh: bool, hint: &str, error: Option<&str>, busy: bool) {
        head(ui, &mut at, "Your Telegram password");
        let hint: String = hint.chars().filter(|c| !c.is_control()).take(60).collect();
        note(ui, &mut at, &if hint.is_empty() { "This account has one".into() } else { format!("Hint: {hint}") }, SOFT);
        at += 18.0;
        let on = !self.form.is_empty();
        if typed(ui, &mut at, &mut self.form, "Password", true, fresh, on, busy) {
            let p = std::mem::take(&mut self.form);
            self.core.sign_in(json!({"@type": "checkAuthenticationPassword", "password": p}));
        }
        wrong(ui, &mut at, error);
        if quiet(ui, &mut at, "Start over") {
            self.to(Way::Open);
            self.welcome.again = true;
        }
    }

    fn trouble(&mut self, ui: &mut Ui, mut at: Pen, auth: &Auth) {
        let (name, text, button) = match auth {
            Auth::Busy => ("TMPlayer is already open", "Close the other one, and this one goes on by itself", ""),
            Auth::Failed(e) => ("Telegram could not start", e.as_str(), "Try again"),
            _ => ("Signed out", "Sign in again to see your videos", "Sign in"),
        };
        head(ui, &mut at, name);
        note(ui, &mut at, text, SOFT);
        at += 24.0;
        if button.is_empty() {
            let every = Duration::from_secs(2);
            if self.asked.1.elapsed() > every {
                self.asked.1 = Instant::now();
                self.core.connect();
            }
            ui.ctx().request_repaint_after(every);
        } else if pill(ui, at.row(210.0, 48.0), button, true, None) {
            self.core.connect();
        }
    }

    /// Takes in the chats, and the videos that are the library's in a moment.
    fn look_around(&mut self, ctx: &egui::Context) {
        let settled = self.welcome.since.is_some_and(|s| s.elapsed() > SETTLE);
        if let Some(wait) = self.welcome.looked.and_then(|l| LOOK.checked_sub(l.elapsed())) {
            ctx.request_repaint_after(wait);
            return;
        }
        self.welcome.looked = Some(Instant::now());
        self.latest();
        let (mut all, _) = self.chats_with_videos(&Sources::default());
        // One's own chat is where most put what they want to watch.
        all.sort_by_key(|c| c.id != crate::shelf::saved());
        let w = &mut self.welcome;
        if w.since.is_none() && !all.is_empty() {
            w.since = Some(Instant::now());
        }
        w.chats = if w.some || settled { in_place(&w.chats, all) } else { all };
    }

    /// All chats, or some of them. The title, the switch and the button stay where they are, and only
    /// what is between them changes.
    fn which(&mut self, ui: &mut Ui, mut at: Pen, tall: f32) {
        head(ui, &mut at, "Where are your videos?");
        at += 22.0;
        if let Some(some) = switch(ui, &mut at, ["All chats", "Specific chats"], self.welcome.some) {
            self.welcome.some = some;
            self.chat_filter.clear();
        }
        at += 24.0;
        let area = at.row(460.0, tall);
        let t = motion::both(motion::travel(ui.ctx(), egui::Id::unique("welcome some"), self.welcome.some, 0.28, 0.24));
        if t < 1.0 {
            ui.scope(|ui| {
                ui.multiply_opacity(1.0 - t);
                self.every(ui, area, at.k * (1.0 - 0.06 * t));
            });
        }
        if t > 0.0 {
            ui.scope(|ui| {
                ui.multiply_opacity(t);
                self.pick_some(ui, area.translate(vec2(0.0, 18.0 * at.k * (1.0 - t))), at.k);
            });
        }
        at += tall + 22.0;
        let n = self.welcome.picked.len();
        let (text, on) = match (self.welcome.some, n) {
            (false, _) => ("Start watching".to_string(), true),
            (_, 0) => ("Pick a chat".into(), false),
            (_, 1) => ("Start with 1 chat".into(), true),
            _ => (format!("Start with {n} chats"), true),
        };
        if pill(ui, at.row(210.0, 48.0), &text, on, None) {
            let chats = std::mem::take(&mut self.welcome.picked);
            self.begin_with(if self.welcome.some { Sources { only: true, chats } } else { Sources::default() });
        }
    }

    /// A few of the chats side by side, for all of them.
    fn every(&mut self, ui: &mut Ui, area: Rect, k: f32) {
        let some: Vec<Chat> = self.welcome.chats.iter().take(7).cloned().collect();
        let (size, apart) = (72.0 * k, 54.0 * k);
        // Until they are there, their places are.
        let n = if some.is_empty() { 7 } else { some.len() };
        let middle = area.center().y - 22.0 * k;
        for i in 0..n {
            let at = pos2(area.center().x + (i as f32 - (n - 1) as f32 / 2.0) * apart, middle);
            ui.painter().circle_filled(at, size / 2.0 + 4.0 * k, Color32::BLACK);
            match some.get(i) {
                // The next one covers the side of it, and would cut a second letter.
                Some(c) => self.face_with(ui, Rect::from_center_size(at, Vec2::splat(size)), c, 1),
                None => {
                    ui.painter().circle_filled(at, size / 2.0, FILL);
                }
            }
        }
        let text = if some.is_empty() { "Your chats are on their way" } else { "Everything you have" };
        ui.painter().text(pos2(area.center().x, middle + size / 2.0 + 20.0 * k), Align2::CENTER_TOP, text, theme::body(16.0 * k), SOFT);
    }

    /// The chats to tick.
    fn pick_some(&mut self, ui: &mut Ui, r: Rect, k: f32) {
        let round = 30.0 * k;
        plate(ui, r, round);
        let p = ui.painter().clone();
        let (find, rest) = r.split_top_bottom_at_y(r.top() + FIND * k);
        p.text(pos2(find.left() + 31.0 * k, find.center().y), Align2::CENTER_CENTER, icon::SEARCH, theme::icons(15.0 * k), SOFT);
        let line = Rect::from_min_max(pos2(find.left() + 50.0 * k, find.top()), pos2(find.right() - 24.0 * k, find.bottom()));
        ui.put(line, edit(&mut self.chat_filter, "Search", theme::body(16.0 * k), line.width()));
        p.hline(r.left() + 8.0 * k..=r.right() - 8.0 * k, find.bottom(), Stroke::new(1.0, Color32::from_white_alpha(15)));

        let want = self.chat_filter.trim().to_lowercase();
        let list: Vec<Chat> = self.welcome.chats.iter().filter(|c| want.is_empty() || c.title.to_lowercase().contains(&want)).cloned().collect();
        if list.is_empty() {
            let text = if self.welcome.chats.is_empty() { "Your chats are on their way" } else { "No chat with that name" };
            p.text(rest.center(), Align2::CENTER_CENTER, text, theme::body(15.0 * k), SOFT);
            return;
        }
        let tall = ITEM * k;
        // As far in as the round corners of the plate need.
        let inner = Rect::from_min_max(pos2(rest.left() + 9.0 * k, rest.top() + 1.0), pos2(rest.right() - 9.0 * k, rest.bottom() - 1.0));
        let goes_on = list.len() as f32 * tall + 8.0 * k > inner.height();
        let bar = Rect::from_min_max(pos2(r.right() - 11.0 * k, rest.top() + 10.0 * k), pos2(r.right() - 5.0 * k, r.bottom() - round));
        let (above, below) = ui
            .scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                // Always in sight, so that it is seen that there is more.
                ui.spacing_mut().scroll = egui::style::ScrollStyle {
                    bar_width: 6.0 * k,
                    floating_width: 4.0 * k,
                    floating_allocated_width: 0.0,
                    bar_inner_margin: 0.0,
                    bar_outer_margin: 0.0,
                    handle_min_length: 36.0 * k,
                    foreground_color: true,
                    dormant_background_opacity: 0.0,
                    active_background_opacity: 0.0,
                    interact_background_opacity: 0.0,
                    dormant_handle_opacity: 0.34,
                    active_handle_opacity: 0.5,
                    interact_handle_opacity: 0.8,
                    fade: egui::style::ScrollFadeStyle { strength: 0.0, ..Default::default() },
                    ..egui::style::ScrollStyle::thin()
                };
                let v = &mut ui.visuals_mut().widgets;
                for w in [&mut v.inactive, &mut v.hovered, &mut v.active] {
                    (w.fg_stroke.color, w.corner_radius) = (Color32::WHITE, CornerRadius::same(3));
                }
                let o = egui::ScrollArea::vertical().id_salt(("welcome chats", &want)).auto_shrink(false).scroll_bar_rect(bar).show_viewport(ui, |ui, view| {
                    let origin = ui.max_rect().min;
                    ui.set_height(list.len() as f32 * tall + 8.0 * k);
                    let (from, to) = ((view.top() / tall).floor().max(0.0) as usize, (view.bottom() / tall).ceil().max(0.0) as usize);
                    let wide = inner.width() - if goes_on { 8.0 * k } else { 0.0 };
                    for (i, c) in list.iter().enumerate().take(to + 1).skip(from.saturating_sub(1)) {
                        self.choice(ui, Rect::from_min_size(origin + vec2(0.0, 4.0 * k + i as f32 * tall), vec2(wide, tall)), c, k);
                    }
                });
                (o.state.clamped_offset().y, o.content_size.y - o.inner_rect.height() - o.state.clamped_offset().y)
            })
            .inner;
        // What goes on beyond the edges fades into them.
        let high = 26.0 * k;
        let edge = |left: f32| (left / high).clamp(0.0, 1.0);
        let side = inner.with_max_x(inner.right() - 8.0 * k);
        if edge(above) > 0.0 {
            parts::fade(&p, side.with_max_y(side.top() + high), FILL.gamma_multiply(0.9 * edge(above)), Align2::CENTER_TOP);
        }
        if edge(below) > 0.0 {
            parts::fade(&p, side.with_min_y(side.bottom() - high), FILL.gamma_multiply(0.9 * edge(below)), Align2::CENTER_BOTTOM);
        }
    }

    fn choice(&mut self, ui: &mut Ui, r: Rect, c: &Chat, k: f32) {
        let resp = ui.interact(r, ui.scope_id().with(("choice", c.id)), Sense::click());
        if resp.clicked() && !self.welcome.picked.remove(&c.id) {
            self.welcome.picked.insert(c.id);
        }
        let on = self.welcome.picked.contains(&c.id);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, &c.title));
        let t = lift(ui, &resp, self.keys);
        ui.painter().rect_filled(r, 18.0 * k, Color32::from_white_alpha((20.0 * t) as u8));
        self.face(ui, Rect::from_center_size(pos2(r.left() + 29.0 * k, r.center().y), Vec2::splat(42.0 * k)), c);
        let there = motion::ease(ui.ctx(), resp.id.with("in"), on, 0.18, 0.12);
        let p = ui.painter();
        let ink = parts::mix(SOFT, Color32::WHITE, there.max(t));
        let x = r.left() + 64.0 * k;
        let g = words(p, &c.title, theme::body(16.0 * k), ink, r.right() - 50.0 * k - x, 1);
        p.galley(pos2(x, r.center().y - g.size().y / 2.0), g, ink);
        let mark = pos2(r.right() - 24.0 * k, r.center().y);
        p.circle_stroke(mark, 11.25 * k, Stroke::new(1.5 * k, Color32::from_white_alpha(61).gamma_multiply(1.0 - there)));
        if there > 0.0 {
            p.circle_filled(mark, 12.0 * k * there, Color32::WHITE);
            motion::mark(p, mark, icon::CHECK, theme::icons(11.5 * k), Color32::BLACK.gamma_multiply(there), there);
        }
        if self.came == Some(resp.id) {
            ui.scroll_to_rect(r.expand2(vec2(0.0, 34.0 * k)), None);
        }
    }

    fn begin_with(&mut self, chats: Sources) {
        self.core.store.edit(|d| {
            d.settings.chats = chats;
            d.settings.choose = false;
        });
        self.chat_filter.clear();
        self.pages = vec![Page::Home];
        self.welcome = State::default();
        self.sources_changed();
    }
}

/// What things lie on, with an edge that is hardly there.
fn plate(ui: &Ui, r: Rect, round: f32) {
    ui.painter().rect(r, round, FILL, Stroke::new(1.0, Color32::from_white_alpha(11)), egui::StrokeKind::Inside);
}

/// Words in the middle, drawn closer together by a part of their size.
fn title(ui: &Ui, text: &str, size: f32, closer: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob { halign: egui::Align::Center, ..Default::default() };
    let format = egui::TextFormat { extra_letter_spacing: size * closer, line_height: Some(size * 1.08), ..egui::TextFormat::simple(theme::body(size), Color32::WHITE) };
    job.append(text, 0.0, format);
    ui.painter().layout_job(job)
}

fn head(ui: &Ui, at: &mut Pen, text: &str) {
    ui.painter().galley(pos2(at.x, at.y), title(ui, text, 40.0 * at.k, -0.035), Color32::WHITE);
    *at += 44.0;
}

fn note(ui: &Ui, at: &mut Pen, text: &str, ink: Color32) {
    *at += 12.0;
    let mut job = egui::text::LayoutJob::simple(text.into(), theme::body(16.0 * at.k), ink, 440.0 * at.k);
    job.halign = egui::Align::Center;
    job.wrap.max_rows = 4;
    let g = ui.painter().layout_job(job);
    let h = g.size().y;
    ui.painter().galley(pos2(at.x, at.y), g, ink);
    at.y += h;
}

/// What went wrong has its place, so that nothing moves for it.
fn wrong(ui: &Ui, at: &mut Pen, text: Option<&str>) {
    let top = at.y;
    if let Some(t) = text {
        note(ui, at, t, theme::BAD);
    }
    at.y = (at.y + 6.0 * at.k).max(top + 40.0 * at.k);
}

fn pill_width(ui: &Ui, text: &str, side: f32) -> f32 {
    ui.painter().layout_no_wrap(text.into(), theme::strong(15.5), Color32::WHITE).size().x + side * 2.0
}

/// The button for what comes next. With `code` it has the sign of a QR code, of this size.
fn pill(ui: &mut Ui, r: Rect, text: &str, on: bool, code: Option<f32>) -> bool {
    let resp = ui.interact(r, ui.scope_id().with(("pill", r.top() as i32 / 8, code.is_some())), if on { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, on, text));
    let t = if on { lift(ui, &resp, parts::keys(ui)) } else { 0.0 };
    let there = motion::both(ui.ctx().animate_bool_with_time(resp.id.with("on"), on, 0.18));
    let k = r.height() / 48.0;
    if there < 1.0 {
        plate(ui, r, r.height() / 2.0);
    }
    ui.painter().rect_filled(r, r.height() / 2.0, parts::mix(Color32::WHITE, Color32::from_gray(226), t).gamma_multiply(there));
    parts::halo(ui, &resp, r, r.height() / 2.0);
    let ink = parts::mix(FAINT, Color32::BLACK, there);
    let g = ui.painter().layout_no_wrap(text.into(), theme::strong(15.5 * k), ink);
    let mut x = r.center().x - g.size().x / 2.0;
    if let Some(k) = code {
        x += 15.0 * k;
        let corner = pos2(x - 30.0 * k, r.center().y - 10.0 * k);
        let part = |a: f32, b: f32, c: f32, d: f32| Rect::from_min_max(corner + vec2(a, b) * k, corner + vec2(c, d) * k);
        for (a, b) in [(3.0, 3.0), (11.5, 3.0), (3.0, 11.5)] {
            ui.painter().rect_stroke(part(a, b, a + 5.5, b + 5.5), 1.3 * k, Stroke::new(1.6 * k, ink), egui::StrokeKind::Middle);
        }
        for (a, b) in [(11.0, 11.0), (15.2, 11.0), (13.1, 13.1), (11.0, 15.2), (15.2, 15.2)] {
            ui.painter().rect_filled(part(a, b, a + 2.1, b + 2.1), 0.4 * k, ink);
        }
    }
    ui.painter().galley(pos2(x, r.center().y - g.size().y / 2.0), g, ink);
    resp.clicked()
}

/// The button for the other way.
fn dim(ui: &mut Ui, r: Rect, text: &str) -> bool {
    let resp = ui.interact(r, ui.scope_id().with("dim"), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    let t = lift(ui, &resp, parts::keys(ui));
    plate(ui, r, r.height() / 2.0);
    ui.painter().rect_filled(r, r.height() / 2.0, Color32::from_white_alpha((15.0 * t) as u8));
    parts::halo(ui, &resp, r, r.height() / 2.0);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, theme::body(15.0 * r.height() / 48.0), Color32::WHITE);
    resp.clicked()
}

/// The other way, in words only.
fn quiet(ui: &mut Ui, at: &mut Pen, text: &str) -> bool {
    let g = ui.painter().layout_no_wrap(text.into(), theme::body(15.0 * at.k), Color32::PLACEHOLDER);
    let r = at.row(g.size().x / at.k + 32.0, 40.0);
    let resp = ui.interact(r, ui.scope_id().with(("quiet", text)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    let t = lift(ui, &resp, parts::keys(ui));
    ui.painter().rect_filled(r, r.height() / 2.0, Color32::from_white_alpha((26.0 * t) as u8));
    parts::halo(ui, &resp, r, r.height() / 2.0);
    ui.painter().galley(r.center() - g.size() / 2.0, g, parts::mix(SOFT, Color32::WHITE, t));
    *at += 40.0;
    resp.clicked()
}

/// One of two, with the white that lies under it sliding over. Returns the other one when it is wanted.
fn switch(ui: &mut Ui, at: &mut Pen, names: [&str; 2], second: bool) -> Option<bool> {
    let k = at.k;
    let font = theme::body(16.5 * k);
    let wide = names.iter().map(|n| ui.painter().layout_no_wrap((*n).into(), font.clone(), SOFT).size().x / k + 56.0).fold(0.0, f32::max);
    let all = at.row(wide * 2.0 + 8.0, 52.0);
    *at += 52.0;
    plate(ui, all, all.height() / 2.0);
    let t = motion::both(motion::travel(ui.ctx(), egui::Id::unique("welcome switch"), second, 0.26, 0.26));
    let half = |n: f32| Rect::from_min_size(all.min + vec2(4.0 + n * wide, 4.0) * k, vec2(wide, 44.0) * k);
    ui.painter().rect_filled(half(t), 22.0 * k, Color32::WHITE);
    let mut picked = None;
    for (i, name) in names.into_iter().enumerate() {
        let r = half(i as f32);
        let on = (i == 1) == second;
        let resp = ui.interact(r, ui.scope_id().with(("switch", i)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, name));
        let up = lift(ui, &resp, parts::keys(ui));
        parts::halo(ui, &resp, r, 22.0 * k);
        let under = if i == 1 { t } else { 1.0 - t };
        let ink = parts::mix(parts::mix(SOFT, Color32::WHITE, up), Color32::BLACK, under);
        ui.painter().text(r.center(), Align2::CENTER_CENTER, name, font.clone(), ink);
        if resp.clicked() && !on {
            picked = Some(i == 1);
        }
    }
    picked
}

fn edit<'a>(text: &'a mut String, hint: &str, font: egui::FontId, wide: f32) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text)
        .hint_text(RichText::new(hint).font(font.clone()).color(FAINT))
        .char_limit(256)
        .frame(egui::Frame::NONE)
        .font(font)
        .align(Align2::LEFT_CENTER)
        .desired_width(wide)
}

/// A line to type in, with a round button at its end. Returns whether what is in it is to be sent.
#[allow(clippy::too_many_arguments)]
fn typed(ui: &mut Ui, at: &mut Pen, text: &mut String, hint: &str, secret: bool, fresh: bool, on: bool, busy: bool) -> bool {
    let k = at.k;
    let r = at.row(360.0, 60.0);
    *at += 60.0;
    plate(ui, r, r.height() / 2.0);
    let line = Rect::from_min_max(pos2(r.left() + 26.0 * k, r.top()), pos2(r.right() - 66.0 * k, r.bottom()));
    let resp = ui.put(line, edit(text, hint, theme::body(19.0 * k), line.width()).password(secret));
    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if fresh || enter {
        resp.request_focus();
    }
    let t = ui.ctx().animate_bool_with_time(resp.id.with("typing"), resp.has_focus(), 0.2);
    ui.painter().rect_stroke(r, r.height() / 2.0, Stroke::new(1.5, Color32::from_white_alpha(77).gamma_multiply(t)), egui::StrokeKind::Inside);

    let middle = pos2(r.right() - 30.0 * k, r.center().y);
    let button = ui.interact(Rect::from_center_size(middle, Vec2::splat(48.0 * k)), ui.scope_id().with("send"), if on && !busy { Sense::click() } else { Sense::hover() });
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, on && !busy, "Next"));
    let there = ui.ctx().animate_bool_with_time(button.id.with("on"), on || busy, 0.18);
    let up = lift(ui, &button, parts::keys(ui));
    let p = ui.painter().clone();
    p.circle_filled(middle, 24.0 * k, parts::mix(Color32::from_gray(44), parts::mix(Color32::WHITE, Color32::from_gray(226), up), there));
    parts::halo(ui, &button, button.rect, 24.0 * k);
    if busy {
        egui::Spinner::new().size(20.0 * k).color(Color32::BLACK).paint_at(ui, Rect::from_center_size(middle, Vec2::splat(20.0 * k)));
    } else {
        let pen = Stroke::new(1.8 * k, parts::mix(FAINT, Color32::BLACK, there));
        p.line_segment([middle - vec2(6.0 * k, 0.0), middle + vec2(6.0 * k, 0.0)], pen);
        p.line([(1.0, -5.0), (6.0, 0.0), (1.0, 5.0)].map(|(x, y)| middle + vec2(x, y) * k).to_vec(), pen);
    }
    on && !busy && (enter || button.clicked())
}

/// A box for each digit, over one line that is typed or pasted into.
fn boxes(ui: &mut Ui, at: &mut Pen, text: &mut String, n: usize, fresh: bool) {
    let k = at.k;
    let wide = (480.0 / n as f32 - 10.0).min(58.0);
    let r = at.row((wide + 10.0) * n as f32 - 10.0, 68.0);
    *at += 68.0;
    let resp = ui
        .scope(|ui| {
            let v = ui.visuals_mut();
            v.text_cursor.stroke = Stroke::NONE;
            v.selection.bg_fill = Color32::TRANSPARENT;
            v.selection.stroke = Stroke::NONE;
            ui.put(r, edit(text, "", theme::body(18.0), r.width()).text_color(Color32::TRANSPARENT))
        })
        .inner;
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Code"));
    *text = digits(text, n);
    if fresh {
        resp.request_focus();
    }
    let p = ui.painter();
    let place = |i: f32| Rect::from_min_size(r.min + vec2(i * (wide + 10.0) * k, 0.0), vec2(wide, 68.0) * k);
    for i in 0..n {
        let b = place(i as f32);
        plate(ui, b, 20.0 * k);
        if let Some(d) = text.get(i..i + 1) {
            p.text(b.center(), Align2::CENTER_CENTER, d, theme::body(27.0 * k), Color32::WHITE);
        }
    }
    if resp.has_focus() {
        let next = text.len().min(n - 1) as f32;
        let next = if motion::calm() { next } else { ui.ctx().animate_value_with_time(resp.id.with("next"), next, 0.12) };
        p.rect_stroke(place(next), 20.0 * k, Stroke::new(1.5, Color32::from_white_alpha(128)), egui::StrokeKind::Inside);
    }
}

/// The first `n` digits of what was typed or pasted.
fn digits(text: &str, n: usize) -> String {
    text.chars().filter(char::is_ascii_digit).take(n).collect()
}
/// The code in round dots, about `wide` pixels across. Each dot has a whole number of them.
fn qr(ctx: &egui::Context, text: &str, wide: usize) -> Option<egui::TextureHandle> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let n = code.width();
    let dark: Vec<bool> = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
    let cell = (wide / n).clamp(2, 40);
    let side = n * cell;
    let dots = (0..side * side).map(|i| Color32::from_gray(255 - (ink(&dark, n, cell, i % side, i / side) * 243.0) as u8)).collect();
    Some(ctx.load_texture("qr", egui::ColorImage::new([side, side], dots), egui::TextureOptions::LINEAR))
}

/// How much of a pixel of it is dark, from 0 to 1.
fn ink(dark: &[bool], n: usize, cell: usize, px: usize, py: usize) -> f32 {
    let at = vec2(px as f32 + 0.5, py as f32 + 0.5) / cell as f32;
    // How far it is outside of a round square in the middle of a corner.
    let square = |middle: Vec2, half: f32, round: f32| {
        let d = (at - middle).abs() - Vec2::splat(half - round);
        d.max(Vec2::ZERO).length() + d.x.max(d.y).min(0.0) - round
    };
    let cover = |d: f32| (0.5 - d * cell as f32).clamp(0.0, 1.0);
    let far = n as f32 - 3.5;
    for (x, y) in [(3.5, 3.5), (far, 3.5), (3.5, far)] {
        let middle = vec2(x, y);
        if (at - middle).abs().max_elem() < 3.5 {
            return (cover(square(middle, 3.5, 1.5)) - cover(square(middle, 2.5, 0.9))).max(cover(square(middle, 1.5, 0.7)));
        }
    }
    let (x, y) = (px / cell, py / cell);
    if dark[y * n + x] { cover((at - vec2(x as f32 + 0.5, y as f32 + 0.5)).length() - 0.46) } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_thing_is_asked_at_a_time() {
        assert_eq!(step(&Auth::Phone, Way::Open, false), Step::Start);
        assert_eq!(step(&Auth::Phone, Way::Scan, false), Step::Scan);
        assert_eq!(step(&Auth::Qr("tg://login".into()), Way::Phone, false), Step::Phone);
        let code = Auth::Code(String::new(), 5);
        assert_eq!(step(&code, Way::Phone, false), Step::Code);
        assert_eq!(step(&code, Way::Phone, true), Step::Phone);
        assert_eq!(step(&Auth::Password(String::new()), Way::Open, true), Step::Start);
        assert_eq!(step(&Auth::Password(String::new()), Way::Open, false), Step::Password);
        assert_eq!(step(&Auth::Ready, Way::Phone, true), Step::Chats);
    }

    #[test]
    fn the_wall_has_no_poster_beside_itself() {
        for c in 0..COLUMNS {
            for row in 0..ROWS {
                let n = poster(c, row);
                assert!((1..6).all(|d| poster(c, row + d) != n), "{c} {row}");
                assert!((1..4).all(|d| (0..ROWS).all(|r| poster(c + d, r) != n)), "{c} {row}");
            }
        }
        let all: BTreeSet<&str> = POSTERS.iter().copied().collect();
        assert_eq!(all.len(), POSTERS.len());
        assert!(all.iter().all(|p| p.ends_with(".jpg") && p[..p.len() - 4].bytes().all(|b| b.is_ascii_alphanumeric())));
    }

    #[test]
    fn the_list_always_ends_within_a_chat() {
        for room in [0.0, 90.0, 100.0, 149.0, 150.0, 210.0, 270.0, 300.0] {
            let h = in_sight(room);
            assert!((h / ITEM % 1.0 - PEEK).abs() < 1e-3);
            assert!(h <= room.max((1.0 + PEEK) * ITEM) + 1e-3);
        }
        assert!((in_sight((4.0 + PEEK) * ITEM) - (4.0 + PEEK) * ITEM).abs() < 1e-3);
    }

    #[test]
    fn the_code_can_still_be_read() {
        let code = qrcode::QrCode::new(b"tg://login?token=AQAAAbcdefghijklmnopqrstuvwxyz0123456789").unwrap();
        let (n, cell) = (code.width(), 7);
        let dark: Vec<bool> = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
        for (i, d) in dark.iter().enumerate() {
            // A phone looks at the middle of each.
            let seen = ink(&dark, n, cell, i % n * cell + cell / 2, i / n * cell + cell / 2);
            assert_eq!(seen > 0.5, *d, "{} {}", i % n, i / n);
        }
    }

    #[test]
    fn a_chat_stays_where_it_is_looked_at() {
        let chats = |ids: &[i64]| ids.iter().map(|&id| Chat { id, ..Default::default() }).collect::<Vec<_>>();
        let ids = |c: Vec<Chat>| c.iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(ids(in_place(&chats(&[3, 1, 2]), chats(&[9, 1, 2, 3, 4]))), [3, 1, 2, 9, 4]);
        assert_eq!(ids(in_place(&chats(&[3, 1, 2]), chats(&[2, 3]))), [3, 2]);
        assert_eq!(ids(in_place(&[], chats(&[5, 6]))), [5, 6]);
    }

    #[test]
    fn only_digits_go_in_the_boxes() {
        assert_eq!(digits("12 345", 5), "12345");
        assert_eq!(digits("Login code: 98765. Do not", 5), "98765");
        assert_eq!(digits("1234567", 5), "12345");
        assert_eq!(digits("\u{663}\u{0}abc", 5), "");
    }
}

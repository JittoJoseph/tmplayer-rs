//! Home: a stage with the newest titles, and rows of what to go on with and what came in.

use super::*;
use crate::rows::Row;

/// Something to go on with.
#[derive(Clone)]
struct Next {
    title: Option<Arc<Title>>,
    video: Arc<Video>,
    place: f32,
    at: u64,
}

#[derive(Default)]
struct Rows {
    go_on: Vec<Next>,
    recent: Vec<Arc<Title>>,
    more: Arc<Vec<Row>>,
    clips: Vec<Arc<Video>>,
}

pub struct State {
    pub stale: bool,
    made: Option<(Instant, usize)>,
    rows: Arc<Rows>,
    /// How many titles there were, and how many of them were known, when the rows were put
    /// together and when they were last looked at.
    arranged: (usize, usize),
    had: (usize, usize),
    now: String,
    last: String,
    since: Instant,
    /// The viewer chose one: it stays longer.
    held: bool,
}

impl Default for State {
    fn default() -> State {
        State { stale: true, made: None, rows: Default::default(), arranged: (0, 0), had: (0, 0), now: String::new(), last: String::new(), since: Instant::now(), held: false }
    }
}

const STAY: Duration = Duration::from_secs(9);
const CROSS: f32 = 0.7;
const ON_STAGE: usize = 7;

impl Screens {
    fn make_rows(&mut self, shelf: &Arc<Shelf>) -> Rows {
        let core = self.core.clone();
        // Left part way, and the episode after one seen to its end.
        let (left, done): (Vec<_>, Vec<_>) = {
            let d = core.store.get();
            let left = d.unfinished().into_iter().take(40).map(|w| (w.video.clone(), w.position, w.duration, w.updated)).collect();
            let mut done: Vec<_> = d.watch.values().filter(|w| w.finished && now().saturating_sub(w.updated) < 90 * 86_400).map(|w| (w.video.clone(), w.updated)).collect();
            done.sort_by_key(|d| std::cmp::Reverse(d.1));
            done.truncate(40);
            (left, done)
        };
        let mut go_on: Vec<Next> = vec![];
        for (video, position, duration, at) in left {
            let video = Arc::new(video);
            let title = self.title_of(&video);
            go_on.push(Next { title, video, place: (position / duration.max(1.0)) as f32, at });
        }
        for (video, at) in done {
            let Some(t) = self.title_of(&Arc::new(video)).filter(|t| t.show()) else { continue };
            let (item, place) = t.next(&core.store.get());
            let seen = core.store.get().seen(&item.video).is_some_and(|w| w.finished);
            if place == 0.0 && !seen && !t.finished(&core.store.get()) {
                go_on.push(Next { title: Some(t), video: item.video, place: 0.0, at });
            }
        }
        go_on.sort_by_key(|n| std::cmp::Reverse(n.at));
        let mut seen = std::collections::HashSet::new();
        go_on.retain(|n| seen.insert(n.title.as_ref().map_or_else(|| n.video.key(), |t| t.key.clone())));
        go_on.truncate(16);

        let all = self.entries();
        let have = (all.len(), all.iter().filter(|e| e.work.is_some()).count());
        // While many are still being looked up, the rows are not put together anew for each.
        let much = have.1.abs_diff(self.home.arranged.1) >= 40 || self.home.arranged.1 == 0;
        let more = if self.home.stale || have != self.home.arranged && (much || have == self.home.had) {
            self.home.arranged = have;
            Arc::new(rows::arrange(&all))
        } else {
            self.home.rows.more.clone()
        };
        self.home.had = have;
        Rows { go_on, recent: all.iter().take(40).map(|e| e.title.clone()).collect(), more, clips: shelf.clips.iter().take(30).cloned().collect() }
    }

    pub(super) fn home(&mut self, ui: &mut Ui, f: &mut Flow) {
        let shelf = self.latest();
        let stamp = Arc::as_ptr(&shelf) as usize;
        if self.home.stale || self.home.made.is_none_or(|(at, s)| s != stamp || at.elapsed() > Duration::from_secs(4)) {
            if self.home.stale {
                self.entries = None;
            }
            self.home.rows = Arc::new(self.make_rows(&shelf));
            self.home.made = Some((Instant::now(), stamp));
            self.home.stale = false;
        }
        let made = self.home.rows.clone();
        let loading = self.far == Far::Coming;
        let error = self.core.model().feed(&FeedKey::Everywhere(String::new())).and_then(|f| f.error.clone());

        self.stage(ui, f, &made.recent, loading);
        let w = self.poster_width(f);
        let (poster, wide) = (vec2(w, w * 1.5), vec2(w * 1.86, w * 1.86 * 9.0 / 16.0));
        if !made.go_on.is_empty() {
            self.heading_line(ui, f, "Continue watching", false);
            self.row(ui, f, "go on", made.go_on.len(), wide, 18.0, 0, |me, ui, i, r| me.next_card(ui, r, &made.go_on[i]));
            f.y += 30.0;
        }
        if made.recent.is_empty() && made.clips.is_empty() {
            if loading {
                self.heading_line(ui, f, "Recently added", false);
                self.row(ui, f, "waiting", 8, poster, 18.0, 0, |_, ui, _, r| {
                    hole(ui, Rect::from_min_size(r.min, vec2(r.width(), r.width() * 1.5)));
                    ui.interact(r, ui.scope_id().with("nothing"), Sense::hover())
                });
            } else {
                let text = error.unwrap_or_else(|| {
                    if self.core.store.get().settings.chats.all() {
                        "No videos in your chats yet. Anything sent to you, or saved in Saved Messages, shows up here.".into()
                    } else {
                        "No videos in the chats you chose. Settings, under Telegram, has the others.".into()
                    }
                });
                let g = words(ui.painter(), &text, theme::body(16.0), theme::SOFT, 520.0, 4);
                ui.painter().galley(f.at(f.gutter), g, theme::SOFT);
                f.y += 80.0;
            }
            return;
        }
        let section = |me: &mut Screens, ui: &mut Ui, f: &mut Flow, id: &str, name: &str, list: &[Arc<Title>], to: Option<(Page, Pick)>| {
            if list.is_empty() {
                return;
            }
            if me.heading_line(ui, f, name, to.is_some()) {
                let (page, pick) = to.expect("a link");
                me.pick = pick;
                me.go(page);
            }
            me.row(ui, f, id, list.len(), poster, 18.0, 0, |me, ui, i, r| me.poster(ui, r, &list[i], id));
            f.y += 30.0;
        };
        section(self, ui, f, "recent", "Recently added", &made.recent, Some((Page::Browse, Pick::default())));
        let mine = self.my_list();
        section(self, ui, f, "mine", "My List", &mine, Some((Page::List, self.pick.clone())));
        for r in made.more.iter() {
            section(self, ui, f, &r.id, &r.name, &r.titles, r.whole.then(|| (Page::Browse, Pick::of_row(&r.name))));
        }
        if !made.clips.is_empty() {
            self.heading_line(ui, f, "Other videos", false);
            self.row(ui, f, "clips", made.clips.len(), wide + vec2(0.0, 30.0), 18.0, 0, |me, ui, i, r| me.clip(ui, r, &made.clips[i], "home", &[]));
            f.y += 30.0;
        }
    }

    fn next_card(&mut self, ui: &mut Ui, r: Rect, n: &Next) -> Response {
        let id = ui.scope_id().with(("next", n.video.chat, n.video.message));
        let name = self.names.of(&n.video);
        let Some(t) = &n.title else {
            let video = self.core.fresh(&n.video);
            let resp = self.wide(ui, r, id, "", "w300", &video.thumb, Label { first: &name.title, second: "", over: Some(None) }, n.place, "");
            self.video_menu(&resp, &n.video, &[]);
            if resp.clicked() {
                self.play(&n.video, vec![]);
            }
            return resp;
        };
        let work = self.work(&t.name).here();
        let episode = if t.show() { self.episode(&name, work.as_deref()) } else { None };
        let (art, size) = match (&episode, &work) {
            (Some(e), _) if !e.still.is_empty() => (e.still.clone(), "w300"),
            (_, Some(w)) if !w.backdrop.is_empty() => (w.backdrop.clone(), "w780"),
            _ => (String::new(), "w780"),
        };
        let thumb = if art.is_empty() { self.core.fresh(&n.video).thumb.clone() } else { Picture::default() };
        let title = work.as_ref().map_or_else(|| t.name.title.clone(), |w| w.title.clone());
        let code = if t.show() { name.code() } else { String::new() };
        let details = work.as_ref().and_then(|w| self.meta.details(w).here());
        let resp = self.wide(ui, r, id, &art, size, &thumb, Label { first: &title, second: &code, over: Some(details.as_deref()) }, n.place, "");
        let go = t.clone();
        parts::context(&resp, |ui| {
            if parts::action(ui, icon::INFO, "Open its page", "") {
                self.go(Page::Title(go.key.clone()));
            }
            self.video_menu_lines(ui, &n.video, &[]);
        });
        if resp.clicked() {
            let item = t.items.iter().find(|i| i.video.same(&n.video)).cloned().unwrap_or_else(|| t.newest().clone());
            self.play(&n.video, t.queue(&item));
        }
        resp
    }

    /// The large picture at the top of Home, which goes from one title to the next by itself.
    fn stage(&mut self, ui: &mut Ui, f: &mut Flow, recent: &[Arc<Title>], loading: bool) {
        let tall = ui.clip_rect().height();
        let base = (tall * 0.78).clamp(400.0, 1100.0);
        let mut cast: Vec<(Arc<Title>, Arc<Work>)> = vec![];
        let mut waiting = loading && recent.is_empty();
        // What was seen to its end has had its turn.
        let fresh: Vec<&Arc<Title>> = {
            let d = self.core.store.get();
            recent.iter().filter(|t| !t.finished(&d)).take(14).collect()
        };
        for t in fresh {
            match self.work(&t.name) {
                Look::Here(w) if !w.backdrop.is_empty() => cast.push((t.clone(), w)),
                Look::Waiting => waiting = true,
                _ => {}
            }
            if cast.len() == ON_STAGE {
                break;
            }
        }
        if cast.is_empty() {
            // Nothing to show on it: the rows start right under the bar.
            f.y += if waiting { base } else { TOP + 34.0 };
            return;
        }
        let at = cast.iter().position(|(t, _)| t.key == self.home.now).unwrap_or(0);
        if self.home.now != cast[at].0.key {
            self.home.now = cast[at].0.key.clone();
            self.home.since = Instant::now();
        }
        let top = f.origin.y >= f.screen.top() - 40.0;
        let stay = if self.home.held { STAY * 2 } else { STAY };
        let passed = self.home.since.elapsed();
        if cast.len() > 1 && top {
            if passed > stay && !self.keys && ui.input(|i| i.focused) {
                self.show_on_stage(&cast[(at + 1) % cast.len()].0.key, false);
            } else {
                ui.ctx().request_repaint_after(stay.saturating_sub(passed).max(Duration::from_millis(50)));
            }
        }
        let t = (self.home.since.elapsed().as_secs_f32() / CROSS).min(1.0);
        let t = t * t * (3.0 - 2.0 * t);
        if t < 1.0 {
            ui.ctx().request_repaint();
        }
        let before = cast.iter().find(|(t, _)| t.key == self.home.last).map(|(_, w)| w.backdrop.clone()).unwrap_or_default();
        let (title, work) = cast[at].clone();
        self.scene(ui, f, &[(&before, if t < 1.0 { 1.0 } else { 0.0 }), (&work.backdrop, t)], base);
        // The next one is fetched before its turn.
        let after = cast[(at + 1) % cast.len()].1.backdrop.clone();
        self.backdrop(&after, f.width * ui.ctx().pixels_per_point());

        let details = self.meta.details(&work).here();
        let bottom = f.origin.y + base - 34.0;
        let x = f.origin.x + f.gutter;
        let width = (f.inner() * 0.52).clamp(300.0, 680.0);
        let (next, place) = title.next(&self.core.store.get());
        let text = play_words(&title, &next, place);
        let mut bx = x;
        let by = bottom - 48.0;
        let keys = self.keys;
        let r = parts::pill(ui, pos2(bx, by), icon::PLAY, &text, true, keys);
        if self.came == Some(r.id) {
            ui.scroll_to_rect(Rect::from_min_size(f.origin, vec2(10.0, 10.0)), None);
        }
        if r.clicked() {
            self.play_title(&title);
        }
        bx = r.rect.right() + 36.0;
        if disc(ui, pos2(bx, by + 24.0), 48.0, icon::INFO, "More about it", false, keys).clicked() {
            self.go(Page::Title(title.key.clone()));
        }
        bx += 60.0;
        let on = self.listed(&title);
        if disc(ui, pos2(bx, by + 24.0), 48.0, if on { icon::CHECK } else { icon::ADD }, if on { "Take off My List" } else { "Add to My List" }, false, keys).clicked() {
            self.list_or_not(&title);
        }
        let mut y = by - 22.0;
        let g = words(ui.painter(), &work.overview, theme::body(15.5), theme::SOFT.gamma_multiply(t), width, 2);
        y -= g.size().y;
        ui.painter().galley(pos2(x, y), g, theme::SOFT);
        y -= 34.0;
        let whole = ui.opacity();
        ui.set_opacity(whole * t);
        self.facts(ui, pos2(x, y), &title, Some(&work), details.as_deref(), false);
        ui.set_opacity(whole);
        y -= 20.0;
        self.sign(ui, pos2(x, y), &work.title, details.as_deref(), width, t);

        // One dot each. They stand still, so that an open window at rest draws nothing.
        let mut dx = f.origin.x + f.width - f.gutter;
        for i in (0..cast.len()).rev() {
            let on = motion::ease(ui.ctx(), ui.scope_id().with(("dot on", i)), i == at, 0.35, 0.35);
            let w = 7.0 + 15.0 * on;
            let r = Rect::from_min_size(pos2(dx - w, by + 20.5), vec2(w, 7.0));
            let resp = ui.interact(r.expand2(vec2(5.0, 12.0)), ui.scope_id().with(("dot", i)), Sense::CLICK);
            let up = lift(ui, &resp, false);
            ui.painter().rect_filled(r, 3.5, parts::mix(Color32::from_white_alpha(80 + (100.0 * up) as u8), theme::TEXT, on));
            if resp.clicked() {
                self.show_on_stage(&cast[i].0.key, true);
            }
            dx -= w + 9.0;
        }
        f.y += base;
    }

    fn show_on_stage(&mut self, key: &str, held: bool) {
        if self.home.now != key {
            self.home.last = std::mem::replace(&mut self.home.now, key.into());
            self.home.since = Instant::now();
            self.home.held = held;
        }
    }

    /// Wide pictures over each other at the top of a page, melting into it at the foot and on the
    /// side where the words are.
    pub(super) fn scene(&mut self, ui: &mut Ui, f: &Flow, art: &[(&str, f32)], base: f32) {
        let full = Rect::from_min_size(f.origin - vec2(0.0, f.rise), vec2(f.width, parts::whole(ui, (f.width * 9.0 / 16.0).min(base * 1.22).max(base))));
        if !full.intersects(f.screen) {
            return;
        }
        // Leaving slower than the page gives it depth.
        let gone = (f.screen.top() - f.origin.y).max(0.0);
        let pic = full.translate(vec2(0.0, gone * 0.35));
        let p = ui.painter().clone();
        let old = ui.clip_rect();
        ui.set_clip_rect(full.intersect(old));
        for (name, alpha) in art {
            if *alpha <= 0.0 {
                continue;
            }
            let have = self.backdrop(name, f.width * ui.ctx().pixels_per_point());
            if let Some((tex, tint)) = have {
                // A picture that arrives late comes in softly too.
                let t = ui.ctx().animate_bool_with_time(ui.scope_id().with(("art", *name)), true, 0.4);
                parts::cover(ui, pic, &tex, CornerRadius::ZERO, Color32::WHITE.gamma_multiply(alpha * t));
                self.tint = tint;
            } else {
                ui.ctx().animate_bool_with_time(ui.scope_id().with(("art", *name)), false, 0.0);
            }
        }
        ui.set_clip_rect(old);
        let side = Rect::from_min_size(full.min, vec2(full.width() * 0.72, full.height()));
        parts::fade(&p, side, f.ground.gamma_multiply(0.9), Align2::LEFT_CENTER);
        // Twice, so it is deep behind the words and gone soon after: a snow field has to carry them too.
        parts::fade(&p, Rect::from_min_size(full.min, vec2(full.width() * 0.62, full.height())), f.ground.gamma_multiply(0.5), Align2::LEFT_CENTER);
        let foot = Rect::from_min_max(pos2(full.left(), full.top() + full.height() * 0.38), full.max);
        parts::fade(&p, foot, f.ground, Align2::CENTER_BOTTOM);
        parts::fade(&p, Rect::from_min_size(full.min, vec2(full.width(), 130.0)), Color32::from_black_alpha(120), Align2::CENTER_TOP);
    }

    /// A title's own lettering when there is a picture of it, else its name, standing on `at`.
    /// Returns its height.
    pub(super) fn sign(&mut self, ui: &Ui, at: egui::Pos2, name: &str, d: Option<&crate::meta::Details>, width: f32, alpha: f32) -> f32 {
        if let Some(d) = d.filter(|d| !d.logo.is_empty()) {
            let Some((tex, _)) = self.images.web(&d.logo, "w500") else { return 0.0 };
            // The same area for every shape, so a long one is not tiny and a square one not huge.
            let most = vec2(width.min(440.0), 168.0);
            let h = (46_000.0 / d.logo_shape).sqrt().min(most.y).min(most.x / d.logo_shape);
            let size = vec2(h * d.logo_shape, h);
            egui::Image::new(&tex).tint(Color32::WHITE.gamma_multiply(alpha)).paint_at(ui, Rect::from_min_size(at - vec2(0.0, size.y), size));
            return size.y;
        }
        let size = (width * 0.085).clamp(30.0, 56.0);
        let g = words(ui.painter(), name, theme::display(size), theme::TEXT.gamma_multiply(alpha), width + 60.0, 2);
        let h = g.size().y;
        ui.painter().galley(at - vec2(0.0, h), g, theme::TEXT);
        h
    }

    /// Year, length and kind; with `all_of_it` also how good it is said to be,
    /// who it is for and how sharp it is.
    pub(super) fn facts(&mut self, ui: &Ui, at: egui::Pos2, t: &Title, w: Option<&Work>, d: Option<&crate::meta::Details>, all_of_it: bool) {
        let p = ui.painter();
        let mut x = at.x;
        if let Some(w) = w.filter(|w| all_of_it && w.rating > 0.0) {
            p.text(pos2(x + 7.0, at.y + 10.0), Align2::CENTER_CENTER, icon::STARRED, theme::icons(12.5), theme::NEW);
            x = p.text(pos2(x + 20.0, at.y + 10.0), Align2::LEFT_CENTER, format!("{:.1}", w.rating), theme::strong(14.5), theme::TEXT).right() + 16.0;
        }
        let mut all = vec![];
        if let Some(y) = w.and_then(|w| w.year).or(t.name.year) {
            all.push(y.to_string());
        }
        if t.show() {
            let e = t.episodes();
            let seasons = e.keys().map(|k| k.0).collect::<std::collections::BTreeSet<_>>().len();
            all.push(if seasons > 1 { format!("{seasons} seasons") } else if e.len() == 1 { "1 episode".into() } else { format!("{} episodes", e.len()) });
        } else if let Some(m) = d.map(|d| d.minutes).filter(|m| *m > 0) {
            all.push(parts::minutes(m));
        }
        if let Some(w) = w {
            all.extend(w.genres.iter().take(2).cloned());
        }
        let text = all.join("  \u{b7}  ");
        x = p.text(pos2(x, at.y + 10.0), Align2::LEFT_CENTER, text, theme::body(14.5), theme::TEXT).right() + 14.0;
        if !all_of_it {
            return;
        }
        let mut tags: Vec<String> = d.map(|d| d.certificate.clone()).filter(|c| !c.is_empty()).into_iter().collect();
        let best = t.copies();
        // With more than one copy the button that chooses between them says it.
        if !t.show() && best.len() == 1 {
            tags.extend(best[0].name.quality.or_else(|| best[0].video.quality()).map(String::from));
            tags.extend(best[0].name.hdr.then(|| "HDR".into()));
        }
        for tag in tags {
            let g = p.layout_no_wrap(tag, theme::strong(11.5), theme::SOFT);
            let r = Rect::from_min_size(pos2(x, at.y), vec2(g.size().x + 14.0, 20.0));
            p.rect_stroke(r, 5.0, Stroke::new(1.0, Color32::from_white_alpha(90)), egui::StrokeKind::Inside);
            p.galley(r.center() - g.size() / 2.0, g, theme::SOFT);
            x = r.right() + 8.0;
        }
    }
}

/// The words on the button that plays a title.
pub(super) fn play_words(t: &Title, next: &Item, place: f32) -> String {
    let verb = if place > 0.0 { "Resume" } else { "Play" };
    if t.show() { format!("{verb} {}", next.name.code()) } else { verb.into() }
}

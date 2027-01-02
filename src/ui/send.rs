//! Sending titles to another chat: the cards that ask what and where to, and how far it has come.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use egui::{Area, Id, LayerId, Order, Pos2, ScrollArea, UiBuilder};

use super::*;
use crate::core::Room;
use crate::send::{self, Group, Job, Kind, Piece, Progress, Stage, Target, Want};
use welcome::{dim, edit, pill};

const ROUND: f32 = 20.0;
const SIDE: f32 = 24.0;
const ROW: f32 = 60.0;
const FEWER: [(usize, &str); 4] = [(0, "Everything"), (50, "Newest 50"), (100, "Newest 100"), (200, "Newest 200")];
const WHOLE: usize = 100_000;
const ENOUGH: usize = 5000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Card {
    What,
    To,
    New,
    Check,
    Stop,
    Quit,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Source {
    #[default]
    Library,
    One(String),
    /// What a job had left, for another chat.
    Rest(Vec<Piece>),
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Choice {
    source: Source,
    by_title: bool,
    genre: Option<String>,
    few: usize,
    chats: BTreeSet<i64>,
    titles: HashSet<String>,
    want: Want,
}

#[derive(Clone, Default)]
struct Sums {
    chats: Vec<(Chat, usize)>,
    off: usize,
    all: usize,
    count: HashMap<usize, usize>,
    pool: Vec<usize>,
    pieces: Arc<Vec<Piece>>,
    extra: usize,
}

#[derive(Clone, Default)]
struct Plan {
    new: Vec<Piece>,
    there: usize,
    locked: usize,
    seconds: u64,
}

pub struct State {
    card: Option<Card>,
    last: Option<Card>,
    choice: Choice,
    find: String,
    to: Target,
    name: String,
    quiet: bool,
    hide: bool,
    more: bool,
    /// Titles that are still being looked up.
    unsure: usize,
    tall: f32,
    panel: bool,
    was: Option<Stage>,
    groups: Option<((usize, usize), Arc<Vec<Group>>)>,
    sums: Option<(usize, Choice, Arc<Sums>)>,
    there: Option<((i64, usize, usize), Arc<HashSet<String>>)>,
    plan: Option<((usize, usize, u64), Arc<Plan>)>,
    rooms: Option<(Instant, Arc<Vec<Room>>)>,
}

impl Default for State {
    fn default() -> State {
        State {
            card: None,
            last: None,
            choice: Choice::default(),
            find: String::new(),
            to: Target::default(),
            name: "My videos".into(),
            quiet: true,
            hide: false,
            more: false,
            unsure: 0,
            tall: 300.0,
            panel: false,
            was: None,
            groups: None,
            sums: None,
            there: None,
            plan: None,
            rooms: None,
        }
    }
}

impl State {
    pub fn asks(&self) -> bool {
        self.card.is_some()
    }

    pub fn has_panel(&self) -> bool {
        self.panel && self.was.is_some()
    }
}

fn num(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn many(n: usize, what: &str) -> String {
    format!("{} {what}{}", num(n), if n == 1 { "" } else { "s" })
}

fn much(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    match gb {
        _ if gb >= 1000.0 => format!("{:.1} TB", gb / 1000.0),
        _ if gb >= 1.0 => format!("{gb:.0} GB"),
        _ => format!("{:.0} MB", (bytes as f64 / 1e6).ceil()),
    }
}

fn long(seconds: u64) -> String {
    match seconds {
        0..50 => "under a minute".into(),
        50..5400 => format!("about {} min", ((seconds + 30) / 60).max(1)),
        _ => format!("about {} hours", format!("{:.1}", seconds as f64 / 3600.0).trim_end_matches(".0")),
    }
}

fn countdown(s: u64) -> String {
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn finds(name: &str, want: &str) -> bool {
    let (name, want) = (name.to_lowercase(), want.trim().to_lowercase());
    want.is_empty() || name.starts_with(&want) || name.split_whitespace().any(|w| w.starts_with(&want))
}

fn line(ui: &Ui, x: f32, y: f32, text: &str, font: egui::FontId, ink: Color32, width: f32) -> f32 {
    let mut job = egui::text::LayoutJob::simple(text.into(), font, ink, width);
    (job.halign, job.wrap.max_rows) = (egui::Align::Center, 3);
    let g = ui.painter().layout_job(job);
    let h = g.size().y;
    ui.painter().galley(pos2(x, y), g, ink);
    h
}

fn small(ui: &mut Ui, at: Pos2, mark: &str, tip: &str) -> bool {
    let resp = ui.interact(Rect::from_center_size(at, Vec2::splat(38.0)), ui.scope_id().with(("small", tip)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    let t = lift(ui, &resp, parts::keys(ui));
    ui.painter().circle_filled(at, 19.0, Color32::from_white_alpha((28.0 * t) as u8));
    parts::halo(ui, &resp, resp.rect, 19.0);
    ui.painter().text(at, Align2::CENTER_CENTER, mark, theme::icons(15.0), parts::mix(theme::SOFT, theme::TEXT, t));
    resp.clicked()
}

fn none(ui: &Ui, r: Rect, first: &str, second: &str) {
    let y = r.center().y - 26.0;
    let h = line(ui, r.center().x, y, first, theme::strong(16.0), theme::TEXT, r.width() - 48.0);
    line(ui, r.center().x, y + h + 6.0, second, theme::body(14.0), theme::FAINT, r.width() - 48.0);
}

impl Screens {
    pub(super) fn send_library(&mut self) {
        if self.core.sending().is_some_and(|p| !p.over()) {
            self.send.panel = true;
            return;
        }
        self.send.choice = Choice { genre: self.pick.kind.clone(), ..Default::default() };
        self.send.more = false;
        self.show_card(Card::What);
    }

    pub(super) fn send_title(&mut self, t: &Title) {
        if self.core.sending().is_some_and(|p| !p.over()) {
            self.send.panel = true;
            return;
        }
        self.send.choice = Choice { source: Source::One(t.key.clone()), ..Default::default() };
        self.send.more = false;
        self.show_card(Card::To);
    }

    fn show_card(&mut self, card: Card) {
        self.send.card = Some(card);
        self.send.find.clear();
    }

    /// Whether the app may close now. If not, it asks.
    pub fn may_close(&mut self) -> bool {
        let busy = self.core.sending().is_some_and(|p| matches!(p.stage, Stage::Sending | Stage::Waiting(_) | Stage::Offline));
        if busy && self.send.card != Some(Card::Quit) {
            self.show_card(Card::Quit);
            return false;
        }
        true
    }

    fn groups(&mut self) -> Arc<Vec<Group>> {
        if let Source::One(key) = &self.send.choice.source {
            let Some(t) = self.known.get(key).cloned() else { return Default::default() };
            let stamp = (Arc::as_ptr(&t) as usize, 1);
            if let Some((_, g)) = self.send.groups.as_ref().filter(|g| g.0 == stamp) {
                return g.clone();
            }
            let work = self.work(&t.name).here();
            let g = Arc::new(vec![Group { items: t.items.clone(), title: t, work }]);
            self.send.groups = Some((stamp, g.clone()));
            return g;
        }
        self.reach = self.reach.max(WHOLE);
        let all = self.entries();
        self.send.unsure = all.iter().filter(|e| e.work.is_none()).filter(|e| matches!(self.work(&e.title.name), Look::Waiting)).count();
        let stamp = (self.entries.as_ref().map_or(0, |e| e.1), all.iter().filter(|e| e.work.is_some()).count());
        if let Some((_, g)) = self.send.groups.as_ref().filter(|g| g.0 == stamp) {
            return g.clone();
        }
        // What was looked up and is not known may be any video.
        let sure = self.core.store.get().settings.artwork;
        let g = Arc::new(send::join(all.iter().filter(|e| e.work.is_some() || !sure)));
        self.send.groups = Some((stamp, g.clone()));
        g
    }

    fn sums(&mut self, groups: &Arc<Vec<Group>>) -> Arc<Sums> {
        let stamp = Arc::as_ptr(groups) as usize;
        if let Some((_, _, s)) = self.send.sums.as_ref().filter(|(at, c, _)| *at == stamp && *c == self.send.choice) {
            return s.clone();
        }
        let c = self.send.choice.clone();
        let mut s = Sums::default();
        if let Source::Rest(left) = &c.source {
            s.pieces = Arc::new(left.clone());
        } else {
            let in_genre = |g: &Group| c.genre.as_ref().is_none_or(|k| g.work.as_ref().is_some_and(|w| rows::in_kind_named(w, k)));
            s.pool = groups.iter().enumerate().filter(|(_, g)| in_genre(g)).map(|(i, _)| i).collect();
            let mut of: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
            for &i in &s.pool {
                for chat in groups[i].items.iter().map(|i| i.video.chat).collect::<BTreeSet<_>>() {
                    of.entry(chat).or_default().push(i);
                }
            }
            let (locked, mut named): (HashSet<i64>, HashMap<i64, Chat>) = {
                let mut m = self.core.model();
                let mut all = m.chats();
                all.extend(m.chats_beside(|id| of.contains_key(&id)));
                (of.keys().copied().filter(|id| m.is_locked(*id)).collect(), all.into_iter().map(|c| (c.id, c)).collect())
            };
            let of_these = |list: &[usize], want: Want, from: Option<&BTreeSet<i64>>| send::pieces(list.iter().map(|i| (*i, &groups[*i])), want, from, |id| locked.contains(&id));
            let free = |p: &[Piece]| p.iter().filter(|p| !p.locked).count();
            if c.source == Source::Library {
                for (chat, list) in &of {
                    let n = free(&of_these(list, c.want, Some(&BTreeSet::from([*chat]))));
                    if n == 0 {
                        s.off += 1;
                    } else {
                        let unknown = || Chat { id: *chat, title: "A chat".into(), ..Default::default() };
                        s.chats.push((named.remove(chat).unwrap_or_else(unknown), n));
                    }
                }
                s.chats.sort_by_key(|(c, n)| (std::cmp::Reverse(*n), c.id));
            }
            let all = of_these(&s.pool, c.want, None);
            s.all = free(&all);
            for p in &all {
                *s.count.entry(p.title).or_default() += 1;
            }
            let chosen: Vec<usize> = match (&c.source, c.by_title) {
                (Source::One(_), _) => s.pool.clone(),
                (_, true) => s.pool.iter().copied().filter(|i| c.titles.contains(&groups[*i].title.key)).collect(),
                (_, false) => {
                    let has = |i: &usize| groups[*i].items.iter().any(|x| c.chats.contains(&x.video.chat));
                    s.pool.iter().copied().filter(has).take(if c.few == 0 { usize::MAX } else { c.few }).collect()
                }
            };
            // A title picked by hand goes even when another genre is being looked at.
            let chosen = if c.by_title { (0..groups.len()).filter(|i| c.titles.contains(&groups[*i].title.key)).collect() } else { chosen };
            let from = (c.source == Source::Library && !c.by_title).then_some(&c.chats);
            let pieces = of_these(&chosen, c.want, from);
            s.extra = if c.want == Want::All { pieces.len() - of_these(&chosen, Want::Full, from).len().min(pieces.len()) } else { 0 };
            s.pieces = Arc::new(pieces);
        }
        let s = Arc::new(s);
        self.send.sums = Some((stamp, c, s.clone()));
        s
    }

    /// The files that are in the chat already, once that is known.
    fn there(&mut self, chat: i64) -> Option<Arc<HashSet<String>>> {
        if chat == 0 {
            return Some(Default::default());
        }
        let key = FeedKey::Chat(chat, String::new());
        let whole = FeedKey::Everywhere(String::new());
        let (n, loading, done, everywhere) = {
            let mut m = self.core.model();
            m.keep(&key);
            let everywhere = m.feed(&whole).map_or(0, |f| f.videos().len());
            m.feed(&key).map_or((0, false, false, everywhere), |f| (f.videos().len(), f.loading(), f.done(), everywhere))
        };
        if !done && n < ENOUGH {
            if !loading {
                self.core.more(&key);
            }
            return None;
        }
        let stamp = (chat, n, everywhere);
        if let Some((_, t)) = self.send.there.as_ref().filter(|t| t.0 == stamp) {
            return Some(t.clone());
        }
        let m = self.core.model();
        let all = [m.feed(&key), m.feed(&whole)].into_iter().flatten().flat_map(|f| f.videos());
        let t: Arc<HashSet<String>> = Arc::new(all.filter(|v| v.chat == chat && !v.unique.is_empty()).map(|v| v.unique.clone()).collect());
        drop(m);
        self.send.there = Some((stamp, t.clone()));
        Some(t)
    }

    fn plan(&mut self, pieces: &Arc<Vec<Piece>>, there: &Arc<HashSet<String>>, slow: u64) -> Arc<Plan> {
        let stamp = (Arc::as_ptr(pieces) as usize, Arc::as_ptr(there) as usize, slow);
        if let Some((_, p)) = self.send.plan.as_ref().filter(|p| p.0 == stamp) {
            return p.clone();
        }
        let (had, new): (Vec<Piece>, Vec<Piece>) = pieces.iter().cloned().partition(|p| there.contains(&p.unique));
        let free: Vec<Piece> = new.iter().filter(|p| !p.locked).cloned().collect();
        let p = Arc::new(Plan { there: had.len(), locked: new.len() - free.len(), seconds: send::seconds(send::plan(free, slow > 0).len(), slow), new });
        self.send.plan = Some((stamp, p.clone()));
        p
    }

    fn rooms(&mut self) -> Arc<Vec<Room>> {
        if let Some((_, r)) = self.send.rooms.as_ref().filter(|r| r.0.elapsed() < Duration::from_secs(1)) {
            return r.clone();
        }
        let r = Arc::new(self.core.model().rooms());
        self.send.rooms = Some((Instant::now(), r.clone()));
        r
    }

    pub(super) fn cards(&mut self, ui: &Ui, out: &mut Drawn) {
        let ctx = ui.ctx().clone();
        let id = Id::unique("send card");
        let layer = LayerId::new(Order::Middle, id);
        let Some(card) = self.send.card else { return };
        out.visible = true;
        ctx.memory_mut(|m| m.set_modal_layer(layer));
        let full = ctx.content_rect();
        let arrow = ui.input(|i| [Key::ArrowUp, Key::ArrowDown, Key::ArrowLeft, Key::ArrowRight].into_iter().any(|k| i.key_pressed(k)));
        if arrow && ui.memory(|m| m.focused().is_none()) {
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::Next));
        }
        let fresh = self.send.last != Some(card);
        self.send.last = Some(card);
        let wide = if card == Card::What { 740.0 } else { 440.0f32 }.min(full.width() - 32.0);
        let most = full.height() - 48.0;
        let tall = match card {
            Card::What => 660.0f32.min(most),
            Card::To => 600.0f32.min(most),
            _ => self.send.tall.min(most),
        };
        let whole = if matches!(card, Card::What | Card::To) { tall } else { self.send.tall };
        let mut shut = ui.input(|i| i.key_pressed(Key::Escape)) && !egui::Popup::is_any_open(&ctx);
        Area::new(id).order(Order::Middle).fixed_pos(full.min).constrain(false).movable(false).default_size(full.size()).show(&ctx, |ui| {
            let (here, _) = parts::arrive(ui, id.with("here"));
            ui.painter().rect_filled(full, 0.0, Color32::from_black_alpha((165.0 * here) as u8));
            ui.set_opacity(here);
            shut |= ui.interact(full, id.with("behind"), Sense::CLICK | Sense::DRAG).clicked();
            let r = Rect::from_center_size(full.center() + vec2(0.0, 14.0 * (1.0 - here)), vec2(wide, tall));
            ui.interact(r, id.with("body"), Sense::CLICK | Sense::DRAG);
            ui.painter().add(egui::Shadow { offset: [0, 18], blur: 60, spread: 0, color: Color32::from_black_alpha(160) }.as_shape(r, ROUND));
            ui.painter().rect(r, ROUND, theme::SURFACE, Stroke::new(1.0, Color32::from_white_alpha(18)), egui::StrokeKind::Inside);
            let (t, _) = parts::arrive(ui, id.with(card));
            ui.set_opacity(here * t);
            let mut end = None;
            let mut inside = |ui: &mut Ui, r: Rect| {
                end = match card {
                    Card::What => self.what(ui, r),
                    Card::To => self.where_to(ui, r, fresh),
                    Card::New => self.new_channel(ui, r, fresh),
                    Card::Check => self.check(ui, r),
                    Card::Stop | Card::Quit => self.sure_of(ui, r, card, out),
                }
                .map(|y| y - r.top());
            };
            if whole > r.height() + 1.0 {
                scroll(ui, r, ("tall", card), whole, |ui, origin, _, _| inside(ui, Rect::from_min_size(origin, vec2(wide, whole))));
            } else {
                inside(ui, r);
            }
            (self.in_row, self.fence) = (false, None);
            let all = focusable(ui);
            self.up_and_down(ui, &all, &all);
            if let Some(tall) = end {
                if (self.send.tall - tall).abs() > 0.5 {
                    self.send.tall = tall;
                    ui.ctx().request_repaint();
                }
            }
        });
        if shut {
            self.send.card = None;
        }
        if self.send.card.is_none() {
            self.send.last = None;
            self.send.choice.source = match std::mem::take(&mut self.send.choice.source) {
                Source::Rest(_) => Source::Library,
                s => s,
            };
            motion::left(&ctx, layer);
        }
        if self.send.card != Some(card) {
            ctx.request_repaint();
        }
    }

    /// The name of a card, and its ways out. Answers whether to go back.
    fn head(&mut self, ui: &mut Ui, r: Rect, name: &str, back: bool) -> bool {
        let y = r.top() + 34.0;
        let gone = back && small(ui, pos2(r.left() + 32.0, y), icon::BACK, "Back");
        ui.painter().text(pos2(r.left() + if back { 60.0 } else { SIDE }, y), Align2::LEFT_CENTER, name, theme::strong(18.0), theme::TEXT);
        if small(ui, pos2(r.right() - 32.0, y), icon::CLOSE, "Close") {
            self.send.card = None;
        }
        gone
    }

    fn what(&mut self, ui: &mut Ui, r: Rect) -> Option<f32> {
        let groups = self.groups();
        let s = self.sums(&groups);
        let looking = self.far == Far::Coming;
        self.head(ui, r, "What to send", false);
        let (left, right) = (r.left() + SIDE, r.right() - SIDE);
        let mut y = r.top() + 66.0;
        let (to, used) = parts::segments(ui, pos2(left, y), &["From chats", "Titles"], usize::from(self.send.choice.by_title));
        if let Some(i) = to {
            self.send.choice.by_title = i == 1;
        }
        let few = FEWER.iter().position(|f| f.0 == self.send.choice.few).unwrap_or(0);
        let genre = self.send.choice.genre.clone();
        let named = genre.clone().unwrap_or_else(|| "All genres".into());
        let (a, b) = (parts::selector_width(ui, &named, 15.0), parts::selector_width(ui, FEWER[few].1, 15.0));
        let mut x = right - a - b + 8.0;
        if x < left + used + 8.0 {
            y += 42.0;
            x = left - 12.0;
        }
        let resp = parts::selector(ui, "send genre", pos2(x, y), &named, 15.0, genre.is_some());
        let kinds = rows::kinds_of(groups.iter().filter_map(|g| g.work.as_deref()));
        let items: Vec<(&str, String, bool)> = [("All genres", String::new(), genre.is_none())].into_iter().chain(kinds.iter().map(|(k, n)| (k.as_str(), num(*n), genre.as_deref() == Some(k)))).collect();
        if let Some(i) = parts::choose_of(ui, &resp, &items, 8, 250.0) {
            self.send.choice.genre = i.checked_sub(1).map(|i| kinds[i].0.clone());
        }
        let resp = parts::selector(ui, "send amount", pos2(x + a, y), FEWER[few].1, 15.0, few > 0);
        if let Some(i) = parts::choose(ui, &resp, &FEWER.map(|f| f.1), few, 4, 190.0) {
            self.send.choice.few = FEWER[i].0;
        }
        y += 50.0;
        let mut find = std::mem::take(&mut self.send.find);
        parts::field(ui, Rect::from_min_max(pos2(left, y), pos2(right, y + 42.0)), &mut find, "Search");
        self.send.find = find;
        y += 54.0;
        let foot = r.bottom() - 76.0;
        let area = Rect::from_min_max(pos2(r.left() + 12.0, y), pos2(r.right() - 12.0, foot));
        if self.send.choice.by_title {
            self.pick_titles(ui, area, &groups, &s);
        } else {
            self.pick_chats(ui, area, &s);
        }
        ui.painter().hline(r.x_range(), foot, Stroke::new(1.0, Color32::from_white_alpha(18)));

        let free: Vec<&Piece> = s.pieces.iter().filter(|p| !p.locked).collect();
        let middle = foot + 38.0;
        let p = ui.painter().clone();
        let next = Rect::from_min_size(pos2(right - 120.0, middle - 22.0), vec2(120.0, 44.0));
        let (mut x, room) = (left, next.left() - 16.0);
        if self.send.unsure > 0 {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
        if looking || self.send.unsure > 0 {
            egui::Spinner::new().size(18.0).color(theme::SOFT).paint_at(ui, Rect::from_center_size(pos2(x + 9.0, middle), Vec2::splat(18.0)));
            x += 30.0;
        }
        let c = &self.send.choice;
        let text = if looking {
            let n = self.core.model().feed(&FeedKey::Everywhere(String::new())).map_or(0, |f| f.videos().len());
            format!("Looking through your chats: {} so far", many(n, "video"))
        } else if free.is_empty() {
            if c.by_title { "Tick what to send" } else { "Tick the chats to send from" }.into()
        } else {
            let n = many(free.len(), "video");
            let g = p.layout_no_wrap(n, theme::strong(16.0), theme::TEXT);
            let wide = g.size().x;
            p.galley(pos2(x, middle - g.size().y / 2.0), g, theme::TEXT);
            x += wide + 10.0;
            let of = match (c.by_title, s.chats.iter().all(|x| c.chats.contains(&x.0.id))) {
                (true, _) => many(c.titles.len(), "title"),
                (false, true) => "All chats".into(),
                (false, false) => many(c.chats.len(), "chat"),
            };
            format!("{of} \u{b7} {}", much(free.iter().map(|p| p.size).sum()))
        };
        let g = words(&p, &text, theme::body(14.0), theme::FAINT, room - x, 1);
        p.galley(pos2(x, middle - g.size().y / 2.0), g, theme::FAINT);
        if pill(ui, next, "Next", !free.is_empty() && !looking, None) {
            self.show_card(Card::To);
        }
        None
    }

    fn pick_chats(&mut self, ui: &mut Ui, area: Rect, s: &Arc<Sums>) {
        let want = self.send.find.clone();
        let list: Vec<&(Chat, usize)> = s.chats.iter().filter(|c| finds(&c.0.title, &want)).collect();
        if list.is_empty() {
            return match (s.chats.is_empty(), self.far == Far::Coming) {
                (true, true) => none(ui, area, "Your chats are on their way", ""),
                (true, false) => none(ui, area, "Nothing to send here", "The chats with these titles do not allow forwarding."),
                _ => none(ui, area, &format!("No chat called \"{}\"", want.trim()), "Only chats with titles are listed."),
            };
        }
        let whole = usize::from(want.trim().is_empty());
        let columns = if area.width() > 540.0 { 2 } else { 1 };
        let n = list.len() + whole;
        let rows = n.div_ceil(columns);
        let note = whole == 1 && s.off > 0;
        scroll(ui, area, ("send chats", &want), rows as f32 * ROW + if note { 46.0 } else { 8.0 }, |ui, origin, view, width| {
            let cell = width / columns as f32;
            for i in in_view(view, ROW, rows).flat_map(|row| row * columns..(row * columns + columns).min(n)) {
                let r = Rect::from_min_size(origin + vec2((i % columns) as f32 * cell, (i / columns) as f32 * ROW), vec2(cell, ROW));
                if i < whole {
                    let on = s.chats.iter().all(|c| self.send.choice.chats.contains(&c.0.id));
                    if self.tick_row(ui, r, None, "All chats", s.all, on) {
                        self.send.choice.chats = if on { BTreeSet::new() } else { s.chats.iter().map(|c| c.0.id).collect() };
                    }
                } else {
                    let (c, n) = list[i - whole];
                    let on = self.send.choice.chats.contains(&c.id);
                    if self.tick_row(ui, r, Some(c), &c.title, *n, on) && !self.send.choice.chats.remove(&c.id) {
                        self.send.choice.chats.insert(c.id);
                    }
                }
            }
            if note {
                let text = if s.off == 1 { "1 more chat does not allow forwarding.".to_string() } else { format!("{} more chats do not allow forwarding.", s.off) };
                ui.painter().text(origin + vec2(14.0, rows as f32 * ROW + 12.0), Align2::LEFT_TOP, text, theme::body(13.5), theme::FAINT);
            }
        });
    }

    fn tick_row(&mut self, ui: &mut Ui, r: Rect, c: Option<&Chat>, name: &str, n: usize, on: bool) -> bool {
        let resp = ui.interact(r, ui.scope_id().with(("send from", c.map_or(0, |c| c.id))), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, name));
        let t = lift(ui, &resp, self.keys);
        let there = motion::ease(ui.ctx(), resp.id.with("in"), on, 0.18, 0.12);
        ui.painter().rect_filled(r.shrink(2.0), 14.0, Color32::from_white_alpha((16.0 * t + 8.0 * there) as u8));
        self.row_of(ui, r, c, icon::BROWSE, name, &many(n, "video"), 44.0);
        parts::tick(ui.painter(), pos2(r.right() - 26.0, r.center().y), 0.9, there);
        self.keep_in_sight(ui, &resp, r);
        resp.clicked()
    }

    fn keep_in_sight(&self, ui: &Ui, resp: &Response, r: Rect) {
        if self.came == Some(resp.id) {
            ui.scroll_to_rect(r.expand2(vec2(0.0, 30.0)), None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn row_of(&mut self, ui: &Ui, r: Rect, c: Option<&Chat>, mark: &str, name: &str, second: &str, right: f32) {
        let face = Rect::from_center_size(pos2(r.left() + 34.0, r.center().y), Vec2::splat(42.0));
        match c {
            Some(c) => self.face(ui, face, c),
            None => {
                ui.painter().circle_filled(face.center(), 21.0, theme::RAISED);
                ui.painter().text(face.center(), Align2::CENTER_CENTER, mark, theme::icons(16.0), theme::TEXT);
            }
        }
        let x = r.left() + 68.0;
        let g = words(ui.painter(), name, theme::strong(15.0), theme::TEXT, r.right() - right - x, 1);
        ui.painter().galley(pos2(x, r.center().y - g.size().y), g, theme::TEXT);
        ui.painter().text(pos2(x, r.center().y + 2.0), Align2::LEFT_TOP, second, theme::body(13.0), theme::FAINT);
    }

    fn pick_titles(&mut self, ui: &mut Ui, area: Rect, groups: &Arc<Vec<Group>>, s: &Arc<Sums>) {
        let want = self.send.find.clone();
        let most = if self.send.choice.few == 0 { usize::MAX } else { self.send.choice.few };
        let list: Vec<usize> = s.pool.iter().copied().take(most).filter(|i| finds(groups[*i].name(), &want)).collect();
        if list.is_empty() {
            return match want.trim() {
                "" if self.far == Far::Coming => none(ui, area, "Your titles are on their way", ""),
                "" => none(ui, area, "No titles here", ""),
                w => none(ui, area, &format!("Nothing called \"{w}\""), ""),
            };
        }
        const TOP_LINE: f32 = 48.0;
        let gap = 12.0;
        let columns = ((area.width() - 12.0 + gap) / (104.0 + gap)).floor().max(2.0) as usize;
        let w = (area.width() - 24.0 - gap * (columns - 1) as f32) / columns as f32;
        let (h, rows) = (w * 1.5 + gap, list.len().div_ceil(columns));
        let genre = self.send.choice.genre.clone();
        scroll(ui, area, ("send titles", &want, &genre, most), TOP_LINE + rows as f32 * h + 8.0, |ui, origin, view, width| {
            let all = Rect::from_min_size(origin, vec2(width, TOP_LINE - 4.0));
            let on = list.iter().all(|i| self.send.choice.titles.contains(&groups[*i].title.key));
            let resp = ui.interact(all, ui.scope_id().with("all titles"), Sense::click());
            let name = format!("All {}", many(list.len(), "title"));
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, &name));
            let t = lift(ui, &resp, self.keys);
            ui.painter().rect_filled(all, 14.0, Color32::from_white_alpha((16.0 * t) as u8));
            ui.painter().text(pos2(all.left() + 14.0, all.center().y), Align2::LEFT_CENTER, name, theme::strong(15.0), theme::TEXT);
            parts::tick(ui.painter(), pos2(all.right() - 26.0, all.center().y), 0.9, motion::ease(ui.ctx(), resp.id.with("in"), on, 0.18, 0.12));
            self.keep_in_sight(ui, &resp, all);
            if resp.clicked() {
                for i in &list {
                    let key = &groups[*i].title.key;
                    if on {
                        self.send.choice.titles.remove(key);
                    } else {
                        self.send.choice.titles.insert(key.clone());
                    }
                }
            }
            for i in in_view(view.translate(vec2(0.0, -TOP_LINE)), h, rows).flat_map(|row| row * columns..(row * columns + columns).min(list.len())) {
                let r = Rect::from_min_size(origin + vec2(6.0 + (i % columns) as f32 * (w + gap), TOP_LINE + (i / columns) as f32 * h), vec2(w, w * 1.5));
                self.tick_poster(ui, r, &groups[list[i]], s.count.get(&list[i]).copied().unwrap_or(0));
            }
        });
    }

    fn tick_poster(&mut self, ui: &mut Ui, r: Rect, g: &Group, n: usize) {
        let key = &g.title.key;
        let resp = ui.interact(r, ui.scope_id().with(("send title", key)), Sense::click());
        if resp.clicked() && !self.send.choice.titles.remove(key) {
            self.send.choice.titles.insert(key.clone());
        }
        let on = self.send.choice.titles.contains(key);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, g.name()));
        self.keep_in_sight(ui, &resp, r);
        self.art(ui, r, g, 0.0);
        let (t, there) = (lift(ui, &resp, self.keys), motion::ease(ui.ctx(), resp.id.with("in"), on, 0.18, 0.12));
        let p = ui.painter();
        p.rect_filled(r, theme::ROUND, Color32::from_black_alpha((110.0 * there) as u8));
        ring(ui, r, t.max(there));
        if n > 1 {
            parts::badge(p, &many(n, "video"), theme::strong(11.5), r.left_bottom() + vec2(7.0, -29.0), false, theme::glass(0.84), theme::TEXT);
        }
        if t.max(there) > 0.0 {
            p.circle_filled(r.right_top() + vec2(-18.0, 18.0), 11.0, theme::glass(0.6 * t.max(there)));
            parts::tick(p, r.right_top() + vec2(-18.0, 18.0), 0.9, there);
        }
    }

    fn art(&mut self, ui: &Ui, r: Rect, g: &Group, turned: f32) {
        let poster = g.work.as_ref().map_or("", |w| w.poster.as_str());
        match self.images.web(poster, "w342") {
            Some((tex, _)) if turned != 0.0 => egui::Image::new(&tex).rotate(turned, Vec2::splat(0.5)).paint_at(ui, r),
            Some((tex, _)) => parts::cover(ui, r, &tex, theme::ROUND, Color32::WHITE),
            None if turned != 0.0 => {}
            None if !poster.is_empty() => hole(ui, r),
            None => self.plain_cover(ui, r, &g.title),
        }
    }

    fn where_to(&mut self, ui: &mut Ui, r: Rect, fresh: bool) -> Option<f32> {
        if self.head(ui, r, "Send to", self.send.choice.source == Source::Library) {
            self.show_card(Card::What);
            return None;
        }
        let mut find = std::mem::take(&mut self.send.find);
        let resp = parts::field(ui, Rect::from_min_size(pos2(r.left() + SIDE, r.top() + 64.0), vec2(r.width() - SIDE * 2.0, 42.0)), &mut find, "Search");
        self.send.find = find;
        if fresh {
            resp.request_focus();
        }
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let want = self.send.find.clone();
        let rooms = self.rooms();
        let list: Vec<&Room> = rooms.iter().filter(|r| finds(&r.chat.title, &want)).collect();
        let area = Rect::from_min_max(pos2(r.left() + 12.0, r.top() + 116.0), pos2(r.right() - 12.0, r.bottom() - 12.0));
        let all = want.trim().is_empty();
        if list.is_empty() && !all {
            none(ui, area, &format!("No chat called \"{}\"", want.trim()), "Only chats you can write in are listed.");
            return None;
        }
        let mut picked = list.first().filter(|_| enter && !all).map(|r| (*r).clone());
        // The way to a new channel comes right after Saved Messages.
        let at = if all { usize::from(list.first().is_some_and(|r| r.kind == Kind::Me)) } else { usize::MAX };
        let n = list.len() + usize::from(all);
        scroll(ui, area, ("send to", &want), n as f32 * ROW, |ui, origin, view, width| {
            for i in in_view(view, ROW, n) {
                let r = Rect::from_min_size(origin + vec2(0.0, i as f32 * ROW), vec2(width, ROW));
                let room = (i != at).then(|| list[i - usize::from(i > at)]);
                let name = room.map_or("New private channel", |r| r.chat.title.as_str());
                let resp = ui.interact(r, ui.scope_id().with(("send to", room.map_or(0, |r| r.chat.id))), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                let t = lift(ui, &resp, self.keys);
                ui.painter().rect_filled(r.shrink2(vec2(2.0, 1.0)), 14.0, Color32::from_white_alpha((18.0 * t) as u8));
                self.row_of(ui, r, room.map(|r| &r.chat), icon::ADD, name, &room.map_or("To share with several people".into(), about), 16.0);
                self.keep_in_sight(ui, &resp, r);
                if resp.clicked() {
                    match room {
                        Some(r) => picked = Some(r.clone()),
                        None => self.show_card(Card::New),
                    }
                }
            }
        });
        if let Some(r) = picked {
            if r.slow {
                self.core.ask_slow(r.chat.id);
            }
            self.send.to = Target { chat: r.chat.id, name: r.chat.title.clone(), kind: r.kind, slow: u64::from(r.slow), ..Default::default() };
            self.show_card(Card::Check);
        }
        None
    }

    fn target_face(&mut self, ui: &Ui, r: Rect, to: &Target) {
        let known = (to.chat != 0).then(|| self.core.model().chat(to.chat)).flatten();
        let c = known.unwrap_or(Chat { title: to.name.clone(), colour: crate::images::BLUE, id: to.chat, ..Default::default() });
        self.face(ui, r, &c);
    }

    fn new_channel(&mut self, ui: &mut Ui, r: Rect, fresh: bool) -> Option<f32> {
        if self.head(ui, r, "New private channel", true) {
            self.show_card(Card::To);
            return None;
        }
        let x = r.center().x;
        let mut y = r.top() + 78.0;
        let name = self.send.name.trim().to_string();
        let shown = Target { name: name.clone(), new: true, kind: Kind::Channel, ..Default::default() };
        self.target_face(ui, Rect::from_center_size(pos2(x, y + 42.0), Vec2::splat(84.0)), &shown);
        y += 106.0;
        let b = Rect::from_min_size(pos2(r.left() + SIDE, y), vec2(r.width() - SIDE * 2.0, 50.0));
        ui.painter().rect_filled(b, 25.0, Color32::from_white_alpha(20));
        let inner = b.shrink2(vec2(24.0, 0.0));
        let resp = ui.put(inner, edit(&mut self.send.name, "Name", theme::body(16.0), inner.width()).char_limit(send::NAME));
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Name"));
        if fresh {
            resp.request_focus();
        }
        if resp.has_focus() {
            ui.painter().rect_stroke(b, 25.0, Stroke::new(1.5, Color32::from_white_alpha(110)), egui::StrokeKind::Inside);
        }
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        y += 64.0;
        y += line(ui, x, y, "Send once, then share its link with anyone you like.", theme::body(14.0), theme::FAINT, b.width()) + 22.0;
        if (pill(ui, Rect::from_min_size(pos2(b.left(), y), vec2(b.width(), 50.0)), "Continue", !name.is_empty(), None) || enter) && !name.is_empty() {
            self.send.to = shown;
            self.show_card(Card::Check);
        }
        Some(y + 50.0 + SIDE)
    }

    fn check(&mut self, ui: &mut Ui, r: Rect) -> Option<f32> {
        if self.head(ui, r, "", true) {
            self.show_card(Card::To);
            return None;
        }
        let mut to = self.send.to.clone();
        let slow = if to.slow > 0 { self.core.model().slow_for(to.chat) } else { Some(0) };
        to.slow = slow.unwrap_or(60);
        let groups = self.groups();
        let s = self.sums(&groups);
        let there = self.there(to.chat);
        let ready = there.is_some() && slow.is_some();
        let plan = self.plan(&s.pieces, &there.unwrap_or_default(), to.slow);
        let n = plan.new.len() - plan.locked;
        let (x, left, wide) = (r.center().x, r.left() + SIDE, r.width() - SIDE * 2.0);

        let mut y = r.top() + 58.0;
        self.fan(ui, pos2(x, y + 66.0), &groups, &s.pieces, &to);
        y += 150.0;
        let big = |ui: &Ui, y: f32, text: &str| line(ui, x, y, text, theme::display(21.0), theme::TEXT, wide);
        if ready && n == 0 {
            let (first, second) = if plan.there == 0 { ("These can't be sent", "Their chat does not allow forwarding.".to_string()) } else { ("Nothing new to send", format!("{} has all {} already.", to.name, num(plan.there))) };
            y += big(ui, y, first) + 8.0;
            y += line(ui, x, y, second.as_str(), theme::body(14.5), theme::SOFT, wide) + 22.0;
            if pill(ui, Rect::from_min_size(pos2(left, y), vec2(wide, 50.0)), "Choose another chat", true, None) {
                self.show_card(Card::To);
            }
            return Some(y + 50.0 + SIDE);
        }
        y += big(ui, y, &format!("{} to {}", many(n, "video"), to.name)) + 8.0;
        let c = self.send.choice.clone();
        if c.source == Source::Library && !c.by_title {
            let from = match c.chats.len() {
                1 => s.chats.iter().find(|x| c.chats.contains(&x.0.id)).map_or("1 chat".into(), |x| x.0.title.clone()),
                _ if s.chats.iter().all(|x| c.chats.contains(&x.0.id)) => "all chats".into(),
                n => many(n, "chat"),
            };
            y += line(ui, x, y, &format!("From {from}"), theme::body(14.5), theme::SOFT, wide) + 3.0;
        }
        let online = self.core.model().online;
        let facts = [(plan.there, "already there"), (plan.locked, "can't be sent")].iter().filter(|f| f.0 > 0).map(|f| format!("{} {}", num(f.0), f.1)).collect::<Vec<_>>().join(" \u{b7} ");
        let time = match (ready, online) {
            (false, false) => "No internet".to_string(),
            (false, true) => "Looking at what is there already".into(),
            _ if to.slow > 0 => format!("Slow mode is on there: {}", long(plan.seconds)),
            _ => format!("Takes {}", long(plan.seconds)),
        };
        for text in [facts, time].iter().filter(|t| !t.is_empty()) {
            y += line(ui, x, y, text, theme::body(14.5), theme::SOFT, wide) + 3.0;
        }
        y += 11.0;
        if n > 60 && matches!(to.kind, Kind::Person | Kind::Group) {
            let hint = Rect::from_min_size(pos2(left, y), vec2(wide, 46.0));
            ui.painter().rect_filled(hint, 14.0, Color32::from_white_alpha(12));
            let b = parts::plain(ui, hint.right() - 6.0, hint.center().y, "Use a channel", theme::TEXT);
            let g = words(ui.painter(), &format!("That is {} messages in this chat.", num(n)), theme::body(13.5), theme::SOFT, b.rect.left() - hint.left() - 24.0, 2);
            ui.painter().galley(pos2(hint.left() + 14.0, hint.center().y - g.size().y / 2.0), g, theme::SOFT);
            if b.clicked() {
                self.show_card(Card::New);
            }
            y += 54.0;
        }
        y = self.advanced(ui, pos2(left, y), wide, &s, &plan);
        if pill(ui, Rect::from_min_size(pos2(left, y), vec2(wide, 50.0)), &format!("Send {}", many(n, "video")), ready && n > 0, None) {
            self.core.send_on(Job::new(to, plan.new.clone(), self.send.quiet, self.send.hide));
            (self.send.card, self.send.panel) = (None, true);
        }
        Some(y + 50.0 + SIDE)
    }

    fn fan(&mut self, ui: &Ui, at: Pos2, groups: &[Group], pieces: &[Piece], to: &Target) {
        let titles: BTreeSet<usize> = pieces.iter().map(|p| p.title).collect();
        let of = |p: &Piece| groups.iter().find(|g| g.items.iter().any(|i| i.video.unique == p.unique));
        let shown: Vec<Group> = match &self.send.choice.source {
            Source::Rest(left) => left.iter().filter_map(of).take(1).cloned().collect(),
            _ => titles.iter().filter_map(|i| groups.get(*i)).filter(|g| g.work.as_ref().is_some_and(|w| !w.poster.is_empty())).take(3).cloned().collect(),
        };
        let shown = if shown.is_empty() { titles.iter().filter_map(|i| groups.get(*i)).take(1).cloned().collect() } else { shown };
        let middle = at - vec2(78.0, 0.0);
        let size = vec2(82.0, 123.0);
        for (i, g) in shown.iter().enumerate().rev() {
            let (turned, x) = [(0.0, 0.0), (0.19, 26.0), (-0.22, -26.0)][i];
            let r = Rect::from_center_size(middle + vec2(x, 0.0), if i == 0 { size } else { size * 0.94 });
            if i == 0 && shown.len() > 1 {
                ui.painter().add(egui::Shadow { offset: [0, 6], blur: 22, spread: 0, color: Color32::from_black_alpha(150) }.as_shape(r, theme::ROUND));
            }
            self.art(ui, r, g, turned);
        }
        ui.painter().text(at + vec2(14.0, 0.0), Align2::CENTER_CENTER, icon::ALONG, theme::icons(20.0), theme::FAINT);
        self.target_face(ui, Rect::from_center_size(at + vec2(88.0, 0.0), Vec2::splat(84.0)), to);
    }

    fn advanced(&mut self, ui: &mut Ui, at: Pos2, wide: f32, s: &Sums, plan: &Plan) -> f32 {
        let whole = !matches!(self.send.choice.source, Source::Rest(_));
        let want = self.send.choice.want;
        let r = Rect::from_min_size(at, vec2(wide, 46.0));
        let resp = ui.interact(r, ui.scope_id().with("advanced"), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, self.send.more, "Advanced"));
        if resp.clicked() {
            self.send.more = !self.send.more;
        }
        let t = lift(ui, &resp, self.keys);
        ui.painter().rect_filled(r, 14.0, Color32::from_white_alpha((14.0 * t) as u8));
        parts::halo(ui, &resp, r, 14.0);
        let p = ui.painter().clone();
        p.text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, "Advanced", theme::strong(14.5), theme::TEXT);
        let open = motion::both(motion::travel(ui.ctx(), resp.id.with("open"), self.send.more, 0.22, 0.18));
        p.text(pos2(r.right() - 18.0, r.center().y + 1.0), Align2::CENTER_CENTER, if self.send.more { icon::UP } else { icon::DOWN }, theme::icons(11.0), theme::SOFT);
        if whole {
            p.text(pos2(r.right() - 38.0, r.center().y), Align2::RIGHT_CENTER, want.name(), theme::body(14.0), theme::FAINT);
        }
        let top = r.bottom() + 4.0;
        if open <= 0.0 {
            return top + 10.0;
        }
        let height = if whole { 216.0 } else { 98.0 };
        let old = ui.clip_rect();
        ui.set_clip_rect(old.intersect(Rect::from_min_size(pos2(at.x - 6.0, top), vec2(wide + 12.0, height * open))));
        let (inside, mut y) = (wide - 24.0, top + 4.0);
        if whole {
            p.with_clip_rect(ui.clip_rect()).text(pos2(at.x + 12.0, y), Align2::LEFT_TOP, "Resolution", theme::body(14.5), theme::SOFT);
            y += 26.0;
            let names = Want::EACH.map(|w| w.name().to_string());
            let now = Want::EACH.iter().position(|w| *w == want);
            let b = Rect::from_min_size(pos2(at.x + 6.0, y), vec2(wide - 12.0, 38.0));
            let to = ui.scope_builder(UiBuilder::new().max_rect(b), |ui| parts::steps(ui, &names, now)).inner;
            if let Some(i) = to {
                self.send.choice.want = Want::EACH[i];
            }
            y += 46.0;
            let g = words(ui.painter(), &resolutions(want, &plan.new, s.extra), theme::body(13.0), theme::FAINT, inside, 2);
            ui.painter().galley(pos2(at.x + 12.0, y), g, theme::FAINT);
            y += 42.0;
        }
        for (on, text) in [(&mut self.send.quiet, "No notification sound"), (&mut self.send.hide, "Hide where they came from")] {
            let r = Rect::from_min_size(pos2(at.x, y), vec2(wide, 46.0));
            let resp = ui.interact(r, ui.scope_id().with(("send switch", text)), Sense::click());
            if resp.clicked() {
                *on = !*on;
            }
            ui.painter().text(pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, text, theme::body(14.5), theme::TEXT);
            settings::knob(ui, &resp, pos2(r.right() - 10.0, r.center().y), *on, text);
            y += 46.0;
        }
        ui.set_clip_rect(old);
        top + height * open + 10.0
    }

    fn sure_of(&mut self, ui: &mut Ui, r: Rect, card: Card, out: &mut Drawn) -> Option<f32> {
        let Some(p) = self.core.sending() else {
            self.send.card = None;
            return None;
        };
        let (name, second, stay, go) = match card {
            Card::Stop => ("Stop sending?", format!("{} of {} are there already. They stay.", num(p.done), num(p.total)), "Keep sending", "Stop"),
            _ => ("Close TMPlayer?", "Sending goes on when you open it again.".to_string(), "Stay", "Close"),
        };
        let (x, left, wide) = (r.center().x, r.left() + SIDE, r.width() - SIDE * 2.0);
        let mut y = r.top() + 32.0;
        y += line(ui, x, y, name, theme::display(21.0), theme::TEXT, wide) + 8.0;
        y += line(ui, x, y, &second, theme::body(14.5), theme::SOFT, wide) + 24.0;
        if pill(ui, Rect::from_min_size(pos2(left, y), vec2(wide, 50.0)), stay, true, None) {
            self.send.card = None;
        }
        y += 58.0;
        if dim(ui, Rect::from_min_size(pos2(left, y), vec2(wide, 50.0)), go) {
            self.send.card = None;
            if card == Card::Stop {
                self.core.set_sending(send::State::Stopped);
                self.send.panel = true;
            } else {
                out.window = Some(Move::Close);
            }
        }
        Some(y + 50.0 + SIDE)
    }

    /// How far it is, in the bar at the top. Answers where the bar is free from then on.
    pub(super) fn sending_chip(&mut self, ui: &mut Ui, right: f32) -> f32 {
        let now = self.core.sending();
        let stage = now.as_ref().map(|p| p.stage);
        if stage != self.send.was {
            let ended = now.as_ref().is_some_and(|p| p.over()) && self.send.was.is_some();
            self.send.panel |= ended;
            self.send.was = stage;
        }
        let Some(p) = now else {
            self.send.panel = false;
            return right;
        };
        if let Stage::Waiting(_) = p.stage {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        let full = ui.max_rect();
        let text = match p.stage {
            Stage::Sending => format!("Sending {} of {}", num(p.done), num(p.total)),
            Stage::Paused => "Paused".into(),
            Stage::Waiting(_) | Stage::Offline => "Waiting".into(),
            Stage::Done => "Sent".into(),
            _ => "Stopped".into(),
        };
        let paint = ui.painter().clone();
        let g = paint.layout_no_wrap(if full.width() > 860.0 { text.clone() } else { String::new() }, theme::strong(13.5), theme::TEXT);
        let w = if g.size().x > 1.0 { g.size().x + 52.0 } else { 36.0 };
        let r = Rect::from_min_size(pos2(right - w - 6.0, full.top() + BAR - 17.0), vec2(w, 34.0));
        let resp = ui.interact(r, ui.scope_id().with("sending"), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &text));
        let t = lift(ui, &resp, self.keys).max(if self.send.panel { 1.0 } else { 0.0 });
        paint.rect_filled(r, 17.0, Color32::from_white_alpha(24 + (22.0 * t) as u8));
        parts::halo(ui, &resp, r, 17.0);
        let c = pos2(r.left() + 18.0, r.center().y);
        if p.stage == Stage::Done {
            paint.text(c, Align2::CENTER_CENTER, icon::CHECK, theme::icons(13.0), theme::ACCENT);
        } else {
            paint.circle_stroke(c, 8.0, Stroke::new(2.5, Color32::from_white_alpha(50)));
            arc(&paint, c, 8.0, p.done as f32 / p.total.max(1) as f32, Stroke::new(2.5, theme::ACCENT));
        }
        paint.galley(pos2(r.left() + 34.0, r.center().y - g.size().y / 2.0), g, theme::TEXT);
        if resp.clicked() {
            self.send.panel = !self.send.panel;
        }
        self.sending_panel(ui, &p, &resp);
        r.left() - 4.0
    }

    fn sending_panel(&mut self, ui: &Ui, p: &Progress, chip: &Response) {
        let ctx = ui.ctx().clone();
        let id = Id::unique("sending panel");
        let layer = LayerId::new(Order::Middle, id);
        let shown = self.send.panel && !self.send.asks();
        let was = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
        ctx.data_mut(|d| d.insert_temp(id, shown));
        if !shown {
            if was {
                motion::left(&ctx, layer);
            }
            return;
        }
        let full = ctx.content_rect();
        let wide = 380.0f32.min(full.width() - 32.0);
        let right = chip.rect.right().max(full.left() + wide + 16.0);
        let tall = ctx.data(|d| d.get_temp::<f32>(id.with("tall"))).unwrap_or(210.0);
        let r = Rect::from_min_size(pos2(right - wide, full.top() + TOP - 8.0), vec2(wide, tall));
        let area = Area::new(id).order(Order::Middle).fixed_pos(r.min).constrain(false).movable(false).default_size(r.size());
        let end = area.show(&ctx, |ui| {
            let (t, _) = parts::arrive(ui, id.with("here"));
            ui.set_opacity(t);
            ui.interact(r, id.with("body"), Sense::CLICK | Sense::DRAG);
            ui.painter().add(parts::surface().corner_radius(ROUND).paint(r));
            self.panel_inside(ui, r, p)
        });
        ctx.data_mut(|d| d.insert_temp(id.with("tall"), end.inner - r.top()));
        if (end.inner - r.top() - tall).abs() > 0.5 {
            ctx.request_repaint();
        }
        let elsewhere = ui.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|at| !r.contains(at) && !chip.rect.contains(at)));
        if elsewhere || ui.input(|i| i.key_pressed(Key::Escape)) {
            self.send.panel = false;
            ctx.request_repaint();
        }
    }

    fn panel_inside(&mut self, ui: &mut Ui, r: Rect, p: &Progress) -> f32 {
        let (left, wide) = (r.left() + 20.0, r.width() - 40.0);
        let name = p.to.name.as_str();
        let about = long(p.seconds);
        let about = about[..1].to_uppercase() + &about[1..];
        let (first, second) = match p.stage {
            Stage::Sending if p.again => (format!("Sending to {name}"), "Went on where it stopped. Nothing is sent twice.".to_string()),
            Stage::Sending => (format!("Sending to {name}"), format!("{about} left. You can keep watching.")),
            Stage::Paused => ("Paused".into(), "Nothing is sent until you go on.".into()),
            Stage::Waiting(n) => ("Telegram asks for a break".into(), format!("Goes on by itself in {}", countdown(n))),
            Stage::Offline => ("No internet".into(), "Goes on by itself when you are back online.".into()),
            Stage::Done => {
                let out = if p.left.is_empty() { String::new() } else { format!(" {} left out.", num(p.left.len())) };
                (format!("{} sent", many(p.done, "video")), if p.done == 0 { out.trim().into() } else { format!("{} in {name}.{out}", if p.done == 1 { "It is" } else { "They are" }) })
            }
            Stage::Stopped => ("Stopped".into(), format!("{} went to {name} and stay there.", many(p.done, "video"))),
            Stage::Refused => (format!("You can't write in {name} now"), format!("{} were not sent.", num(p.total - p.done))),
            Stage::Limited => ("Telegram has limited your account".into(), "Nothing more is sent. Telegram's @SpamBot says when it ends.".into()),
        };
        let done = p.stage == Stage::Done;
        let mut y = r.top() + 20.0;
        self.target_face(ui, Rect::from_min_size(pos2(left, y), Vec2::splat(44.0)), &p.to);
        let g = words(ui.painter(), &first, theme::strong(16.0), theme::TEXT, wide - 58.0, 2);
        let small = words(ui.painter(), if done { &second } else { "" }, theme::body(13.5), theme::SOFT, wide - 58.0, 2);
        let high = g.size().y + if done { small.size().y + 2.0 } else { 0.0 };
        let top = y + ((44.0 - high) / 2.0).max(0.0);
        let under = top + g.size().y + 2.0;
        ui.painter().galley(pos2(left + 58.0, top), g, theme::TEXT);
        if done {
            ui.painter().galley(pos2(left + 58.0, under), small, theme::SOFT);
        }
        y += high.max(44.0) + 16.0;
        if !done {
            let g = ui.painter().layout_no_wrap(num(p.done), theme::display(30.0), theme::TEXT);
            let (w, h) = (g.size().x, g.size().y);
            ui.painter().galley(pos2(left, y), g, theme::TEXT);
            ui.painter().text(pos2(left + w + 9.0, y + h - 6.0), Align2::LEFT_BOTTOM, format!("of {}", num(p.total)), theme::body(15.0), theme::FAINT);
            y += h + 8.0;
            parts::progress(ui.painter(), Rect::from_min_size(pos2(left, y), vec2(wide, 5.0)), p.done as f32 / p.total.max(1) as f32);
            y += 17.0;
            let g = words(ui.painter(), &second, theme::body(13.5), theme::SOFT, wide, 3);
            let h = g.size().y;
            ui.painter().galley(pos2(left, y), g, theme::SOFT);
            y += h + 16.0;
        }
        let link = done && p.to.new && !p.to.link.is_empty() && p.done > 0;
        let buttons: &[(&str, bool)] = match p.stage {
            Stage::Sending | Stage::Waiting(_) => &[("Pause", false), ("Stop", false)],
            Stage::Paused => &[("Go on", true), ("Stop", false)],
            Stage::Offline => &[("Stop", false)],
            Stage::Done if link => &[("Copy the link", true), ("Done", false)],
            Stage::Done => &[("Done", true)],
            Stage::Stopped => &[("Done", false), ("Send the rest", true)],
            Stage::Refused => &[("Done", false), ("Another chat", true)],
            Stage::Limited => &[("Done", false), ("Keep for later", true)],
        };
        let each = (wide - 8.0 * (buttons.len() - 1) as f32) / buttons.len() as f32;
        for (i, (text, strong)) in buttons.iter().enumerate() {
            let b = Rect::from_min_size(pos2(left + i as f32 * (each + 8.0), y), vec2(each, 42.0));
            if button(ui, b, text, *strong) {
                self.answer(ui, text, p);
            }
        }
        y += 42.0;
        if done && !p.left.is_empty() {
            y += 16.0;
            let tall = (p.left.len() as f32 * 40.0).min(200.0);
            let area = Rect::from_min_size(pos2(left - 6.0, y), vec2(wide + 12.0, tall));
            scroll(ui, area, "left out", p.left.len() as f32 * 40.0, |ui, origin, view, width| {
                for i in in_view(view, 40.0, p.left.len()) {
                    let (name, why) = &p.left[i];
                    let (x, y) = (origin.x + 6.0, origin.y + i as f32 * 40.0);
                    let g = words(ui.painter(), name, theme::strong(13.0), theme::TEXT, width - 12.0, 1);
                    ui.painter().galley(pos2(x, y), g, theme::TEXT);
                    ui.painter().text(pos2(x, y + 18.0), Align2::LEFT_TOP, why.map_or("", |w| w.words()), theme::body(12.5), theme::FAINT);
                }
            });
            y += tall;
        }
        y + 20.0
    }

    fn answer(&mut self, ui: &Ui, text: &str, p: &Progress) {
        match text {
            "Pause" | "Keep for later" => self.core.set_sending(send::State::Paused),
            "Go on" | "Send the rest" => self.core.set_sending(send::State::Sending),
            "Stop" => self.show_card(Card::Stop),
            "Copy the link" => {
                ui.ctx().copy_text(p.to.link.clone());
                self.say("The link is copied".into());
            }
            "Another chat" => {
                let left = self.core.store.get().sending.as_ref().map(Job::rest).unwrap_or_default();
                self.send.choice = Choice { source: Source::Rest(left), ..Default::default() };
                self.show_card(Card::To);
            }
            _ => drop(self.core.forget_sending()),
        }
        ui.ctx().request_repaint();
    }
}

fn about(r: &Room) -> String {
    match r.kind {
        Kind::Me => "Only you".into(),
        Kind::Person => "Person".into(),
        Kind::Group if r.members > 1 => format!("Group \u{b7} {} members", num(r.members as usize)),
        Kind::Group => "Group".into(),
        Kind::Channel if r.members > 1 => format!("Channel \u{b7} {} subscribers", num(r.members as usize)),
        Kind::Channel => "Channel".into(),
    }
}

fn resolutions(want: Want, all: &[Piece], extra: usize) -> String {
    let free = || all.iter().filter(|p| !p.locked);
    let (n, name) = (free().count(), want.name());
    let have = free().filter(|p| p.quality == name).count();
    match (want, have) {
        (Want::All, _) if extra == 0 => "None of them has a second copy.".into(),
        (Want::All, _) => format!("With {} extra {} of the same videos.", num(extra), if extra == 1 { "copy" } else { "copies" }),
        (_, h) if h == n && n == 1 => format!("It is in {name}."),
        (_, h) if h == n => format!("All of them are in {name}."),
        (_, 0) => format!("There is no {name} copy: the closest one is sent."),
        (_, h) => format!("{} in {name}. {} {} no {name} copy: the closest one is sent.", num(h), num(n - h), if n - h == 1 { "has" } else { "have" }),
    }
}

fn button(ui: &mut Ui, r: Rect, text: &str, strong: bool) -> bool {
    let resp = ui.interact(r, ui.scope_id().with(("sending button", text)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    let t = lift(ui, &resp, parts::keys(ui));
    let fill = if strong { parts::mix(Color32::from_gray(236), Color32::WHITE, t) } else { Color32::from_white_alpha(26 + (26.0 * t) as u8) };
    ui.painter().rect_filled(r, r.height() / 2.0, fill);
    parts::halo(ui, &resp, r, r.height() / 2.0);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, theme::strong(14.0), if strong { theme::INK } else { theme::TEXT });
    resp.clicked()
}

fn arc(p: &egui::Painter, c: Pos2, radius: f32, part: f32, pen: Stroke) {
    let n = (part.clamp(0.0, 1.0) * 40.0).ceil() as usize;
    if n > 0 {
        let at = |i: usize| {
            let a = part.min(1.0) * std::f32::consts::TAU * i as f32 / n as f32 - std::f32::consts::FRAC_PI_2;
            c + vec2(a.cos(), a.sin()) * radius
        };
        p.line((0..=n).map(at).collect(), pen);
    }
}

fn in_view(view: Rect, tall: f32, n: usize) -> std::ops::Range<usize> {
    let from = (view.top() / tall).floor().max(0.0) as usize;
    from.saturating_sub(1).min(n)..((view.bottom() / tall).ceil().max(0.0) as usize + 1).min(n)
}

fn scroll(ui: &mut Ui, area: Rect, id: impl std::hash::Hash + std::fmt::Debug, tall: f32, add: impl FnOnce(&mut Ui, Pos2, Rect, f32)) {
    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(area));
        ScrollArea::vertical().id_salt(id).auto_shrink(false).show_viewport(ui, |ui, view| {
            let origin = ui.max_rect().min;
            ui.set_height(tall);
            add(ui, origin, view, area.width() - if tall > area.height() { 10.0 } else { 0.0 });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_times_read_well() {
        assert_eq!([0, 999, 1000, 1438, 1234567].map(num), ["0", "999", "1,000", "1,438", "1,234,567"]);
        assert_eq!((many(1, "video"), many(2, "video")), ("1 video".into(), "2 videos".into()));
        assert_eq!([10, 70, 600, 7200, 9000].map(long), ["under a minute", "about 1 min", "about 10 min", "about 2 hours", "about 2.5 hours"]);
        assert_eq!((countdown(42), countdown(3700)), ("0:42".into(), "1:01:40".into()));
        assert_eq!((much(5_000_000), much(12_400_000_000), much(1_471_000_000_000)), ("5 MB".into(), "12 GB".into(), "1.5 TB".into()));
    }

    #[test]
    fn a_chat_is_found_by_any_of_its_words() {
        assert!(finds("The Old Harbour", "har") && finds("The Old Harbour", " the old ") && finds("x", ""));
        assert!(!finds("The Old Harbour", "bour") && !finds("", "a"));
    }

    #[test]
    fn what_the_resolutions_come_to_is_said() {
        let p = |q: &str, locked| Piece { quality: q.into(), locked, ..Default::default() };
        let all = [p("1080p", false), p("720p", false), p("4K", true)];
        assert_eq!(resolutions(Want::Full, &all, 0), "1 in 1080p. 1 has no 1080p copy: the closest one is sent.");
        assert_eq!(resolutions(Want::Full, &all[..1], 0), "It is in 1080p.");
        assert_eq!(resolutions(Want::Uhd, &all, 0), "There is no 4K copy: the closest one is sent.");
        assert_eq!(resolutions(Want::All, &all, 3), "With 3 extra copies of the same videos.");
    }

    #[test]
    fn only_what_is_in_view_is_drawn() {
        let view = |a: f32, b: f32| Rect::from_min_max(pos2(0.0, a), pos2(1.0, b));
        assert_eq!(in_view(view(0.0, 100.0), 50.0, 10), 0..3);
        assert_eq!(in_view(view(200.0, 300.0), 50.0, 10), 3..7);
        assert_eq!(in_view(view(-500.0, -100.0), 50.0, 10), 0..1);
        assert!(in_view(view(900.0, 999.0), 50.0, 3).is_empty());
    }
}

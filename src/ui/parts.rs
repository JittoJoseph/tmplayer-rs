//! The pieces every screen is made of.

use std::sync::Arc;

use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Galley, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2};

use super::motion;
use super::theme::{self, icon};

/// A page being laid out from top to bottom. Everything on it is placed by hand, which lets a row
/// reach past the margins and keeps what is off the screen from costing anything.
pub struct Flow {
    pub origin: Pos2,
    pub width: f32,
    pub gutter: f32,
    pub y: f32,
    /// What is on screen.
    pub screen: Rect,
    /// The page's own colour, which pictures fade into.
    pub ground: Color32,
    /// How far the page is still below its place, which its large pictures are not.
    pub rise: f32,
}

impl Flow {
    pub fn at(&self, x: f32) -> Pos2 {
        self.origin + vec2(x, self.y)
    }

    pub fn inner(&self) -> f32 {
        self.width - self.gutter * 2.0
    }
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()), f(a.a(), b.a()))
}

fn quad(p: &Painter, r: Rect, c: [Color32; 4]) {
    let mut m = egui::Mesh::default();
    for (at, c) in [r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()].into_iter().zip(c) {
        m.colored_vertex(at, c);
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(1, 2, 3);
    p.add(m);
}

/// `c` coming in over `r` from nothing, along an S curve so neither end shows as a line.
pub fn fade(p: &Painter, r: Rect, c: Color32, from: Align2) {
    const STEPS: usize = 10;
    let curve = |t: f32| t * t * (3.0 - 2.0 * t);
    for i in 0..STEPS {
        let (a, b) = (i as f32 / STEPS as f32, (i + 1) as f32 / STEPS as f32);
        let (ca, cb) = (c.gamma_multiply(curve(a)), c.gamma_multiply(curve(b)));
        // `a` is the clear end.
        match from {
            Align2::CENTER_BOTTOM => quad(p, Rect::from_x_y_ranges(r.x_range(), r.top() + r.height() * a..=r.top() + r.height() * b), [ca, ca, cb, cb]),
            Align2::CENTER_TOP => quad(p, Rect::from_x_y_ranges(r.x_range(), r.bottom() - r.height() * b..=r.bottom() - r.height() * a), [cb, cb, ca, ca]),
            _ => quad(p, Rect::from_x_y_ranges(r.right() - r.width() * b..=r.right() - r.width() * a, r.y_range()), [cb, ca, cb, ca]),
        }
    }
}

pub fn words(p: &Painter, text: &str, font: FontId, ink: Color32, width: f32, rows: usize) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::simple(text.into(), font, ink, width.max(1.0));
    job.wrap.max_rows = rows;
    // One line is cut in the middle of a word, which shows more of it.
    job.wrap.break_anywhere = rows == 1;
    p.layout_job(job)
}

/// A picture filling `r`, its overhang cut off: evenly at the sides, and mostly from below, where
/// pictures have less to lose.
pub fn cover(ui: &Ui, r: Rect, t: &egui::TextureHandle, round: CornerRadius, tint: Color32) {
    let size = t.resolution_vec2();
    let (have, want) = (size.x / size.y.max(1.0), r.width() / r.height().max(1.0));
    let uv = if have > want {
        let w = want / have;
        Rect::from_min_max(pos2((1.0 - w) / 2.0, 0.0), pos2((1.0 + w) / 2.0, 1.0))
    } else {
        let h = have / want;
        let top = (1.0 - h) * 0.28;
        Rect::from_min_max(pos2(0.0, top), pos2(1.0, top + h))
    };
    egui::Image::new(t).uv(uv).corner_radius(round).tint(tint).paint_at(ui, r);
}

/// A length of whole pixels, so that what ends there has no soft edge.
pub fn whole(ui: &Ui, length: f32) -> f32 {
    let scale = ui.ctx().pixels_per_point();
    (length * scale).round() / scale
}

/// How much there is of a picture that had to be waited for: it comes in over what stood in its
/// place. One that was there from the start is there at once.
pub fn come(ui: &Ui, id: egui::Id, there: bool) -> f32 {
    motion::both(ui.ctx().animate_bool_with_time(id.with("came"), there, 0.3))
}

/// 0 at rest, 1 under the pointer or the keyboard, and on its way between.
pub fn lift(ui: &Ui, r: &Response, keys: bool) -> f32 {
    let t = ui.ctx().animate_bool_with_time(r.id.with("lift"), if keys { r.has_focus() } else { r.hovered() }, 0.16);
    1.0 - (1.0 - t) * (1.0 - t)
}

/// A card's picture grown a little, with the shadow and the ring that say it is the one.
pub fn raised(ui: &Ui, pic: Rect, t: f32) -> Rect {
    let r = Rect::from_center_size(pic.center(), pic.size() * (1.0 + 0.045 * t));
    if t > 0.01 {
        let shadow = egui::Shadow { offset: [0, 10], blur: 28, spread: 0, color: Color32::from_black_alpha((150.0 * t) as u8) };
        ui.painter().add(shadow.as_shape(r, theme::ROUND));
    }
    r
}

pub fn ring(ui: &Ui, r: Rect, t: f32) {
    if t > 0.01 {
        ui.painter().rect_stroke(r, theme::ROUND, Stroke::new(2.5, Color32::WHITE.gamma_multiply(t)), StrokeKind::Outside);
    }
}

/// A rounded button with words in it, white for the one thing most likely wanted. Returns its
/// response; its width follows the words.
pub fn pill(ui: &mut Ui, at: Pos2, mark: &str, text: &str, strong: bool, keys: bool) -> Response {
    let p = ui.painter().clone();
    let ink = if strong { theme::INK } else { theme::TEXT };
    let g = p.layout_no_wrap(text.into(), theme::strong(15.5), ink);
    let head = if mark.is_empty() { 0.0 } else { 26.0 };
    let r = Rect::from_min_size(at, vec2(g.size().x + head + 48.0, 48.0));
    let resp = ui.interact(r, ui.scope_id().with(("pill", mark, at.x as i32, at.y as i32 / 400, text.len())), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    let t = lift(ui, &resp, keys);
    let r = r.expand(1.5 * t);
    let fill = if strong { mix(Color32::from_gray(236), Color32::WHITE, t) } else { Color32::from_white_alpha(34 + (30.0 * t) as u8) };
    p.rect_filled(r, r.height() / 2.0, fill);
    if keys && resp.has_focus() {
        p.rect_stroke(r.expand(3.0), r.height() / 2.0 + 3.0, Stroke::new(2.0, Color32::WHITE), StrokeKind::Outside);
    }
    // What opens a menu has its mark at the end.
    let opens = mark == icon::DOWN;
    if opens {
        p.text(pos2(r.right() - 27.0, r.center().y + 1.0), Align2::CENTER_CENTER, mark, theme::icons(11.0), ink);
    } else if !mark.is_empty() {
        p.text(pos2(r.left() + 31.0, r.center().y), Align2::CENTER_CENTER, mark, theme::icons(16.0), ink);
    }
    p.galley(pos2(r.left() + 24.0 + if opens { 0.0 } else { head }, r.center().y - g.size().y / 2.0), g, ink);
    resp
}

/// A round button over artwork.
pub fn disc(ui: &mut Ui, at: Pos2, size: f32, mark: &str, tip: &str, on: bool, keys: bool) -> Response {
    let r = Rect::from_center_size(at, Vec2::splat(size));
    let resp = ui.interact(r, ui.scope_id().with(("disc", tip, at.x as i32)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    let t = lift(ui, &resp, keys);
    let p = ui.painter();
    let fill = if on { Color32::from_gray(236) } else { Color32::from_white_alpha(34 + (34.0 * t) as u8) };
    p.circle_filled(r.center(), size / 2.0 * (1.0 + 0.05 * t), fill);
    if keys && resp.has_focus() {
        p.circle_stroke(r.center(), size / 2.0 + 4.0, Stroke::new(2.0, Color32::WHITE));
    }
    p.text(r.center(), Align2::CENTER_CENTER, mark, theme::icons(size * 0.36), if on { theme::INK } else { theme::TEXT });
    resp.on_hover_text(tip)
}

/// A few words on a dark patch in the corner of a picture. Returns the patch.
pub fn badge(p: &Painter, text: &str, font: FontId, at: Pos2, to_left: bool, fill: Color32, ink: Color32) -> Rect {
    let g = p.layout_no_wrap(text.into(), font, ink);
    let size = vec2(g.size().x + 14.0, 22.0);
    let r = if to_left { Rect::from_min_size(pos2(at.x - size.x, at.y), size) } else { Rect::from_min_size(at, size) };
    p.rect_filled(r, 6.0, fill);
    p.galley(r.center() - g.size() / 2.0, g, ink);
    r
}

pub fn progress(p: &Painter, r: Rect, part: f32) {
    p.rect_filled(r, r.height() / 2.0, Color32::from_white_alpha(70));
    p.rect_filled(Rect::from_min_size(r.min, vec2((r.width() * part.clamp(0.0, 1.0)).max(r.height()), r.height())), r.height() / 2.0, theme::ACCENT);
}

/// The stand-in for a card on its way.
pub fn hole(ui: &Ui, r: Rect) {
    let t = ui.input(|i| i.time);
    let pulse = 0.5 + 0.5 * ((t * 2.2 - r.left() as f64 * 0.004).sin() as f32);
    ui.painter().rect_filled(r, theme::ROUND, Color32::from_white_alpha(9 + (9.0 * pulse) as u8));
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

/// How long ago, in whole days and up.
pub fn ago(seconds: i64) -> String {
    let many = |n: i64, what: &str| if n == 1 { format!("1 {what} ago") } else { format!("{n} {what}s ago") };
    match seconds / 86_400 {
        ..=0 => "Today".into(),
        1 => "Yesterday".into(),
        d @ 2..=29 => many(d, "day"),
        d @ 30..=364 => many(d / 30, "month"),
        d => many(d / 365, "year"),
    }
}

/// Whether the viewer goes about with the keys, which is when things show that they have the focus.
pub fn keys(ui: &Ui) -> bool {
    ui.data(|d| d.get_temp(egui::Id::unique("keys"))).unwrap_or(false)
}

pub fn set_keys(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("keys"), on));
}

/// The ring around what has the focus.
pub fn halo(ui: &Ui, resp: &Response, r: Rect, round: f32) {
    if keys(ui) && resp.has_focus() {
        ui.painter().rect_stroke(r.expand(3.0), round + 3.0, Stroke::new(2.0, Color32::WHITE), StrokeKind::Outside);
    }
}

/// One choice out of two or three, side by side. Returns the one clicked, and how wide they are.
pub fn segments(ui: &mut Ui, at: Pos2, names: &[&str], now: usize) -> (Option<usize>, f32) {
    let p = ui.painter().clone();
    let wide: Vec<f32> = names.iter().map(|n| p.layout_no_wrap((*n).into(), theme::strong(14.0), theme::TEXT).size().x + 32.0).collect();
    let all = Rect::from_min_size(at, vec2(wide.iter().sum::<f32>() + 6.0, 38.0));
    p.rect_filled(all, 12.0, Color32::from_white_alpha(16));
    let mut x = at.x + 3.0;
    let mut picked = None;
    for (i, (n, w)) in names.iter().zip(wide).enumerate() {
        let r = Rect::from_min_size(pos2(x, at.y + 3.0), vec2(w, 32.0));
        x += w;
        let resp = ui.interact(r, ui.scope_id().with(("segment", n)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, i == now, *n));
        let t = lift(ui, &resp, keys(ui));
        if i == now {
            p.rect_filled(r, 9.0, Color32::from_white_alpha(44));
        }
        halo(ui, &resp, r.shrink(2.0), 8.0);
        p.text(r.center(), Align2::CENTER_CENTER, n, theme::strong(14.0), if i == now { theme::TEXT } else { mix(theme::FAINT, theme::TEXT, t) });
        if resp.clicked() && i != now {
            picked = Some(i);
        }
    }
    (picked, all.width())
}

/// How wide [`segments`] will be.
pub fn segments_width(ui: &Ui, names: &[&str]) -> f32 {
    names.iter().map(|n| ui.painter().layout_no_wrap((*n).into(), theme::strong(14.0), theme::TEXT).size().x + 32.0).sum::<f32>() + 6.0
}

/// Words that open a menu. They stand on the page like a heading, in white once something is chosen.
/// `name` stays the same when the words change.
pub fn selector(ui: &mut Ui, name: &str, at: Pos2, text: &str, size: f32, on: bool) -> Response {
    let p = ui.painter().clone();
    let g = p.layout_no_wrap(text.into(), theme::strong(size), Color32::PLACEHOLDER);
    let r = Rect::from_min_size(at, vec2(g.size().x + 44.0, 38.0));
    let resp = ui.interact(r, ui.scope_id().with(("selector", name)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    let t = if open { 1.0 } else { lift(ui, &resp, keys(ui)) };
    p.rect_filled(r, 12.0, Color32::from_white_alpha((24.0 * t) as u8));
    halo(ui, &resp, r, 12.0);
    let ink = if on { theme::TEXT } else { mix(theme::SOFT, theme::TEXT, t) };
    p.galley(pos2(r.left() + 12.0, r.center().y - g.size().y / 2.0), g, ink);
    p.text(pos2(r.right() - 18.0, r.center().y + 1.5), Align2::CENTER_CENTER, icon::DOWN, theme::icons(10.0), ink);
    resp
}

/// How wide [`selector`] will be.
pub fn selector_width(ui: &Ui, text: &str, size: f32) -> f32 {
    ui.painter().layout_no_wrap(text.into(), theme::strong(size), theme::TEXT).size().x + 44.0
}

/// A selector over names, laid out in columns so that all of them are in sight. The first stands
/// for no choice.
pub fn filter(ui: &mut Ui, at: Pos2, any: &str, names: &[String], now: &mut Option<String>) -> f32 {
    let resp = selector(ui, any, at, now.as_deref().unwrap_or(any), 16.0, now.is_some());
    let all: Vec<&str> = [any].into_iter().chain(names.iter().map(String::as_str)).collect();
    let chosen = now.as_ref().and_then(|n| names.iter().position(|x| x == n)).map_or(0, |i| i + 1);
    if let Some(i) = choose(ui, &resp, &all, chosen, 6, 200.0) {
        *now = i.checked_sub(1).map(|i| names[i].clone());
    }
    resp.rect.width()
}

/// Opens names in columns of about `rows` under `resp`. Returns the one clicked.
pub fn choose(ui: &Ui, resp: &Response, names: &[&str], now: usize, rows: usize, wide: f32) -> Option<usize> {
    let items: Vec<(&str, String, bool)> = names.iter().enumerate().map(|(i, n)| (*n, String::new(), i == now)).collect();
    let mut picked = None;
    let columns = columns(ui, items.len(), rows, wide);
    menu(resp, wide * columns as f32, |ui| picked = grid(ui, &items, columns, wide));
    picked
}

/// The same for any number of them at once: names, a little more, and whether each is chosen. It
/// stays open until a click beside it.
pub fn choose_many(ui: &Ui, resp: &Response, items: &[(&str, String, bool)], rows: usize, wide: f32) -> Option<usize> {
    let mut picked = None;
    let columns = columns(ui, items.len(), rows, wide);
    popup(resp, egui::PopupCloseBehavior::CloseOnClickOutside, wide * columns as f32, |ui| picked = grid(ui, items, columns, wide));
    picked
}

fn columns(ui: &Ui, count: usize, rows: usize, wide: f32) -> usize {
    let most = ((ui.ctx().content_rect().width() - 60.0) / wide).floor().max(1.0) as usize;
    count.div_ceil(rows.max(1)).clamp(1, most)
}

fn grid(ui: &mut Ui, items: &[(&str, String, bool)], columns: usize, wide: f32) -> Option<usize> {
    let rows = items.len().div_ceil(columns).max(1);
    let (all, _) = ui.allocate_exact_size(vec2(wide * columns as f32, rows as f32 * ITEM), Sense::hover());
    let mut picked = None;
    for (i, (n, more, on)) in items.iter().enumerate() {
        let r = Rect::from_min_size(all.min + vec2((i / rows) as f32 * wide, (i % rows) as f32 * ITEM), vec2(wide, ITEM));
        if item(ui, r, "", n, more, Some(*on)) {
            picked = Some(i);
        }
    }
    picked
}

/// What everything that opens over a page lies on.
pub fn surface() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(Stroke::new(1.0, Color32::from_white_alpha(18)))
        .corner_radius(14.0)
        .inner_margin(8.0)
        .shadow(egui::Shadow { offset: [0, 12], blur: 40, spread: 0, color: Color32::from_black_alpha(150) })
}

/// From 0 to 1 while something that has just opened comes in, and whether this is its first moment.
pub fn arrive(ui: &Ui, id: egui::Id) -> (f32, bool) {
    let (now, pass) = (ui.input(|i| i.time), ui.ctx().cumulative_pass_nr());
    let (since, last) = ui.data(|d| d.get_temp::<(f64, u64)>(id)).unwrap_or((now, 0));
    let first = pass > last + 1;
    let since = if first { now } else { since };
    ui.data_mut(|d| d.insert_temp(id, (since, pass)));
    let t = ((now - since) / 0.2).clamp(0.0, 1.0) as f32;
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    (1.0 - (1.0 - t).powi(3), first)
}

/// What is inside a popup: the surface, coming in, with the focus on the choice made before.
fn inside(ui: &mut Ui, width: f32, over: bool, add: impl FnOnce(&mut Ui)) {
    // What was picked where nothing closes by it does not count here.
    picked(ui.ctx());
    let (t, first) = arrive(ui, ui.scope_id().with("arrive"));
    ui.set_opacity(t);
    let place = egui::Id::unique("first in menu");
    if first {
        ui.data_mut(|d| d.remove::<(egui::Id, bool)>(place));
    }
    let tall = (ui.ctx().content_rect().height() * 0.66).max(160.0);
    // One that opens from another menu stands off it.
    let on = if over { surface().fill(Color32::from_rgb(43, 43, 47)) } else { surface() };
    on.show(ui, |ui| {
        ui.set_width(width);
        ui.set_max_height(tall);
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().max_height(tall).show(ui, add);
    });
    // One opened with the mouse gives the keys their place once they are used.
    let given = egui::Id::unique("menu has the focus");
    let had = !first && ui.data(|d| d.get_temp(given)).unwrap_or(false);
    if keys(ui) && !had {
        if let Some((id, _)) = ui.data(|d| d.get_temp::<(egui::Id, bool)>(place)) {
            ui.memory_mut(|m| m.request_focus(id));
        }
    }
    let now = keys(ui);
    ui.data_mut(|d| d.insert_temp(given, now));
}

/// Opens under what `resp` is of when that is clicked, and closes with a choice.
pub fn menu(resp: &Response, width: f32, add: impl FnOnce(&mut Ui)) {
    popup(resp, egui::PopupCloseBehavior::CloseOnClick, width, add);
}

fn popup(resp: &Response, close: egui::PopupCloseBehavior, width: f32, add: impl FnOnce(&mut Ui)) {
    let id = egui::Popup::default_response_id(resp);
    let before = egui::Popup::is_id_open(&resp.ctx, id);
    // At the right of the window it ends where its button does, unless that is in a menu itself.
    let over = resp.layer_id.order == egui::Order::Foreground;
    let end = resp.rect.center().x > resp.ctx.content_rect().center().x && !over;
    let align = if end { egui::RectAlign::BOTTOM_END } else { egui::RectAlign::BOTTOM_START };
    egui::Popup::menu(resp).align(align).close_behavior(close).gap(8.0).frame(egui::Frame::NONE).show(|ui| inside(ui, width, over, add));
    if picked(&resp.ctx) && close == egui::PopupCloseBehavior::CloseOnClick {
        egui::Popup::close_id(&resp.ctx, id);
    }
    // The keys go on from where they were.
    let now = egui::Popup::is_id_open(&resp.ctx, id);
    if before && !now {
        motion::left(&resp.ctx, egui::LayerId::new(egui::Order::Foreground, id));
    }
    if before && !now && resp.ctx.data(|d| d.get_temp(egui::Id::unique("keys"))).unwrap_or(false) {
        resp.request_focus();
    }
}

/// Opens at the pointer with the other mouse button.
pub fn context(resp: &Response, add: impl FnOnce(&mut Ui)) {
    let id = egui::Popup::default_response_id(resp);
    let before = egui::Popup::is_id_open(&resp.ctx, id);
    egui::Popup::context_menu(resp).frame(egui::Frame::NONE).show(|ui| {
        inside(ui, 268.0, false, add);
        if picked(ui.ctx()) {
            ui.close();
        }
    });
    if before && !egui::Popup::is_id_open(&resp.ctx, id) {
        motion::left(&resp.ctx, egui::LayerId::new(egui::Order::Foreground, id));
    }
}

/// Whether a line was just picked, which closes its menu with the keys too.
fn picked(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(egui::Id::unique("picked in menu"))).is_some()
}

/// How tall a line of a menu is.
pub const ITEM: f32 = 38.0;

/// A line of a menu: a mark, what it is, and a little more at the end. `on` is for one of several
/// choices, which all leave room in front for the tick of the chosen one.
fn item(ui: &mut Ui, r: Rect, mark: &str, text: &str, more: &str, on: Option<bool>) -> bool {
    let (choice, on) = (on.is_some(), on == Some(true));
    // By its place in the menu, for the menu itself moves while it finds its own.
    let place = (r.min - ui.max_rect().min).round();
    let resp = ui.interact(r, ui.scope_id().with(("item", text, place.x as i32, place.y as i32)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, text));
    let place = egui::Id::unique("first in menu");
    ui.data_mut(|d| {
        let had = d.get_temp::<(egui::Id, bool)>(place);
        if had.is_none_or(|(_, chosen)| on && !chosen) {
            d.insert_temp(place, (resp.id, on));
        }
    });
    let p = ui.painter().clone();
    let lit = if keys(ui) { resp.has_focus() } else { resp.hovered() };
    if lit {
        p.rect_filled(r, 8.0, Color32::from_white_alpha(22));
    }
    let ink = if lit || on { theme::TEXT } else { theme::SOFT };
    let left = if choice { 36.0 } else if mark.is_empty() { 14.0 } else { 44.0 };
    if !mark.is_empty() {
        p.text(pos2(r.left() + 22.0, r.center().y), Align2::CENTER_CENTER, mark, theme::icons(15.0), ink);
    }
    let mut right = r.right() - 14.0;
    if on {
        p.text(pos2(r.left() + 19.0, r.center().y + 1.0), Align2::CENTER_CENTER, icon::CHECK, theme::icons(13.0), theme::TEXT);
    }
    if !more.is_empty() {
        let g = p.layout_no_wrap(more.into(), theme::body(13.0), theme::FAINT);
        right -= g.size().x;
        p.galley(pos2(right, r.center().y - g.size().y / 2.0), g, theme::FAINT);
        right -= 12.0;
    }
    let g = words(&p, text, if on { theme::strong(14.5) } else { theme::body(14.5) }, ink, right - r.left() - left, 1);
    p.galley(pos2(r.left() + left, r.center().y - g.size().y / 2.0), g, ink);
    if resp.clicked() {
        ui.data_mut(|d| d.insert_temp(egui::Id::unique("picked in menu"), true));
    }
    resp.clicked()
}

fn next_line(ui: &mut Ui) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), ITEM), Sense::hover()).0
}

/// A line of a menu of choices.
pub fn option(ui: &mut Ui, text: &str, more: &str, on: bool) -> bool {
    let r = next_line(ui);
    item(ui, r, "", text, more, Some(on))
}

/// A line of a menu of things to do.
pub fn action(ui: &mut Ui, mark: &str, text: &str, more: &str) -> bool {
    let r = next_line(ui);
    item(ui, r, mark, text, more, None)
}

/// The name of a menu that opened from another, which leads back there.
pub fn head(ui: &mut Ui, text: &str) -> bool {
    let r = next_line(ui);
    let clicked = item(ui, r, icon::LEFT, text, "", None);
    ui.add_space(4.0);
    clicked
}

/// What the lines under it are.
pub fn title(ui: &mut Ui, text: &str) {
    let r = next_line(ui);
    ui.painter().text(pos2(r.left() + 14.0, r.center().y), Align2::LEFT_CENTER, text, theme::strong(15.5), theme::TEXT);
}

/// Values from low to high side by side, as wide as the menu. Returns the one clicked.
pub fn steps(ui: &mut Ui, names: &[String], now: Option<usize>) -> Option<usize> {
    let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    let all = all.shrink2(vec2(6.0, 2.0));
    let p = ui.painter().clone();
    p.rect_filled(all, 9.0, Color32::from_white_alpha(14));
    let wide = all.width() / names.len().max(1) as f32;
    let mut picked = None;
    for (i, n) in names.iter().enumerate() {
        let r = Rect::from_min_size(all.min + vec2(i as f32 * wide, 0.0), vec2(wide, all.height()));
        let resp = ui.interact(r, ui.scope_id().with(("step", n)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, now == Some(i), n));
        let t = lift(ui, &resp, keys(ui));
        if now == Some(i) {
            p.rect_filled(r.shrink(3.0), 7.0, Color32::from_white_alpha(235));
        } else {
            p.rect_filled(r.shrink(3.0), 7.0, Color32::from_white_alpha((22.0 * t) as u8));
        }
        let ink = if now == Some(i) { theme::INK } else { mix(theme::SOFT, theme::TEXT, t) };
        p.text(r.center(), Align2::CENTER_CENTER, n, theme::strong(13.0), ink);
        if resp.clicked() {
            picked = Some(i);
        }
    }
    picked
}

/// A value with a button on either side of it. Returns which way it was pressed.
pub fn nudge(ui: &mut Ui, text: &str, value: &str) -> f64 {
    let r = next_line(ui);
    let p = ui.painter().clone();
    p.text(pos2(r.left() + 14.0, r.center().y), Align2::LEFT_CENTER, text, theme::body(14.5), theme::SOFT);
    let mut way = 0.0;
    for (x, sign, by) in [(r.right() - 20.0, "+", 1.0), (r.right() - 108.0, "\u{2212}", -1.0)] {
        let b = Rect::from_center_size(pos2(x, r.center().y), vec2(28.0, 28.0));
        let resp = ui.interact(b, ui.scope_id().with(("nudge", text, sign)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{text} {sign}")));
        let t = lift(ui, &resp, keys(ui));
        p.circle_filled(b.center(), 14.0, Color32::from_white_alpha(16 + (26.0 * t) as u8));
        p.text(b.center() - vec2(0.0, 0.5), Align2::CENTER_CENTER, sign, theme::strong(16.0), theme::TEXT);
        if resp.clicked() {
            way = by;
        }
    }
    p.text(pos2(r.right() - 64.0, r.center().y), Align2::CENTER_CENTER, value, theme::strong(13.5), theme::TEXT);
    way
}

/// A line between two parts of a menu.
pub fn rule(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 13.0), Sense::hover());
    ui.painter().hline(r.x_range().shrink(10.0), r.center().y, Stroke::new(1.0, Color32::from_white_alpha(20)));
}

/// A quiet button that ends at `right`.
pub fn plain(ui: &mut Ui, right: f32, middle: f32, text: &str, ink: Color32) -> Response {
    let p = ui.painter().clone();
    let g = p.layout_no_wrap(text.into(), theme::strong(14.0), ink);
    let r = Rect::from_min_max(pos2(right - g.size().x - 32.0, middle - 18.0), pos2(right, middle + 18.0));
    let resp = ui.interact(r, ui.scope_id().with(("plain", text, middle as i32)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    let t = lift(ui, &resp, keys(ui));
    p.rect_filled(r, 12.0, Color32::from_white_alpha(22 + (26.0 * t) as u8));
    halo(ui, &resp, r, 12.0);
    p.galley(pos2(r.left() + 16.0, middle - g.size().y / 2.0), g, ink);
    resp
}

/// A search field as wide as `r`.
pub fn field(ui: &mut Ui, r: Rect, text: &mut String, hint: &str) -> Response {
    let p = ui.painter().clone();
    p.rect_filled(r, r.height() / 2.0, Color32::from_white_alpha(24));
    p.text(pos2(r.left() + 24.0, r.center().y), Align2::CENTER_CENTER, icon::SEARCH, theme::icons(16.0), theme::SOFT);
    let inner = Rect::from_min_max(pos2(r.left() + 44.0, r.top()), pos2(r.right() - 20.0, r.bottom()));
    let edit = egui::TextEdit::singleline(text)
        .hint_text(egui::RichText::new(hint).color(theme::FAINT))
        .frame(egui::Frame::NONE)
        .font(theme::body(16.0))
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(inner.width());
    let resp = ui.put(inner, edit);
    if resp.has_focus() {
        p.rect_stroke(r, r.height() / 2.0, Stroke::new(1.5, Color32::from_white_alpha(110)), StrokeKind::Inside);
    }
    resp
}

pub fn minutes(m: u32) -> String {
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// The sign that a video is waited for, and after a while what for.
pub fn wait(ui: &Ui, full: Rect, strength: f32, why: &str) {
    const LONG: f32 = 8.0;
    let (id, pass, now) = (egui::Id::unique("waited for"), ui.ctx().cumulative_pass_nr(), std::time::Instant::now());
    // Not drawn in the last frame, it is another wait.
    let since = ui.ctx().data(|d| d.get_temp::<(std::time::Instant, u64)>(id)).filter(|(_, last)| last + 1 >= pass).map_or(now, |w| w.0);
    ui.ctx().data_mut(|d| d.insert_temp(id, (since, pass)));
    egui::Spinner::new().size(46.0).color(theme::TEXT.gamma_multiply(strength)).paint_at(ui, Rect::from_center_size(full.center(), vec2(46.0, 46.0)));
    let words = motion::both((since.elapsed().as_secs_f32() - LONG) / 0.4) * strength;
    if words > 0.0 {
        let g = ui.painter().layout(why.into(), theme::strong(15.0), theme::TEXT.gamma_multiply(words), (full.width() - 48.0).clamp(120.0, 440.0));
        let r = Rect::from_center_size(pos2(full.center().x, full.center().y + 62.0 + g.size().y / 2.0), g.size() + vec2(32.0, 18.0));
        ui.painter().rect_filled(r, 14.0, theme::glass(0.7).gamma_multiply(words));
        ui.painter().galley(r.center() - g.size() / 2.0, g, theme::TEXT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_things() {
        assert_eq!((minutes(45), minutes(120), minutes(125)), ("45 min".into(), "2 h".into(), "2 h 5 min".into()));
        assert_eq!(mix(Color32::BLACK, Color32::WHITE, 0.5), Color32::from_rgb(128, 128, 128));
        assert_eq!(mix(Color32::BLACK, Color32::WHITE, 9.0), Color32::WHITE);
    }
}

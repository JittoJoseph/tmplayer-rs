//! The pieces every screen is made of.

use std::sync::Arc;

use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Galley, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2};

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

/// One choice out of a few, as a row of words. Returns the one clicked, and how wide they are.
pub fn chips(ui: &mut Ui, at: Pos2, names: &[String], now: usize, keys: bool) -> (Option<usize>, f32) {
    let mut x = at.x;
    let mut picked = None;
    for (i, n) in names.iter().enumerate() {
        let (resp, r) = chip(ui, pos2(x, at.y), n, "", i == now, keys);
        if resp.clicked() {
            picked = Some(i);
        }
        x = r.right() + 8.0;
    }
    (picked, x - 8.0 - at.x)
}

fn chip(ui: &mut Ui, at: Pos2, text: &str, mark: &str, on: bool, keys: bool) -> (Response, Rect) {
    let p = ui.painter().clone();
    let ink = if on { theme::INK } else { theme::TEXT };
    let g = p.layout_no_wrap(text.into(), theme::strong(14.0), ink);
    let tail = if mark.is_empty() { 0.0 } else { 20.0 };
    let r = Rect::from_min_size(at, vec2(g.size().x + 32.0 + tail, 36.0));
    let resp = ui.interact(r, ui.scope_id().with(("chip", text, at.x as i32)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, text));
    let t = lift(ui, &resp, keys);
    p.rect_filled(r, 18.0, if on { Color32::from_gray(236) } else { Color32::from_white_alpha(20 + (26.0 * t) as u8) });
    if keys && resp.has_focus() {
        p.rect_stroke(r.expand(3.0), 21.0, Stroke::new(2.0, Color32::WHITE), StrokeKind::Outside);
    }
    if !mark.is_empty() {
        p.text(pos2(r.right() - 20.0, r.center().y + 0.5), Align2::CENTER_CENTER, mark, theme::icons(10.0), ink);
    }
    p.galley(pos2(r.left() + 16.0, r.center().y - g.size().y / 2.0), g, ink);
    (resp, r)
}

/// A list that opens under its own button, where nothing chosen means everything. Returns how
/// wide the button is.
pub fn filter(ui: &mut Ui, at: Pos2, what: &str, names: &[String], now: &mut Option<String>, keys: bool) -> f32 {
    let (resp, r) = chip(ui, at, now.as_deref().unwrap_or(what), icon::DOWN, now.is_some(), keys);
    menu(&resp, |ui| {
        if option(ui, "Any", "", now.is_none()) {
            *now = None;
        }
        for n in names {
            if option(ui, n, "", now.as_ref() == Some(n)) {
                *now = Some(n.clone());
            }
        }
    });
    r.width()
}

/// Opens under what `resp` is of when that is clicked, and closes with a choice.
pub fn menu(resp: &Response, add: impl FnOnce(&mut Ui)) {
    egui::Popup::menu(resp).gap(8.0).show(|ui| {
        ui.set_width(250.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        egui::ScrollArea::vertical().max_height(420.0).show(ui, add);
    });
}

/// A line of a menu, with a tick if it is the one chosen and a little more at its end.
pub fn option(ui: &mut Ui, text: &str, more: &str, on: bool) -> bool {
    line(ui, text, more, on, 34.0)
}

/// A line of a menu of things to do, where nothing is ticked.
pub fn action(ui: &mut Ui, text: &str, more: &str) -> bool {
    line(ui, text, more, false, 14.0)
}

fn line(ui: &mut Ui, text: &str, more: &str, on: bool, left: f32) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, text));
    let p = ui.painter().with_clip_rect(r);
    if resp.hovered() || resp.has_focus() {
        p.rect_filled(r, 8.0, Color32::from_white_alpha(22));
    }
    if on {
        p.text(r.left_center() + vec2(17.0, 0.0), Align2::CENTER_CENTER, icon::CHECK, theme::icons(12.0), theme::TEXT);
    }
    let tail = p.layout_no_wrap(more.into(), theme::body(13.0), theme::FAINT);
    let room = r.width() - left - 12.0 - if more.is_empty() { 0.0 } else { tail.size().x + 12.0 };
    let g = words(&p, text, if on { theme::strong(14.0) } else { theme::body(14.0) }, theme::TEXT, room, 1);
    p.galley(pos2(r.left() + left, r.center().y - g.size().y / 2.0), g, theme::TEXT);
    p.galley(pos2(r.right() - 12.0 - tail.size().x, r.center().y - tail.size().y / 2.0), tail, theme::FAINT);
    resp.clicked()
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

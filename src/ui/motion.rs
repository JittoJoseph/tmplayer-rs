//! How things come, go and change. Everything that moves takes its time and its curve from here, so
//! that the whole app moves alike. Nothing moves for longer than it takes, and a window at rest
//! draws nothing.

use std::sync::atomic::{AtomicBool, Ordering};

use egui::emath::TSTransform;
use egui::epaint::ClippedShape;
use egui::{Color32, Context, FontId, Id, LayerId, Painter, Pos2, Shape, Ui};

/// How long a page takes to give way to another.
const TURN: f32 = 0.34;
/// How long what was closed stays in sight.
const LEAVE: f32 = 0.13;

/// The system was asked for less movement.
static CALM: AtomicBool = AtomicBool::new(false);

pub fn set_calm(calm: bool) {
    CALM.store(calm, Ordering::Relaxed);
}

pub fn calm() -> bool {
    CALM.load(Ordering::Relaxed)
}

/// Fast at first, and gently to its place.
pub fn out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Gently at both ends, for one picture becoming another.
pub fn both(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One step of `dt` seconds on the way between 0 and 1. It can turn around anywhere.
fn step(at: f32, on: bool, dt: f32, come: f32, go: f32) -> f32 {
    let (to, time) = if on { (1.0, come) } else { (0.0, go) };
    if time <= 0.0 {
        return to;
    }
    if on { (at + dt / time).min(1.0) } else { (at - dt / time).max(0.0) }
}

/// The time since the last frame. One that took long, or came after a rest, does not make anything jump.
fn passed(ctx: &Context) -> f32 {
    ctx.input(|i| i.stable_dt).min(1.0 / 30.0)
}

/// From 0 to 1 in `come` seconds while `on`, and back in `go`. What was never seen before is at 0.
pub fn travel(ctx: &Context, id: Id, on: bool, come: f32, go: f32) -> f32 {
    let pass = ctx.cumulative_pass_nr();
    let (before, last) = ctx.data(|d| d.get_temp::<(f32, u64)>(id)).unwrap_or((0.0, u64::MAX));
    let (come, go) = if calm() { (0.0, 0.0) } else { (come, go) };
    // Asked for twice in a frame, it moves once.
    let now = if last == pass { before } else { step(before, on, passed(ctx), come, go) };
    ctx.data_mut(|d| d.insert_temp(id, (now, pass)));
    if now != if on { 1.0 } else { 0.0 } {
        ctx.request_repaint();
    }
    now
}

/// The same with the curve for what comes in and goes.
pub fn ease(ctx: &Context, id: Id, on: bool, come: f32, go: f32) -> f32 {
    out(travel(ctx, id, on, come, go))
}

/// An icon at `at`, a part of its size. The size of the letters would fill the font's texture.
pub fn mark(p: &Painter, at: Pos2, icon: &str, font: FontId, ink: Color32, scale: f32) {
    if ink.a() == 0 {
        return;
    }
    let g = p.layout_no_wrap(icon.into(), font, ink);
    let mut s = Shape::galley(at - g.size() / 2.0, g, ink);
    s.transform(TSTransform::new(at.to_vec2() * (1.0 - scale), scale));
    p.add(s);
}

/// What a layer shows in this frame so far, from the `from`th shape on.
fn seen(ctx: &Context, layer: LayerId, from: usize, to: usize) -> Vec<ClippedShape> {
    ctx.graphics(|g| g.get(layer).map(|l| l.all_entries().take(to).skip(from).filter(|s| !matches!(s.shape, Shape::Noop)).cloned().collect())).unwrap_or_default()
}

/// All that this layer shows so far, to fade with `again`.
pub fn picture(ui: &Ui) -> Vec<ClippedShape> {
    seen(ui.ctx(), ui.layer_id(), 0, usize::MAX)
}

/// How many shapes a layer has so far.
pub fn count(ui: &Ui) -> usize {
    ui.ctx().graphics(|g| g.get(ui.layer_id()).map_or(0, |l| l.all_entries().len()))
}

/// Draws shapes once more, `strength` of them.
pub fn again(p: &Painter, shapes: &[ClippedShape], strength: f32) {
    let mut p = p.clone();
    p.set_opacity(strength);
    for s in shapes {
        p.with_clip_rect(s.clip_rect).add(s.shape.clone());
    }
}

/// One page giving way to another. The old one is not drawn anew for it: its last frame is kept and
/// fades, so the new one is there for the pointer and the keys at once.
pub struct Turn {
    at: f32,
    old: Vec<ClippedShape>,
    /// Up again, and not further in.
    pub back: bool,
    /// Out of a video, which was dark.
    pub dark: bool,
}

impl Turn {
    /// The first page comes out of nothing too.
    pub fn new() -> Turn {
        Turn { at: 0.0, old: vec![], back: false, dark: false }
    }

    /// Once at the start of a frame.
    pub fn go_on(&mut self, ctx: &Context) {
        if self.at < 1.0 {
            self.at = if CALM.load(Ordering::Relaxed) { 1.0 } else { step(self.at, true, passed(ctx), TURN, 0.0) };
        }
        if self.at < 1.0 {
            ctx.request_repaint();
        } else {
            self.old = vec![];
        }
    }

    /// From now on something else is shown. `old` is the part of this layer that goes.
    pub fn start(&mut self, ui: &Ui, old: Option<(usize, usize)>, dark: bool) {
        self.old = old.map(|(from, to)| seen(ui.ctx(), ui.layer_id(), from, to)).unwrap_or_default();
        (self.at, self.dark) = (0.0, dark);
        ui.ctx().request_repaint();
    }

    /// How much of the new one is there.
    pub fn new_one(&self) -> f32 {
        out(self.at)
    }

    /// How far it still is from its place.
    pub fn rise(&self) -> f32 {
        18.0 * (1.0 - self.new_one()) * if self.back { -1.0 } else { 1.0 }
    }

    /// Draws what is left of the old one.
    pub fn draw_old(&self, ui: &Ui) {
        if !self.old.is_empty() {
            again(ui.painter(), &self.old, 1.0 - both(self.at / 0.6));
        }
    }
}

#[derive(Clone)]
struct Left {
    layer: LayerId,
    shapes: std::sync::Arc<Vec<ClippedShape>>,
    at: f32,
}

/// A menu has just been closed. What it showed fades where it was.
pub fn left(ctx: &Context, layer: LayerId) {
    let shapes = seen(ctx, layer, 0, usize::MAX);
    if !shapes.is_empty() && !CALM.load(Ordering::Relaxed) {
        let id = Id::unique("closed menus");
        ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<Left>>(id).push(Left { layer, shapes: shapes.into(), at: 0.0 }));
        ctx.request_repaint();
    }
}

/// Draws the menus that were closed a moment ago. Once a frame, before anything opens.
pub fn leavings(ctx: &Context) {
    let id = Id::unique("closed menus");
    let mut all = ctx.data(|d| d.get_temp::<Vec<Left>>(id)).unwrap_or_default();
    if all.is_empty() {
        return;
    }
    let dt = passed(ctx);
    all.retain_mut(|l| {
        l.at = step(l.at, true, dt, LEAVE, 0.0);
        l.at < 1.0
    });
    for l in &all {
        again(&ctx.layer_painter(LayerId::new(l.layer.order, l.layer.id.with("closed"))), &l.shapes, 1.0 - both(l.at));
    }
    if !all.is_empty() {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(id, all));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_gets_there_and_can_turn_around() {
        let mut at = 0.0;
        for _ in 0..6 {
            at = step(at, true, 0.02, 0.2, 0.1);
        }
        assert!((at - 0.6).abs() < 1e-4);
        // Back from where it is, without a jump.
        at = step(at, false, 0.02, 0.2, 0.1);
        assert!((at - 0.4).abs() < 1e-4);
        assert_eq!((step(0.9, true, 5.0, 0.2, 0.1), step(0.1, false, 5.0, 0.2, 0.1)), (1.0, 0.0));
        // No time at all is no movement.
        assert_eq!((step(0.0, true, 0.0, 0.0, 0.0), step(1.0, false, 0.0, 0.0, 0.0)), (1.0, 0.0));
    }

    #[test]
    fn curves_begin_and_end_where_they_should() {
        for f in [out, both] {
            assert_eq!((f(-1.0), f(0.0), f(1.0), f(9.0)), (0.0, 0.0, 1.0, 1.0));
            assert!((0..100).all(|i| f(i as f32 / 100.0) <= f((i + 1) as f32 / 100.0)));
        }
    }

    #[test]
    fn it_rests_once_it_is_there() {
        let ctx = Context::default();
        let id = Id::unique("x");
        let mut at = vec![];
        for _ in 0..40 {
            ctx.run_ui(Default::default(), |ui| at.push(travel(ui.ctx(), id, true, 0.2, 0.2))).textures_delta.clear();
        }
        assert!(at[0] < 0.2 && at.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(at.last(), Some(&1.0));
    }
}

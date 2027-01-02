//! The mouse wheel as a volume knob. egui spreads a notch over many frames, which is right for a
//! page and wrong for a number, so this counts what the wheel itself reported.

use std::time::{Duration, Instant};

use egui::{Event, MouseWheelSource, MouseWheelUnit, TouchPhase};

/// What one notch changes, in percent: as much as the arrow keys.
const NOTCH: f64 = 5.0;
/// How far fingers go on a touchpad for as much as a notch.
const POINTS: f32 = 50.0;
/// After so long without a turn, the next one is a new one.
const PAUSE: Duration = Duration::from_millis(400);
/// As loud as the video was made. What is over it is made louder.
const FULL: f64 = 100.0;
const MOST: f64 = 130.0;

#[derive(Default)]
pub struct Wheel {
    /// Where the volume is, with the part of a percent that a slow finger gathers.
    level: f64,
    /// How far this turn goes up: over 100 only if it began there.
    top: f64,
    last: Option<Instant>,
}

impl Wheel {
    /// The volume after these events, if they turn the wheel. `now` is the volume before them.
    pub fn turn(&mut self, events: &[Event], now: f64, at: Instant) -> Option<f64> {
        let by: f64 = events.iter().filter_map(notches).sum();
        if by == 0.0 {
            return None;
        }
        // Within a turn mpv may not have told yet what the last notch did.
        if self.last.replace(at).is_none_or(|last| at.saturating_duration_since(last) > PAUSE) {
            if (self.level - now).abs() > 0.5 {
                self.level = now;
            }
            self.top = if now < FULL { FULL } else { MOST };
        }
        self.level = (self.level + by * NOTCH).clamp(0.0, self.top);
        Some(self.level)
    }
}

fn notches(e: &Event) -> Option<f64> {
    let Event::MouseWheel { unit, delta, phase: TouchPhase::Move, source, modifiers } = e else { return None };
    // With a key held it is for something else, and what rolls on after the fingers left is not meant.
    if modifiers.any() || *source == MouseWheelSource::Momentum || !delta.y.is_finite() || delta.y == 0.0 {
        return None;
    }
    Some(f64::from(match (source, unit) {
        // The Mac makes a slow notch a tenth of a line and a fast one many.
        (MouseWheelSource::Wheel, _) | (_, MouseWheelUnit::Page) => delta.y.signum(),
        (_, MouseWheelUnit::Line) => delta.y.clamp(-10.0, 10.0),
        (_, MouseWheelUnit::Point) => (delta.y / POINTS).clamp(-10.0, 10.0),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{vec2, Modifiers};

    fn event(unit: MouseWheelUnit, y: f32, source: MouseWheelSource) -> Event {
        Event::MouseWheel { unit, delta: vec2(0.0, y), phase: TouchPhase::Move, source, modifiers: Modifiers::NONE }
    }

    fn lines(y: f32) -> Event {
        event(MouseWheelUnit::Line, y, MouseWheelSource::Unknown)
    }

    fn after(ms: u64, from: Instant) -> Instant {
        from + Duration::from_millis(ms)
    }

    #[test]
    fn a_notch_counts_once_however_many_frames_follow() {
        let (mut w, t) = (Wheel::default(), Instant::now());
        assert_eq!(w.turn(&[lines(1.0)], 60.0, t), Some(65.0));
        for frame in 1..30 {
            assert_eq!(w.turn(&[], 65.0, after(frame * 16, t)), None);
        }
        assert_eq!(w.turn(&[lines(-1.0)], 65.0, after(900, t)), Some(60.0));
    }

    #[test]
    fn fast_notches_count_as_much_as_slow_ones() {
        let (mut w, t) = (Wheel::default(), Instant::now());
        assert_eq!(w.turn(&[lines(-1.0), lines(-1.0), lines(-1.0)], 60.0, t), Some(45.0));
        // mpv has not told of them yet.
        assert_eq!(w.turn(&[lines(-1.0)], 60.0, after(16, t)), Some(40.0));
    }

    #[test]
    fn over_full_takes_a_second_turn() {
        let (mut w, t) = (Wheel::default(), Instant::now());
        for i in 0..8 {
            assert!(w.turn(&[lines(1.0)], 90.0, after(i * 100, t)).unwrap() <= 100.0);
        }
        assert_eq!(w.turn(&[lines(1.0)], 100.0, after(1500, t)), Some(105.0));
        assert_eq!(w.turn(&[lines(9.0)], 105.0, after(1600, t)), Some(130.0));
        assert_eq!(w.turn(&[lines(-1.0)], 130.0, after(1700, t)), Some(125.0));
    }

    #[test]
    fn a_touchpad_goes_bit_by_bit() {
        let (mut w, t) = (Wheel::default(), Instant::now());
        let mut now: f64 = 60.0;
        for i in 0..50 {
            now = w.turn(&[event(MouseWheelUnit::Point, 1.0, MouseWheelSource::Trackpad)], now.round(), after(i * 500, t)).unwrap();
        }
        assert!((now - 65.0).abs() < 0.01, "{now}");
    }

    #[test]
    fn a_notch_on_the_mac_is_one_slow_or_fast() {
        for y in [0.1, 1.0, 12.0] {
            assert_eq!(Wheel::default().turn(&[event(MouseWheelUnit::Line, y, MouseWheelSource::Wheel)], 60.0, Instant::now()), Some(65.0));
        }
    }

    #[test]
    fn what_is_not_a_turn_changes_nothing() {
        let t = Instant::now();
        for y in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0] {
            assert_eq!(Wheel::default().turn(&[lines(y)], 60.0, t), None);
        }
        assert_eq!(Wheel::default().turn(&[event(MouseWheelUnit::Point, 80.0, MouseWheelSource::Momentum)], 60.0, t), None);
        let held = Event::MouseWheel { unit: MouseWheelUnit::Line, delta: vec2(0.0, 1.0), phase: TouchPhase::Move, source: MouseWheelSource::Unknown, modifiers: Modifiers::CTRL };
        assert_eq!(Wheel::default().turn(&[held], 60.0, t), None);
        assert_eq!(Wheel::default().turn(&[lines(-1e30)], 60.0, t), Some(10.0));
    }
}

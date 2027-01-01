//! `--bench <video>`: plays a file through the real window and measures every place a viewer
//! takes it: windowed, moved to the other screen, fullscreen there, fullscreen back home.

use std::time::{Duration, Instant};

use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::window::{Fullscreen, Window};

use crate::mpv::Mpv;

const COUNTERS: &[&str] =
    &["frame-drop-count", "decoder-frame-drop-count", "mistimed-frame-count", "vo-delayed-frame-count"];

pub struct Bench {
    pub file: String,
    pub overlay: bool,
    seconds: f64,
    step: usize,
    settled: bool,
    at: Instant,
    counts: Vec<i64>,
    time: f64,
    cpu: f64,
    asked: Option<Instant>,
    /// The next of [`JUMPS`], and the one on its way: since when, and to where.
    jump: usize,
    jumping: Option<(Instant, f64)>,
    pub done: bool,
}

const STEPS: &[(&str, usize, bool)] = &[
    ("windowed, main screen", 0, false),
    ("windowed, other screen", 1, false),
    ("fullscreen, other screen", 1, true),
    ("fullscreen, main screen", 0, true),
];

/// To the log as well, and never with a panic: a windowed program may have no one reading.
fn say(line: String) {
    use std::io::Write;
    log::info!("{line}");
    let _ = writeln!(std::io::stdout(), "{line}");
}

const JUMPS: &[f64] = &[0.6, 0.85, 0.3];

fn cpu_seconds() -> f64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    let s = |f: FILETIME| (((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64) as f64 / 1e7;
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u).ok() };
    s(k) + s(u)
}

impl Bench {
    pub fn new(file: String, seconds: f64, overlay: bool, step: usize) -> Bench {
        Bench {
            file,
            overlay,
            seconds,
            step,
            settled: false,
            at: Instant::now(),
            counts: vec![],
            time: 0.0,
            cpu: 0.0,
            asked: Some(Instant::now()),
            jump: 0,
            jumping: None,
            done: false,
        }
    }

    /// How long the picture takes to go on after a jump to where nothing is on disk yet.
    fn jumps(&mut self, mpv: &Mpv) {
        let s = mpv.state();
        if s.duration <= 0.0 && self.at.elapsed() < Duration::from_secs(20) {
            return;
        }
        if let Some((since, to)) = self.jumping {
            let there = !s.seeking && !s.buffering && s.time > to + 0.2 && s.time < to + 30.0;
            if there || since.elapsed() > Duration::from_secs(20) {
                say(format!("jump to {to:.0} s: {}", if there { format!("playing after {:.1} s", since.elapsed().as_secs_f64()) } else { "nothing after 20 s".into() }));
                self.jumping = None;
                self.jump += 1;
            }
            return;
        }
        let Some(part) = JUMPS.get(self.jump) else {
            self.done = true;
            return;
        };
        let to = s.duration * part;
        mpv.command(&["seek", &to.to_string(), "absolute+exact"]);
        self.jumping = Some((Instant::now(), to));
    }

    fn counts(mpv: &Mpv) -> Vec<i64> {
        COUNTERS.iter().map(|c| mpv.get(c).and_then(|v| v.parse().ok()).unwrap_or(0)).collect()
    }

    /// Called often from the event loop.
    pub fn tick(&mut self, window: &Window, mpv: &Mpv) {
        if self.done {
            return;
        }
        let s = mpv.state();
        if self.step < STEPS.len() && (!s.loaded || self.counts.is_empty() && (s.time <= 0.0 || s.buffering)) {
            return;
        }
        if let Some(t) = self.asked.take() {
            say(format!("first picture after {:.1} s", t.elapsed().as_secs_f64()));
        }
        let Some((name, monitor, full)) = STEPS.get(self.step) else {
            return self.jumps(mpv);
        };
        let monitors: Vec<_> = window.available_monitors().collect();
        let Some(m) = monitors.get(*monitor) else {
            self.step += 1;
            return;
        };
        let now = Instant::now();
        if self.counts.is_empty() {
            crate::app::fill_screen(window, None);
            let p = m.position();
            window.set_outer_position(PhysicalPosition::new(p.x + 80, p.y + 80));
            let _ = window.request_inner_size(PhysicalSize::new(1280, 720));
            if *full {
                crate::app::fill_screen(window, Some(Fullscreen::Borderless(Some(m.clone()))));
            }
            self.counts = Self::counts(mpv);
            self.time = mpv.state().time;
            (self.at, self.settled, self.cpu) = (now, false, cpu_seconds());
            return;
        }
        // The jump itself is judged apart from what follows it.
        let length = if self.settled { self.seconds } else { 1.5 };
        if now - self.at < Duration::from_secs_f64(length) {
            return;
        }
        let counts = Self::counts(mpv);
        let d: Vec<i64> = counts.iter().zip(&self.counts).map(|(a, b)| a - b).collect();
        let wall = (now - self.at).as_secs_f64();
        let time = mpv.state().time;
        let cpu = cpu_seconds();
        say(format!(
            "{:<26} {:<7} out {:>9} drop {:>3} dec-drop {:>3} mistimed {:>3} delayed {:>3} clock {:>5.3} cpu {:>5.1}% vf {} disp {} hw {}",
            name,
            if self.settled { "steady" } else { "moving" },
            format!("{}x{}", window.inner_size().width, window.inner_size().height),
            d[0], d[1], d[2], d[3],
            (time - self.time) / wall,
            (cpu - self.cpu) / wall * 100.0,
            mpv.get("estimated-vf-fps").unwrap_or_default().chars().take(6).collect::<String>(),
            mpv.get("estimated-display-fps").unwrap_or_default().chars().take(6).collect::<String>(),
            mpv.get("hwdec-current").unwrap_or_default(),
        ));
        if self.settled {
            self.step += 1;
            self.counts.clear();
        } else {
            self.settled = true;
            self.counts = counts;
            self.time = time;
            self.cpu = cpu;
            self.at = now;
        }
    }
}

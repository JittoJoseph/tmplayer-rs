//! What Windows and macOS do differently, each in a file of its own.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod media;
#[cfg(target_os = "macos")]
pub use {macos::*, media::Media};

#[cfg(not(any(windows, target_os = "macos")))]
compile_error!("TMPlayer runs on Windows and macOS.");

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(windows, allow(dead_code))]
pub enum Press {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    By(f64),
    To(f64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Playing {
    pub title: String,
    pub time: f64,
    pub duration: f64,
    pub rate: f64,
    pub next: bool,
    pub previous: bool,
}

impl Playing {
    pub fn differs(&self, old: &Playing, ago: f64) -> bool {
        let should = Playing { time: self.time, duration: self.duration, ..old.clone() };
        *self != should || (self.duration - old.duration).abs() > 0.5 || (self.time - old.time - ago * old.rate).abs() > 1.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_is_told_only_what_it_cannot_know() {
        let old = Playing { title: "Night Train".into(), time: 10.0, duration: 600.0, rate: 1.0, next: true, previous: false };
        assert!(!Playing { time: 15.2, ..old.clone() }.differs(&old, 5.0));
        assert!(Playing { time: 45.0, ..old.clone() }.differs(&old, 5.0));
        assert!(Playing { time: 15.0, rate: 0.0, ..old.clone() }.differs(&old, 5.0));
        assert!(Playing { time: 15.0, rate: 2.0, ..old.clone() }.differs(&old, 5.0));
        assert!(Playing { time: 15.0, title: "Harbour".into(), ..old.clone() }.differs(&old, 5.0));
        assert!(Playing { time: 15.0, next: false, ..old.clone() }.differs(&old, 5.0));
        let still = Playing { rate: 0.0, ..old };
        assert!(!still.clone().differs(&still, 500.0));
    }
}

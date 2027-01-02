//! Settings: its parts by name at the left, and the one that is open at the right.

use super::*;
use crate::names;

const PARTS: [&str; 7] = ["Playback", "Languages and subtitles", "Artwork", "Storage", "Telegram", "Shortcuts", "About"];
const SIZES: [(&str, f32); 4] = [("Small", 0.75), ("Normal", 1.0), ("Large", 1.3), ("Huge", 1.7)];
const SPACE: [u32; 8] = [0, 1, 2, 5, 10, 20, 50, 100];

/// How much may be kept of what was streamed, in words.
fn space(gb: u32) -> String {
    if gb == 0 { "Nothing".into() } else { format!("{gb} GB") }
}

/// The languages in a setting, by name and in their order. What has no name stays as it is.
fn spoken(codes: &str) -> Vec<(String, String)> {
    codes.split(',').map(str::trim).filter(|c| !c.is_empty()).map(|c| (c.to_string(), names::language(c))).collect()
}

/// Puts a language last, or takes it out if it is there.
fn toggle(codes: &mut String, code: &str) {
    let mut all = spoken(codes);
    let name = names::language(code);
    let had = all.len();
    all.retain(|(_, n)| *n != name);
    if all.len() == had {
        all.push((code.to_string(), name));
    }
    *codes = all.into_iter().map(|l| l.0).collect::<Vec<_>>().join(",");
}

/// The size in the list nearest to what is set, which may be from before there was a list.
fn size_of(scale: f32) -> usize {
    (0..SIZES.len()).min_by(|a, b| (SIZES[*a].1 - scale).abs().total_cmp(&(SIZES[*b].1 - scale).abs())).unwrap_or(1)
}

/// The switch at the right end of a row that is pressed as a whole.
pub(super) fn knob(ui: &Ui, resp: &Response, right: egui::Pos2, on: bool, text: &str) {
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, text));
    let t = ui.ctx().animate_bool_with_time(resp.id, on, 0.14);
    let up = lift(ui, resp, parts::keys(ui));
    let track = Rect::from_center_size(right - vec2(23.0, 0.0), vec2(46.0, 27.0));
    ui.painter().rect_filled(track, 13.5, parts::mix(Color32::from_gray(62 + (22.0 * up) as u8), theme::ACCENT, t));
    ui.painter().circle_filled(pos2(track.left() + 13.5 + 19.0 * t, track.center().y), 10.0, parts::mix(Color32::from_gray(225), theme::INK, t));
    parts::halo(ui, resp, track, 13.5);
}

/// The rows of a part, one under the other with a line between them.
struct Rows {
    left: f32,
    width: f32,
    y: f32,
    first: bool,
}

impl Rows {
    /// Words at the left, what they mean under them, and room for `control` at the right. Returns
    /// the whole row.
    fn row(&mut self, ui: &Ui, text: &str, note: &str, control: f32) -> Rect {
        let wide = (self.width - control - 28.0).max(120.0);
        let g = words(ui.painter(), text, theme::strong(15.5), theme::TEXT, wide, 2);
        let n = (!note.is_empty()).then(|| words(ui.painter(), note, theme::body(13.5), theme::FAINT, wide, 4));
        let tall = g.size().y + n.as_ref().map_or(0.0, |n| n.size().y + 4.0);
        let r = Rect::from_min_size(pos2(self.left, self.y), vec2(self.width, tall.max(38.0) + 30.0));
        if !self.first {
            ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, Color32::from_white_alpha(18)));
        }
        self.first = false;
        let top = r.center().y - tall / 2.0;
        let under = top + g.size().y + 4.0;
        ui.painter().galley(pos2(r.left(), top), g, theme::TEXT);
        if let Some(n) = n {
            ui.painter().galley(pos2(r.left(), under), n, theme::FAINT);
        }
        self.y = r.bottom();
        r
    }

    fn switch(&mut self, ui: &mut Ui, on: &mut bool, text: &str, note: &str) {
        let r = self.row(ui, text, note, 46.0);
        let resp = ui.interact(r, ui.scope_id().with(("switch", text)), Sense::click());
        if resp.clicked() {
            *on = !*on;
        }
        knob(ui, &resp, pos2(r.right(), r.center().y), *on, text);
    }

    /// Something to press. Returns whether it was.
    fn button(&mut self, ui: &mut Ui, text: &str, note: &str, button: &str) -> bool {
        let r = self.row(ui, text, note, 170.0);
        parts::plain(ui, r.right(), r.center().y, button, theme::TEXT).clicked()
    }

    /// One of several, in a menu. Returns the one clicked.
    fn choice(&mut self, ui: &mut Ui, text: &str, note: &str, all: &[&str], now: Option<usize>, shown: &str) -> Option<usize> {
        let wide = parts::selector_width(ui, shown, 15.0);
        let r = self.row(ui, text, note, wide);
        let resp = parts::selector(ui, text, pos2(r.right() - wide + 12.0, r.center().y - 19.0), shown, 15.0, true);
        parts::choose(ui, &resp, all, now.unwrap_or(usize::MAX), 8, 170.0)
    }

    /// Any number of languages, the first chosen the most wanted.
    fn languages(&mut self, ui: &mut Ui, text: &str, note: &str, codes: &mut String) {
        let chosen = spoken(codes);
        let shown = match &chosen[..] {
            [] => "Any".to_string(),
            [a] => a.1.clone(),
            [a, b] => format!("{}, {}", a.1, b.1),
            [a, rest @ ..] => format!("{} and {} more", a.1, rest.len()),
        };
        let wide = parts::selector_width(ui, &shown, 15.0);
        let r = self.row(ui, text, note, wide);
        let resp = parts::selector(ui, text, pos2(r.right() - wide + 12.0, r.center().y - 19.0), &shown, 15.0, true);
        let all = names::languages();
        let items: Vec<(&str, String, bool)> = all
            .iter()
            .map(|(_, n)| {
                let at = chosen.iter().position(|c| c.1 == *n);
                (*n, at.filter(|_| chosen.len() > 1).map_or(String::new(), |i| (i + 1).to_string()), at.is_some())
            })
            .collect();
        if let Some(i) = parts::choose_many(ui, &resp, &items, 11, 150.0) {
            toggle(codes, all[i].0);
        }
    }

    /// A key of the viewer's own, which is not shown.
    fn secret(&mut self, ui: &mut Ui, value: &mut String, text: &str, note: &str) {
        let wide = (self.width * 0.42).clamp(150.0, 270.0);
        let r = self.row(ui, text, note, wide);
        let b = Rect::from_min_max(pos2(r.right() - wide, r.center().y - 20.0), pos2(r.right(), r.center().y + 20.0));
        ui.painter().rect_filled(b, 12.0, Color32::from_white_alpha(16));
        let edit = egui::TextEdit::singleline(value)
            .id(ui.scope_id().with(("secret", text)))
            .hint_text(RichText::new("Optional").color(theme::FAINT))
            .password(true)
            .frame(egui::Frame::NONE)
            .font(theme::body(14.5))
            .align(Align2::LEFT_CENTER)
            .desired_width(b.width() - 28.0);
        if ui.put(b.shrink2(vec2(14.0, 0.0)), edit).has_focus() {
            ui.painter().rect_stroke(b, 12.0, Stroke::new(1.5, Color32::from_white_alpha(110)), egui::StrokeKind::Inside);
        }
    }

    /// A few words under the rows.
    fn words(&mut self, ui: &Ui, text: &str) {
        let g = words(ui.painter(), text, theme::body(13.5), theme::FAINT, self.width.min(560.0), 5);
        let h = g.size().y;
        ui.painter().galley(pos2(self.left, self.y + 16.0), g, theme::FAINT);
        self.y += h + 16.0;
    }
}

impl Screens {
    pub(super) fn settings(&mut self, ui: &mut Ui, f: &mut Flow) {
        let before = self.core.store.get().settings.clone();
        let mut s = before.clone();
        f.y = TOP + 34.0;
        let top = f.y;
        let heading = |ui: &Ui, at: egui::Pos2, text: &str, size: f32| {
            ui.painter().text(at, Align2::LEFT_TOP, text, theme::display(size), theme::TEXT);
        };
        heading(ui, f.at(f.gutter), "Settings", 34.0);
        let beside = f.inner() >= 820.0;
        let (left, mut y) = if beside {
            // The names, in a column of their own.
            let wide = 250.0;
            let mut y = f.origin.y + top + 66.0;
            for (i, name) in PARTS.iter().enumerate() {
                let r = Rect::from_min_size(pos2(f.origin.x + f.gutter - 14.0, y), vec2(wide, 42.0));
                y += 44.0;
                let resp = ui.interact(r, ui.scope_id().with(("part", i)), Sense::click());
                let on = i == self.section;
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, *name));
                let chosen = motion::ease(ui.ctx(), resp.id.with("on"), on, 0.2, 0.2);
                let t = lift(ui, &resp, self.keys).max(chosen);
                ui.painter().rect_filled(r, 12.0, Color32::from_white_alpha((14.0 * t + 12.0 * chosen) as u8));
                parts::halo(ui, &resp, r.shrink(3.0), 10.0);
                let ink = parts::mix(theme::FAINT, theme::TEXT, t);
                ui.painter().text(pos2(r.left() + 14.0, r.center().y), Align2::LEFT_CENTER, name, theme::strong(15.0), ink);
                if resp.clicked() {
                    self.open_section(i);
                }
            }
            f.y = y - f.origin.y;
            self.fence = Some((f.origin.x + f.gutter + wide, ui.scope_id().with(("part", self.section))));
            let left = f.gutter + wide + 54.0;
            (left, top + 54.0)
        } else {
            let resp = parts::selector(ui, "part", f.at(f.gutter - 12.0) + vec2(0.0, 54.0), PARTS[self.section], 18.0, true);
            if let Some(i) = parts::choose(ui, &resp, &PARTS, self.section, 7, 240.0) {
                self.open_section(i);
            }
            (f.gutter, top + 104.0)
        };
        // Another part comes in softly, and its name with it.
        let whole = ui.opacity();
        let (t, _) = parts::arrive(ui, ui.scope_id().with(("part comes", self.section)));
        ui.set_opacity(whole * t);
        if beside {
            heading(ui, f.origin + vec2(left, top + 8.0), PARTS[self.section], 24.0);
        }
        y += 10.0 * (1.0 - t);
        let mut rows = Rows { left: f.origin.x + left, width: (f.width - left - f.gutter).min(780.0), y: f.origin.y + y, first: true };
        match self.section {
            0 => {
                rows.switch(ui, &mut s.autoplay_next, "Play the next one", "Goes on with the next episode when one ends.");
                rows.switch(ui, &mut s.match_refresh, "Match playback to the screen", "Smoother slow camera moves. Starts with the next video.");
                rows.switch(ui, &mut s.software_decoding, "Decode without the graphics chip", "Only if a video shows wrong colours or blocks.");
            }
            1 => {
                rows.languages(ui, "Sound", "The first a video has is played.", &mut s.audio_languages);
                rows.languages(ui, "Subtitles", "The first a video has is shown, and looked for online.", &mut s.subtitle_languages);
                let names = SIZES.map(|s| s.0);
                let wide = parts::segments_width(ui, &names);
                let r = rows.row(ui, "Subtitle size", "", wide);
                if let Some(i) = parts::segments(ui, pos2(r.right() - wide, r.center().y - 19.0), &names, size_of(s.subtitle_scale)).0 {
                    s.subtitle_scale = SIZES[i].1;
                }
                rows.secret(ui, &mut s.subtitles_key, "OpenSubtitles key", "With a free key from opensubtitles.com the player can find subtitles online.");
            }
            2 => {
                rows.switch(ui, &mut s.artwork, "Posters and descriptions", "Only a title and its year are looked up, nothing about you or your chats.");
                rows.secret(ui, &mut s.tmdb_key, "TMDB key", "Your own, to ask TMDB directly.");
                rows.words(ui, "This product uses the TMDB API but is not endorsed or certified by TMDB.");
            }
            3 => self.storage(ui, &mut rows, &mut s),
            4 => self.telegram(ui, &mut rows),
            5 => shortcuts(ui, &mut rows),
            _ => self.about(ui, &mut rows),
        }
        y = rows.y - f.origin.y;
        f.y = f.y.max(y) + 30.0;
        if s != before {
            if s.tmdb_key != before.tmdb_key {
                let key = if s.tmdb_key.trim().is_empty() { env!("TMDB_API_KEY").to_string() } else { s.tmdb_key.trim().to_string() };
                self.meta.set_key(&key);
            }
            self.core.store.edit(|d| d.settings = s);
        }
    }

    fn open_section(&mut self, i: usize) {
        self.section = i;
        self.sure = false;
    }

    fn storage(&mut self, ui: &mut Ui, rows: &mut Rows, s: &mut crate::store::Settings) {
        let core = self.core.clone();
        let names: Vec<String> = SPACE.iter().map(|g| space(*g)).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let now = SPACE.iter().position(|g| *g == s.cache_gb);
        if let Some(i) = rows.choice(ui, "Room for streamed videos", "What you watched lately starts at once. The oldest is cleared first.", &names, now, &space(s.cache_gb)) {
            s.cache_gb = SPACE[i];
        }
        if rows.button(ui, "In use now", &bytes(core.cached_bytes()), "Clear") {
            core.clear_cache();
        }
        let saved = core.store.get().downloads.len();
        let count = match saved {
            0 => "None yet. Right-click a title to save it on this computer.".to_string(),
            1 => "1 video on this computer".to_string(),
            n => format!("{n} videos on this computer"),
        };
        if rows.button(ui, "Saved videos", &count, "Open") {
            self.go(Page::Downloads);
        }
        if rows.button(ui, "Save them in", &core.download_folder().to_string_lossy(), "Change") {
            let (tx, ctx) = (self.folder.0.clone(), ui.ctx().clone());
            std::thread::spawn(move || {
                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                    let _ = tx.send(p.to_string_lossy().into_owned());
                    ctx.request_repaint();
                }
            });
        }
    }

    fn telegram(&mut self, ui: &mut Ui, rows: &mut Rows) {
        let core = self.core.clone();
        let (me, online) = {
            let m = core.model();
            (m.me.clone(), m.online)
        };
        if rows.button(ui, "Chats", "Look through the videos of one chat.", "Open") {
            self.go(Page::Chats);
        }
        let now = core.store.get().settings.chats.words();
        if rows.button(ui, "Chats in your library", &now, "Choose") {
            self.chat_filter.clear();
            self.go(Page::Sources);
        }
        let state = if online { "Connected" } else { "Connecting to Telegram" };
        let shared = if core.places.shared { ". Shared with the other TMPlayer on this computer, which would be signed out too." } else { "" };
        let r = rows.row(ui, if me.is_empty() { "Account" } else { &me }, &format!("{state}{shared}"), if self.sure { 230.0 } else { 120.0 });
        if !self.sure {
            self.sure = parts::plain(ui, r.right(), r.center().y, "Sign out", theme::TEXT).clicked();
            return;
        }
        let yes = parts::plain(ui, r.right(), r.center().y, "Yes, sign out", theme::BAD);
        let no = parts::plain(ui, yes.rect.left() - 10.0, r.center().y, "Cancel", theme::TEXT);
        if yes.clicked() {
            core.sign_out();
        }
        if yes.clicked() || no.clicked() {
            self.sure = false;
        }
    }

    fn about(&mut self, ui: &mut Ui, rows: &mut Rows) {
        let state = self.updates.state();
        let (text, button) = match &state {
            State::Off(why) => (why.to_string(), ""),
            State::Checking => ("Looking for an update".into(), ""),
            State::Latest => ("This is the latest version.".into(), "Check again"),
            State::Coming(v, part) => (format!("Downloading {v}, {:.0}%", part * 100.0), ""),
            State::Ready(v) => (format!("{v} is ready. It goes in the next time TMPlayer starts."), "Restart now"),
            State::Failed(_) => ("No answer from GitHub, or not a good one.".into(), "Try again"),
        };
        let name = concat!("TMPlayer ", env!("CARGO_PKG_VERSION"));
        if button.is_empty() {
            rows.row(ui, name, &text, 0.0);
        } else if rows.button(ui, name, &text, button) {
            match state {
                State::Ready(_) => self.restart = true,
                _ => self.updates.look(),
            }
        }
        rows.words(ui, "Free software under the GPL, with mpv and TDLib inside.");
    }
}

fn shortcuts(ui: &Ui, rows: &mut Rows) {
    let all: [(&str, &[(&str, &str)]); 2] = [
        ("Everywhere", &[("Arrows, Enter", "Move and open"), ("Esc", "Back"), ("/", "Search")]),
        (
            "While playing",
            &[
                ("Space", "Play or pause"),
                ("Left, Right", "10 seconds, with Shift a minute"),
                ("Up, Down", "Volume"),
                ("F", "Fullscreen"),
                ("Z", "Fill the screen or show all of the picture"),
                ("S", "Next subtitles"),
                ("A", "Next sound track"),
                ("[  ]", "Slower, faster"),
                ("N, P", "Next, previous video"),
                ("E", "Episodes of the series"),
                ("I", "Playback details"),
                ("Drop a file", "Add subtitles"),
            ],
        ),
    ];
    let p = ui.painter();
    rows.y += 10.0;
    for (name, keys) in all {
        p.text(pos2(rows.left, rows.y), Align2::LEFT_TOP, name, theme::strong(13.5), theme::FAINT);
        rows.y += 30.0;
        for (k, what) in keys {
            let g = p.layout_no_wrap((*k).into(), theme::strong(13.0), theme::TEXT);
            let r = Rect::from_min_size(pos2(rows.left, rows.y), g.size() + vec2(20.0, 11.0));
            p.rect_filled(r, 8.0, Color32::from_white_alpha(22));
            p.galley(r.min + vec2(10.0, 5.5), g, theme::TEXT);
            p.text(pos2(rows.left + 140.0, r.center().y), Align2::LEFT_CENTER, what, theme::body(14.5), theme::SOFT);
            rows.y += 38.0;
        }
        rows.y += 16.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_keep_their_order() {
        let mut s = String::from(" mal, en-US,,xx ");
        assert_eq!(spoken(&s).iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["Malayalam", "English (US)", "xx"]);
        toggle(&mut s, "ta");
        assert_eq!(s, "mal,en-US,xx,ta");
        // Whatever code it was written with.
        toggle(&mut s, "ml");
        assert_eq!(s, "en-US,xx,ta");
        for junk in ["", ",,,", "\u{0}", "-", "en-", "____"] {
            let mut s = junk.to_string();
            let has = |s: &str| spoken(s).iter().any(|l| l.1 == "English");
            for _ in 0..3 {
                let before = has(&s);
                toggle(&mut s, "en");
                assert_ne!(has(&s), before, "{junk:?}");
            }
        }
    }

    #[test]
    fn a_size_from_before_has_a_name() {
        for (scale, name) in [(0.5, "Small"), (1.0, "Normal"), (1.1, "Normal"), (2.0, "Huge"), (f32::NAN, "Small")] {
            assert_eq!(SIZES[size_of(scale)].0, name, "{scale}");
        }
    }
}

//! Settings, in panels.

use super::*;

/// A switch with its words at its left and, under them, what it means.
fn switch(ui: &mut Ui, on: &mut bool, text: &str, note: &str) {
    let width = ui.available_width();
    let g = words(ui.painter(), text, theme::body(15.0), theme::TEXT, width - 70.0, 2);
    let n = (!note.is_empty()).then(|| words(ui.painter(), note, theme::body(12.5), theme::FAINT, width - 70.0, 3));
    let h = g.size().y + n.as_ref().map_or(0.0, |n| n.size().y + 3.0);
    let (r, resp) = ui.allocate_exact_size(vec2(width, h.max(26.0) + 14.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, text));
    if resp.clicked() {
        *on = !*on;
    }
    let mut y = r.center().y - h / 2.0;
    let gh = g.size().y;
    ui.painter().galley(pos2(r.left(), y), g, theme::TEXT);
    y += gh + 3.0;
    if let Some(n) = n {
        ui.painter().galley(pos2(r.left(), y), n, theme::FAINT);
    }
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.14);
    let track = Rect::from_center_size(pos2(r.right() - 23.0, r.center().y), vec2(44.0, 25.0));
    ui.painter().rect_filled(track, 12.5, parts::mix(Color32::from_gray(70), theme::ACCENT, t));
    ui.painter().circle_filled(pos2(track.left() + 12.5 + 19.0 * t, track.center().y), 9.5, if *on { theme::INK } else { Color32::WHITE });
    if resp.has_focus() {
        ui.painter().rect_stroke(track.expand(3.0), 15.5, Stroke::new(2.0, Color32::WHITE), egui::StrokeKind::Outside);
    }
}

fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(theme::body(12.5)).color(theme::FAINT));
}

fn field<'t>(value: &'t mut String, hint: &'t str, width: f32) -> egui::TextEdit<'t> {
    egui::TextEdit::singleline(value).hint_text(hint).desired_width(width).margin(vec2(12.0, 8.0))
}

/// Words at the left and something to change at the right.
fn line(ui: &mut Ui, text: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(38.0);
        ui.label(RichText::new(text).font(theme::body(15.0)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add);
    });
}

fn panel(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.label(RichText::new(title).font(theme::strong(18.0)));
    ui.add_space(6.0);
    egui::Frame::new().fill(Color32::from_white_alpha(11)).corner_radius(16.0).inner_margin(egui::Margin::symmetric(22, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    ui.add_space(26.0);
}

impl Screens {
    pub(super) fn settings(&mut self, ui: &mut Ui, f: &mut Flow) {
        let core = self.core.clone();
        let before = core.store.get().settings.clone();
        let mut s = before.clone();
        let width = f.inner().min(760.0);
        let left = (f.width - width) / 2.0;
        f.y = TOP + 26.0;
        let area = Rect::from_min_size(f.at(left), vec2(width, 4000.0));
        let used = ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            panel(ui, "Watching", |ui| {
                switch(ui, &mut s.autoplay_next, "Play the next one when a video ends", "");
                switch(ui, &mut s.match_refresh, "Match playback to the screen", "Smoother slow camera moves. Starts with the next video.");
                switch(ui, &mut s.software_decoding, "Decode video without the graphics chip", "Only if a video shows wrong colours or blocks.");
            });
            panel(ui, "Sound and subtitles", |ui| {
                line(ui, "Subtitle size", |ui| {
                    ui.add(egui::Slider::new(&mut s.subtitle_scale, 0.5..=2.0).step_by(0.1).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                });
                line(ui, "Preferred sound languages", |ui| {
                    ui.add(field(&mut s.audio_languages, "for example: ml,en", 200.0));
                });
                line(ui, "Preferred subtitle languages", |ui| {
                    ui.add(field(&mut s.subtitle_languages, "for example: ml,en", 200.0));
                });
                line(ui, "OpenSubtitles key", |ui| {
                    ui.add(field(&mut s.subtitles_key, "optional", 260.0).password(true));
                });
                note(ui, "With a free key from opensubtitles.com, the player can look for subtitles online.");
            });
            panel(ui, "Artwork", |ui| {
                switch(ui, &mut s.artwork, "Posters and descriptions from the web", "Only a title and its year are looked up, nothing about you or your chats.");
                line(ui, "TMDB key", |ui| {
                    ui.add(field(&mut s.tmdb_key, "optional", 260.0).password(true));
                });
                note(ui, "This product uses the TMDB API but is not endorsed or certified by TMDB.");
            });
            panel(ui, "Storage", |ui| {
                line(ui, "Space for streamed videos", |ui| {
                    ui.add(egui::Slider::new(&mut s.cache_gb, 0..=100).logarithmic(true).suffix(" GB"));
                });
                note(ui, "The oldest are deleted first.");
                line(ui, &format!("In use: {}", bytes(core.cached_bytes())), |ui| {
                    if ui.button("Clear now").clicked() {
                        core.clear_cache();
                    }
                });
                line(ui, "Downloads are saved in", |ui| {
                    if ui.button("Change").clicked() {
                        let (tx, ctx) = (self.folder.0.clone(), ui.ctx().clone());
                        std::thread::spawn(move || {
                            if let Some(p) = rfd::FileDialog::new().pick_folder() {
                                let _ = tx.send(p.to_string_lossy().into_owned());
                                ctx.request_repaint();
                            }
                        });
                    }
                });
                note(ui, &core.download_folder().to_string_lossy());
            });
            panel(ui, "Chats", |ui| {
                line(ui, "Look through the videos of one chat", |ui| {
                    if ui.button("Open").clicked() {
                        self.go(Page::Chats);
                    }
                });
            });
            panel(ui, "Account", |ui| {
                let (me, online) = {
                    let m = core.model();
                    (m.me.clone(), m.online)
                };
                line(ui, &format!("{me}{}", if online { "" } else { "  (connecting to Telegram)" }), |ui| {
                    if !self.sure {
                        self.sure = ui.button("Sign out").clicked();
                        return;
                    }
                    if ui.button("Cancel").clicked() {
                        self.sure = false;
                    }
                    if ui.button(RichText::new("Sign out of Telegram on this PC").color(theme::BAD)).clicked() {
                        core.sign_out();
                        self.sure = false;
                    }
                });
                if core.places.shared {
                    note(ui, "Shared with the other TMPlayer on this PC: signing out here signs that one out too.");
                }
            });
            panel(ui, "Keys", |ui| {
                egui::Grid::new("keys").num_columns(2).spacing(vec2(36.0, 9.0)).show(ui, |ui| {
                    for (k, what) in [
                        ("Arrows, Enter, Esc", "Move, open, back"),
                        ("/ or Ctrl F", "Search"),
                        ("Space", "Play or pause"),
                        ("Left, Right", "10 seconds, with Shift a minute"),
                        ("Up, Down", "Volume"),
                        ("F", "Fullscreen"),
                        ("Z", "Fill the screen or show all of the picture"),
                        ("S, A", "Next subtitles, next sound track"),
                        ("[ and ]", "Speed"),
                        ("N, P", "Next, previous video"),
                        ("Drop a file", "Add subtitles while playing"),
                        ("I", "Playback details"),
                    ] {
                        ui.label(RichText::new(k).font(theme::strong(13.5)));
                        ui.label(RichText::new(what).color(theme::SOFT));
                        ui.end_row();
                    }
                });
            });
            panel(ui, "About", |ui| {
                let state = self.updates.state();
                let (text, button) = match &state {
                    State::Off(why) => (format!("Updates: {}", why.to_lowercase()), ""),
                    State::Checking => ("Looking for an update".into(), ""),
                    State::Latest => ("This is the latest version".into(), "Check again"),
                    State::Coming(v, part) => (format!("Downloading {v}, {:.0}%", part * 100.0), ""),
                    State::Ready(v) => (format!("{v} is ready"), "Restart and update"),
                    State::Failed(_) => ("No answer from GitHub, or not a good one".into(), "Try again"),
                };
                line(ui, concat!("TMPlayer ", env!("CARGO_PKG_VERSION")), |ui| {
                    if !button.is_empty() && ui.button(button).clicked() {
                        match state {
                            State::Ready(_) => self.restart = true,
                            _ => self.updates.look(),
                        }
                    }
                    ui.label(RichText::new(text).font(theme::body(13.5)).color(theme::SOFT));
                });
                note(ui, "Updates come from GitHub and go in when TMPlayer starts. Free software under the GPL, with mpv and TDLib inside.");
            });
            ui.min_rect().height()
        });
        f.y += used.inner + 30.0;
        if s != before {
            if s.tmdb_key != before.tmdb_key {
                let key = if s.tmdb_key.trim().is_empty() { env!("TMDB_API_KEY").to_string() } else { s.tmdb_key.trim().to_string() };
                self.meta.set_key(&key);
            }
            core.store.edit(|d| d.settings = s);
        }
    }
}

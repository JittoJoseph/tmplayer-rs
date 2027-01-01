//! The episodes of the series that plays, opened over the video: a season at a time, each with its
//! picture, how much of it is left, and what it is about once it is pointed at.

use super::*;

const ROW: f32 = 97.0;
const PICTURE: Vec2 = vec2(144.0, 81.0);

/// What is looked at while it is open.
#[derive(Default)]
pub(super) struct Guide {
    season: u32,
    /// Its seasons are shown to choose from.
    seasons: bool,
    /// The line the keys are at.
    at: usize,
}

impl Screens {
    /// Draws it when the player has it open. Returns the episode to play instead, and what plays
    /// after what from there.
    pub(super) fn guide(&mut self, ui: &mut Ui, p: &mut Player) -> Option<(Arc<Video>, Vec<Arc<Video>>)> {
        let by = p.episodes()?;
        let playing = Arc::new(p.video.clone());
        let now = self.names.of(&playing);
        let (season, number) = (now.season.unwrap_or(1), now.episode.unwrap_or(0));
        let key = self.title_of(&playing)?.key.clone();
        let (t, loading) = self.gathered(&key)?;
        let all = t.episodes();
        let seasons: Vec<u32> = all.keys().map(|k| k.0).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        let place = |s: u32| all.keys().filter(|k| k.0 == s).position(|k| (k.0, k.1) == (season, number));

        let (t_in, first) = parts::arrive(ui, egui::Id::unique("guide"));
        // Where to scroll to: a line, and whether it goes to the middle.
        let mut go = None;
        if first {
            self.guide = Guide { season, seasons: false, at: place(season).unwrap_or(0) };
            go = Some(true);
        }
        let count = all.keys().filter(|k| k.0 == self.guide.season).count();
        let mut picked = None;
        if !self.guide.seasons {
            let (up, down, left, right, enter) = ui.input(|i| {
                let k = |key| i.key_pressed(key);
                (k(Key::ArrowUp), k(Key::ArrowDown), k(Key::ArrowLeft), k(Key::ArrowRight), k(Key::Enter))
            });
            if up || down {
                self.guide.at = if up { self.guide.at.saturating_sub(1) } else { (self.guide.at + 1).min(count.saturating_sub(1)) };
                go = Some(false);
            }
            let here = seasons.iter().position(|s| *s == self.guide.season).unwrap_or(0);
            let to = if left { here.checked_sub(1) } else if right { Some(here + 1) } else { None };
            if let Some(s) = to.and_then(|i| seasons.get(i)) {
                self.turn(*s, place(*s));
                go = Some(true);
            }
            if enter {
                picked = Some(self.guide.at);
            }
        }

        let work = self.work(&t.name).here();
        let known = work.as_ref().and_then(|w| self.meta.season(w, self.guide.season).here());
        let like = t.items.iter().find(|i| i.video.key() == playing.key()).cloned().unwrap_or(Item { video: playing.clone(), name: now });
        let queue = t.queue(&like);
        let list: Vec<(u32, Item, f32, bool, f64)> = all.iter().filter(|(k, _)| k.0 == self.guide.season).map(|(k, copies)| self.copy_for(k.1, copies, &queue)).collect();

        let full = ui.max_rect();
        let at = pos2((by.center().x + 150.0).min(full.right() - 16.0), by.top() - 64.0);
        let wide = 480.0_f32.min(full.width() - 48.0);
        let tall = (full.height() * 0.58).min(full.height() - 300.0).max(ROW * 1.5);
        let mut clicked = None;
        egui::Area::new(egui::Id::unique("guide area")).order(egui::Order::Foreground).pivot(Align2::RIGHT_BOTTOM).fixed_pos(at).show(ui.ctx(), |ui| {
            ui.set_opacity(t_in);
            parts::surface().show(ui, |ui| {
                ui.set_width(wide);
                ui.spacing_mut().item_spacing.y = 0.0;
                // The seasons come up where the episodes were, under the pointer.
                let rows = tall.min(ROW * list.len() as f32);
                if self.guide.seasons {
                    ui.set_min_height(50.0 + rows);
                    if parts::head(ui, "Seasons") {
                        self.guide.seasons = false;
                    }
                    let tall = (tall - 3.0).min(parts::ITEM * seasons.len() as f32);
                    egui::ScrollArea::vertical().id_salt("seasons").max_height(tall).min_scrolled_height(tall).show(ui, |ui| {
                        for s in &seasons {
                            let n = all.keys().filter(|k| k.0 == *s).count();
                            if parts::option(ui, &season_name(*s), &episodes_in(n), *s == self.guide.season) {
                                self.turn(*s, place(*s));
                            }
                        }
                    });
                    return;
                }
                let (head, _) = ui.allocate_exact_size(vec2(wide, 50.0), Sense::hover());
                if seasons.len() > 1 {
                    if parts::selector(ui, "guide season", head.min + vec2(2.0, 4.0), &season_name(self.guide.season), 17.0, true).clicked() {
                        self.guide.seasons = true;
                    }
                } else {
                    ui.painter().text(pos2(head.left() + 14.0, head.top() + 23.0), Align2::LEFT_CENTER, "Episodes", theme::strong(17.0), theme::TEXT);
                }
                let end = pos2(head.right() - 14.0, head.top() + 23.0);
                if loading {
                    egui::Spinner::new().size(16.0).color(theme::FAINT).paint_at(ui, Rect::from_center_size(end - vec2(8.0, 0.0), vec2(16.0, 16.0)));
                } else {
                    ui.painter().text(end, Align2::RIGHT_CENTER, episodes_in(list.len()), theme::body(13.0), theme::FAINT);
                }
                let tall = rows;
                let mut area = egui::ScrollArea::vertical().id_salt(("guide", self.guide.season)).max_height(tall).min_scrolled_height(tall);
                if go == Some(true) {
                    let line = self.guide.at as f32 * ROW;
                    area = area.vertical_scroll_offset((line - (tall - ROW) / 2.0).clamp(0.0, (ROW * list.len() as f32 - tall).max(0.0)));
                }
                area.show(ui, |ui| {
                    for (i, (n, item, part, seen, length)) in list.iter().enumerate() {
                        let (r, resp) = ui.allocate_exact_size(vec2(wide, ROW), Sense::click());
                        if go == Some(false) && i == self.guide.at {
                            ui.scroll_to_rect(r, None);
                        }
                        let about = known.as_ref().and_then(|k| k.iter().find(|e| e.number == *n));
                        let on = (self.guide.season, *n) == (season, number);
                        let lit = if self.keys { i == self.guide.at } else { resp.hovered() };
                        self.episode_line(ui, r, &resp, Line { number: *n, item, about, part: *part, seen: *seen, length: *length, on, lit });
                        if resp.clicked() {
                            clicked = Some(i);
                        }
                    }
                });
            });
        });
        let (number_to, item, ..) = list.get(clicked.or(picked)?)?;
        p.close_menu();
        // The one that plays goes on.
        ((self.guide.season, *number_to) != (season, number)).then(|| (item.video.clone(), t.queue(item)))
    }

    fn turn(&mut self, season: u32, place: Option<usize>) {
        self.guide = Guide { season, seasons: false, at: place.unwrap_or(0) };
    }

    /// The copy of an episode to play: the one that was begun, or the one most like what plays now.
    /// With it how much of it was seen, whether all of it was, and its length.
    fn copy_for(&self, number: u32, copies: &[Item], queue: &[Arc<Video>]) -> (u32, Item, f32, bool, f64) {
        let begun = {
            let d = self.core.store.get();
            copies.iter().filter_map(|c| Some((c, d.watch.get(&c.video.key())?.updated))).max_by_key(|(_, at)| *at).map(|(c, _)| c.clone())
        };
        let item = begun.unwrap_or_else(|| copies.iter().find(|c| queue.iter().any(|q| q.key() == c.video.key())).unwrap_or(&copies[0]).clone());
        let (part, seen, length) = self.watched(&item.video);
        (number, item, part, seen, length)
    }

    fn episode_line(&mut self, ui: &mut Ui, r: Rect, resp: &Response, l: Line) {
        let name = l.about.map(|e| e.title.as_str()).filter(|n| !n.is_empty()).unwrap_or(&l.item.name.episode_title);
        let title = match (l.number, name) {
            (0, "") => l.item.name.title.clone(),
            (0, n) => n.to_string(),
            (e, "") => format!("Episode {e}"),
            (e, n) => format!("{e}. {n}"),
        };
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, l.on, &title));
        if !ui.is_rect_visible(r) {
            return;
        }
        let p = ui.painter().clone();
        if l.lit || l.on {
            p.rect_filled(r.shrink2(vec2(0.0, 1.0)), 12.0, Color32::from_white_alpha(if l.lit { 26 } else { 12 }));
        }
        let pic = Rect::from_min_size(r.min + vec2(8.0, 8.0), PICTURE);
        let round = CornerRadius::same(8);
        p.rect_filled(pic, round, theme::PANEL);
        let size = if PICTURE.x * ui.ctx().pixels_per_point() > 300.0 { "w780" } else { "w300" };
        self.still(ui, pic, l.about.map_or("", |e| e.still.as_str()), size, &l.item.video.thumb, round);
        if l.seen && !l.on {
            p.rect_filled(pic, round, Color32::from_black_alpha(110));
            let c = pos2(pic.right() - 15.0, pic.top() + 15.0);
            p.circle_filled(c, 10.0, theme::glass(0.86));
            p.text(c, Align2::CENTER_CENTER, icon::CHECK, theme::icons(9.5), theme::ACCENT);
        } else if l.part > 0.0 {
            parts::progress(&p, Rect::from_min_max(pos2(pic.left() + 8.0, pic.bottom() - 9.0), pos2(pic.right() - 8.0, pic.bottom() - 6.0)), l.part);
        }
        if l.lit && !l.on {
            p.circle_filled(pic.center(), 17.0, theme::glass(0.78));
            p.text(pic.center() + vec2(1.0, 0.0), Align2::CENTER_CENTER, icon::PLAY, theme::icons(13.0), theme::TEXT);
        }

        let (x, room) = (pic.right() + 14.0, r.right() - 12.0 - pic.right() - 14.0);
        let ink = if l.seen && !l.on && !l.lit { theme::SOFT } else { theme::TEXT };
        let first = words(&p, &title, theme::strong(14.5), ink, room, 1);
        let (second, tint) = if l.on { ("Playing now".to_string(), theme::ACCENT) } else { (left(l.about.map_or(0, |e| e.minutes), l.length, l.part, l.seen), theme::FAINT) };
        let second = words(&p, &second, theme::body(12.5), tint, room, 1);
        // What happens in one not seen yet is only told when asked for.
        let more = l.about.map(|e| e.overview.as_str()).filter(|o| !o.is_empty() && (l.lit || l.on));
        let more = more.map(|o| words(&p, o, theme::body(12.5), theme::SOFT, room, 2));
        let high = first.size().y + 2.0 + second.size().y + more.as_ref().map_or(0.0, |m| m.size().y + 5.0);
        let mut y = r.center().y - high / 2.0;
        let step = first.size().y + 2.0;
        p.galley(pos2(x, y), first, ink);
        y += step;
        let step = second.size().y + 5.0;
        p.galley(pos2(x, y), second, tint);
        if let Some(m) = more {
            p.galley(pos2(x, y + step), m, theme::SOFT);
        }
    }
}

struct Line<'a> {
    number: u32,
    item: &'a Item,
    about: Option<&'a crate::meta::Episode>,
    part: f32,
    seen: bool,
    length: f64,
    /// It is the one that plays.
    on: bool,
    lit: bool,
}

pub(super) fn season_name(s: u32) -> String {
    if s == 0 { "Specials".into() } else { format!("Season {s}") }
}

fn episodes_in(n: usize) -> String {
    if n == 1 { "1 episode".into() } else { format!("{n} episodes") }
}

/// How long it is, or how much of it is left once it was begun. The file knows better than what was
/// written about it.
fn left(said: u32, length: f64, part: f32, seen: bool) -> String {
    let long = if length > 0.0 { (length / 60.0).round() as u32 } else { said };
    match long {
        0 => String::new(),
        m if part > 0.0 && !seen => format!("{} left", parts::minutes(((m as f32 * (1.0 - part)).round() as u32).max(1))),
        m => parts::minutes(m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_much_is_left() {
        assert_eq!(left(45, 0.0, 0.0, false), "45 min");
        assert_eq!(left(45, 3000.0, 0.0, false), "50 min");
        assert_eq!(left(0, 3000.0, 0.5, false), "25 min left");
        assert_eq!(left(0, 3000.0, 1.0, true), "50 min");
        assert_eq!(left(0, 3000.0, 1.7, false), "1 min left");
        assert_eq!(left(0, f64::NAN, f32::NAN, false), "");
        assert_eq!((season_name(0), season_name(3)), ("Specials".into(), "Season 3".into()));
        assert_eq!((episodes_in(1), episodes_in(8)), ("1 episode".into(), "8 episodes".into()));
    }
}

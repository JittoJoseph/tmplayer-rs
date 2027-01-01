//! The page of one title: what it is, its episodes or its copies, and who is in it.

use super::*;

impl Screens {
    pub(super) fn title_page(&mut self, ui: &mut Ui, f: &mut Flow, key: &str) {
        let Some(mut t) = self.known.get(key).cloned() else {
            f.y = TOP + 60.0;
            ui.painter().text(f.at(f.gutter), Align2::LEFT_TOP, "This title is not in your chats any more.", theme::body(16.0), theme::SOFT);
            return;
        };
        // Its other episodes and copies may be further back than Home goes.
        let feed = FeedKey::Everywhere(t.name.title.clone());
        let (found, loading, done) = match self.core.model().feed(&feed) {
            Some(x) => (x.videos().to_vec(), x.loading(), x.done()),
            None => (vec![], false, false),
        };
        if !loading && !done && found.len() < 1000 {
            self.core.more(&feed);
        }
        if !found.is_empty() {
            self.shelf(&feed, &found);
            t = self.known.get(key).cloned().unwrap_or(t);
        }

        let work = self.work(&t.name).here();
        let details = work.as_ref().and_then(|w| self.meta.details(w).here());
        let name = work.as_ref().map_or_else(|| t.name.title.clone(), |w| w.title.clone());
        let tall = ui.clip_rect().height();
        let base = (tall * 0.76).clamp(400.0, 1100.0);
        let art = work.as_ref().map(|w| w.backdrop.clone()).unwrap_or_default();
        if art.is_empty() {
            self.still_scene(ui, f, &t, base);
        } else {
            self.scene(ui, f, &[(&art, 1.0)], base);
        }

        let keys = self.keys;
        let x = f.origin.x + f.gutter;
        let width = (f.inner() * 0.55).clamp(300.0, 720.0);
        let by = f.origin.y + base - 48.0 - 34.0;
        let (next, place) = t.next(&self.core.store.get());
        let r = parts::pill(ui, pos2(x, by), icon::PLAY, &home::play_words(&t, &next, place), true, keys);
        if self.came == Some(r.id) {
            ui.scroll_to_rect(Rect::from_min_size(f.origin, vec2(10.0, 10.0)), None);
        }
        if r.clicked() {
            self.play(&next.video, t.queue(&next));
        }
        if place > 0.0 {
            parts::progress(ui.painter(), Rect::from_min_size(pos2(r.rect.left() + 22.0, r.rect.bottom() + 9.0), vec2(r.rect.width() - 44.0, 3.0)), place);
        }
        let mut bx = r.rect.right() + 36.0;
        let on = self.listed(&t);
        if disc(ui, pos2(bx, by + 24.0), 48.0, if on { icon::CHECK } else { icon::ADD }, if on { "Take off My List" } else { "Add to My List" }, false, keys).clicked() {
            self.list_or_not(&t);
        }
        bx += 60.0;
        if place > 0.0 {
            if disc(ui, pos2(bx, by + 24.0), 48.0, icon::REFRESH, "Start from the beginning", false, keys).clicked() {
                self.mark(&next.video, false);
                self.play(&next.video, t.queue(&next));
            }
            bx += 60.0;
        }
        let (_, seen, _) = self.watched(&next.video);
        let seen = seen || t.finished(&self.core.store.get());
        if disc(ui, pos2(bx, by + 24.0), 48.0, icon::SEEN, if seen { "Mark as not watched" } else { "Mark as watched" }, seen, keys).clicked() {
            let all: Vec<_> = if seen { t.items.iter().map(|i| i.video.clone()).collect() } else if t.show() { t.episodes().values().map(|c| c[0].video.clone()).collect() } else { vec![next.video.clone()] };
            for v in all {
                self.mark(&v, !seen);
            }
        }
        bx += 60.0;
        if !t.show() && !next.video.locked && disc(ui, pos2(bx, by + 24.0), 48.0, icon::DOWNLOAD, "Save on this PC", false, keys).clicked() {
            self.save(&next.video);
        }

        let mut y = by - 22.0;
        let overview = work.as_ref().map(|w| w.overview.clone()).unwrap_or_default();
        if !overview.is_empty() {
            let g = words(ui.painter(), &overview, theme::body(15.5), theme::SOFT, width, if tall > 620.0 { 5 } else { 3 });
            y -= g.size().y;
            ui.painter().galley(pos2(x, y), g, theme::SOFT);
        }
        if let Some(line) = details.as_ref().map(|d| d.tagline.as_str()).filter(|l| !l.is_empty() && tall > 700.0) {
            let g = words(ui.painter(), line, theme::strong(15.5), theme::TEXT, width, 1);
            y -= g.size().y + 8.0;
            ui.painter().galley(pos2(x, y), g, theme::TEXT);
        }
        y -= 34.0;
        self.facts(ui, pos2(x, y), &t, work.as_deref(), details.as_deref());
        y -= 20.0;
        self.sign(ui, pos2(x, y), &name, details.as_deref(), width, 1.0);
        f.y = base;

        if t.show() {
            self.episodes(ui, f, &t, work.as_deref(), &next, loading || !done);
        } else {
            self.versions(ui, f, &t);
        }
        if let Some(d) = details.as_ref().filter(|d| !d.cast.is_empty()) {
            self.cast(ui, f, d, &t.key);
        }
        self.related(ui, f, &t, work.as_deref());
        if work.is_some() {
            let g = words(ui.painter(), "Pictures and descriptions from TMDB. This product uses the TMDB API but is not endorsed or certified by TMDB.", theme::body(12.0), theme::FAINT, f.inner(), 2);
            ui.painter().galley(f.at(f.gutter), g, theme::FAINT);
            f.y += 30.0;
        }
    }

    /// The stage of a title without artwork: its thumbnail, large and dim.
    fn still_scene(&mut self, ui: &mut Ui, f: &Flow, t: &Title, base: f32) {
        let full = Rect::from_min_size(f.origin, vec2(f.width, base));
        let thumb = t.items.iter().map(|i| &i.video.thumb).find(|t| t.file != 0 || !t.mini.is_empty()).cloned();
        if let Some((tex, _)) = thumb.and_then(|p| self.images.get(&self.core, &p)) {
            parts::cover(ui, full, &tex, CornerRadius::ZERO, Color32::from_gray(90));
        }
        parts::fade(ui.painter(), full, f.ground, Align2::CENTER_BOTTOM);
    }

    fn episodes(&mut self, ui: &mut Ui, f: &mut Flow, t: &Arc<Title>, w: Option<&Work>, next: &Item, loading: bool) {
        let all = t.episodes();
        let seasons: Vec<u32> = all.keys().map(|k| k.0).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        let first = next.name.season.unwrap_or(1);
        let season = self.seasons.get(&t.key).copied().filter(|s| seasons.contains(s)).unwrap_or(first);
        let names: Vec<String> = seasons.iter().map(|s| if *s == 0 { "Specials".into() } else { format!("Season {s}") }).collect();
        let now = seasons.iter().position(|s| *s == season).unwrap_or(0);
        if let Some(i) = parts::choices(ui, f.at(f.gutter), &names, now, self.keys) {
            self.seasons.insert(t.key.clone(), seasons[i]);
        }
        if loading {
            let x = f.origin.x + f.width - f.gutter - 20.0;
            egui::Spinner::new().size(18.0).color(theme::FAINT).paint_at(ui, Rect::from_center_size(pos2(x, f.origin.y + f.y + 18.0), vec2(18.0, 18.0)));
        }
        f.y += 56.0;
        let known = w.and_then(|w| self.meta.season(w, season).here());
        let list: Vec<(u32, Vec<Item>)> = all.into_iter().filter(|(k, _)| k.0 == season).map(|(k, v)| (k.1, v)).collect();
        let start = list.iter().position(|(e, _)| season == first && Some(*e) == next.name.episode).unwrap_or(0);
        let wide = (self.poster_width(f) * 1.9).clamp(260.0, 400.0);
        let card = vec2(wide, wide * 9.0 / 16.0 + 120.0);
        self.row(ui, f, &format!("episodes {} {season}", t.key), list.len(), card, 20.0, start, |me, ui, i, r| {
            let (number, copies) = &list[i];
            let item = copies.iter().find(|c| c.video.key() == next.video.key()).unwrap_or(&copies[0]);
            let about = known.as_ref().and_then(|k| k.iter().find(|e| e.number == *number));
            let name = about.map(|e| e.title.as_str()).filter(|n| !n.is_empty()).unwrap_or(&item.name.episode_title);
            let first = if name.is_empty() { item.name.code() } else { format!("{number}. {name}") };
            let (place, finished, length) = me.watched(&item.video);
            let mut facts = vec![];
            match about.map(|e| e.minutes).filter(|m| *m > 0) {
                Some(m) => facts.push(parts::minutes(m)),
                None if length > 60.0 => facts.push(parts::minutes((length / 60.0) as u32)),
                _ => {}
            }
            facts.extend(item.name.quality.map(String::from));
            if item.video.size > 0 {
                facts.push(bytes(item.video.size));
            }
            let id = ui.scope_id().with(("episode", &t.key, season, number));
            let still = about.map_or("", |e| e.still.as_str());
            let size = if r.width() * ui.ctx().pixels_per_point() > 420.0 { "w780" } else { "w300" };
            let resp = me.wide(ui, r, id, still, size, &item.video.thumb, (&first, &facts.join("  \u{b7}  ")), place, "");
            if finished {
                let c = pos2(r.right() - 18.0, r.top() + 18.0);
                ui.painter().circle_filled(c, 12.0, theme::glass(0.86));
                ui.painter().text(c, Align2::CENTER_CENTER, icon::CHECK, theme::icons(11.0), theme::ACCENT);
            }
            if let Some(e) = about.filter(|e| !e.overview.is_empty()) {
                let g = words(ui.painter(), &e.overview, theme::body(13.0), theme::SOFT, r.width(), 3);
                ui.painter().galley(pos2(r.left(), r.top() + r.width() * 9.0 / 16.0 + 54.0), g, theme::SOFT);
            }
            resp.context_menu(|ui| {
                ui.set_min_width(260.0);
                if copies.len() > 1 {
                    for c in copies {
                        let text = [c.name.facts().join(" "), bytes(c.video.size)].join("  \u{b7}  ");
                        if ui.button(format!("Play {text}")).clicked() {
                            me.play(&c.video, t.queue(c));
                            ui.close();
                        }
                    }
                    ui.separator();
                }
                me.video_menu_lines(ui, &item.video, &t.queue(item));
            });
            if resp.clicked() {
                me.play(&item.video, t.queue(item));
            }
            resp
        });
        f.y += 26.0;
    }

    fn versions(&mut self, ui: &mut Ui, f: &mut Flow, t: &Arc<Title>) {
        let all = t.copies();
        self.heading_line(ui, f, if all.len() == 1 { "Version" } else { "Versions" }, false);
        let keys = self.keys;
        for item in &all {
            let v = &item.video;
            let r = Rect::from_min_size(f.at(f.gutter), vec2(f.inner().min(980.0), 64.0));
            f.y += 72.0;
            if !r.intersects(f.screen.expand(200.0)) {
                continue;
            }
            let resp = ui.interact(r, ui.scope_id().with(("version", v.chat, v.message)), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Play {}", item.name.facts().join(" "))));
            let up = lift(ui, &resp, keys);
            let p = ui.painter().clone();
            p.rect_filled(r, 14.0, Color32::from_white_alpha(13 + (20.0 * up) as u8));
            if keys && resp.has_focus() {
                p.rect_stroke(r, 14.0, Stroke::new(2.0, Color32::WHITE), egui::StrokeKind::Outside);
            }
            if self.came == Some(resp.id) {
                ui.scroll_to_rect(r.expand2(vec2(0.0, 90.0)), None);
            }
            let quality = item.name.quality.or_else(|| v.quality()).unwrap_or("Video");
            p.text(pos2(r.left() + 22.0, r.center().y), Align2::LEFT_CENTER, quality, theme::display(18.0), theme::TEXT);
            let mut facts: Vec<String> = item.name.facts().into_iter().skip(usize::from(item.name.quality.is_some())).map(String::from).collect();
            if let Some(n) = item.name.part {
                facts.insert(0, format!("Part {n}"));
            }
            facts.extend(item.name.languages.iter().take(4).map(|l| l.to_string()));
            if facts.is_empty() {
                facts.push("Original".into());
            }
            let (place, finished, length) = self.watched(v);
            let mut more = vec![bytes(v.size)];
            if length > 60.0 {
                more.push(parts::minutes((length / 60.0) as u32));
            }
            if finished {
                more.push("Watched".into());
            }
            more.retain(|m| !m.is_empty());
            let (x, room) = (r.left() + 116.0, r.width() - 116.0 - 130.0);
            let g = words(&p, &facts.join("  \u{b7}  "), theme::strong(14.0), theme::TEXT, room, 1);
            p.galley(pos2(x, r.top() + 13.0), g, theme::TEXT);
            let g = words(&p, &more.join("  \u{b7}  "), theme::body(12.5), theme::FAINT, room, 1);
            p.galley(pos2(x, r.top() + 35.0), g, theme::FAINT);
            if place > 0.0 {
                parts::progress(&p, Rect::from_min_max(pos2(r.left() + 16.0, r.bottom() - 4.0), pos2(r.right() - 16.0, r.bottom() - 1.0)), place);
            }
            p.text(pos2(r.right() - 32.0, r.center().y), Align2::CENTER_CENTER, icon::PLAY, theme::icons(17.0), theme::TEXT);
            if !v.locked && disc(ui, pos2(r.right() - 84.0, r.center().y), 38.0, icon::DOWNLOAD, "Save on this PC ", false, false).clicked() {
                self.save(v);
            }
            self.video_menu(&resp, v, &[]);
            let resp = resp.on_hover_ui(|ui| drop(ui.label(format!("From {}", self.core.model().chat_title(v.chat)))));
            if resp.clicked() {
                self.play(v, t.queue(item));
            }
        }
        f.y += 24.0;
    }

    fn cast(&mut self, ui: &mut Ui, f: &mut Flow, d: &crate::meta::Details, key: &str) {
        let by = match d.makers.as_slice() {
            [] => "Cast".into(),
            m => format!("Cast  \u{b7}  {} {}", if d.work.show { "created by" } else { "directed by" }, m.join(", ")),
        };
        self.heading_line(ui, f, &by, false);
        let size = (self.poster_width(f) * 0.68).clamp(84.0, 132.0);
        self.row(ui, f, &format!("cast {key}"), d.cast.len(), vec2(size + 16.0, size + 52.0), 14.0, 0, |me, ui, i, r| {
            let who = &d.cast[i];
            let face = Rect::from_min_size(pos2(r.center().x - size / 2.0, r.top()), vec2(size, size));
            let p = ui.painter().clone();
            p.circle_filled(face.center(), size / 2.0, Color32::from_white_alpha(20));
            match me.images.web(&who.photo, "w185") {
                Some((tex, _)) => parts::cover(ui, face, &tex, CornerRadius::same((size / 2.0) as u8), Color32::WHITE),
                None => {
                    let first: String = who.name.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect();
                    p.text(face.center(), Align2::CENTER_CENTER, first, theme::display(size * 0.26), theme::SOFT);
                }
            }
            for (text, font, ink, y) in [(&who.name, theme::strong(13.0), theme::TEXT, 10.0), (&who.role, theme::body(12.0), theme::FAINT, 29.0)] {
                let g = words(&p, text, font, ink, r.width(), 1);
                p.galley(pos2(r.center().x - g.size().x / 2.0, face.bottom() + y), g, ink);
            }
            ui.interact(r, ui.scope_id().with(("person", i)), Sense::hover())
        });
        f.y += 26.0;
    }

    /// Other titles here that share the most with this one.
    fn related(&mut self, ui: &mut Ui, f: &mut Flow, t: &Title, w: Option<&Work>) {
        let Some(w) = w else { return };
        let mut near: Vec<(f32, Arc<Title>)> = vec![];
        for e in self.entries().iter().filter(|e| e.title.key != t.key) {
            let much = e.work.as_ref().map_or(0.0, |x| rows::kinship(w, x));
            if much > 0.0 {
                near.push((much, e.title.clone()));
            }
        }
        near.sort_by(|a, b| b.0.total_cmp(&a.0));
        near.truncate(20);
        if near.len() < 3 {
            return;
        }
        self.heading_line(ui, f, "More like this", false);
        let pw = self.poster_width(f);
        self.row(ui, f, &format!("near {}", t.key), near.len(), vec2(pw, pw * 1.5 + 50.0), 18.0, 0, |me, ui, i, r| me.poster(ui, r, &near[i].1, "near"));
        f.y += 26.0;
    }
}

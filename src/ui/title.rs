//! The page of one title: what it is, its episodes, who is in it, and what is like it.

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
        let (mut next, mut place) = t.next(&self.core.store.get());
        // The copy that was chosen here, over the one that would be.
        let copies = if t.show() { vec![] } else { t.copies() };
        if let Some(c) = self.copies.get(&t.key).and_then(|k| copies.iter().find(|c| c.video.key() == *k)) {
            let (p, finished, _) = self.watched(&c.video);
            (next, place) = (c.clone(), if finished { 0.0 } else { p });
        }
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
        let mut bx = r.rect.right() + 12.0;
        if copies.len() > 1 {
            let r = parts::pill(ui, pos2(bx, by), icon::DOWN, &copy_name(&next), false, keys).on_hover_text("Choose a version");
            bx = r.rect.right() + 12.0;
            parts::menu(&r, 380.0, |ui| {
                for c in &copies {
                    if parts::option(ui, &copy_facts(c), &bytes(c.video.size), c.video.key() == next.video.key()) {
                        self.copies.insert(t.key.clone(), c.video.key());
                    }
                }
            });
        }
        bx += 24.0;
        let on = self.listed(&t);
        if disc(ui, pos2(bx, by + 24.0), 48.0, if on { icon::CHECK } else { icon::ADD }, if on { "Take off My List" } else { "Add to My List" }, false, keys).clicked() {
            self.list_or_not(&t);
        }
        bx += 60.0;
        let seen = self.watched(&next.video).1 || t.finished(&self.core.store.get());
        let more = disc(ui, pos2(bx, by + 24.0), 48.0, icon::MORE, "More", false, keys);
        parts::menu(&more, 268.0, |ui| {
            if place > 0.0 && parts::action(ui, icon::REFRESH, "Start from the beginning", "") {
                self.mark(&next.video, false);
                self.play(&next.video, t.queue(&next));
            }
            if parts::action(ui, icon::SEEN, if seen { "Mark as not watched" } else { "Mark as watched" }, "") {
                let all: Vec<_> = if seen { t.items.iter().map(|i| i.video.clone()).collect() } else if t.show() { t.episodes().values().map(|c| c[0].video.clone()).collect() } else { vec![next.video.clone()] };
                for v in all {
                    self.mark(&v, !seen);
                }
            }
            if !t.show() && !next.video.locked && parts::action(ui, icon::DOWNLOAD, "Save on this PC", "") {
                self.save(&next.video);
            }
        });

        let mut y = by - 22.0;
        if let Some(d) = details.as_ref().filter(|d| !d.makers.is_empty()) {
            let text = format!("{} {}", if t.show() { "Created by" } else { "Directed by" }, d.makers.join(", "));
            let g = words(ui.painter(), &text, theme::body(13.5), theme::FAINT, width, 1);
            y -= g.size().y;
            ui.painter().galley(pos2(x, y), g, theme::FAINT);
            y -= 10.0;
        }
        let overview = work.as_ref().map(|w| w.overview.clone()).unwrap_or_default();
        if !overview.is_empty() {
            let g = words(ui.painter(), &overview, theme::body(15.5), theme::SOFT, width, if tall > 620.0 { 4 } else { 3 });
            y -= g.size().y;
            ui.painter().galley(pos2(x, y), g, theme::SOFT);
        }
        y -= 34.0;
        self.facts(ui, pos2(x, y), &t, work.as_deref(), details.as_deref(), true);
        y -= 20.0;
        self.sign(ui, pos2(x, y), &name, details.as_deref(), width, 1.0);
        f.y = base;

        if t.show() {
            self.episodes(ui, f, &t, work.as_deref(), &next, loading || !done);
        }
        if let Some(d) = details.as_ref().filter(|d| !d.cast.is_empty()) {
            self.cast(ui, f, d, &t.key);
        }
        self.related(ui, f, &t, work.as_deref());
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
        let high = if names.len() > 1 {
            // Its words begin where everything else does.
            let r = parts::selector(ui, "season", f.at(f.gutter - 12.0), &names[now], 19.0, true);
            let list: Vec<&str> = names.iter().map(String::as_str).collect();
            if let Some(i) = parts::choose(ui, &r, &list, now, 8, 190.0) {
                self.seasons.insert(t.key.clone(), seasons[i]);
            }
            52.0
        } else {
            self.heading_line(ui, f, if season == 1 { "Episodes" } else { &names[0] }, false);
            0.0
        };
        if loading {
            let x = f.origin.x + f.width - f.gutter - 20.0;
            egui::Spinner::new().size(18.0).color(theme::FAINT).paint_at(ui, Rect::from_center_size(pos2(x, f.origin.y + f.y + high * 0.5 - 10.0), vec2(18.0, 18.0)));
        }
        f.y += high;
        let known = w.and_then(|w| self.meta.season(w, season).here());
        let list: Vec<(u32, Vec<Item>)> = all.into_iter().filter(|(k, _)| k.0 == season).map(|(k, v)| (k.1, v)).collect();
        let start = list.iter().position(|(e, _)| season == first && Some(*e) == next.name.episode).unwrap_or(0);
        let wide = (self.poster_width(f) * 1.9).clamp(260.0, 400.0);
        let card = vec2(wide, wide * 9.0 / 16.0 + 82.0);
        self.row(ui, f, &format!("episodes {} {season}", t.key), list.len(), card, 20.0, start, |me, ui, i, r| {
            let (number, copies) = &list[i];
            let item = copies.iter().find(|c| c.video.key() == next.video.key()).unwrap_or(&copies[0]);
            let about = known.as_ref().and_then(|k| k.iter().find(|e| e.number == *number));
            let name = about.map(|e| e.title.as_str()).filter(|n| !n.is_empty()).unwrap_or(&item.name.episode_title);
            let first = if name.is_empty() { item.name.code() } else { format!("{number}. {name}") };
            let (place, finished, length) = me.watched(&item.video);
            let long = about.map(|e| e.minutes).filter(|m| *m > 0).unwrap_or((length / 60.0) as u32);
            let long = if long > 0 { parts::minutes(long) } else { String::new() };
            let id = ui.scope_id().with(("episode", &t.key, season, number));
            let still = about.map_or("", |e| e.still.as_str());
            let size = if r.width() * ui.ctx().pixels_per_point() > 420.0 { "w780" } else { "w300" };
            let resp = me.wide(ui, r, id, still, size, &item.video.thumb, Label { first: &first, second: &long, over: None }, place, "");
            if finished {
                let c = pos2(r.right() - 18.0, r.top() + 18.0);
                ui.painter().circle_filled(c, 12.0, theme::glass(0.86));
                ui.painter().text(c, Align2::CENTER_CENTER, icon::CHECK, theme::icons(11.0), theme::ACCENT);
            }
            if let Some(e) = about.filter(|e| !e.overview.is_empty()) {
                let g = words(ui.painter(), &e.overview, theme::body(13.0), theme::FAINT, r.width(), 2);
                ui.painter().galley(pos2(r.left(), r.top() + r.width() * 9.0 / 16.0 + 35.0), g, theme::FAINT);
            }
            parts::context(&resp, |ui| {
                if copies.len() > 1 {
                    for c in copies {
                        if parts::action(ui, icon::PLAY, &copy_facts(c), &bytes(c.video.size)) {
                            me.play(&c.video, t.queue(c));
                        }
                    }
                    parts::rule(ui);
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

    fn cast(&mut self, ui: &mut Ui, f: &mut Flow, d: &crate::meta::Details, key: &str) {
        self.heading_line(ui, f, "Cast", false);
        let size = (self.poster_width(f) * 0.68).clamp(84.0, 132.0);
        self.row(ui, f, &format!("cast {key}"), d.cast.len(), vec2(size + 16.0, size + 34.0), 14.0, 0, |me, ui, i, r| {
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
            let g = words(&p, &who.name, theme::body(13.0), theme::SOFT, r.width(), 1);
            p.galley(pos2(r.center().x - g.size().x / 2.0, face.bottom() + 10.0), g, theme::SOFT);
            let resp = ui.interact(r, ui.scope_id().with(("person", i)), Sense::hover());
            if who.role.is_empty() { resp } else { resp.on_hover_text(format!("{} as {}", who.name, who.role)) }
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
        self.row(ui, f, &format!("near {}", t.key), near.len(), vec2(pw, pw * 1.5), 18.0, 0, |me, ui, i, r| me.poster(ui, r, &near[i].1, "near"));
        f.y += 26.0;
    }
}

/// What a copy is called on the button that chooses between them.
fn copy_name(i: &Item) -> String {
    let quality = i.name.quality.or_else(|| i.video.quality()).unwrap_or("Original");
    let part = i.name.part.map(|n| format!("Part {n}  ")).unwrap_or_default();
    format!("{part}{quality}{}", if i.name.hdr { " HDR" } else { "" })
}

/// The same with all that tells one from another.
fn copy_facts(i: &Item) -> String {
    let more = [i.name.source, i.name.sound].into_iter().flatten().map(String::from);
    let spoken = i.name.languages.iter().take(3).map(|l| l.to_string());
    [copy_name(i)].into_iter().chain(more).chain(spoken).collect::<Vec<_>>().join("  \u{b7}  ")
}

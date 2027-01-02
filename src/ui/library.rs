//! Looking through what there is: every title by kind, the chats, one chat, My List, a search, and the downloads.

use super::*;

impl Screens {
    /// The name of a page, under the bar, for one that the bar does not name.
    pub(super) fn page_name(&mut self, ui: &Ui, f: &mut Flow, name: &str) {
        f.y = TOP + 34.0;
        let g = words(ui.painter(), name, theme::display(34.0), theme::TEXT, f.inner(), 1);
        ui.painter().galley(f.at(f.gutter), g, theme::TEXT);
        f.y += 64.0;
    }

    pub(super) fn line(&mut self, ui: &Ui, f: &mut Flow, text: &str) {
        let g = words(ui.painter(), text, theme::body(16.0), theme::SOFT, f.inner().min(620.0), 4);
        let h = g.size().y;
        ui.painter().galley(f.at(f.gutter), g, theme::SOFT);
        f.y += h + 20.0;
    }

    /// What stands in the middle of a page with nothing on it, and how something gets there.
    fn blank(&mut self, ui: &Ui, f: &mut Flow, mark: &str, first: &str, second: &str) {
        let p = ui.painter();
        let x = f.screen.center().x;
        let mut y = f.origin.y + f.y + ((f.screen.height() - f.y) * 0.34 - 60.0).max(20.0);
        p.circle_filled(pos2(x, y), 34.0, Color32::from_white_alpha(14));
        p.text(pos2(x, y), egui::Align2::CENTER_CENTER, mark, theme::icons(24.0), theme::SOFT);
        y += 56.0;
        for (text, font, colour) in [(first, theme::display(21.0), theme::TEXT), (second, theme::body(15.0), theme::SOFT)] {
            if text.is_empty() {
                continue;
            }
            let g = words(p, text, font, colour, f.inner().min(460.0), 3);
            let h = g.size().y;
            p.galley(pos2(x - g.size().x / 2.0, y), g, colour);
            y += h + 8.0;
        }
        f.y = y - f.origin.y;
    }

    /// Every title, or those of one kind or language.
    pub(super) fn browse(&mut self, ui: &mut Ui, f: &mut Flow) {
        f.y = TOP + 22.0;
        let all = self.entries();
        let mut x = f.gutter;
        if all.iter().any(|e| e.title.show()) {
            let (to, wide) = parts::segments(ui, f.at(x), &["All", rows::SERIES], usize::from(self.pick.series));
            if let Some(i) = to {
                self.pick.series = i == 1;
            }
            x += wide + 14.0;
        }
        let (kinds, tongues) = (rows::kinds(&all), rows::tongues(&all));
        for (any, names, now) in [("All genres", &kinds, &mut self.pick.kind), ("All languages", &tongues, &mut self.pick.tongue)] {
            if !names.is_empty() {
                x += parts::filter(ui, f.at(x), any, names, now) + 4.0;
            }
        }
        f.y += 60.0;
        let list = rows::picked(&all, &self.pick);
        // What another choice brings comes in softly.
        let whole = ui.opacity();
        let (t, _) = parts::arrive(ui, ui.scope_id().with(("picked", self.pick.series, &self.pick.kind, &self.pick.tongue)));
        ui.set_opacity(whole * t);
        self.posters(ui, f, &list, "browse");
        ui.set_opacity(whole);
        // Further back, as far as is sensible to look everything up.
        let near = f.origin.y + f.y < f.screen.bottom() + 900.0;
        if near && self.far == Far::Enough && self.reach < 3000 {
            self.reach += 500;
            self.far = Far::Coming;
        }
        if self.far != Far::Coming {
            if list.is_empty() {
                if self.pick != Pick::default() {
                    self.blank(ui, f, icon::BROWSE, "Nothing matches these filters", "");
                } else if self.core.store.get().settings.chats.all() {
                    self.blank(ui, f, icon::BROWSE, "No titles here yet", "They come from the videos in your chats.");
                } else {
                    self.blank(ui, f, icon::BROWSE, "No titles here yet", "They come from the chats you chose in Settings, under Telegram.");
                }
            }
        } else {
            let r = Rect::from_center_size(pos2(f.origin.x + f.width / 2.0, f.origin.y + f.y + 24.0), egui::Vec2::splat(28.0));
            if r.intersects(f.screen) {
                egui::Spinner::new().size(28.0).color(theme::SOFT).paint_at(ui, r);
            }
            f.y += 60.0;
        }
    }

    pub(super) fn chats(&mut self, ui: &mut Ui, f: &mut Flow) {
        self.page_name(ui, f, "Chats");
        let all = self.core.model().chats();
        let r = Rect::from_min_size(f.at(f.gutter), vec2(f.inner().min(420.0), 44.0));
        let mut filter = std::mem::take(&mut self.chat_filter);
        parts::field(ui, r, &mut filter, "Find a chat");
        let want = filter.trim().to_lowercase();
        self.chat_filter = filter;
        f.y += 72.0;
        let list: Vec<Chat> = all.iter().filter(|c| want.is_empty() || c.title.to_lowercase().contains(&want)).cloned().collect();
        if list.is_empty() {
            let text = if all.is_empty() { "Your chats are on their way from Telegram." } else { "No chat with that name." };
            return self.line(ui, f, text);
        }
        let least = (f.width * 0.1).clamp(128.0, 190.0);
        self.cells(ui, f, list.len(), least, |w| w * 0.72 + 58.0, |me, ui, i, r| me.chat_card(ui, r, &list[i]));
    }

    fn chat_card(&mut self, ui: &mut Ui, r: Rect, c: &Chat) -> Response {
        let resp = ui.interact(r, ui.scope_id().with(("chat", c.id)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &c.title));
        let up = lift(ui, &resp, self.keys);
        let size = r.width() * 0.72;
        let face = Rect::from_center_size(pos2(r.center().x, r.top() + size / 2.0), egui::Vec2::splat(size * (1.0 + 0.04 * up)));
        self.face(ui, face, c);
        if up > 0.01 {
            ui.painter().circle_stroke(face.center(), face.width() / 2.0 + 3.5, Stroke::new(2.5, Color32::WHITE.gamma_multiply(up)));
        }
        let mut job = egui::text::LayoutJob::simple(c.title.clone(), theme::strong(14.0), theme::TEXT, r.width() - 4.0);
        job.wrap.max_rows = 2;
        job.halign = egui::Align::Center;
        let g = ui.painter().layout_job(job);
        ui.painter().galley(pos2(r.center().x, r.top() + size + 14.0), g, theme::TEXT);
        if resp.clicked() {
            self.query.clear();
            self.clips = false;
            self.go(Page::Chat(c.id));
        }
        resp
    }

    /// What is searched for: what was typed, once the typing rests.
    fn settled(&mut self, ui: &Ui, place: &str) -> String {
        let typed = self.query.trim().to_string();
        if typed != self.asked.0 {
            self.asked = (typed.clone(), Instant::now());
        }
        let held = egui::Id::unique(("searched", place));
        let rest = Duration::from_millis(350);
        if typed.is_empty() || self.asked.1.elapsed() >= rest {
            ui.data_mut(|d| d.insert_temp(held, typed.clone()));
            return typed;
        }
        ui.ctx().request_repaint_after(rest);
        ui.data(|d| d.get_temp(held)).unwrap_or_default()
    }

    pub(super) fn chat(&mut self, ui: &mut Ui, f: &mut Flow, id: i64) {
        let chat = self.core.model().chats().into_iter().find(|c| c.id == id).unwrap_or_else(|| Chat { id, title: self.core.model().chat_title(id).into(), ..Default::default() });
        f.y = TOP + 34.0;
        let face = Rect::from_min_size(f.at(f.gutter), vec2(76.0, 76.0));
        self.face(ui, face, &chat);
        let tools = 360.0f32.min(f.inner() * 0.4);
        let right = f.origin.x + f.width - f.gutter;
        let g = words(ui.painter(), &chat.title, theme::display(30.0), theme::TEXT, f.inner() - tools - 190.0, 1);
        ui.painter().galley(pos2(face.right() + 22.0, face.center().y - g.size().y / 2.0), g, theme::TEXT);
        let y = face.center().y;
        let mut query = std::mem::take(&mut self.query);
        parts::field(ui, Rect::from_min_size(pos2(right - tools, y - 22.0), vec2(tools, 44.0)), &mut query, "Search this chat");
        self.query = query;
        let keys = self.keys;
        let key = FeedKey::Chat(id, self.settled(ui, "chat"));
        if disc(ui, pos2(right - tools - 36.0, y), 44.0, icon::REFRESH, "Load again", false, keys).clicked() {
            self.core.refresh(&key);
        }
        f.y += 106.0;
        self.results(ui, f, &key, "This chat has no videos");
    }

    pub(super) fn search(&mut self, ui: &mut Ui, f: &mut Flow) {
        f.y = TOP + 40.0;
        let w = f.inner().min(760.0);
        let r = Rect::from_min_size(pos2(f.origin.x + (f.width - w) / 2.0, f.origin.y + f.y), vec2(w, 54.0));
        let mut query = std::mem::take(&mut self.query);
        let edit = parts::field(ui, r, &mut query, "Search your videos");
        self.query = query;
        if self.query.is_empty() && !edit.has_focus() && !self.keys && ui.memory(|m| m.focused().is_none()) {
            edit.request_focus();
        }
        f.y += 92.0;
        let query = self.settled(ui, "everywhere");
        if query.is_empty() {
            let shelf = self.latest();
            let titles = shelf.titles.iter().take(60).cloned().collect::<Vec<_>>();
            if !titles.is_empty() {
                self.heading_line(ui, f, "Recently added", false);
                self.posters(ui, f, &titles, "search");
            }
            return;
        }
        self.results(ui, f, &FeedKey::Everywhere(query), "No video with that name");
    }

    fn posters(&mut self, ui: &mut Ui, f: &mut Flow, list: &[Arc<Title>], id: &str) {
        let least = self.poster_width(f) * 0.94;
        self.cells(ui, f, list.len(), least, |w| w * 1.5, |me, ui, i, r| me.poster(ui, r, &list[i], id));
    }

    /// A feed as posters and as clips, with more of it coming in near its end.
    fn results(&mut self, ui: &mut Ui, f: &mut Flow, key: &FeedKey, empty: &str) {
        let (videos, loading, done, error) = match self.core.model().feed(key) {
            Some(x) => (x.videos().to_vec(), x.loading(), x.done(), x.error.clone()),
            None => (vec![], false, false, None),
        };
        // A chat that is looked at by itself shows what it has.
        let videos = if matches!(key, FeedKey::Everywhere(_)) { self.from_sources(videos) } else { videos };
        let shelf = self.shelf(key, &videos);
        let both = !shelf.titles.is_empty() && !shelf.clips.is_empty();
        let clips = if both { self.clips } else { shelf.titles.is_empty() };
        if both {
            if let Some(i) = parts::segments(ui, f.at(f.gutter), &["Titles", "Clips"], usize::from(clips)).0 {
                self.clips = i == 1;
            }
            f.y += 62.0;
        }
        if clips {
            let mut queue = shelf.clips.clone();
            queue.sort_by_key(|v| (v.chat, v.message));
            let least = (f.width * 0.17).clamp(210.0, 320.0);
            self.cells(ui, f, shelf.clips.len(), least, |w| w * 9.0 / 16.0 + 38.0, |me, ui, i, r| me.clip(ui, r, &shelf.clips[i], "feed", &queue));
        } else {
            self.posters(ui, f, &shelf.titles, "feed");
        }
        if let Some(e) = &error {
            self.line(ui, f, e);
        } else if done && videos.is_empty() {
            self.blank(ui, f, icon::SEARCH, empty, "");
        }
        let near = f.origin.y + f.y < f.screen.bottom() + 900.0;
        if near && !loading && !done {
            self.core.more(key);
        }
        if !done {
            let r = Rect::from_center_size(pos2(f.origin.x + f.width / 2.0, f.origin.y + f.y + 24.0), egui::Vec2::splat(28.0));
            if r.intersects(f.screen) {
                egui::Spinner::new().size(28.0).color(theme::SOFT).paint_at(ui, r);
            }
            f.y += 60.0;
        }
    }

    pub(super) fn my_list(&mut self) -> Vec<Arc<Title>> {
        let mut all: Vec<(u64, Arc<Video>)> = self.core.store.get().list.values().map(|l| (l.added, Arc::new(l.video.clone()))).collect();
        all.sort_by_key(|l| std::cmp::Reverse(l.0));
        all.iter().filter_map(|(_, v)| self.title_of(v)).collect()
    }

    pub(super) fn list(&mut self, ui: &mut Ui, f: &mut Flow) {
        f.y = TOP + 26.0;
        let all = self.my_list();
        if all.is_empty() {
            return self.blank(ui, f, icon::LIST, "Your list is empty", "Add a title with the plus button on its page.");
        }
        self.posters(ui, f, &all, "list");
    }

    pub(super) fn downloads(&mut self, ui: &mut Ui, f: &mut Flow) {
        let core = self.core.clone();
        let folder = core.download_folder();
        self.page_name(ui, f, "Saved videos");
        let keys = self.keys;
        let mut list = core.store.get().downloads.clone();
        list.sort_by_key(|d| std::cmp::Reverse(d.added));
        if list.is_empty() {
            return self.blank(ui, f, icon::DOWNLOAD, "Nothing saved yet", "Right-click a title, or press More while it plays, to save it on this computer.");
        }
        for d in &list {
            let wide = f.inner().min(920.0);
            let r = Rect::from_min_size(f.at(f.gutter - 10.0), vec2(wide, 92.0));
            f.y += 100.0;
            if !r.intersects(f.screen) {
                continue;
            }
            let v = Arc::new(d.video.clone());
            let id = d.video.key();
            let resp = ui.interact(r, ui.scope_id().with(("download", &id)), Sense::click());
            let up = lift(ui, &resp, keys);
            let p = ui.painter().clone();
            p.rect_filled(r, 14.0, Color32::from_white_alpha((22.0 * up) as u8));
            if keys && resp.has_focus() {
                p.rect_stroke(r, 14.0, Stroke::new(2.0, Color32::WHITE), egui::StrokeKind::Outside);
            }
            let name = self.names.of(&v);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Play {}", name.title)));
            let work = if name.known { self.work(&name).here() } else { None };
            let pic = Rect::from_min_size(r.min + vec2(10.0, 10.0), vec2(128.0, 72.0));
            p.rect_filled(pic, theme::ROUND, theme::PANEL);
            let art = work.as_ref().and_then(|w| self.images.web(&w.backdrop, "w300")).map(|t| t.0);
            if let Some(tex) = art.or_else(|| self.images.get(&core, &core.fresh(&v).thumb).map(|t| t.0)) {
                parts::cover(ui, pic, &tex, theme::ROUND, Color32::WHITE);
            }
            let title = work.as_ref().map_or_else(|| name.title.clone(), |w| w.title.clone());
            let title = if name.show() { format!("{title}  \u{b7}  {}", name.code()) } else { title };
            let x = pic.right() + 20.0;
            let room = r.right() - 190.0 - x;
            let g = words(&p, &title, theme::strong(15.5), theme::TEXT, room, 1);
            p.galley(pos2(x, r.top() + 20.0), g, theme::TEXT);
            let here = d.saved.as_ref().filter(|p| p.exists());
            let going = core.download_progress(&id);
            let (text, ink) = match (&d.saved, &d.error, going) {
                (Some(_), ..) if here.is_some() => (bytes(d.video.size), theme::FAINT),
                (Some(_), ..) => ("The file was moved or deleted".into(), theme::FAINT),
                (_, Some(e), _) => (e.clone(), theme::BAD),
                (.., Some(x)) => (format!("{:.0}% of {}", x * 100.0, bytes(d.video.size)), theme::SOFT),
                _ => ("Waiting".into(), theme::FAINT),
            };
            let g = words(&p, &text, theme::body(13.0), ink, room, 1);
            p.galley(pos2(x, r.top() + 46.0), g, ink);
            if let (Some(x2), None) = (going, &d.saved) {
                parts::progress(&p, Rect::from_min_size(pos2(x, r.top() + 72.0), vec2(room.max(40.0), 3.0)), x2);
            }
            let y = r.center().y;
            // What else can be done with it shows with the pointer on it, and where something is amiss.
            if !ui.rect_contains_pointer(r) && d.error.is_none() && !(keys && resp.has_focus()) {
                if resp.clicked() {
                    self.play(&v, vec![]);
                }
                continue;
            }
            if disc(ui, pos2(r.right() - 36.0, y), 40.0, icon::CLOSE, &format!("Take {title} off this list"), false, false).clicked() {
                core.forget_download(&id);
            }
            if let Some(path) = here {
                if disc(ui, pos2(r.right() - 86.0, y), 40.0, icon::FOLDER, "Show in folder", false, false).clicked() {
                    crate::os::reveal(path, true);
                }
            } else if d.error.is_some() && disc(ui, pos2(r.right() - 86.0, y), 40.0, icon::REFRESH, "Try again", false, false).clicked() {
                core.download(&v);
            }
            if resp.clicked() {
                self.play(&v, vec![]);
            }
        }
        f.y += 16.0;
        let r = parts::pill(ui, f.at(f.gutter), icon::FOLDER, "Open the folder", false, keys);
        if r.on_hover_text(folder.to_string_lossy()).clicked() {
            crate::os::reveal(&folder, false);
        }
        f.y += 60.0;
    }
}

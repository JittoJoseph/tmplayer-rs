//! Which chats the library is made from: a switch for each.

use super::*;
use crate::store::Sources;

const TALL: f32 = 70.0;

impl Screens {
    pub(super) fn sources(&mut self, ui: &mut Ui, f: &mut Flow) {
        self.page_name(ui, f, "Chats in your library");
        let now = self.core.store.get().settings.chats.clone();
        let mut next = now.clone();
        let wide = f.inner().min(780.0);
        let note = format!("{} Nothing changes in Telegram, and what you began to watch stays.", now.words());
        let g = words(ui.painter(), &note, theme::body(15.0), theme::SOFT, wide, 4);
        let h = g.size().y;
        ui.painter().galley(f.at(f.gutter), g, theme::SOFT);
        f.y += h + 22.0;

        let right = f.origin.x + f.gutter + wide;
        let middle = f.origin.y + f.y + 22.0;
        let off = parts::plain(ui, right, middle, "Turn all off", theme::TEXT);
        let on = parts::plain(ui, off.rect.left() - 10.0, middle, "Turn all on", theme::TEXT);
        if on.clicked() {
            next = Sources::default();
        } else if off.clicked() {
            next = Sources { only: true, ..Default::default() };
        }
        let mut filter = std::mem::take(&mut self.chat_filter);
        let room = (on.rect.left() - 18.0 - f.origin.x - f.gutter).clamp(120.0, 420.0);
        parts::field(ui, Rect::from_min_size(f.at(f.gutter), vec2(room, 44.0)), &mut filter, "Find a chat");
        let want = filter.trim().to_lowercase();
        self.chat_filter = filter;
        f.y += 64.0;

        let (all, count) = self.chats_with_videos(&now);
        let list: Vec<&Chat> = all.iter().filter(|c| want.is_empty() || c.title.to_lowercase().contains(&want)).collect();
        if list.is_empty() {
            let text = if all.is_empty() { "Your chats are on their way from Telegram." } else { "No chat with that name." };
            return self.line(ui, f, text);
        }
        let top = f.origin.y + f.y;
        let from = ((f.screen.top() - top) / TALL - 2.0).floor().max(0.0) as usize;
        let to = (((f.screen.bottom() - top) / TALL + 2.0).ceil().max(0.0) as usize).min(list.len());
        for (i, c) in list.iter().enumerate().take(to).skip(from) {
            let r = Rect::from_min_size(pos2(f.origin.x + f.gutter, top + i as f32 * TALL), vec2(wide, TALL));
            let (id, mut on) = (c.id, now.takes(c.id));
            let resp = ui.interact(r, ui.scope_id().with(("source", id)), Sense::click());
            if resp.clicked() {
                on = !on;
                next.set(id, on);
            }
            if i > 0 {
                ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, Color32::from_white_alpha(18)));
            }
            self.face(ui, Rect::from_center_size(pos2(r.left() + 23.0, r.center().y), Vec2::splat(46.0)), c);
            let x = r.left() + 64.0;
            let name = words(ui.painter(), &c.title, theme::strong(15.5), if on { theme::TEXT } else { theme::SOFT }, r.right() - 70.0 - x, 1);
            let has = match count.get(&id) {
                None => String::new(),
                Some(1) => "1 recent video".into(),
                Some(n) => format!("{n} recent videos"),
            };
            let y = if has.is_empty() { r.center().y - name.size().y / 2.0 } else { r.center().y - name.size().y - 1.0 };
            ui.painter().galley(pos2(x, y), name, theme::TEXT);
            ui.painter().text(pos2(x, r.center().y + 3.0), Align2::LEFT_TOP, has, theme::body(13.5), theme::FAINT);
            settings::knob(ui, &resp, pos2(r.right(), r.center().y), on, &c.title);
            if self.came == Some(resp.id) {
                ui.scroll_to_rect(r.expand2(vec2(0.0, 80.0)), None);
            }
        }
        f.y += list.len() as f32 * TALL;
        if next != now {
            self.core.store.edit(|d| d.settings.chats = next);
            self.sources_changed();
        }
    }

    /// The chats, those with the most of the latest videos first, and how many that are. One that
    /// is archived is here too if it has any.
    pub(super) fn chats_with_videos(&self, now: &Sources) -> (Vec<Chat>, HashMap<i64, usize>) {
        let mut m = self.core.model();
        let mut count: HashMap<i64, usize> = HashMap::new();
        for v in m.feed(&FeedKey::Everywhere(String::new())).map_or(&[][..], |x| x.videos()) {
            *count.entry(v.chat).or_default() += 1;
        }
        let mut all = m.chats();
        let more = m.chats_beside(|id| count.contains_key(&id) || now.chats.contains(&id));
        all.extend(more);
        all.sort_by_key(|c| std::cmp::Reverse(count.get(&c.id).copied().unwrap_or(0)));
        (all, count)
    }
}

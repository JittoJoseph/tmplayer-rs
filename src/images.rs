//! Every picture on screen: thumbnails from Telegram, posters from the web. Asked for when first
//! seen, decoded off the UI thread, forgotten when long unseen.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use crossbeam_channel::{Receiver, Sender};
use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use parking_lot::{Condvar, Mutex};

use crate::core::Core;
use crate::media::{base64, Picture};
use crate::meta::address;
use crate::web::{Answer, Web};

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    File(i32),
    Mini(u64),
    Web(String, &'static str),
}

enum Work {
    File(i32, String),
    Mini(u64, String),
}

struct Made {
    image: ColorImage,
    tint: Color32,
}

struct Slot {
    texture: Option<TextureHandle>,
    tint: Color32,
    used: u64,
}

#[derive(Default)]
struct Queue {
    /// The newest wish is served first.
    todo: Mutex<(Vec<(String, &'static str)>, bool)>,
    changed: Condvar,
}

/// The colours of chats without a photo as Telegram Desktop has them, top and foot, in Telegram's order.
const FACES: [([u8; 3], [u8; 3]); 7] = [
    ([0xff, 0x84, 0x5e], [0xd4, 0x52, 0x46]),
    ([0xfe, 0xbb, 0x5b], [0xf6, 0x81, 0x36]),
    ([0xb6, 0x94, 0xf9], [0x6c, 0x61, 0xdf]),
    ([0x9a, 0xd1, 0x64], [0x46, 0xba, 0x43]),
    ([0x5b, 0xcb, 0xe3], [0x35, 0x9a, 0xd4]),
    ([0x5c, 0xaf, 0xfa], [0x40, 0x8a, 0xcf]),
    ([0xff, 0x8a, 0xac], [0xd9, 0x55, 0x74]),
];
/// Saved Messages has this one.
pub const BLUE: u8 = 5;

pub struct Images {
    slots: HashMap<Key, Slot>,
    work: Sender<Work>,
    web: Arc<Queue>,
    made: Receiver<(Key, Option<Made>)>,
    frame: u64,
    shade: Option<TextureHandle>,
    faces: [Option<TextureHandle>; FACES.len()],
}

/// Bytes of pictures handed to the GPU in one frame at most, so a screenful arriving at once
/// cannot stall it. One always goes.
const PER_FRAME: usize = 6 << 20;
const KEPT: usize = 240 << 20;
const ON_DISK: u64 = 700 << 20;
const MOST: u64 = 24 << 20;

fn decode(bytes: &[u8], widest: u32) -> Option<Made> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(192 * 1024 * 1024);
    reader.limits(limits);
    let mut i = reader.decode().ok()?;
    if i.width() > widest {
        i = i.thumbnail(widest, widest);
    }
    let small = i.thumbnail_exact(24, 14).to_rgb8();
    let rgba = i.to_rgba8();
    Some(Made { image: ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()), tint: tint(small.as_raw()) })
}

/// The colour a picture leaves in the eye: its stronger colours count for more, and it is brought
/// to one even, dark brightness so a page can be tinted with it.
fn tint(rgb: &[u8]) -> Color32 {
    let mut sum = [0f32; 3];
    let mut all = 0f32;
    for p in rgb.chunks_exact(3) {
        let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
        let (high, low) = (r.max(g).max(b), r.min(g).min(b));
        let weight = (high - low) * (high - low) / 255.0 + 1.0;
        for (s, c) in sum.iter_mut().zip([r, g, b]) {
            *s += c * weight;
        }
        all += weight;
    }
    let c = sum.map(|s| s / all.max(1.0));
    let light = (c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11).max(1.0);
    let f = 78.0 / light;
    Color32::from_rgb((c[0] * f).min(190.0) as u8, (c[1] * f).min(190.0) as u8, (c[2] * f).min(190.0) as u8)
}

fn hash(s: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Deletes the pictures longest unseen until the folder is small enough.
fn trim(folder: &Path) {
    let Ok(all) = std::fs::read_dir(folder) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = all
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len(), e.path()))
        })
        .collect();
    let mut size: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, n, path) in files {
        if size <= ON_DISK {
            return;
        }
        if std::fs::remove_file(path).is_ok() {
            size -= n;
        }
    }
}

fn from_web(web: &Web, folder: &Path, name: &str, size: &'static str) -> Option<Made> {
    let widest = if size == "original" { 2560 } else { 1280 };
    let path = folder.join(format!("{size}-{name}"));
    if let Some(m) = std::fs::read(&path).ok().and_then(|b| decode(&b, widest)) {
        return Some(m);
    }
    let bytes = match web.get(&address(name, size), &[], MOST) {
        Answer::Body(b) => b,
        Answer::Nothing => return None,
        // Some networks block TMDB's own address.
        Answer::Later(_) if size != "original" => match web.get(&format!("https://web.tmplayer.org/tmdb/img/{size}/{name}"), &[], MOST) {
            Answer::Body(b) => b,
            _ => return None,
        },
        Answer::Later(_) => return None,
    };
    let made = decode(&bytes, widest)?;
    let tmp = folder.join(format!("{size}-{name}.tmp"));
    if std::fs::write(&tmp, &bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
    Some(made)
}

impl Drop for Images {
    fn drop(&mut self) {
        self.web.todo.lock().1 = true;
        self.web.changed.notify_all();
    }
}

impl Images {
    pub fn new(folder: PathBuf, wake: impl Fn() + Clone + Send + 'static) -> Images {
        let (work, todo) = crossbeam_channel::unbounded::<Work>();
        let (done, made) = crossbeam_channel::unbounded();
        for _ in 0..2 {
            let (todo, done, wake) = (todo.clone(), done.clone(), wake.clone());
            let _ = std::thread::Builder::new().name("images".into()).spawn(move || {
                for w in todo {
                    let r = match w {
                        Work::File(id, path) => (Key::File(id), std::fs::read(path).ok().and_then(|b| decode(&b, 640))),
                        Work::Mini(h, text) => (Key::Mini(h), base64(&text).and_then(|b| decode(&b, 640))),
                    };
                    if done.send(r).is_err() {
                        return;
                    }
                    wake();
                }
            });
        }
        let web: Arc<Queue> = Default::default();
        let _ = std::fs::create_dir_all(&folder);
        let client = Arc::new(Web::new());
        for n in 0..5 {
            let (queue, done, wake, folder, client) = (web.clone(), done.clone(), wake.clone(), folder.clone(), client.clone());
            let _ = std::thread::Builder::new().name("posters".into()).spawn(move || {
                if n == 0 {
                    trim(&folder);
                }
                loop {
                    let (name, size) = {
                        let mut t = queue.todo.lock();
                        loop {
                            if t.1 {
                                return;
                            }
                            // The latest asked for is what is on screen now; the large picture at
                            // the top of a page is asked for first, and must not come last.
                            let at = t.0.iter().rposition(|w| w.1 == "w1280").or(t.0.len().checked_sub(1));
                            if let Some(at) = at {
                                break t.0.remove(at);
                            }
                            queue.changed.wait(&mut t);
                        }
                    };
                    let made = from_web(&client, &folder, &name, size);
                    if done.send((Key::Web(name, size), made)).is_err() {
                        return;
                    }
                    wake();
                }
            });
        }
        Images { slots: HashMap::new(), work, web, made, frame: 0, shade: None, faces: Default::default() }
    }

    /// Dark at the foot and clear from the middle up, to stretch over a picture with words on it.
    /// A picture of its own, as only those can have round corners.
    pub fn shade(&mut self, ctx: &Context) -> TextureHandle {
        self.shade
            .get_or_insert_with(|| {
                let dark = |i: usize| {
                    let t = ((i as f32 / 63.0 - 0.35) / 0.65).clamp(0.0, 1.0);
                    Color32::from_black_alpha((t * t * (3.0 - 2.0 * t) * 215.0) as u8)
                };
                ctx.load_texture("shade", ColorImage::new([1, 64], (0..64).map(dark).collect()), TextureOptions::LINEAR)
            })
            .clone()
    }

    /// What a chat without a photo is shown on.
    pub fn face(&mut self, ctx: &Context, colour: u8) -> TextureHandle {
        let n = colour as usize % FACES.len();
        self.faces[n]
            .get_or_insert_with(|| {
                let (top, foot) = FACES[n];
                let at = |i: usize| {
                    let part = |c: usize| (top[c] as f32 + (foot[c] as f32 - top[c] as f32) * i as f32 / 31.0).round() as u8;
                    Color32::from_rgb(part(0), part(1), part(2))
                };
                ctx.load_texture("face", ColorImage::new([1, 32], (0..32).map(at).collect()), TextureOptions::LINEAR)
            })
            .clone()
    }

    /// Once a frame, before anything is drawn.
    pub fn begin(&mut self, ctx: &Context, core: &Core) {
        self.frame += 1;
        for (id, path) in core.pictures.1.try_iter() {
            let _ = self.work.send(Work::File(id, path));
        }
        let mut sent = 0;
        while sent < PER_FRAME {
            let Ok((key, made)) = self.made.try_recv() else { break };
            if let (Some(slot), Some(made)) = (self.slots.get_mut(&key), made) {
                sent += made.image.pixels().len() * 4;
                slot.tint = made.tint;
                slot.texture = Some(ctx.load_texture("picture", made.image, TextureOptions::LINEAR));
            }
        }
        if !self.made.is_empty() {
            ctx.request_repaint();
        }
        let weight = |s: &Slot| s.texture.as_ref().map_or(0, |t| t.resolution()[0] * t.resolution()[1] * 4);
        let mut total: usize = self.slots.values().map(weight).sum();
        if total > KEPT {
            // Only what has a picture: one on its way would be asked for twice.
            let mut old: Vec<(u64, Key, usize)> = self.slots.iter().filter(|(_, s)| s.texture.is_some() && s.used + 2 < self.frame).map(|(k, s)| (s.used, k.clone(), weight(s))).collect();
            old.sort_by_key(|o| o.0);
            for (_, key, n) in old {
                if total <= KEPT * 3 / 4 {
                    break;
                }
                self.slots.remove(&key);
                total -= n;
            }
        }
    }

    /// A poster, a backdrop or a face by its name at TMDB, with the colour it leaves in the eye.
    pub fn web(&mut self, name: &str, size: &'static str) -> Option<(TextureHandle, Color32)> {
        if name.is_empty() {
            return None;
        }
        let key = Key::Web(name.into(), size);
        let frame = self.frame;
        let web = &self.web;
        let slot = self.slots.entry(key).or_insert_with(|| {
            web.todo.lock().0.push((name.into(), size));
            web.changed.notify_one();
            Slot { texture: None, tint: Color32::BLACK, used: frame }
        });
        slot.used = frame;
        slot.texture.clone().map(|t| (t, slot.tint))
    }

    /// The best there is now: the picture, or its blurred miniature with `false`.
    pub fn get(&mut self, core: &Arc<Core>, p: &Picture) -> Option<(TextureHandle, bool)> {
        let frame = self.frame;
        if p.file != 0 {
            let known = self.slots.contains_key(&Key::File(p.file));
            let slot = self.slots.entry(Key::File(p.file)).or_insert(Slot { texture: None, tint: Color32::BLACK, used: frame });
            slot.used = frame;
            if let Some(t) = &slot.texture {
                return Some((t.clone(), true));
            }
            if !known {
                core.want_picture(p.file);
            }
        }
        if p.mini.is_empty() {
            return None;
        }
        let h = hash(&p.mini);
        let work = &self.work;
        let slot = self.slots.entry(Key::Mini(h)).or_insert_with(|| {
            let _ = work.send(Work::Mini(h, p.mini.clone()));
            Slot { texture: None, tint: Color32::BLACK, used: frame }
        });
        slot.used = frame;
        slot.texture.clone().map(|t| (t, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_picture_is_none() {
        assert!(decode(b"", 640).is_none());
        assert!(decode(&[0xff, 0xd8, 0xff, 0xe0, 1, 2, 3], 640).is_none());
    }

    #[test]
    fn the_strong_colour_wins() {
        let mut p = [120u8, 120, 120].repeat(20);
        p.extend([220u8, 20, 20].repeat(10));
        let t = tint(&p);
        assert!(t.r() > t.g() + 40 && t.r() > t.b() + 40, "{t:?}");
        let _ = tint(&[]);
        let _ = tint(&[0; 30]);
    }
}

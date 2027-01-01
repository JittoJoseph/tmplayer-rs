//! The look: a dark room lit by the artwork. Manrope for words, Windows' own icons.

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke};

pub const BACK: Color32 = Color32::from_rgb(11, 11, 14);
pub const PANEL: Color32 = Color32::from_rgb(27, 27, 33);
/// What menus lie on.
pub const SURFACE: Color32 = Color32::from_rgb(29, 29, 32);
pub const RAISED: Color32 = Color32::from_rgb(42, 42, 50);
pub const LINE: Color32 = Color32::from_rgb(48, 48, 56);
pub const TEXT: Color32 = Color32::from_rgb(244, 244, 247);
pub const SOFT: Color32 = Color32::from_rgb(190, 190, 200);
pub const FAINT: Color32 = Color32::from_rgb(150, 150, 162);
pub const ACCENT: Color32 = Color32::from_rgb(121, 208, 245);
pub const NEW: Color32 = Color32::from_rgb(245, 165, 36);
/// Words on a white button.
pub const INK: Color32 = Color32::from_rgb(14, 14, 18);
pub const BAD: Color32 = Color32::from_rgb(255, 128, 128);

pub const ROUND: CornerRadius = CornerRadius::same(10);

/// A see-through surface over artwork.
pub fn glass(strength: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(20, 20, 26, (strength.clamp(0.0, 1.0) * 255.0) as u8)
}

pub mod icon {
    pub const SEARCH: &str = "\u{E721}";
    pub const DOWNLOAD: &str = "\u{E896}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const PLAY: &str = "\u{F5B0}";
    pub const PAUSE: &str = "\u{F8AE}";
    pub const BACK: &str = "\u{E72B}";
    pub const FULL: &str = "\u{E740}";
    pub const WINDOW: &str = "\u{E73F}";
    pub const VOLUME: &str = "\u{E767}";
    pub const MUTE: &str = "\u{E74F}";
    pub const CAPTIONS: &str = "\u{E7F0}";
    pub const NEXT: &str = "\u{E893}";
    pub const BACK_10: &str = "\u{ED3C}";
    pub const FORWARD_30: &str = "\u{ED3D}";
    pub const CHECK: &str = "\u{E73E}";
    pub const CLOSE: &str = "\u{E711}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const FOLDER: &str = "\u{E8B7}";
    pub const AUDIO: &str = "\u{E8D6}";
    pub const ADD: &str = "\u{E710}";
    pub const INFO: &str = "\u{E946}";
    pub const BROWSE: &str = "\u{F0E2}";
    pub const EPISODES: &str = "\u{E7C4}";
    pub const LIST: &str = "\u{E8FD}";
    pub const STARRED: &str = "\u{E735}";
    pub const LEFT: &str = "\u{E76B}";
    pub const RIGHT: &str = "\u{E76C}";
    pub const DOWN: &str = "\u{E70D}";
    pub const MORE: &str = "\u{E712}";
    pub const SEEN: &str = "\u{E7B3}";
    pub const SPEED: &str = "\u{EC4A}";
    pub const FIT: &str = "\u{E9A6}";
    pub const CAST: &str = "\u{E7F4}";
    pub const MINIMISE: &str = "\u{E921}";
    pub const MAXIMISE: &str = "\u{E922}";
    pub const RESTORE: &str = "\u{E923}";
    pub const SHUT: &str = "\u{E8BB}";
}

pub fn body(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}

pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}

pub fn icons(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub fn apply(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let mut load = |name: &str, files: &[&str]| -> bool {
        for f in files {
            if let Ok(bytes) = std::fs::read(format!("{windir}\\Fonts\\{f}")) {
                fonts.font_data.insert(name.into(), FontData::from_owned(bytes).into());
                return true;
            }
        }
        false
    };
    let text = load("segoe", &["segoeui.ttf"]);
    let icons = load("icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    // Names in other scripts, whichever of these the system has.
    let others: Vec<&str> = [("indic", "Nirmala.ttc"), ("indic2", "Nirmala.ttf"), ("cjk", "msyh.ttc"), ("korean", "malgun.ttf"), ("emoji", "seguiemj.ttf"), ("symbols", "seguisym.ttf")]
        .into_iter()
        .filter(|(n, f)| load(n, &[f]))
        .map(|(n, _)| n)
        .collect();
    let base = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (name, bytes) in [
        ("manrope", include_bytes!("../../assets/fonts/Manrope-500.ttf").as_slice()),
        ("manrope bold", include_bytes!("../../assets/fonts/Manrope-700.ttf").as_slice()),
        ("manrope extra", include_bytes!("../../assets/fonts/Manrope-800.ttf").as_slice()),
    ] {
        fonts.font_data.insert(name.into(), FontData::from_static(bytes).into());
    }
    let family = |first: &str| -> Vec<String> {
        [first].into_iter().chain(text.then_some("segoe")).chain(others.iter().copied()).map(String::from).chain(base.iter().cloned()).collect()
    };
    let regular = family("manrope");
    fonts.families.insert(FontFamily::Name("strong".into()), family("manrope bold"));
    fonts.families.insert(FontFamily::Name("display".into()), family("manrope extra"));
    fonts.families.insert(FontFamily::Name("icons".into()), if icons { vec!["icons".into()] } else { regular.clone() });
    fonts.families.insert(FontFamily::Monospace, regular.clone());
    fonts.families.insert(FontFamily::Proportional, regular);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        use egui::TextStyle::*;
        s.text_styles = [(Small, body(12.5)), (Body, body(14.5)), (Button, strong(14.0)), (Heading, strong(22.0)), (Monospace, FontId::monospace(13.0))].into();
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.interact_size.y = 32.0;
        s.spacing.slider_width = 260.0;
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        s.interaction.selectable_labels = false;
        s.animation_time = 0.12;
        let v = &mut s.visuals;
        v.panel_fill = BACK;
        v.window_fill = Color32::from_rgb(36, 36, 43);
        v.window_stroke = Stroke::new(1.0, Color32::from_white_alpha(20));
        v.window_corner_radius = CornerRadius::same(12);
        v.menu_corner_radius = CornerRadius::same(10);
        v.extreme_bg_color = PANEL;
        v.override_text_color = Some(TEXT);
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = ACCENT.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(1.5, ACCENT);
        v.slider_trailing_fill = true;
        v.popup_shadow = egui::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(120) };
        for (w, fill) in [(&mut v.widgets.inactive, PANEL), (&mut v.widgets.hovered, RAISED), (&mut v.widgets.active, RAISED), (&mut v.widgets.open, RAISED)] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::NONE;
            w.corner_radius = ROUND;
            w.expansion = 0.0;
        }
        v.widgets.inactive.bg_fill = RAISED;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    });
}

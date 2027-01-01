//! Colors, fonts and the handful of custom controls.
use eframe::egui::*;
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(0x0F, 0x10, 0x12);
pub const SIDE: Color32 = Color32::from_rgb(0x15, 0x16, 0x19);
pub const RAISED: Color32 = Color32::from_rgb(0x20, 0x22, 0x26);
pub const HOVER: Color32 = Color32::from_rgb(0x2B, 0x2D, 0x32);
pub const LINE: Color32 = Color32::from_rgb(0x2A, 0x2C, 0x31);
pub const TEXT: Color32 = Color32::from_rgb(0xEE, 0xEC, 0xE8);
pub const DIM: Color32 = Color32::from_rgb(0xA3, 0xA2, 0xA0);
pub const FAINT: Color32 = Color32::from_rgb(0x70, 0x71, 0x74);
pub const ACCENT: Color32 = Color32::from_rgb(0xF4, 0xA6, 0x58);
pub const BAD: Color32 = Color32::from_rgb(0xEC, 0x75, 0x66);
pub const GOOD: Color32 = Color32::from_rgb(0x86, 0xC9, 0x9A);

/// Warm for bass through to cool for treble, like color temperature.
pub fn tone(hz: f32) -> Color32 {
    let t = ((hz / 20.0).log10() / 3.0).clamp(0.0, 1.0);
    let stops = [
        (0.0, [0xF2, 0x7E, 0x3F]),
        (0.3, [0xF6, 0xB2, 0x5E]),
        (0.55, [0xF3, 0xE4, 0xBE]),
        (0.78, [0x8F, 0xD6, 0xD0]),
        (1.0, [0x4A, 0xAE, 0xE0]),
    ];
    let i = stops.iter().rposition(|s| s.0 <= t).unwrap_or(0).min(stops.len() - 2);
    let (a, b) = (stops[i], stops[i + 1]);
    let f = (t - a.0) / (b.0 - a.0);
    let mix = |k: usize| (a.1[k] as f32 + (b.1[k] as f32 - a.1[k] as f32) * f) as u8;
    Color32::from_rgb(mix(0), mix(1), mix(2))
}

pub fn semi(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semi".into()))
}
pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}
fn icons(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub mod icon {
    pub const UNDO: &str = "\u{E7A7}";
    pub const REDO: &str = "\u{E7A6}";
    pub const SWAP: &str = "\u{E8AB}";
    pub const GEAR: &str = "\u{E713}";
    pub const EDIT: &str = "\u{E70F}";
    pub const DELETE: &str = "\u{E74D}";
    pub const LIBRARY: &str = "\u{E8F1}";
    pub const MIC_OFF: &str = "\u{F781}";
    pub const OPEN: &str = "\u{E8E5}";
    pub const SAVE: &str = "\u{E74E}";
    pub const COPY: &str = "\u{E8C8}";
    pub const REVERT: &str = "\u{E777}";
    pub const BACK: &str = "\u{E72B}";
    pub const TARGET: &str = "\u{E1D2}";
    pub const HEAD: &str = "\u{E77B}";
    pub const DOWN: &str = "\u{E70D}";
}

pub fn setup(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let dir = std::env::var("WINDIR").unwrap_or("C:\\Windows".into()) + "\\Fonts\\";
    let mut load = |name: &str, files: &[&str], family: FontFamily| {
        let data = files.iter().find_map(|f| std::fs::read(format!("{dir}{f}")).ok());
        let fallback = fonts.families[&FontFamily::Proportional].clone();
        let list = fonts.families.entry(family).or_insert(fallback);
        if let Some(data) = data {
            list.insert(0, name.into());
            fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(data)));
        }
    };
    load("segoe", &["segoeui.ttf"], FontFamily::Proportional);
    load("semi", &["seguisb.ttf", "segoeuib.ttf"], FontFamily::Name("semi".into()));
    load("icons", &["SegoeIcons.ttf", "segmdl2.ttf"], FontFamily::Name("icons".into()));
    ctx.set_fonts(fonts);
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Body, body(13.5)),
            (TextStyle::Button, body(13.5)),
            (TextStyle::Heading, semi(20.0)),
            (TextStyle::Small, body(12.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        s.interaction.selectable_labels = false;
        s.interaction.tooltip_delay = 0.4;
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(10.0, 5.0);
        s.spacing.menu_margin = Margin::same(12);
        let v = &mut s.visuals;
        v.panel_fill = BG;
        v.window_fill = RAISED;
        v.window_stroke = Stroke::new(1.0, HOVER);
        v.window_corner_radius = 10.into();
        v.menu_corner_radius = 10.into();
        v.popup_shadow = Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(140) };
        v.extreme_bg_color = BG;
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = ACCENT.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        for (w, fill) in [(&mut v.widgets.inactive, RAISED), (&mut v.widgets.hovered, HOVER), (&mut v.widgets.active, HOVER)] {
            w.weak_bg_fill = fill;
            w.bg_fill = fill;
            w.bg_stroke = Stroke::NONE;
            w.corner_radius = 6.into();
            w.expansion = 0.0;
        }
    });
}

pub fn fade(ui: &Ui, id: Id, on: bool) -> f32 {
    ui.ctx().animate_bool_with_time(id, on, 0.12)
}
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t)
}

/// Icon with an optional label.
pub fn button(ui: &mut Ui, glyph: &str, label: &str, enabled: bool) -> Response {
    let color = if enabled { TEXT } else { FAINT.gamma_multiply(0.6) };
    let text = ui.painter().layout_no_wrap(label.to_owned(), body(13.5), color);
    let width = if label.is_empty() { 34.0 } else { text.size().x + if glyph.is_empty() { 24.0 } else { 46.0 } };
    let (rect, r) = ui.allocate_exact_size(vec2(width, 32.0), if enabled { Sense::click() } else { Sense::hover() });
    let t = fade(ui, r.id, r.hovered() && enabled);
    let base = if label.is_empty() { Color32::TRANSPARENT } else { RAISED };
    ui.painter().rect_filled(rect, 7.0, mix(base, HOVER, t));
    let mut x = rect.left() + 12.0;
    if !glyph.is_empty() {
        let at = if label.is_empty() { rect.center() } else { pos2(rect.left() + 19.0, rect.center().y) };
        ui.painter().text(at, Align2::CENTER_CENTER, glyph, icons(15.0), color);
        x += 22.0;
    }
    ui.painter().galley(pos2(x, rect.center().y - text.size().y / 2.0), text, color);
    if enabled { r.on_hover_cursor(CursorIcon::PointingHand) } else { r }
}

pub fn glyph(ui: &Ui, at: Pos2, glyph: &str, size: f32, color: Color32) {
    ui.painter().text(at, Align2::CENTER_CENTER, glyph, icons(size), color);
}

/// Title on the left, current value on the right.
pub fn caption(ui: &mut Ui, title: &str, value: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, title, body(13.5), TEXT);
    ui.painter().text(rect.right_center(), Align2::RIGHT_CENTER, value, body(13.0), DIM);
}

/// Small row with a name and a choice, opening a menu when clicked.
pub fn choice(ui: &mut Ui, id: &str, title: &str, value: &str, current: bool) -> Response {
    let id = ui.make_persistent_id(id);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let r = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    ui.painter().rect_filled(rect, 6.0, mix(SIDE, RAISED, fade(ui, id, r.hovered())));
    let y = rect.center().y;
    let (name, chosen) = if current { (TEXT, ACCENT) } else { (DIM, DIM) };
    ui.painter().text(pos2(rect.left() + 8.0, y), Align2::LEFT_CENTER, title, body(13.0), name);
    ui.painter().text(pos2(rect.right() - 24.0, y), Align2::RIGHT_CENTER, value, body(13.0), chosen);
    glyph(ui, pos2(rect.right() - 12.0, y), icon::DOWN, 9.0, FAINT);
    r
}

/// A row of choices with a highlight that slides to the chosen one.
pub fn segmented(ui: &mut Ui, id: &str, current: Option<usize>, labels: &[&str]) -> Option<usize> {
    let id = ui.make_persistent_id(id);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter().rect_filled(rect, 8.0, BG);
    // Wider labels get more room.
    let widths: Vec<f32> =
        labels.iter().map(|l| ui.painter().layout_no_wrap(l.to_string(), semi(13.0), TEXT).size().x + 14.0).collect();
    let even = (rect.width() - 6.0) / labels.len() as f32;
    let widths = if widths.iter().all(|w| *w <= even) { vec![even; labels.len()] } else { widths };
    let scale = (rect.width() - 6.0) / widths.iter().sum::<f32>();
    let mut x = rect.left() + 3.0;
    let cells: Vec<Rect> = widths
        .iter()
        .map(|w| {
            let cell = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(w * scale, rect.height() - 6.0));
            x += w * scale;
            cell
        })
        .collect();
    if let Some(c) = current.and_then(|i| cells.get(i)) {
        let left = ui.ctx().animate_value_with_time(id.with("x"), c.left(), 0.14);
        let width = ui.ctx().animate_value_with_time(id.with("w"), c.width(), 0.14);
        let pill = Rect::from_min_size(pos2(left, c.top()), vec2(width, c.height()));
        ui.painter().rect_filled(pill, 6.0, HOVER);
    }
    let mut picked = None;
    for (i, (cell, label)) in cells.iter().zip(labels).enumerate() {
        let r = ui.interact(*cell, id.with(i), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let on = current == Some(i);
        let color = if on { ACCENT } else { mix(DIM, TEXT, fade(ui, r.id, r.hovered())) };
        ui.painter().text(cell.center(), Align2::CENTER_CENTER, label, if on { semi(13.0) } else { body(13.0) }, color);
        if r.clicked() && !on {
            picked = Some(i);
        }
    }
    picked
}

/// Whole-number slider. `middle` fills from the center instead of the left.
pub fn slider(ui: &mut Ui, id: &str, value: u16, max: u16, middle: bool) -> Option<u16> {
    let id = ui.make_persistent_id(id);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    let r = ui.interact(rect, id, Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
    let (left, right) = (rect.left() + 8.0, rect.right() - 8.0);
    let mut now = value.min(max);
    if let Some(p) = r.interact_pointer_pos().filter(|_| r.dragged() || r.clicked()) {
        now = (((p.x - left) / (right - left)).clamp(0.0, 1.0) * max as f32).round() as u16;
    }
    if middle && r.double_clicked() {
        now = max / 2;
    }
    let at = |v: f32| left + (right - left) * v / max as f32;
    let x = if r.dragged() { at(now as f32) } else { ui.ctx().animate_value_with_time(id.with("x"), at(now as f32), 0.08) };
    if r.dragged() {
        ui.ctx().animate_value_with_time(id.with("x"), x, 0.0);
    }
    let y = rect.center().y;
    let track = |a: f32, b: f32| Rect::from_min_max(pos2(a.min(b), y - 2.0), pos2(a.max(b), y + 2.0));
    let p = ui.painter();
    p.rect_filled(track(left, right), 2.0, HOVER);
    let from = if middle { at(max as f32 / 2.0) } else { left };
    p.rect_filled(track(from, x), 2.0, ACCENT);
    if middle {
        p.rect_filled(Rect::from_center_size(pos2(from, y), vec2(2.0, 10.0)), 1.0, FAINT);
    }
    let t = fade(ui, id, r.hovered() || r.dragged());
    ui.painter().circle_filled(pos2(x, y), 7.0 + t, TEXT);
    (now != value).then_some(now)
}

pub fn toggle(ui: &mut Ui, id: &str, title: &str, on: bool) -> bool {
    let id = ui.make_persistent_id(id);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let r = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let t = fade(ui, id, on);
    ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, title, body(13.5), TEXT);
    let pill = Rect::from_min_size(pos2(rect.right() - 38.0, rect.center().y - 10.0), vec2(38.0, 20.0));
    ui.painter().rect_filled(pill, 10.0, mix(HOVER, ACCENT, t));
    let knob = pos2(pill.left() + 10.0 + 18.0 * t, pill.center().y);
    ui.painter().circle_filled(knob, 7.0, mix(DIM, BG, t));
    r.clicked()
}

/// Full-width menu row with an optional second line.
pub fn row(ui: &mut Ui, glyph_text: &str, title: &str, about: &str, enabled: bool) -> Response {
    let width = ui.available_width();
    let left = if glyph_text.is_empty() { 10.0 } else { 36.0 };
    let color = if enabled { TEXT } else { FAINT };
    let plain = about.is_empty();
    let about = ui.painter().layout(about.to_owned(), body(12.0), if enabled { DIM } else { FAINT }, width - left - 10.0);
    let extra = if plain { 0.0 } else { about.size().y + 1.0 };
    let (rect, r) = ui.allocate_exact_size(vec2(width, 32.0 + extra), if enabled { Sense::click() } else { Sense::hover() });
    ui.painter().rect_filled(rect, 6.0, mix(Color32::TRANSPARENT, HOVER, fade(ui, r.id, r.hovered() && enabled)));
    if !glyph_text.is_empty() {
        glyph(ui, pos2(rect.left() + 18.0, rect.top() + 16.0), glyph_text, 15.0, color);
    }
    ui.painter().text(pos2(rect.left() + left, rect.top() + 16.0), Align2::LEFT_CENTER, title, body(13.5), color);
    ui.painter().galley(pos2(rect.left() + left, rect.top() + 26.0), about, DIM);
    if enabled { r.on_hover_cursor(CursorIcon::PointingHand) } else { r }
}

/// Show `text` beside a group of controls while the pointer is anywhere over it.
pub fn explain(ui: &mut Ui, text: &str, add: impl FnOnce(&mut Ui)) {
    let rect = ui.scope(add).response.rect;
    let r = ui.interact(rect, ui.make_persistent_id(("explain", text)), Sense::hover());
    let mut tip = Tooltip::for_widget(&r);
    tip.popup = tip.popup.align(RectAlign::RIGHT_START).gap(16.0).width(280.0);
    if r.contains_pointer() && !ui.input(|i| i.pointer.any_down()) && Tooltip::should_show_tooltip(&r, true) {
        tip.show(|ui| {
            ui.set_max_width(280.0);
            ui.label(text);
        });
    }
}

/// Small explanatory text, always left-aligned.
pub fn note(ui: &mut Ui, text: impl Into<String>, color: Color32) {
    ui.add(Label::new(RichText::new(text).size(12.0).color(color)).halign(Align::LEFT));
}

pub fn heading(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text).font(semi(12.5)).color(DIM)).halign(Align::LEFT));
}

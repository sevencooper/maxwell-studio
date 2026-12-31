//! The interactive EQ graph.
use crate::audio::POINTS;
use crate::eq::{self, Band, Bands, Kind, BANDS, MAX_HZ, MAX_Q, MIN_HZ, MIN_Q};
use crate::theme::{self, *};
use eframe::egui::{epaint::PathStroke, *};

const SAMPLES: usize = 320;
const REACH: f32 = 18.0;

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    Node(usize),
    /// A bandwidth handle. The number is which side, -1 or 1.
    Width(usize, f32),
}

pub struct Graph {
    pub selected: Option<usize>,
    shown: Vec<f32>,
    range: f32,
    grab: Option<Grab>,
    /// Pointer offset from the node when grabbed, so it does not jump.
    offset: Vec2,
    /// Band the right-click menu is for. None when opened on empty space.
    menu_band: Option<usize>,
    slot: Option<u8>,
}

#[derive(Default)]
pub struct Output {
    pub edit: Option<(usize, Band)>,
    /// The user tried to change a built-in preset.
    pub blocked: bool,
    /// Every band is already in use.
    pub full: bool,
}

pub struct Input<'a> {
    pub slot: u8,
    pub bands: &'a Bands,
    pub editable: bool,
    pub ghost: Option<&'a Bands>,
    pub spectrum: Option<[f32; POINTS]>,
}

/// An unused band becomes an ordinary 0 dB peak once touched.
pub fn usable(b: Band) -> Band {
    if b.kind == Kind::Unused { Band { kind: Kind::Peak, gain: 0.0, ..b } } else { b }
}

/// Round to values a person would type.
pub fn tidy(b: Band) -> Band {
    let b = b.clamped();
    let step = if b.hz < 100.0 { 0.5 } else if b.hz < 1000.0 { 1.0 } else if b.hz < 10_000.0 { 10.0 } else { 100.0 };
    Band {
        hz: (b.hz / step).round() * step,
        gain: (b.gain * 10.0).round() / 10.0,
        q: (b.q * 100.0).round() / 100.0,
        ..b
    }
    .clamped()
}

pub fn hz_text(hz: f32) -> String {
    if hz >= 10_000.0 {
        format!("{:.1} kHz", hz / 1000.0)
    } else if hz >= 1000.0 {
        format!("{:.2} kHz", hz / 1000.0)
    } else if hz < 100.0 && hz.fract() > 0.05 {
        format!("{hz:.1} Hz")
    } else {
        format!("{hz:.0} Hz")
    }
}
pub fn gain_text(db: f32) -> String {
    if db.abs() < 0.05 { "0 dB".into() } else { format!("{db:+.1} dB").replace('-', "\u{2212}") }
}

/// Half the bandwidth in octaves.
fn half_width(q: f32) -> f32 {
    (1.0 / (2.0 * q)).asinh() / std::f32::consts::LN_2
}
fn q_for(half: f32) -> f32 {
    1.0 / (2.0 * (half.max(0.01) * std::f32::consts::LN_2).sinh())
}

struct Map {
    rect: Rect,
    range: f32,
}
impl Map {
    fn x(&self, hz: f32) -> f32 {
        self.rect.left() + self.rect.width() * (hz / MIN_HZ).log10() / 3.0
    }
    fn y(&self, db: f32) -> f32 {
        self.rect.center().y - db / self.range * self.rect.height() / 2.0
    }
    fn hz(&self, x: f32) -> f32 {
        MIN_HZ * 1000f32.powf((x - self.rect.left()) / self.rect.width())
    }
    fn db(&self, y: f32) -> f32 {
        (self.rect.center().y - y) / self.rect.height() * 2.0 * self.range
    }
    fn at(&self, b: &Band) -> Pos2 {
        pos2(self.x(b.hz), self.y(b.gain))
    }
    fn line(&self, db: &[f32]) -> Vec<Pos2> {
        let step = self.rect.width() / (db.len() - 1) as f32;
        db.iter().enumerate().map(|(i, v)| pos2(self.rect.left() + i as f32 * step, self.y(*v))).collect()
    }
}

impl Default for Graph {
    fn default() -> Self {
        Graph { selected: None, shown: vec![0.0; SAMPLES], range: 15.0, grab: None, offset: Vec2::ZERO, menu_band: None, slot: None }
    }
}

impl Graph {
    pub fn show(&mut self, ui: &mut Ui, outer: Rect, input: Input) -> Output {
        let mut out = Output::default();
        if self.slot != Some(input.slot) {
            self.slot = Some(input.slot);
            self.selected = None;
            self.grab = None;
        }
        let bands: Bands = input.bands.map(usable);
        let target = eq::curve(&bands, SAMPLES);
        self.animate(ui, &target);

        // Room for the axis labels.
        let rect = Rect::from_min_max(outer.min + vec2(38.0, 26.0), outer.max - vec2(14.0, 26.0));
        let map = Map { rect, range: self.range };
        let response = ui.interact(outer, ui.scope_id().with("graph"), Sense::click_and_drag());
        let pointer = response.hover_pos().or(response.interact_pointer_pos());
        let hovered = self.grab.or_else(|| pointer.and_then(|p| self.find(&map, &bands, p, input.editable)));
        let hot = match hovered {
            Some(Grab::Node(i) | Grab::Width(i, _)) => Some(i),
            None => None,
        };

        self.interact(ui, &map, &bands, &input, &response, hovered, &mut out);
        // Draw the edit straight away instead of one frame later.
        let mut bands = bands;
        if let Some((i, b)) = out.edit {
            bands[i] = b;
            self.shown = eq::curve(&bands, SAMPLES);
        }

        let p = ui.painter_at(outer);
        grid(&p, &map, outer);
        if let Some(levels) = &input.spectrum {
            spectrum(&p, &map, levels);
        }
        if let Some(ghost) = input.ghost {
            let line = map.line(&eq::curve(&ghost.map(usable), SAMPLES));
            p.extend(Shape::dashed_line(&line, Stroke::new(1.5, TEXT.gamma_multiply(0.55)), 6.0, 5.0));
        }
        let strength = if input.ghost.is_some() { 0.35 } else { 1.0 };
        let focus = hot.or(self.selected);
        if let Some(i) = focus.filter(|i| bands[*i].audible()) {
            let one: Vec<f32> = eq::sweep(SAMPLES).map(|hz| bands[i].response(hz)).collect();
            fill(&p, &map, &one, |_| theme::tone(bands[i].hz), 0.20 * strength);
        }
        let shown = self.shown.clone();
        fill(&p, &map, &shown, theme::tone, 0.20 * strength);
        let line = map.line(&shown);
        for (width, alpha) in [(9.0, 0.06), (5.0, 0.12), (2.4, 1.0)] {
            let (left, w) = (rect.left(), rect.width());
            let color = move |_: Rect, at: Pos2| {
                theme::tone(MIN_HZ * 1000f32.powf((at.x - left) / w)).gamma_multiply(alpha * strength)
            };
            p.add(Shape::Path(epaint::PathShape {
                points: line.clone(),
                closed: false,
                fill: Color32::TRANSPARENT,
                stroke: PathStroke::new_uv(width, color),
            }));
        }
        if input.ghost.is_none() {
            self.nodes(ui, &p, &map, &bands, hot, input.editable);
        }
        out
    }

    fn animate(&mut self, ui: &Ui, target: &[f32]) {
        let top = target.iter().fold(0f32, |a, b| a.max(b.abs()));
        let range = if top > 14.0 { (top / 3.0).ceil() * 3.0 + 3.0 } else { 15.0 };
        if self.grab.is_some() {
            // Never lag behind the hand, and keep the scale still.
            self.shown.copy_from_slice(target);
            return;
        }
        let k = 1.0 - (-ui.input(|i| i.stable_dt).min(0.05) * 22.0).exp();
        let mut moving = false;
        for (s, t) in self.shown.iter_mut().zip(target).chain([(&mut self.range, &range)]) {
            if (*t - *s).abs() > 0.02 {
                *s += (*t - *s) * k;
                moving = true;
            } else {
                *s = *t;
            }
        }
        if moving {
            ui.ctx().request_repaint();
        }
    }

    fn handles(map: &Map, b: &Band) -> [Pos2; 2] {
        let half = half_width(b.q);
        let y = map.y(b.gain);
        [-1.0, 1.0].map(|s: f32| pos2(map.x(b.hz * 2f32.powf(half * s)).clamp(map.rect.left(), map.rect.right()), y))
    }

    fn find(&self, map: &Map, bands: &Bands, p: Pos2, editable: bool) -> Option<Grab> {
        // The selected node wins when nodes overlap, then the closest one.
        let node = (0..BANDS)
            .filter(|i| editable || bands[*i].audible())
            .map(|i| (i, map.at(&bands[i]).distance(p) - if self.selected == Some(i) { 6.0 } else { 0.0 }))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let width = self.selected.filter(|i| editable && bands[*i].kind == Kind::Peak).and_then(|i| {
            let ends = Self::handles(map, &bands[i]);
            let side = if ends[0].distance(p) < ends[1].distance(p) { 0 } else { 1 };
            (ends[side].distance(p) < 11.0).then_some(Grab::Width(i, side as f32 * 2.0 - 1.0))
        });
        match node {
            Some((i, d)) if d < 10.0 => Some(Grab::Node(i)),
            _ if width.is_some() => width,
            Some((i, d)) if d < REACH => Some(Grab::Node(i)),
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn interact(&mut self, ui: &mut Ui, map: &Map, bands: &Bands, input: &Input, r: &Response, hovered: Option<Grab>, out: &mut Output) {
        let pointer = r.interact_pointer_pos().or(r.hover_pos());
        let fine = ui.input(|i| i.modifiers.shift);
        if let Some(grab) = hovered {
            ui.set_cursor_icon(match (input.editable, grab) {
                (false, _) => CursorIcon::Default,
                (_, Grab::Width(..)) => CursorIcon::ResizeHorizontal,
                _ if self.grab.is_some() => CursorIcon::Grabbing,
                _ => CursorIcon::Grab,
            });
        }
        if !input.editable {
            out.blocked = r.drag_started() || r.double_clicked();
            if r.clicked() {
                self.selected = hovered.map(|g| match g {
                    Grab::Node(i) | Grab::Width(i, _) => i,
                });
            }
            return;
        }

        if r.drag_started() || r.clicked() {
            // Use where the press began, since a drag is only detected after some movement.
            let origin = ui.input(|i| i.pointer.press_origin()).or(pointer);
            let hit = origin.and_then(|p| self.find(map, bands, p, true));
            self.selected = hit.map(|g| match g {
                Grab::Node(i) | Grab::Width(i, _) => i,
            });
            if r.drag_started() {
                self.grab = hit;
                if let (Some(Grab::Node(i)), Some(p)) = (hit, origin) {
                    self.offset = map.at(&bands[i]) - p;
                }
            }
        }
        if r.double_clicked()
            && let Some(p) = pointer
        {
            if let Some(Grab::Node(i)) = self.find(map, bands, p, true).filter(|g| matches!(g, Grab::Node(i) if bands[*i].audible())) {
                out.edit = Some((i, Band { gain: 0.0, ..bands[i] }));
            } else if map.rect.contains(p) {
                // Claim the unused band closest in frequency.
                let hz = map.hz(p.x);
                let free = (0..BANDS)
                    .filter(|i| !bands[*i].audible())
                    .min_by(|a, b| (bands[*a].hz / hz).ln().abs().total_cmp(&(bands[*b].hz / hz).ln().abs()));
                match free {
                    Some(i) => {
                        out.edit = Some((i, tidy(Band::peak(hz, 1.41, map.db(p.y)))));
                        self.selected = Some(i);
                    }
                    None => out.full = true,
                }
            }
        } else if let (Some(grab), Some(p)) = (self.grab, pointer) {
            match grab {
                Grab::Node(i) => {
                    if fine {
                        // Slow down by re-anchoring to a quarter of the movement.
                        let now = map.at(&bands[i]);
                        let step = ui.input(|i| i.pointer.delta()) * 0.2;
                        self.offset = now + step - p;
                    }
                    let to = p + self.offset;
                    let mut b = Band { hz: map.hz(to.x), gain: map.db(to.y), ..bands[i] };
                    // Light snap to 0 dB.
                    if !fine && b.gain.abs() < 0.25 {
                        b.gain = 0.0;
                    }
                    if ui.input(|i| i.pointer.delta()) != Vec2::ZERO {
                        out.edit = Some((i, if fine { b.clamped() } else { tidy(b) }));
                    }
                }
                Grab::Width(i, _) => {
                    let half = (map.hz(p.x) / bands[i].hz).log2().abs();
                    out.edit = Some((i, tidy(Band { q: q_for(half).clamp(MIN_Q, MAX_Q), ..bands[i] })));
                }
            }
        }
        if r.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
            self.grab = None;
        }

        // Wheel changes width, arrows nudge.
        let focus = match hovered {
            Some(Grab::Node(i) | Grab::Width(i, _)) => Some(i),
            None => self.selected,
        };
        if let Some(i) = focus.filter(|_| r.hovered() && out.edit.is_none()) {
            let wheel = ui.input(|i| i.smooth_scroll_delta().y);
            if wheel != 0.0 {
                let q = (bands[i].q * (wheel * 0.004).exp()).clamp(MIN_Q, MAX_Q);
                self.selected = Some(i);
                out.edit = Some((i, Band { q, ..bands[i] }));
            }
        }
        if let Some(i) = self.selected.filter(|_| out.edit.is_none() && !ui.ctx().egui_wants_keyboard_input()) {
            let (dx, dy, zero) = ui.input_mut(|s| {
                let mut n = |k| {
                    (s.count_and_consume_key(Modifiers::NONE, k) + s.count_and_consume_key(Modifiers::SHIFT, k)) as f32
                };
                let x = n(Key::ArrowRight) - n(Key::ArrowLeft);
                (x, n(Key::ArrowUp) - n(Key::ArrowDown), n(Key::Delete) + n(Key::Backspace) > 0.0)
            });
            let step = if fine { 0.2 } else { 1.0 };
            let b = bands[i];
            if zero {
                out.edit = Some((i, Band { gain: 0.0, ..b }));
            } else if dx != 0.0 || dy != 0.0 {
                let hz = b.hz * 2f32.powf(dx * step / 12.0);
                out.edit = Some((i, tidy(Band { hz, gain: b.gain + dy * step * 0.5, ..b })));
            }
        }

        if r.secondary_clicked() {
            self.menu_band = hovered.map(|(Grab::Node(i) | Grab::Width(i, _))| i);
            self.selected = self.menu_band.or(self.selected);
        }
        let menu_band = self.menu_band;
        Popup::context_menu(r).width(190.0).show(|ui| {
            ui.set_width(190.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            let Some(i) = menu_band else {
                theme::note(ui, "Right-click a point for its options. Double-click the graph to add one.", DIM);
                return;
            };
            theme::heading(ui, &format!("Band {} at {}", i + 1, hz_text(bands[i].hz)));
            for kind in [Kind::Peak, Kind::LowShelf, Kind::HighShelf] {
                let mark = if bands[i].kind == kind { "\u{E73E}" } else { "" };
                if theme::row(ui, mark, kind.label(), "", true).clicked() {
                    out.edit = Some((i, Band { kind, ..bands[i] }));
                    ui.close();
                }
            }
            ui.separator();
            if theme::row(ui, "", "Set to 0 dB", "", bands[i].audible()).clicked() {
                out.edit = Some((i, Band { gain: 0.0, ..bands[i] }));
                ui.close();
            }
            if theme::row(ui, "", "Flip boost and cut", "", bands[i].audible()).clicked() {
                out.edit = Some((i, Band { gain: -bands[i].gain, ..bands[i] }));
                ui.close();
            }
        });
    }

    fn nodes(&self, ui: &Ui, p: &Painter, map: &Map, bands: &Bands, hot: Option<usize>, editable: bool) {
        let focus = hot.or(self.selected);
        // Focused node last, so it sits on top.
        let order = (0..BANDS).filter(|i| Some(*i) != focus).chain(focus);
        for i in order {
            let b = &bands[i];
            if !editable && !b.audible() {
                continue;
            }
            let at = map.at(b);
            let color = theme::tone(b.hz);
            let on = Some(i) == focus;
            let t = theme::fade(ui, ui.scope_id().with(("node", i)), on);
            if self.selected == Some(i) && editable && b.kind == Kind::Peak {
                let ends = Self::handles(map, b);
                p.line_segment(ends, Stroke::new(1.5, color.gamma_multiply(0.55)));
                for e in ends {
                    p.rect_filled(Rect::from_center_size(e, vec2(4.0, 14.0)), 2.0, color);
                }
            }
            if b.audible() {
                p.circle_filled(at, 15.0 + 4.0 * t, color.gamma_multiply(0.10 + 0.10 * t));
                p.circle_filled(at, 8.5 + 1.5 * t, color);
                p.text(at, Align2::CENTER_CENTER, (i + 1).to_string(), theme::semi(11.0), BG);
            } else {
                p.circle(at, 5.5 + 2.0 * t, BG, Stroke::new(1.5, color.gamma_multiply(0.55 + 0.45 * t)));
            }
        }
        if let Some(i) = focus {
            let b = &bands[i];
            let at = map.at(b);
            let font = theme::body(12.5);
            let mut text = format!("{}    {}    Q {:.2}", hz_text(b.hz), gain_text(b.gain), b.q);
            if b.kind != Kind::Peak {
                text = format!("{}    {text}", b.kind.label());
            }
            let text = p.layout_no_wrap(text, font, TEXT);
            let size = text.size() + vec2(20.0, 12.0);
            let above = at.y - 26.0 - size.y > map.rect.top();
            let y = if above { at.y - 26.0 - size.y } else { at.y + 26.0 };
            let x = (at.x - size.x / 2.0).clamp(map.rect.left() + 4.0, map.rect.right() - size.x - 4.0);
            let tip = Rect::from_min_size(pos2(x, y), size);
            p.rect_filled(tip, 7.0, RAISED.gamma_multiply(0.96));
            p.galley(tip.min + vec2(10.0, 6.0), text, TEXT);
        }
    }
}

fn grid(p: &Painter, map: &Map, outer: Rect) {
    let r = map.rect;
    let font = theme::body(11.5);
    for hz in [20., 30., 40., 50., 60., 80., 100., 200., 300., 400., 500., 600., 800., 1e3, 2e3, 3e3, 4e3, 5e3, 6e3, 8e3, 1e4, 2e4] {
        let label = match hz as u32 {
            20 | 50 | 100 | 200 | 500 => format!("{hz}"),
            1000 | 2000 | 5000 | 10000 | 20000 => format!("{}k", hz / 1000.0),
            _ => String::new(),
        };
        let x = p.round_to_pixel_center(map.x(hz));
        p.vline(x, r.y_range(), Stroke::new(1.0, LINE.gamma_multiply(if label.is_empty() { 0.35 } else { 0.8 })));
        p.text(pos2(x, outer.bottom() - 11.0), Align2::CENTER_CENTER, label, font.clone(), FAINT);
    }
    let step = if map.range > 20.0 { 6 } else { 3 };
    let top = (map.range / step as f32).ceil() as i32 * step;
    for db in (-top..=top).step_by(step as usize).filter(|d| (*d as f32).abs() < map.range) {
        let y = p.round_to_pixel_center(map.y(db as f32));
        let color = if db == 0 { FAINT.gamma_multiply(0.8) } else { LINE.gamma_multiply(0.6) };
        p.hline(r.x_range(), y, Stroke::new(1.0, color));
        if db % 6 == 0 {
            let text = if db > 0 { format!("+{db}") } else { db.to_string().replace('-', "\u{2212}") };
            p.text(pos2(r.left() - 9.0, y), Align2::RIGHT_CENTER, text, font.clone(), FAINT);
        }
    }
    for (lo, hi, name) in [
        (20., 60., "Sub-bass"),
        (60., 250., "Bass"),
        (250., 2000., "Mids"),
        (2000., 6000., "Presence"),
        (6000., 20000., "Treble"),
    ] {
        let x = (map.x(lo) + map.x(hi)) / 2.0;
        p.text(pos2(x, outer.top() + 13.0), Align2::CENTER_CENTER, name, font.clone(), FAINT);
    }
}

/// Shade between the curve and 0 dB, fading toward the line.
fn fill(p: &Painter, map: &Map, db: &[f32], color: impl Fn(f32) -> Color32, alpha: f32) {
    let mut mesh = Mesh::default();
    let zero = map.y(0.0);
    for (i, (at, hz)) in map.line(db).into_iter().zip(eq::sweep(db.len())).enumerate() {
        let c = color(hz);
        // Stronger the further the curve is from flat.
        let depth = (db[i].abs() / 6.0).min(1.0);
        mesh.colored_vertex(at, c.gamma_multiply(alpha * (0.5 + 1.0 * depth)));
        mesh.colored_vertex(pos2(at.x, zero), c.gamma_multiply(alpha * 0.15));
        if i > 0 {
            let n = 2 * i as u32;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n, n + 1);
        }
    }
    p.add(mesh);
}

fn spectrum(p: &Painter, map: &Map, levels: &[f32; POINTS]) {
    let r = map.rect;
    let mut mesh = Mesh::default();
    let mut line = Vec::with_capacity(POINTS);
    for (i, v) in levels.iter().enumerate() {
        let f = i as f32 / (POINTS - 1) as f32;
        let at = pos2(r.left() + f * r.width(), r.bottom() - v * r.height() * 0.8);
        let c = theme::tone(MIN_HZ * (MAX_HZ / MIN_HZ).powf(f));
        mesh.colored_vertex(at, c.gamma_multiply(0.13));
        mesh.colored_vertex(pos2(at.x, r.bottom()), c.gamma_multiply(0.02));
        if i > 0 {
            let n = 2 * i as u32;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n, n + 1);
        }
        line.push(at);
    }
    p.add(mesh);
    p.line(line, Stroke::new(1.0, TEXT.gamma_multiply(0.14)));
}

/// Tiny version of a curve for the preset cards.
pub fn thumbnail(p: &Painter, rect: Rect, bands: &Bands, on: f32) {
    let curve = eq::curve(&bands.map(usable), 48);
    let y = |db: f32| rect.center().y - (db / 11.0).clamp(-1.0, 1.0) * rect.height() / 2.0;
    p.hline(rect.x_range(), y(0.0), Stroke::new(1.0, LINE));
    let points = curve.iter().enumerate();
    let points = points.map(|(i, v)| pos2(rect.left() + rect.width() * i as f32 / 47.0, y(*v))).collect();
    let (left, w) = (rect.left(), rect.width());
    let color = move |_: Rect, at: Pos2| {
        mix(FAINT, theme::tone(MIN_HZ * 1000f32.powf((at.x - left) / w)), 0.25 + 0.75 * on)
    };
    p.add(Shape::Path(epaint::PathShape {
        points,
        closed: false,
        fill: Color32::TRANSPARENT,
        stroke: PathStroke::new_uv(1.6 + 0.4 * on, color),
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eq::MAX_GAIN;

    #[test]
    fn width_and_q_are_inverse() {
        for q in [0.1, 0.5, 1.41, 4.0, 10.0] {
            assert!((q_for(half_width(q)) - q).abs() < q * 1e-3);
        }
    }

    #[test]
    fn tidy_values() {
        let b = tidy(Band::peak(1234.5, 1.4142, -3.04));
        assert_eq!((b.hz, b.q, b.gain), (1230., 1.41, -3.0));
        assert_eq!(tidy(Band::peak(5., 99., 40.)), Band::peak(20., MAX_Q, MAX_GAIN));
        assert_eq!((hz_text(1350.), hz_text(62.5), hz_text(45.)), ("1.35 kHz".into(), "62.5 Hz".into(), "45 Hz".into()));
        assert_eq!((gain_text(-3.), gain_text(0.)), ("\u{2212}3.0 dB".into(), "0 dB".into()));
    }

    #[test]
    fn touching_an_unused_band_adds_no_gain() {
        let b = usable(Band { kind: Kind::Unused, hz: 64., q: 1.41, gain: 1. });
        assert_eq!((b.kind, b.gain), (Kind::Peak, 0.));
    }
}

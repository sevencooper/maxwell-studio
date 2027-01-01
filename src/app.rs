use crate::audio::Spectrum;
use crate::device::{Device, Status, Want};
use crate::eq::{self, Band, Bands, Kind, BANDS, MAX_GAIN, MAX_HZ, MAX_Q, MIN_HZ, MIN_Q};
use crate::graph::{self, Graph};
use crate::head::{self, HeadView};
use crate::protocol::{Key as Set, AUTO_OFF_MINUTES, SLOTS, USER_SLOTS};
use crate::script::Script;
use crate::store::{Config, Store};
use crate::theme::{self, *};
use eframe::egui::*;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const BUILT_IN: [&str; 6] = ["Audeze", "Treble Boost", "Bass Boost", "Immersive", "Competition", "Footsteps"];
const FLAT_SLOT: u8 = 0;

#[derive(Default)]
struct History {
    undo: Vec<Bands>,
    redo: Vec<Bands>,
}

struct Toast {
    text: String,
    bad: bool,
    until: Instant,
}

enum Picked {
    Import(String, Result<String, String>),
    Exported(Result<(), String>),
}

pub struct App {
    device: Device,
    store: Store,
    config: Config,
    saved_config: Config,
    spectrum: Spectrum,
    graph: Graph,
    history: [History; 4],
    /// Slot contents when first seen, for "Revert".
    original: [Option<Bands>; 4],
    /// Open while one drag or a quick run of small edits is under way.
    gesture: Option<(u8, usize, Instant)>,
    previous: u8,
    last_active: Option<u8>,
    ghost: Option<Bands>,
    toast: Option<Toast>,
    renaming: Option<(u8, String)>,
    new_name: String,
    profiles: Vec<String>,
    picked: (mpsc::Sender<Picked>, mpsc::Receiver<Picked>),
    script: Option<Script>,
    demo: bool,
    head: HeadView,
    /// When the head view was opened, while it is open.
    head_open: Option<Instant>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, demo: Option<Status>, script: Option<Script>) -> Self {
        theme::setup(&cc.egui_ctx);
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(RawWindowHandle::Win32(h)) = cc.window_handle().map(|h| h.as_raw()) {
                crate::system::blend_title_bar(h.hwnd.get(), [BG.r(), BG.g(), BG.b()]);
            }
        }
        let store = Store::open(demo.is_some());
        let config = store.load();
        let ctx = cc.egui_ctx.clone();
        let wake: crate::device::Wake = std::sync::Arc::new(move || ctx.request_repaint());
        let backups = store.clone();
        let device = Device::start(demo, wake.clone(), Box::new(move |slot, bands| backups.backup(slot, bands)));
        device.state().link = config.anc_eq.then(|| config.anc_link.clone());
        App {
            device,
            profiles: store.profiles(),
            store,
            saved_config: config.clone(),
            config,
            spectrum: Spectrum::start(wake),
            graph: Graph::default(),
            history: Default::default(),
            original: [None; 4],
            gesture: None,
            previous: FLAT_SLOT,
            last_active: None,
            ghost: None,
            toast: None,
            renaming: None,
            new_name: String::new(),
            picked: mpsc::channel(),
            script,
            demo: demo.is_some(),
            head: HeadView::default(),
            head_open: None,
        }
    }

    fn name(&self, slot: u8) -> &str {
        match slot {
            0..6 => BUILT_IN[slot as usize],
            _ => &self.config.slot_names[(slot - 6) as usize],
        }
    }

    fn say(&mut self, text: impl Into<String>, bad: bool) {
        let time = Duration::from_secs(if bad { 8 } else { 4 });
        self.toast = Some(Toast { text: text.into(), bad, until: Instant::now() + time });
    }

    fn select(&mut self, slot: u8) {
        self.device.want([Want::Active(slot)]);
    }

    /// Change one band, grouping quick successive changes into one undo step.
    fn edit(&mut self, slot: u8, i: usize, band: Band, before: &Bands) {
        if before[i] == band {
            return;
        }
        if !matches!(self.gesture, Some((s, j, _)) if s == slot && i == j) {
            self.remember(slot, *before);
        }
        self.gesture = Some((slot, i, Instant::now()));
        self.device.want([Want::Band(slot, i as u8, band)]);
    }

    fn remember(&mut self, slot: u8, bands: Bands) {
        let h = &mut self.history[(slot - 6) as usize];
        h.undo.push(bands);
        if h.undo.len() > 200 {
            h.undo.remove(0);
        }
        h.redo.clear();
    }

    fn replace(&mut self, slot: u8, bands: &Bands) {
        let Some(now) = self.device.state().slot(slot) else { return };
        self.gesture = None;
        self.graph.selected = None;
        if now != *bands {
            self.remember(slot, now);
            self.device.write_slot(slot, bands);
        }
    }

    fn step(&mut self, slot: u8, back: bool) {
        let Some(now) = self.device.state().slot(slot) else { return };
        let h = &mut self.history[(slot - 6) as usize];
        let (from, to) = if back { (&mut h.undo, &mut h.redo) } else { (&mut h.redo, &mut h.undo) };
        if let Some(bands) = from.pop() {
            to.push(now);
            self.gesture = None;
            self.device.write_slot(slot, &bands);
        }
    }

    fn tick(&mut self, ctx: &Context) {
        let (minimized, focused) = ctx.input(|i| (i.viewport().minimized == Some(true), i.focused));
        self.device.set_watched(!minimized);
        if self.device.state().status != Status::Ready {
            self.head_open = None;
        }
        self.device.set_track(self.head_open.is_some());
        let errors = std::mem::take(&mut self.device.state().errors);
        if let Some(e) = errors.last() {
            self.say(e.clone(), true);
        }
        let active = self.device.state().active();
        if active != self.last_active {
            if let Some(old) = self.last_active {
                self.previous = old;
            }
            self.last_active = active;
            self.renaming = None;
        }
        for slot in USER_SLOTS {
            let i = (slot - 6) as usize;
            if self.original[i].is_none() {
                self.original[i] = self.device.state().slot(slot);
            }
        }
        if let Some((_, _, at)) = self.gesture
            && !ctx.input(|i| i.pointer.any_down())
        {
            let rest = Duration::from_millis(700).saturating_sub(at.elapsed());
            if rest.is_zero() {
                self.gesture = None;
            } else {
                ctx.request_repaint_after(rest);
            }
        }
        if let Some(t) = &self.toast {
            let rest = t.until.saturating_duration_since(Instant::now());
            if rest.is_zero() {
                self.toast = None;
            } else {
                ctx.request_repaint_after(rest);
            }
        }
        if self.demo {
            self.spectrum.demo();
        } else {
            self.spectrum.set_on(self.config.spectrum && !minimized && (focused || ctx.input(|i| i.pointer.has_pointer())));
        }
        while let Ok(picked) = self.picked.1.try_recv() {
            match picked {
                Picked::Import(name, Ok(text)) => self.import(&name, &text),
                Picked::Import(_, Err(e)) | Picked::Exported(Err(e)) => self.say(e, true),
                Picked::Exported(Ok(())) => self.say("Exported", false),
            }
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.iter().next().map(|f| f.path().to_owned()));
        if let Some(path) = dropped {
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            match read_profile(&path) {
                Ok(text) => self.import(&name, &text),
                Err(e) => self.say(e, true),
            }
        }
        self.sync_link();
        if self.config != self.saved_config && !ctx.input(|i| i.pointer.any_down()) {
            if let Err(e) = self.store.save(&self.config) {
                self.say(format!("Could not save settings: {e}"), true);
            }
            self.saved_config = self.config.clone();
        }
    }

    /// The headset thread learns preset choices, so copy them into the saved settings.
    fn sync_link(&mut self) {
        if let Some(link) = &self.device.state().link {
            self.config.anc_link = link.clone();
        }
    }

    fn link_anc(&mut self, on: bool) {
        self.config.anc_eq = on;
        let mut state = self.device.state();
        let now = (state.setting(Set::Anc), state.active());
        state.link = on.then(|| {
            let mut link = self.config.anc_link.clone();
            link.begin(now.0, now.1);
            link
        });
    }

    fn anc_presets(&mut self, ui: &mut Ui, mode: Option<u16>) {
        for (i, title) in ["ANC", "Transparency", "Off"].into_iter().enumerate() {
            let current = mode == Some(i as u16);
            let chosen = self.config.anc_link.slots[i].filter(|s| *s < SLOTS);
            let value = chosen.map_or("Not chosen yet".to_owned(), |s| self.name(s).to_owned());
            let r = theme::choice(ui, title, title, &value, current);
            Popup::menu(&r).show(|ui| {
                ui.set_width(200.0);
                ui.spacing_mut().item_spacing.y = 1.0;
                for slot in 0..SLOTS {
                    if !theme::row(ui, "", &self.name(slot).to_owned(), "", true).clicked() {
                        continue;
                    }
                    if current {
                        self.select(slot);
                    } else if let Some(link) = &mut self.device.state().link {
                        link.slots[i] = Some(slot);
                    }
                }
            });
        }
    }

    fn import(&mut self, name: &str, text: &str) {
        let Some(slot) = self.last_active.filter(|s| USER_SLOTS.contains(s)) else {
            self.say("Switch to one of your EQ slots first, then import.", true);
            return;
        };
        match eq::import(text) {
            Ok(got) => {
                self.replace(slot, &got.bands);
                self.say(if got.notes.is_empty() { format!("Loaded {name}") } else { got.notes.join(" ") }, false);
            }
            Err(e) => self.say(e, true),
        }
    }

    fn keys(&mut self, ctx: &Context) {
        if ctx.egui_wants_keyboard_input() || Popup::is_any_open(ctx) {
            return;
        }
        if self.head_open.is_some() {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space)) {
                self.head.recenter();
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.head_open = None;
            }
            return;
        }
        let user = self.last_active.filter(|s| USER_SLOTS.contains(s));
        let pressed = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let redo = pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || pressed(Modifiers::COMMAND, Key::Y);
        let undo = pressed(Modifiers::COMMAND, Key::Z);
        if let (Some(slot), true) = (user, undo || redo) {
            self.step(slot, undo);
        }
        if pressed(Modifiers::NONE, Key::Space) {
            self.compare();
        }
        if pressed(Modifiers::NONE, Key::Escape) {
            self.graph.selected = None;
        }
    }

    fn compare(&mut self) {
        if self.last_active.is_some_and(|a| a != self.previous) {
            self.select(self.previous);
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let (status, battery, muted) = {
            let s = self.device.state();
            (s.status, s.battery, s.mic_muted)
        };
        let ready = status == Status::Ready;
        let device = self.device.clone();
        let get = |k| device.state().setting(k);
        let set = |k, v| device.want([Want::Setting(k, v)]);

        let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::hover());
        ui.painter().text(head.left_top() + vec2(0.0, 13.0), Align2::LEFT_CENTER, "Maxwell 2 ANC", semi(19.0), TEXT);
        let (dot, text) = match status {
            Status::Ready => (GOOD, "Connected"),
            Status::Starting => (FAINT, "Connecting"),
            Status::HeadsetOff => (FAINT, "Headset off"),
            Status::NoDongle => (FAINT, "No dongle"),
            Status::OtherApp => (ACCENT, "Paused"),
        };
        let y = head.top() + 38.0;
        ui.painter().circle_filled(pos2(head.left() + 4.0, y), 4.0, dot);
        ui.painter().text(pos2(head.left() + 16.0, y), Align2::LEFT_CENTER, text, body(13.0), DIM);
        if let Some(level) = battery.filter(|_| ready) {
            battery_icon(ui, pos2(head.right(), y), level);
        }
        if muted == Some(true) && ready {
            theme::glyph(ui, pos2(head.right() - 8.0, head.top() + 13.0), icon::MIC_OFF, 16.0, BAD);
            let r = Rect::from_center_size(pos2(head.right() - 8.0, head.top() + 13.0), vec2(24.0, 24.0));
            ui.interact(r, ui.scope_id().with("mute"), Sense::hover()).on_hover_text("The mic is muted on the headset");
        }
        ui.add_space(14.0);

        ui.add_enabled_ui(ready, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            theme::explain(
                ui,
                "ANC reduces the noise around you. Transparency lets outside sound in through the headset's mics. \
                 Off does neither.",
                |ui| {
                    let anc = get(Set::Anc).map(usize::from);
                    if let Some(v) = theme::segmented(ui, "anc", anc, &["ANC", "Transparency", "Off"]) {
                        set(Set::Anc, v as u16);
                    }
                },
            );
            ui.add_space(4.0);
            let linked = self.config.anc_eq;
            theme::explain(
                ui,
                "Switches to a different preset when you change ANC mode, here or with the button on the headset. \
                 Whatever you pick in a mode is remembered for it. Works while Maxwell Studio is running.",
                |ui| {
                    if theme::toggle(ui, "anc eq", "Separate EQ for each mode", linked) {
                        self.link_anc(!linked);
                    }
                },
            );
            if linked {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    self.anc_presets(ui, get(Set::Anc));
                });
            }
            ui.add_space(20.0);

            theme::explain(
                ui,
                "Balances the headset's separate Game and Chat outputs in Windows. Left makes games louder, right makes \
                 voice chat louder. Double-click to even it out.",
                |ui| {
                    let mix = get(Set::ChatMix).unwrap_or(10);
                    let text = match mix {
                        10 => "Even".into(),
                        m if m < 10 => format!("Game +{}", 10 - m),
                        m => format!("Chat +{}", m - 10),
                    };
                    theme::caption(ui, "Game / chat balance", &text);
                    if let Some(v) = theme::slider(ui, "mix", mix, 20, true) {
                        set(Set::ChatMix, v);
                    }
                },
            );
            ui.add_space(20.0);

            theme::heading(ui, "Microphone");
            ui.add_space(2.0);
            theme::explain(
                ui,
                "Removes background noise, such as fans or typing, from what other people hear. \
                 It does not change what you hear.",
                |ui| {
                    theme::caption(ui, "Mic noise removal", "");
                    let filter = get(Set::MicFilter).map(usize::from);
                    if let Some(v) = theme::segmented(ui, "filter", filter, &["Off", "Low", "High"]) {
                        set(Set::MicFilter, v as u16);
                    }
                },
            );
            ui.add_space(8.0);
            theme::explain(
                ui,
                "How loud you sound to other people. The headset only accepts changes while the mic is in use, \
                 for example during a call.",
                |ui| {
                    let mic = get(Set::MicLevel).unwrap_or(0);
                    theme::caption(ui, "Mic volume", &percent(mic, 15));
                    if let Some(v) = theme::slider(ui, "mic", mic, 15, false) {
                        set(Set::MicLevel, v);
                    }
                },
            );
            ui.add_space(8.0);
            let sidetone = get(Set::Sidetone) == Some(1);
            theme::explain(
                ui,
                "Plays your own voice back to you while you use the mic, so you don't end up talking too loudly.",
                |ui| {
                    if theme::toggle(ui, "sidetone", "Hear yourself (sidetone)", sidetone) {
                        set(Set::Sidetone, !sidetone as u16);
                    }
                },
            );
            let hint = if sidetone {
                "How loudly you hear your own voice."
            } else {
                "How loudly you hear your own voice. Turn on sidetone to change it."
            };
            theme::explain(ui, hint, |ui| {
                ui.add_enabled_ui(sidetone, |ui| {
                    let max = self.device.state().sidetone_max;
                    let level = get(Set::SidetoneLevel).unwrap_or(0);
                    theme::caption(ui, "Sidetone volume", &percent(level, max));
                    if let Some(v) = theme::slider(ui, "sidetone level", level, max, false) {
                        set(Set::SidetoneLevel, v);
                    }
                });
            });
            ui.add_space(20.0);

            theme::heading(ui, "Headset");
            ui.add_space(2.0);
            theme::explain(
                ui,
                "Volume of the headset's own announcements, such as the one you hear when you switch ANC mode. \
                 It does not change your music or games.",
                |ui| {
                    let prompts = get(Set::Prompts).unwrap_or(0);
                    theme::caption(ui, "Announcement volume", &percent(prompts, 15));
                    if let Some(v) = theme::slider(ui, "prompts", prompts, 15, false) {
                        set(Set::Prompts, v);
                    }
                },
            );
            ui.add_space(8.0);
            theme::explain(ui, "Saves battery by turning the headset off after it has been idle this long.", |ui| {
                let off = get(Set::AutoOff);
                let at = off.and_then(|m| AUTO_OFF_MINUTES.iter().position(|x| *x == m));
                let text = match off {
                    Some(0) => "Never".into(),
                    Some(m) if m < 60 => format!("{m} min"),
                    Some(m) => format!("{} h", m as f32 / 60.0),
                    None => String::new(),
                };
                theme::caption(ui, "Turn off when idle", &text);
                let last = AUTO_OFF_MINUTES.len() - 1;
                if let Some(v) = theme::slider(ui, "auto off", at.unwrap_or(0) as u16, last as u16, false) {
                    set(Set::AutoOff, AUTO_OFF_MINUTES[v as usize]);
                }
            });
        });
    }

    fn settings_menu(&mut self, ui: &mut Ui) {
        ui.set_width(270.0);
        ui.spacing_mut().item_spacing.y = 4.0;
        if theme::toggle(ui, "spectrum", "Show live spectrum", self.config.spectrum) {
            self.config.spectrum ^= true;
        }
        theme::note(ui, "Shows what your PC is playing behind the curve. Nothing is recorded.", DIM);
        ui.separator();
        if theme::row(ui, icon::OPEN, "Open profiles and backups", "", true).clicked() {
            let _ = std::fs::create_dir_all(&self.store.root);
            let _ = std::process::Command::new("explorer").arg(&self.store.root).spawn();
            ui.close();
        }
        let (headset, dongle) = {
            let s = self.device.state();
            (s.headset_version.clone(), s.dongle_version.clone())
        };
        let show = |v: Option<String>| v.unwrap_or("unknown".into());
        let text = format!(
            "Headset firmware {}\nDongle firmware {}\nMaxwell Studio {}. Not made by Audeze.",
            show(headset),
            show(dongle),
            env!("CARGO_PKG_VERSION")
        );
        ui.add_space(2.0);
        theme::note(ui, text, FAINT);
    }

    fn cards(&mut self, ui: &mut Ui, active: Option<u8>) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
        let (gap, split) = (6.0, 18.0);
        let width = (rect.width() - gap * 8.0 - split) / 10.0;
        for slot in 0..SLOTS {
            let x = rect.left() + slot as f32 * (width + gap) + if slot >= 6 { split - gap } else { 0.0 };
            let card = Rect::from_min_size(pos2(x, rect.top()), vec2(width, rect.height()));
            let r = ui.interact(card, ui.scope_id().with(("card", slot)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            let on = theme::fade(ui, r.id.with("on"), active == Some(slot));
            let hover = theme::fade(ui, r.id, r.hovered());
            let fill = theme::mix(theme::mix(SIDE, RAISED, hover), RAISED, on);
            ui.painter().rect(card, 9.0, fill, Stroke::new(1.5, ACCENT.gamma_multiply(on)), StrokeKind::Inside);
            let bands = self.device.state().slot(slot);
            if let Some(bands) = &bands {
                let at = Rect::from_min_max(card.min + vec2(10.0, 8.0), pos2(card.right() - 10.0, card.top() + 38.0));
                graph::thumbnail(ui.painter(), at, bands, on.max(hover * 0.6));
            }
            let color = theme::mix(theme::mix(DIM, TEXT, hover), TEXT, on);
            let size = (width * 0.15).clamp(11.0, 12.5);
            let font = if on > 0.5 { semi(size) } else { body(size) };
            let mut job = text::LayoutJob::simple_singleline(self.name(slot).to_owned(), font, color);
            job.wrap = text::TextWrapping::truncate_at_width(width - 6.0);
            let text = ui.painter().layout_job(job);
            ui.painter().galley(pos2(card.center().x - text.size().x / 2.0, card.bottom() - 23.0), text, color);
            if r.clicked() && active != Some(slot) {
                self.select(slot);
            }
            // Preview on the big graph before switching.
            if r.hovered() && active != Some(slot) {
                self.ghost = bands;
            }
        }
    }

    fn title_bar(&mut self, ui: &mut Ui, slot: u8, bands: &Bands) {
        let user = USER_SLOTS.contains(&slot);
        ui.horizontal(|ui| {
            ui.set_height(36.0);
            ui.spacing_mut().item_spacing.x = 6.0;
            let mut finished = None;
            if let Some((_, text)) = self.renaming.as_mut().filter(|r| r.0 == slot) {
                let edit = TextEdit::singleline(text).font(semi(18.0)).char_limit(20).desired_width(200.0);
                let r = ui.add(edit);
                if r.lost_focus() {
                    finished = Some(!ui.input(|i| i.key_pressed(Key::Escape)));
                } else {
                    r.request_focus();
                }
            } else {
                ui.label(RichText::new(self.name(slot)).font(semi(20.0)));
                if user {
                    if theme::button(ui, icon::EDIT, "", true).on_hover_text("Rename").clicked() {
                        self.renaming = Some((slot, self.name(slot).to_owned()));
                    }
                } else {
                    ui.label(RichText::new("Built-in").color(DIM));
                }
            }
            if let Some(keep) = finished
                && let Some((_, text)) = self.renaming.take()
                && keep
                && !text.trim().is_empty()
            {
                self.config.slot_names[(slot - 6) as usize] = text.trim().to_owned();
            }
            if user {
                let saving = self.device.state().saving() || self.gesture.is_some_and(|g| g.2.elapsed() < Duration::from_millis(250));
                let text = if saving { "Saving\u{2026}" } else { "Saved on headset" };
                ui.label(RichText::new(text).size(12.5).color(FAINT));
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let gear = theme::button(ui, icon::GEAR, "", true).on_hover_text("Settings");
                Popup::menu(&gear).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| self.settings_menu(ui));
                if theme::button(ui, icon::HEAD, "", true).on_hover_text("Head tracking").clicked() {
                    self.head.recenter();
                    self.head_open = Some(Instant::now());
                }
                let library = theme::button(ui, icon::LIBRARY, "Profiles", true);
                Popup::menu(&library)
                    .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| self.library(ui, slot, bands));
                let other = self.name(self.previous).to_owned();
                let hint = format!("Switch between this and {other}.\nShortcut: Space");
                if theme::button(ui, icon::SWAP, "Compare", self.previous != slot).on_hover_text(hint).clicked() {
                    self.compare();
                }
                if user {
                    let h = &self.history[(slot - 6) as usize];
                    let (can_undo, can_redo) = (!h.undo.is_empty(), !h.redo.is_empty());
                    if theme::button(ui, icon::REDO, "", can_redo).on_hover_text("Redo (Ctrl+Y)").clicked() {
                        self.step(slot, false);
                    }
                    if theme::button(ui, icon::UNDO, "", can_undo).on_hover_text("Undo (Ctrl+Z)").clicked() {
                        self.step(slot, true);
                    }
                } else {
                    let copy = theme::button(ui, icon::COPY, "Edit a copy", true);
                    Popup::menu(&copy).show(|ui| self.copy_menu(ui, bands));
                }
            });
        });
    }

    fn copy_menu(&mut self, ui: &mut Ui, bands: &Bands) {
        ui.set_width(230.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        theme::heading(ui, "Copy into");
        for slot in USER_SLOTS {
            let Some(now) = self.device.state().slot(slot) else { continue };
            let empty = now.iter().all(|b| !b.audible());
            let about = if empty { "Empty" } else { "Replaces what is there. You can undo." };
            if theme::row(ui, "", &self.name(slot).to_owned(), about, true).clicked() {
                self.replace(slot, &bands.map(graph::usable));
                self.select(slot);
            }
        }
    }

    fn library(&mut self, ui: &mut Ui, slot: u8, bands: &Bands) {
        ui.set_width(330.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        let user = USER_SLOTS.contains(&slot);
        if !user {
            theme::note(ui, "Built-in presets can't be changed. Switch to one of your EQ slots to load a profile into it.", DIM);
            ui.add_space(4.0);
        }
        let mut load: Option<(String, Bands)> = None;
        ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
            if !self.profiles.is_empty() {
                theme::heading(ui, "Saved on this PC");
                let mut remove = None;
                for name in self.profiles.clone() {
                    let r = theme::row(ui, "", &name, "", user);
                    let bin = Rect::from_center_size(pos2(r.rect.right() - 20.0, r.rect.center().y), vec2(28.0, 28.0));
                    let bin_r = ui.interact(bin, r.id.with("bin"), Sense::click()).on_hover_text("Delete");
                    theme::glyph(ui, bin.center(), icon::DELETE, 14.0, if bin_r.hovered() { BAD } else { FAINT });
                    if bin_r.clicked() {
                        remove = Some(name);
                    } else if r.hovered() || r.clicked() {
                        match self.store.load_profile(&name) {
                            Ok(b) if r.clicked() => load = Some((name, b)),
                            Ok(b) => self.ghost = Some(b),
                            Err(e) if r.clicked() => self.say(e, true),
                            Err(_) => {}
                        }
                    }
                }
                if let Some(name) = remove {
                    match self.store.delete_profile(&name) {
                        Ok(()) => self.say(format!("Moved {name} to the \u{201C}deleted\u{201D} folder"), false),
                        Err(e) => self.say(e, true),
                    }
                    self.profiles = self.store.profiles();
                }
                ui.add_space(8.0);
            }
            theme::heading(ui, "Starting points");
            for s in eq::starters() {
                let r = theme::row(ui, "", s.name, s.about, user);
                if r.clicked() {
                    load = Some((s.name.into(), s.bands));
                } else if r.hovered() {
                    self.ghost = Some(s.bands);
                }
            }
        });
        if let Some((name, bands)) = load {
            self.replace(slot, &bands);
            self.say(format!("Loaded {name}. Ctrl+Z brings back what you had."), false);
            ui.close();
        }
        ui.separator();
        ui.horizontal(|ui| {
            let edit = TextEdit::singleline(&mut self.new_name).hint_text("Save this curve as\u{2026}").char_limit(60).desired_width(226.0).margin(Margin::symmetric(10, 7));
            let r = ui.add(edit);
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let name = crate::store::clean(&self.new_name);
            if (theme::button(ui, icon::SAVE, "Save", name.is_some()).clicked() || enter)
                && let Some(name) = name
            {
                if self.profiles.iter().any(|p| p.eq_ignore_ascii_case(&name)) {
                    self.say(format!("{name} already exists. Choose another name."), true);
                } else {
                    match self.store.save_profile(&name, &bands.map(graph::usable)) {
                        Ok(()) => {
                            self.say(format!("Saved {name}"), false);
                            self.new_name.clear();
                        }
                        Err(e) => self.say(e, true),
                    }
                    self.profiles = self.store.profiles();
                }
            }
        });
        if theme::row(ui, icon::OPEN, "Import a file\u{2026}", "AutoEQ, Equalizer APO or Maxwell JSON. You can also drop it on the window.", user).clicked() {
            self.pick_import(ui.ctx().clone());
            ui.close();
        }
        if theme::row(ui, icon::SAVE, "Export this curve\u{2026}", "", true).clicked() {
            self.pick_export(ui.ctx().clone(), slot, bands.map(graph::usable));
            ui.close();
        }
        let original = self.original.get(slot.wrapping_sub(6) as usize).copied().flatten().filter(|o| o != bands);
        if user && theme::row(ui, icon::REVERT, "Revert to how this slot started", "", original.is_some()).clicked() {
            self.replace(slot, &original.unwrap_or(*bands));
            ui.close();
        }
    }

    fn pick_import(&self, ctx: Context) {
        let tx = self.picked.0.clone();
        std::thread::spawn(move || {
            if let Some(path) = rfd::FileDialog::new().add_filter("EQ profiles", &["txt", "json"]).pick_file() {
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let _ = tx.send(Picked::Import(name, read_profile(&path)));
                ctx.request_repaint();
            }
        });
    }

    fn pick_export(&self, ctx: Context, slot: u8, bands: Bands) {
        let tx = self.picked.0.clone();
        let name = crate::store::clean(self.name(slot)).unwrap_or("EQ".into());
        std::thread::spawn(move || {
            let dialog = rfd::FileDialog::new()
                .add_filter("Maxwell profile", &["json"])
                .add_filter("Equalizer APO / AutoEQ", &["txt"])
                .set_file_name(name + ".json");
            if let Some(path) = dialog.save_file() {
                let apo = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt"));
                let text = if apo { eq::to_apo(&bands) } else { eq::to_json(&bands) };
                let _ = tx.send(Picked::Exported(std::fs::write(path, text).map_err(|e| e.to_string())));
                ctx.request_repaint();
            }
        });
    }

    /// Ten columns under the graph for exact values.
    fn strip(&mut self, ui: &mut Ui, slot: u8, bands: &Bands) {
        let editable = USER_SLOTS.contains(&slot);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::hover());
        let gap = 6.0;
        let width = (rect.width() - gap * 9.0) / BANDS as f32;
        for i in 0..BANDS {
            let raw = bands[i];
            let b = graph::usable(raw);
            let cell = Rect::from_min_size(pos2(rect.left() + i as f32 * (width + gap), rect.top()), vec2(width, rect.height()));
            let r = ui.interact(cell, ui.scope_id().with(("cell", i)), Sense::click());
            let on = theme::fade(ui, r.id, self.graph.selected == Some(i));
            ui.painter().rect_filled(cell, 9.0, theme::mix(SIDE, RAISED, on));
            if r.clicked() {
                self.graph.selected = Some(i);
            }
            let tone = theme::tone(b.hz);
            if !editable && raw.kind == Kind::Unused {
                ui.painter().text(cell.center(), Align2::CENTER_CENTER, "\u{2013}", body(13.0), FAINT);
                continue;
            }
            let live = b.audible();
            let bar = Rect::from_min_size(cell.min + vec2(12.0, 0.0), vec2(width - 24.0, 2.5));
            ui.painter().rect_filled(bar, 1.0, tone.gamma_multiply(if live { 0.9 } else { 0.25 }));
            let color = if live { TEXT } else { DIM };
            ui.painter().text(cell.min + vec2(9.0, 13.0), Align2::CENTER_CENTER, (i + 1).to_string(), body(11.0), FAINT);
            if !editable {
                let y = cell.top();
                let text = |dy: f32, s: String, f, c| ui.painter().text(pos2(cell.center().x, y + dy), Align2::CENTER_CENTER, s, f, c);
                text(24.0, graph::gain_text(b.gain), semi(15.0), color);
                text(50.0, graph::hz_text(b.hz), body(13.0), DIM);
                text(74.0, if b.kind == Kind::Peak { format!("Q {:.2}", b.q) } else { b.kind.label().into() }, body(13.0), DIM);
                continue;
            }
            let mut new = b;
            let mut child = ui.new_child(UiBuilder::new().max_rect(cell.shrink2(vec2(2.0, 0.0))).layout(Layout::top_down(Align::Center)));
            child.spacing_mut().item_spacing.y = 0.0;
            child.spacing_mut().button_padding = vec2(4.0, 2.0);
            child.spacing_mut().interact_size = vec2(width - 12.0, 25.0);
            for w in [&mut child.visuals_mut().widgets.inactive] {
                w.weak_bg_fill = Color32::TRANSPARENT;
                w.bg_fill = Color32::TRANSPARENT;
            }
            child.add_space(11.0);
            let number = |s: &str| {
                let s = s.trim().to_lowercase().replace('\u{2212}', "-").replace(',', ".");
                let k = if s.contains('k') { 1000.0 } else { 1.0 };
                let digits: String = s.chars().filter(|c| c.is_ascii_digit() || ".-+".contains(*c)).collect();
                digits.parse::<f64>().ok().map(|v| v * k)
            };
            child.style_mut().override_font_id = Some(semi(15.0));
            child.visuals_mut().override_text_color = Some(color);
            let mut changed = child
                .add(
                    DragValue::new(&mut new.gain)
                        .range(-MAX_GAIN..=MAX_GAIN)
                        .speed(0.05)
                        .custom_formatter(|v, _| graph::gain_text(v as f32))
                        .custom_parser(number)
                        .update_while_editing(false),
                )
                .changed();
            child.style_mut().override_font_id = Some(body(13.0));
            child.visuals_mut().override_text_color = Some(DIM);
            changed |= child
                .add(
                    DragValue::new(&mut new.hz)
                        .range(MIN_HZ..=MAX_HZ)
                        .speed(b.hz as f64 * 0.006)
                        .custom_formatter(|v, _| graph::hz_text(v as f32))
                        .custom_parser(number)
                        .update_while_editing(false),
                )
                .changed();
            changed |= child
                .add(
                    DragValue::new(&mut new.q)
                        .range(MIN_Q..=MAX_Q)
                        .speed(0.01)
                        .custom_formatter(|v, _| format!("Q {v:.2}"))
                        .custom_parser(|s| number(&s.replace(['q', 'Q'], "")))
                        .update_while_editing(false),
                )
                .changed();
            if changed && new != b {
                let mut new = new.clamped();
                new.gain = (new.gain * 10.0).round() / 10.0;
                self.graph.selected = Some(i);
                self.edit(slot, i, new, bands);
            }
        }
    }

    fn message(&self, ui: &Ui, rect: Rect, status: Status) {
        let (title, text) = match status {
            Status::Ready | Status::Starting => ("Connecting\u{2026}", "Reading your presets and settings."),
            Status::NoDongle => ("Plug in the dongle", "Connect the Maxwell 2 ANC dongle to this PC."),
            Status::HeadsetOff => (
                "Turn on your headset",
                "It connects by itself. If it is already on, unplug the dongle and plug it back in.",
            ),
            Status::OtherApp => (
                "Close the Audeze app",
                "Only one app can talk to the headset at a time. Quit it from the tray to continue here.",
            ),
        };
        let p = ui.painter();
        p.text(rect.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, title, semi(24.0), TEXT);
        p.text(rect.center() + vec2(0.0, 18.0), Align2::CENTER_CENTER, text, body(14.0), DIM);
    }

    fn head_view(&mut self, ui: &mut Ui, opened: Instant) {
        let pose = self.device.state().pose;
        let q = self.head.follow(pose);
        let live = theme::fade(ui, Id::unique("head live"), pose.is_some());
        ui.horizontal(|ui| {
            ui.set_height(36.0);
            if theme::button(ui, icon::BACK, "", true).on_hover_text("Back to the EQ (Esc)").clicked() {
                self.head_open = None;
            }
            ui.label(RichText::new("Head tracking").font(semi(20.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let tip = "Look straight ahead, then click. Shortcut: Space";
                if theme::button(ui, icon::TARGET, "Recenter", pose.is_some()).on_hover_text(tip).clicked() {
                    self.head.recenter();
                }
                ui.add_space(4.0);
                ui.allocate_ui(vec2(210.0, 34.0), |ui| {
                    if let Some(v) = theme::segmented(ui, "head side", Some(self.head.behind as usize), &["Mirror", "From behind"]) {
                        self.head.behind = v == 1;
                    }
                });
            });
        });
        let height = (ui.available_height() - 72.0 - 34.0).max(180.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        ui.painter().rect_filled(rect, 12.0, SIDE);
        self.head.paint(&ui.painter_at(rect), rect.shrink(12.0), q, live);
        if pose.is_none() {
            let text = if opened.elapsed() > Duration::from_secs(4) {
                "No motion data is arriving from the headset."
            } else {
                "Starting\u{2026}"
            };
            ui.painter().text(rect.center_top() + vec2(0.0, 28.0), Align2::CENTER_CENTER, text, body(14.0), DIM);
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        } else {
            // Keep easing between samples.
            ui.ctx().request_repaint();
        }

        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::hover());
        let width = (row.width() - 12.0) / 3.0;
        let names = [("Turn", "left", "right"), ("Nod", "down", "up"), ("Tilt", "left", "right")];
        for (i, (angle, (name, less, more))) in head::angles(q).into_iter().zip(names).enumerate() {
            let cell = Rect::from_min_size(row.min + vec2(i as f32 * (width + 6.0), 0.0), vec2(width, row.height()));
            ui.painter().rect_filled(cell, 9.0, SIDE);
            let n = angle.round();
            let text = if pose.is_none() {
                "\u{2013}".into()
            } else if n == 0.0 {
                "0\u{B0}".into()
            } else {
                format!("{}\u{B0} {}", n.abs(), if n < 0.0 { less } else { more })
            };
            ui.painter().text(cell.center() - vec2(0.0, 13.0), Align2::CENTER_CENTER, name, body(12.5), DIM);
            ui.painter().text(cell.center() + vec2(0.0, 10.0), Align2::CENTER_CENTER, text, semi(17.0), TEXT);
        }
        let (foot, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
        let hint = "Just for fun. It doesn't change your sound, and tracking stops when you leave this view.";
        ui.painter().text(foot.left_center(), Align2::LEFT_CENTER, hint, body(12.0), FAINT);
    }

    fn main(&mut self, ui: &mut Ui) {
        let (status, active) = {
            let s = self.device.state();
            (s.status, s.active())
        };
        let bands = active.and_then(|a| self.device.state().slot(a));
        let (Some(slot), Some(bands)) = (active, bands) else {
            self.message(ui, ui.max_rect(), status);
            return;
        };
        let usable = matches!(status, Status::Ready | Status::Starting);
        if !usable {
            self.message(ui, ui.max_rect(), status);
            return;
        }
        if let Some(opened) = self.head_open {
            self.head_view(ui, opened);
            return;
        }
        // Set again below by whatever is hovered this frame.
        let ghost = self.ghost.take();
        self.cards(ui, active);
        ui.add_space(8.0);
        self.title_bar(ui, slot, &bands);
        let editable = USER_SLOTS.contains(&slot);
        let height = (ui.available_height() - 96.0 - 34.0).max(180.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        ui.painter().rect_filled(rect, 12.0, SIDE);
        let spectrum = if self.config.spectrum { self.spectrum.levels() } else { None };
        let ghost = self.ghost.as_ref().or(ghost.as_ref()).filter(|g| **g != bands).copied();
        let out = self.graph.show(
            ui,
            rect,
            graph::Input { slot, bands: &bands, editable, ghost: ghost.as_ref(), spectrum },
        );
        if let Some((i, b)) = out.edit {
            self.edit(slot, i, b, &bands);
        }
        if out.blocked {
            self.say("Built-in presets can't be changed. Use \u{201C}Edit a copy\u{201D} above.", false);
        }
        if out.full {
            self.say("All ten bands are in use. Set one to 0 dB to free it.", false);
        }
        self.strip(ui, slot, &bands);
        self.footer(ui, &bands, editable);
    }

    fn footer(&self, ui: &mut Ui, bands: &Bands, editable: bool) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
        let p = ui.painter();
        if editable {
            let hint = "Drag a point to shape the sound. Scroll changes its width. Double-click adds a point.";
            p.text(rect.left_center(), Align2::LEFT_CENTER, hint, body(12.0), FAINT);
        }
        let peak = eq::peak(bands);
        if peak >= 0.1 {
            let color = if peak > 6.05 { ACCENT } else { DIM };
            let text = format!("Highest boost {}", graph::gain_text(peak));
            let at = p.text(rect.right_center(), Align2::RIGHT_CENTER, text, body(12.0), color);
            ui.interact(at, ui.scope_id().with("peak"), Sense::hover())
                .on_hover_text("Large boosts can distort loud passages.\nIf you hear that, lower the volume or the boost.");
        }
    }

    fn show_toast(&self, ctx: &Context) {
        let Some(t) = &self.toast else { return };
        Area::new(Id::unique("toast")).order(Order::Tooltip).anchor(Align2::CENTER_BOTTOM, vec2(140.0, -152.0)).interactable(false).show(ctx, |ui| {
            Frame::new().fill(HOVER).corner_radius(9).inner_margin(Margin::symmetric(16, 10)).show(ui, |ui| {
                ui.set_max_width(520.0);
                ui.label(RichText::new(&t.text).color(if t.bad { BAD } else { TEXT }));
            });
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.tick(&ctx);
        self.keys(&ctx);
        let side = Frame::new().fill(SIDE).inner_margin(Margin { left: 20, right: 20, top: 16, bottom: 12 });
        Panel::left("side").exact_size(276.0).resizable(false).show_separator_line(false).frame(side).show(ui, |ui| {
            ScrollArea::vertical().scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| self.sidebar(ui));
        });
        let main = Frame::new().fill(BG).inner_margin(Margin { left: 20, right: 20, top: 16, bottom: 10 });
        CentralPanel::default().frame(main).show(ui, |ui| self.main(ui));
        self.show_toast(&ctx);
        if let Some(script) = &mut self.script {
            script.step(&ctx);
        }
    }

    fn raw_input_hook(&mut self, _: &Context, raw: &mut RawInput) {
        if let Some(script) = &mut self.script {
            script.inject(raw);
        }
    }

    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        BG.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.device.finish(Duration::from_secs(2));
        // Presets may have been learned while the window was minimized.
        self.sync_link();
        if self.config != self.saved_config {
            let _ = self.store.save(&self.config);
        }
    }
}

fn percent(v: u16, max: u16) -> String {
    format!("{}%", (v as f32 * 100.0 / max as f32).round())
}

fn read_profile(path: &std::path::Path) -> Result<String, String> {
    if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > 1_000_000 {
        return Err("That file is too large to be an EQ profile.".into());
    }
    std::fs::read_to_string(path).map_err(|_| "Could not read that file as text.".into())
}

/// Drawn right-aligned at `at`, with the percentage beside it.
fn battery_icon(ui: &Ui, at: Pos2, level: u8) {
    let color = if level <= 15 { BAD } else { DIM };
    let body_rect = Rect::from_min_size(at - vec2(26.0, 6.0), vec2(22.0, 12.0));
    let p = ui.painter();
    p.rect_stroke(body_rect, 3.0, Stroke::new(1.2, color), StrokeKind::Inside);
    p.rect_filled(Rect::from_center_size(pos2(at.x - 1.5, at.y), vec2(2.0, 5.0)), 1.0, color);
    let mut inside = body_rect.shrink(2.5);
    inside.set_width(inside.width() * level as f32 / 100.0);
    p.rect_filled(inside, 1.0, color);
    p.text(pos2(body_rect.left() - 6.0, at.y), Align2::RIGHT_CENTER, format!("{level}%"), body(13.0), color);
}

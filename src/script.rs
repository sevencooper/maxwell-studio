//! Plays back mouse and keyboard steps in demo mode, for screenshots and UI checks.
//! Steps: wait N | move X Y | down | up | right | click | double | wheel Y | key NAME | text ... | shot FILE | quit
use eframe::egui::*;
use std::collections::VecDeque;

pub struct Script {
    steps: VecDeque<Vec<String>>,
    pointer: Pos2,
    events: Vec<Event>,
    wait: u32,
    modifiers: Modifiers,
}

impl Script {
    /// With a real headset only waiting, screenshots and quitting are allowed, never input.
    pub fn parse(text: &str, look_only: bool) -> Self {
        let mut steps = VecDeque::new();
        for line in text.split([';', '\n']) {
            let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
            match words.first().map(String::as_str) {
                None => {}
                Some(w) if look_only && !["wait", "shot", "quit"].contains(&w) => {}
                Some("click") => ["down", "up"].iter().for_each(|w| steps.push_back(vec![w.to_string()])),
                Some("double") => ["down", "up", "down", "up"].iter().for_each(|w| steps.push_back(vec![w.to_string()])),
                Some(_) => steps.push_back(words),
            }
        }
        Script { steps, pointer: Pos2::ZERO, events: vec![], wait: 5, modifiers: Modifiers::NONE }
    }

    pub fn inject(&mut self, raw: &mut RawInput) {
        raw.events.retain(|e| !matches!(e, Event::PointerMoved(_) | Event::PointerGone | Event::PointerButton { .. }));
        raw.events.append(&mut self.events);
        raw.focused = true;
        raw.events.push(Event::ModifiersChanged(self.modifiers));
    }

    pub fn step(&mut self, ctx: &Context) {
        ctx.request_repaint();
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        let Some(step) = self.steps.pop_front() else { return };
        let num = |i: usize| step.get(i).and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0);
        let button = |button, pressed| Event::PointerButton { pos: self.pointer, button, pressed, modifiers: self.modifiers };
        match step[0].as_str() {
            "wait" => self.wait = num(1) as u32,
            "move" => {
                self.pointer = pos2(num(1), num(2));
                self.events.push(Event::PointerMoved(self.pointer));
            }
            "down" => self.events.push(button(PointerButton::Primary, true)),
            "up" => self.events.push(button(PointerButton::Primary, false)),
            "right" => {
                self.events.push(button(PointerButton::Secondary, true));
                self.events.push(button(PointerButton::Secondary, false));
            }
            "wheel" => self.events.push(Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0.0, num(1)),
                phase: TouchPhase::Move,
                source: MouseWheelSource::Wheel,
                modifiers: self.modifiers,
            }),
            "ctrl" => self.modifiers = if step[1] == "down" { Modifiers::COMMAND | Modifiers::CTRL } else { Modifiers::NONE },
            "key" => {
                if let Some(key) = Key::from_name(&step[1]) {
                    for pressed in [true, false] {
                        self.events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: self.modifiers });
                    }
                }
            }
            "text" => self.events.push(Event::Text(step[1..].join(" "))),
            "size" => ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(num(1), num(2)))),
            "shot" => {
                let path = step[1].clone();
                self.wait = 3;
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(ScreenshotCallback::new(move |image| save(&path, &image))));
            }
            "quit" => ctx.send_viewport_cmd(ViewportCommand::Close),
            other => eprintln!("unknown step {other}"),
        }
    }
}

fn save(path: &str, image: &ColorImage) {
    let file = std::fs::File::create(path).expect("screenshot file");
    let mut out = png::Encoder::new(std::io::BufWriter::new(file), image.width() as u32, image.height() as u32);
    out.set_color(png::ColorType::Rgba);
    let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
    out.write_header().and_then(|mut w| w.write_image_data(&bytes)).expect("png");
}

#![cfg_attr(not(test), windows_subsystem = "windows")]
mod app;
mod audio;
mod device;
mod eq;
mod graph;
mod head;
mod protocol;
mod script;
mod store;
mod system;
mod theme;

use device::Status;
use eframe::egui;

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    let demo = args.iter().find_map(|a| match a.as_str() {
        "--demo" => Some(Status::Ready),
        "--demo=off" => Some(Status::HeadsetOff),
        "--demo=unplugged" => Some(Status::NoDongle),
        "--demo=busy" => Some(Status::OtherApp),
        _ => None,
    });
    let script = args.iter().position(|a| a == "--script").and_then(|i| args.get(i + 1));
    let script = script.map(|s| script::Script::parse(s, demo.is_none()));
    #[cfg(windows)]
    if demo.is_none() && !system::first_instance("Maxwell Studio") {
        return Ok(());
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(if demo.is_some() { "Maxwell Studio (demo)" } else { "Maxwell Studio" })
        .with_inner_size([1220.0, 780.0])
        .with_min_inner_size([1120.0, 640.0])
        .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("bundled icon"));
    // For measurements: opens off-screen without taking focus.
    let hidden = script.is_some() || args.iter().any(|a| a == "--offscreen");
    if hidden {
        viewport = viewport.with_active(false).with_position([-3000.0, 100.0]);
    }
    let options = eframe::NativeOptions { viewport, centered: !hidden, multisampling: 4, ..Default::default() };
    eframe::run_native("Maxwell Studio", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, demo, script)))))
}

# Maxwell Studio

An unofficial Windows control panel for the **Audeze Maxwell 2 ANC** headset, with a live
ten-band parametric EQ. Written in Rust with [egui](https://github.com/emilk/egui).

![Maxwell Studio](docs/screenshot.png)

## Features

- **Parametric EQ on the headset itself.** Drag points on the graph and hear the change as you go.
  Peak, low shelf and high shelf filters in four user slots.
- **All ten presets at a glance.** Click one to play it, or hover to preview its curve. Built-in presets
  are read-only and can be copied into your own slots.
- **Headset settings.** ANC and transparency, game/chat balance, mic noise removal, mic volume, sidetone,
  announcement volume and auto power-off.
- **[Separate EQ for each ANC mode](#separate-eq-for-each-anc-mode).** The preset follows ANC, transparency and off.
- **[Head tracking view](#head-tracking-view).** A 3D head that follows yours.
- **Profiles.** Save your own, or import and export AutoEQ and Equalizer APO files.
- **Live spectrum** of what the PC is playing. It is analysed in memory and never stored.
- **Undo, compare and automatic backups** of each slot before its first change in a session.

### Separate EQ for each ANC mode

The headset can sound different with ANC on and off, so each mode can have its own preset. Turn on
**Separate EQ for each mode** in the sidebar, then choose a preset for ANC, Transparency and Off. Picking another
preset while in a mode makes it that mode's choice.

It also follows the headset's own ANC button, within about two seconds. This is off by default and works only while
Maxwell Studio is running, including minimized.

### Head tracking view

![Head tracking view](docs/head-tracking.png)

Click the person icon next to the settings gear to see your head movements live, as a mirror or from behind, with turn,
nod and tilt angles. Press Space to recenter if it drifts, and Esc to leave.

It is only a display: there is no spatial audio, and it never changes the sound. Tracking runs only while the view is
open and the window is not minimized.

## Requirements

- Windows x64
- Maxwell 2 ANC with its USB dongle, USB ID `3329:4BA9`. Other Maxwell models and a direct USB cable
  connection are not supported.

Tested on one headset with firmware v1.0.5.7. Close the Audeze app first, including in the tray, because
two programs cannot talk to the dongle at once. Firmware updates, dongle pairing and factory reset still
need the Audeze app.

## Download

Get `Maxwell-Studio.exe` from the [latest release](https://github.com/sevencooper/maxwell-studio/releases/latest) and
run it. There is nothing to install. It is not signed, so Windows may warn you the first time.

## Build

Install [Rust](https://rustup.rs) with the MSVC toolchain, then:

```
cargo build --release
```

The program is `target\release\maxwell-studio.exe`. Try it without a headset using `--demo`.

## Using the graph

| Action | Result |
|---|---|
| Drag a point | Change frequency and gain. Hold Shift for fine control |
| Scroll, or drag the side handles | Change width (Q) |
| Double-click | Add a point, or set one to 0 dB |
| Right-click a point | Filter type and more |
| Arrow keys | Nudge the selected point |
| Space | Compare with the previous preset |
| Ctrl+Z / Ctrl+Y | Undo / redo |

Profiles and backups are in `%APPDATA%\Maxwell Studio`.

## Safety

Every packet comes from a fixed, range-checked list in [`src/protocol.rs`](src/protocol.rs). The app has no
code for flashing firmware, factory reset or writing raw memory. Changes are read back from the headset to
confirm them. The protocol was worked out independently, so use the app at your own risk. See the
[protocol notes](docs/protocol.md).

The curve is a model of the filters, not a measurement. The two "Match Maxwell 2" presets were fitted to
GadgetryTech's B&K 5128 measurements on [headphonedatabase.com](https://headphonedatabase.com/measurements/).

## Tests

`cargo test` uses a simulated headset. Two extra tests, ignored by default, use a real one. Run them one at a time:

- `cargo test live_round -- --ignored --nocapture` changes and restores settings.
- `cargo test live_head -- --ignored --nocapture` prints 20 seconds of head tracking.

## License

[MIT](LICENSE). The libraries it uses have their own licenses, listed with each release.

---

Not affiliated with or endorsed by Audeze. Audeze and Maxwell are trademarks of their owner.

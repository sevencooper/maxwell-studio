//! The background thread that owns the headset connection.
//!
//! The UI records what it wants in `State`. The newest value per control wins, so dragging never
//! builds a backlog. Every write is acknowledged, then read back before it counts as stored.
use crate::eq::{Band, Bands, BANDS};
use crate::head::Quat;
use crate::protocol::{Key, Reply, Request, DONGLE, REPORT, SLOTS, USER_SLOTS, VID};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Starting,
    NoDongle,
    HeadsetOff,
    /// Audeze's own app is running. Two programs polling the dongle steal each other's replies.
    OtherApp,
    Ready,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Want {
    Setting(Key, u16),
    Active(u8),
    Band(u8, u8, Band),
}

impl Want {
    fn same_target(&self, other: &Want) -> bool {
        match (self, other) {
            (Want::Setting(a, _), Want::Setting(b, _)) => a == b,
            (Want::Active(_), Want::Active(_)) => true,
            (Want::Band(s, i, _), Want::Band(t, j, _)) => s == t && i == j,
            _ => false,
        }
    }
}

/// Remembers which preset belongs to each ANC mode.
#[derive(Serialize, Deserialize, Clone, PartialEq, Default, Debug)]
#[serde(default)]
pub struct Link {
    /// By ANC mode.
    pub slots: [Option<u8>; 3],
    mode: Option<u16>,
    active: Option<u8>,
}

impl Link {
    /// Start following, keeping what plays now for the current mode.
    pub fn begin(&mut self, mode: Option<u16>, active: Option<u8>) {
        (self.mode, self.active) = (mode, active);
        if let (Some(m), Some(a)) = (mode, active) {
            self.slots[m as usize % 3] = Some(a);
        }
    }
    /// Returns a preset to switch to. A preset change within a mode becomes that mode's choice.
    fn step(&mut self, mode: u16, active: u8, picking: bool) -> Option<u8> {
        let (entered, changed) = (self.mode != Some(mode), self.active != Some(active));
        (self.mode, self.active) = (Some(mode), Some(active));
        let slot = self.slots.get_mut(mode as usize)?;
        match *slot {
            Some(s) if entered && !picking && s < SLOTS => (s != active).then_some(s),
            _ => {
                if changed || slot.is_none() {
                    *slot = Some(active);
                }
                None
            }
        }
    }
}

pub struct State {
    pub status: Status,
    pub battery: Option<u8>,
    pub mic_muted: Option<bool>,
    pub headset_version: Option<String>,
    pub dongle_version: Option<String>,
    pub sidetone_max: u16,
    /// Messages for the user, newest last.
    pub errors: Vec<String>,
    /// Set by the UI. Polling slows down when nobody is looking.
    pub watched: bool,
    pub quit: bool,
    /// Set to switch presets along with the ANC mode.
    pub link: Option<Link>,
    /// Set by the UI while the head view is open.
    pub track: bool,
    /// The headset is streaming its orientation.
    tracking: bool,
    /// Latest head orientation while tracking.
    pub pose: Option<Quat>,
    values: BTreeMap<Key, u16>,
    active: Option<u8>,
    slots: [Option<Bands>; SLOTS as usize],
    queue: Vec<Want>,
    in_flight: Option<Want>,
}

impl State {
    fn new() -> Self {
        State {
            status: Status::Starting,
            battery: None,
            mic_muted: None,
            headset_version: None,
            dongle_version: None,
            sidetone_max: 31,
            errors: vec![],
            watched: true,
            quit: false,
            link: None,
            track: false,
            tracking: false,
            pose: None,
            values: BTreeMap::new(),
            active: None,
            slots: [None; SLOTS as usize],
            queue: vec![],
            in_flight: None,
        }
    }
    fn wanted(&self) -> impl Iterator<Item = &Want> {
        self.in_flight.iter().chain(&self.queue)
    }
    /// What the user should see: their latest choice, else the last confirmed value.
    pub fn setting(&self, key: Key) -> Option<u16> {
        let newest = self.wanted().filter_map(|w| match w {
            Want::Setting(k, v) if *k == key => Some(*v),
            _ => None,
        });
        newest.last().or_else(|| self.values.get(&key).copied())
    }
    pub fn active(&self) -> Option<u8> {
        let newest = self.wanted().filter_map(|w| if let Want::Active(s) = w { Some(*s) } else { None });
        newest.last().or(self.active)
    }
    pub fn slot(&self, slot: u8) -> Option<Bands> {
        let mut bands = self.slots[slot as usize]?;
        for w in self.wanted() {
            if let Want::Band(s, i, b) = w {
                if *s == slot {
                    bands[*i as usize] = *b;
                }
            }
        }
        Some(bands)
    }
    pub fn saving(&self) -> bool {
        self.wanted().any(|w| matches!(w, Want::Band(..)))
    }
    /// Move to the preset that belongs to the ANC mode, if it changed.
    fn follow(&mut self) {
        let (Some(mode), Some(active)) = (self.values.get(&Key::Anc).copied(), self.active) else { return };
        let picking = self.queue.iter().any(|w| matches!(w, Want::Active(_)));
        if let Some(slot) = self.link.as_mut().and_then(|l| l.step(mode, active, picking)) {
            self.push(Want::Active(slot));
        }
    }
    fn push(&mut self, want: Want) {
        // An edit must land in the slot order the user made it, so a repeated target moves last.
        self.queue.retain(|w| !w.same_target(&want));
        self.queue.push(want);
    }
}

pub type Wake = Arc<dyn Fn() + Send + Sync>;
pub type Backup = Box<dyn FnMut(u8, &Bands) -> Result<(), String> + Send>;

#[derive(Clone)]
pub struct Device(Arc<(Mutex<State>, Condvar)>);

impl Device {
    pub fn start(demo: Option<Status>, wake: Wake, backup: Backup) -> Self {
        let device = Device(Arc::new((Mutex::new(State::new()), Condvar::new())));
        let mut worker = Worker { device: device.clone(), wake, backup, backed_up: vec![], tracking: false };
        let connect: Connect = if let Some(status) = demo {
            Box::new(move || match status {
                Status::Ready => Ok(Box::new(Sim::default()) as Box<dyn Port>),
                other => Err(other),
            })
        } else {
            Box::new(connect_hid)
        };
        std::thread::Builder::new().name("headset".into()).spawn(move || worker.run(connect)).expect("thread");
        device
    }
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.0.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn want(&self, wants: impl IntoIterator<Item = Want>) {
        let mut state = self.state();
        if state.status == Status::Ready {
            wants.into_iter().for_each(|w| state.push(w));
        }
        self.0.1.notify_one();
    }
    /// Queue only the bands that differ from what the slot already has.
    pub fn write_slot(&self, slot: u8, bands: &Bands) {
        let now = self.state().slot(slot);
        let Some(now) = now else { return };
        let changed = (0..BANDS).filter(|&i| now[i] != bands[i]);
        self.want(changed.map(|i| Want::Band(slot, i as u8, bands[i])).collect::<Vec<_>>());
    }
    pub fn set_track(&self, on: bool) {
        let mut state = self.state();
        if state.track != on {
            state.track = on;
            self.0.1.notify_one();
        }
    }
    pub fn set_watched(&self, watched: bool) {
        let mut state = self.state();
        if state.watched != watched {
            state.watched = watched;
            self.0.1.notify_one();
        }
    }
    /// Let queued edits finish and tracking stop, up to `limit`.
    pub fn finish(&self, limit: Duration) {
        self.set_track(false);
        let end = Instant::now() + limit;
        while Instant::now() < end {
            {
                let state = self.state();
                if state.status != Status::Ready || (state.wanted().next().is_none() && !state.tracking) {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.state().quit = true;
        self.0.1.notify_one();
    }
}

#[derive(Debug, PartialEq)]
pub enum LinkError {
    /// No answer. The headset may be off.
    Silent,
    /// The dongle is gone.
    Gone,
    Refused(String),
}

pub trait Port {
    fn ask(&mut self, request: &Request, timeout: Duration) -> Result<Reply, LinkError>;
    /// Wait briefly and return the newest head orientation, if one arrived.
    fn pose(&mut self, time: Duration) -> Result<Option<Quat>, LinkError>;
}

type Connect = Box<dyn Fn() -> Result<Box<dyn Port>, Status> + Send>;

struct Hid {
    device: hidapi::HidDevice,
    stream: [crate::protocol::Stream; 2],
}

fn connect_hid() -> Result<Box<dyn Port>, Status> {
    if crate::system::audeze_app_running() {
        return Err(Status::OtherApp);
    }
    hidapi::HidApi::disable_device_discovery();
    let mut api = hidapi::HidApi::new().map_err(|_| Status::NoDongle)?;
    api.add_devices(VID, DONGLE).map_err(|_| Status::NoDongle)?;
    let path = api.device_list().find(|d| d.usage_page() == 0xFF13 && d.usage() == 1).map(|d| d.path().to_owned());
    let device = api.open_path(&path.ok_or(Status::NoDongle)?).map_err(|_| Status::NoDongle)?;
    let mut hid = Hid { device, stream: Default::default() };
    // Discard replies left over from another program.
    for _ in 0..100 {
        if hid.poll().map_err(|_| Status::NoDongle)?[1] == 0 {
            return Ok(Box::new(hid));
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    Err(Status::NoDongle)
}

impl Hid {
    fn poll(&mut self) -> Result<[u8; REPORT], LinkError> {
        let mut buf = [0u8; REPORT];
        buf[0] = 7;
        match self.device.get_input_report(&mut buf) {
            Ok(REPORT) if buf[0] == 7 => Ok(buf),
            _ => Err(LinkError::Gone),
        }
    }
}

impl Port for Hid {
    fn ask(&mut self, request: &Request, timeout: Duration) -> Result<Reply, LinkError> {
        let report = request.report().ok_or_else(|| LinkError::Refused("Value out of range".into()))?;
        if self.device.write(&report).ok() != Some(REPORT) {
            return Err(LinkError::Gone);
        }
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(4));
            let chunk = self.poll()?;
            // Length zero means nothing new. The bytes after it are stale.
            if chunk[1] == 0 {
                continue;
            }
            let stream = &mut self.stream[(chunk[2] != 0) as usize];
            let packets = stream.feed(&chunk).map_err(LinkError::Refused)?;
            if chunk[2] != request.route() {
                continue;
            }
            for p in packets {
                if let Some(result) = request.parse(&p) {
                    return result.map_err(LinkError::Refused);
                }
            }
        }
        Err(LinkError::Silent)
    }
    fn pose(&mut self, time: Duration) -> Result<Option<Quat>, LinkError> {
        // Orientation comes as ordinary input reports, apart from the polled replies.
        let (mut newest, mut wait) = (None, time.as_millis() as i32);
        let mut buf = [0u8; REPORT];
        for _ in 0..100 {
            match self.device.read_timeout(&mut buf, wait) {
                Ok(0) => break,
                Ok(n) => {
                    if let Some(pose) = crate::protocol::pose(&buf[..n]) {
                        (newest, wait) = (Some(pose), 0);
                    }
                }
                Err(_) => return Err(LinkError::Gone),
            }
        }
        Ok(newest)
    }
}

struct Worker {
    device: Device,
    wake: Wake,
    backup: Backup,
    backed_up: Vec<u8>,
    /// The headset is streaming its orientation.
    tracking: bool,
}

const BAND_GAP: Duration = Duration::from_millis(if cfg!(test) { 2 } else { 60 });
const SETTLE: Duration = Duration::from_millis(1500);
const REPLY: Duration = Duration::from_millis(700);

/// Reads are safe to repeat once. Writes never are.
fn read(link: &mut dyn Port, request: Request) -> Result<Reply, LinkError> {
    match link.ask(&request, REPLY) {
        Err(LinkError::Silent | LinkError::Refused(_)) => link.ask(&request, REPLY),
        other => other,
    }
}

fn number(link: &mut dyn Port, request: Request) -> Result<u16, LinkError> {
    match read(link, request)? {
        Reply::Value(v) => Ok(v),
        _ => Err(LinkError::Refused("Unexpected reply".into())),
    }
}

fn bands(link: &mut dyn Port, slot: u8) -> Result<Bands, LinkError> {
    match read(link, Request::ReadSlot(slot))? {
        Reply::Bands(b) => Ok(*b),
        _ => Err(LinkError::Refused("Unexpected reply".into())),
    }
}

/// The headset acknowledges a change before reads reflect it, so allow it some time.
fn settle<T: PartialEq>(want: &T, mut get: impl FnMut() -> Result<T, LinkError>) -> Result<T, LinkError> {
    let end = Instant::now() + SETTLE;
    loop {
        let now = get()?;
        if now == *want || Instant::now() >= end {
            return Ok(now);
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

impl Worker {
    fn update(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.device.state());
        (self.wake)();
    }

    fn run(&mut self, connect: Connect) {
        loop {
            match connect() {
                Ok(mut link) => {
                    let why = self.session(link.as_mut());
                    self.lost(why);
                }
                Err(status) => self.lost(status),
            }
            if self.wait(Duration::from_millis(1500)) {
                return;
            }
        }
    }

    /// Sleep until there is work. True means the app is closing.
    fn wait(&self, time: Duration) -> bool {
        let guard = self.device.state();
        let idle = |s: &mut State| !s.quit && s.queue.is_empty() && !(s.track && s.watched && s.status == Status::Ready);
        self.device.0.1.wait_timeout_while(guard, time, idle).map(|(s, _)| s.quit).unwrap_or(true)
    }

    fn lost(&self, status: Status) {
        let mut state = self.device.state();
        let dropped = state.wanted().next().is_some();
        state.queue.clear();
        state.in_flight = None;
        state.pose = None;
        state.tracking = false;
        if dropped {
            state.errors.push("The headset disconnected before the last change was stored.".into());
        }
        if state.status != status || dropped {
            state.status = status;
            drop(state);
            (self.wake)();
        }
    }

    /// Runs until the connection ends. Returns the status to show.
    fn session(&mut self, link: &mut dyn Port) -> Status {
        let mut result = self.load(link);
        if let Err(LinkError::Refused(why)) = result {
            self.update(|s| s.errors.push(why));
            return Status::HeadsetOff;
        }
        loop {
            if result.is_ok() {
                result = self.talk(link);
            }
            match std::mem::replace(&mut result, Ok(())) {
                Ok(()) => return Status::NoDongle,
                Err(LinkError::Gone) => return if crate::system::audeze_app_running() { Status::OtherApp } else { Status::NoDongle },
                Err(LinkError::Refused(why)) => self.update(|s| s.errors.push(why)),
                Err(LinkError::Silent) => match link.ask(&Request::DongleVersion, REPLY) {
                    Err(LinkError::Gone) => return Status::NoDongle,
                    reply => {
                        if let Ok(Reply::Text(v)) = reply {
                            self.update(|s| s.dongle_version = Some(v));
                        }
                        return Status::HeadsetOff;
                    }
                },
            }
        }
    }

    fn talk(&mut self, link: &mut dyn Port) -> Result<(), LinkError> {
        self.tracking = false;
        let (mut quick, mut slow) = (Instant::now(), Instant::now());
        let mut last_band: Option<Instant> = None;
        loop {
            // Space out band writes while dragging. The newest value replaces the waiting one.
            if let Some(rest) = last_band.and_then(|t| BAND_GAP.checked_sub(t.elapsed()))
                && matches!(self.device.state().queue.first(), Some(Want::Band(..)))
            {
                std::thread::sleep(rest);
            }
            let (want, watched, linked, track) = {
                let mut state = self.device.state();
                if state.quit {
                    drop(state);
                    return self.track(link, false);
                }
                state.follow();
                let want = (!state.queue.is_empty()).then(|| state.queue.remove(0));
                state.in_flight = want;
                (want, state.watched, state.link.is_some(), state.track && state.watched)
            };
            if let Some(want) = want {
                let result = self.apply(link, want);
                if matches!(want, Want::Band(..)) {
                    last_band = Some(Instant::now());
                }
                self.update(|s| s.in_flight = None);
                result?;
                quick = Instant::now();
                continue;
            }
            self.track(link, track)?;
            // The ANC button only shows up by asking, so keep asking while presets follow it.
            if quick.elapsed() > Duration::from_secs(if watched || linked { 2 } else { 15 }) {
                if crate::system::audeze_app_running() {
                    return Err(LinkError::Gone);
                }
                self.poll(link)?;
                self.device.state().follow();
                quick = Instant::now();
            }
            if slow.elapsed() > Duration::from_secs(if watched { 30 } else { 300 }) {
                self.poll_rest(link)?;
                slow = Instant::now();
            }
            if self.tracking {
                if let Some(pose) = link.pose(Duration::from_millis(30))? {
                    self.update(|s| s.pose = Some(pose));
                }
            } else {
                self.wait(Duration::from_millis(if watched { 500 } else if linked { 2000 } else { 5000 }));
            }
        }
    }

    fn track(&mut self, link: &mut dyn Port, on: bool) -> Result<(), LinkError> {
        if self.tracking == on {
            return Ok(());
        }
        let mut sent = link.ask(&Request::HeadTracking(on), REPLY);
        if on && matches!(sent, Err(LinkError::Refused(_))) {
            // It refuses when already on, for example after a crash.
            link.ask(&Request::HeadTracking(false), REPLY)?;
            std::thread::sleep(Duration::from_millis(300));
            sent = link.ask(&Request::HeadTracking(true), REPLY);
        }
        self.tracking = on && sent.is_ok();
        let mut state = self.device.state();
        state.pose = None;
        state.tracking = self.tracking;
        if on && sent.is_err() {
            state.track = false;
        }
        drop(state);
        (self.wake)();
        sent.map(|_| ())
    }

    /// Active slot first, so the graph appears right away.
    fn load(&mut self, link: &mut dyn Port) -> Result<(), LinkError> {
        let active = number(link, Request::ActiveSlot)? as u8;
        let shown = bands(link, active)?;
        self.update(|s| {
            s.active = Some(active);
            s.slots[active as usize] = Some(shown);
        });
        self.poll_rest(link)?;
        self.poll(link)?;
        if let Ok(max) = number(link, Request::SidetoneMax) {
            self.device.state().sidetone_max = max.clamp(1, 31);
        }
        for slot in (0..SLOTS).filter(|s| *s != active) {
            let b = bands(link, slot)?;
            self.device.state().slots[slot as usize] = Some(b);
        }
        self.update(|s| s.status = Status::Ready);
        for request in [Request::HeadsetVersion, Request::DongleVersion] {
            if let Ok(Reply::Text(v)) = read(link, request) {
                self.update(|s| match request {
                    Request::DongleVersion => s.dongle_version = Some(v),
                    _ => s.headset_version = Some(v),
                });
            }
        }
        Ok(())
    }

    /// Things that change from buttons on the headset.
    fn poll(&mut self, link: &mut dyn Port) -> Result<(), LinkError> {
        let anc = number(link, Request::Get(Key::Anc))?;
        let active = number(link, Request::ActiveSlot)? as u8;
        let muted = number(link, Request::MicMuted)? == 0;
        let mut state = self.device.state();
        let before = (state.values.get(&Key::Anc).copied(), state.active, state.mic_muted);
        if before != (Some(anc), Some(active), Some(muted)) {
            state.values.insert(Key::Anc, anc);
            state.active = Some(active);
            state.mic_muted = Some(muted);
            drop(state);
            (self.wake)();
        }
        Ok(())
    }

    fn poll_rest(&mut self, link: &mut dyn Port) -> Result<(), LinkError> {
        for key in Key::ALL {
            // One unsupported setting should not take the rest down.
            match number(link, Request::Get(key)) {
                Ok(v) => drop(self.device.state().values.insert(key, v)),
                Err(LinkError::Refused(_)) => {}
                Err(e) => return Err(e),
            }
        }
        match number(link, Request::Battery) {
            Ok(v) => self.device.state().battery = Some(v as u8),
            Err(LinkError::Gone) => return Err(LinkError::Gone),
            Err(_) => {}
        }
        (self.wake)();
        Ok(())
    }

    fn apply(&mut self, link: &mut dyn Port, want: Want) -> Result<(), LinkError> {
        match want {
            Want::Setting(key, value) => {
                // The official app only writes sidetone when it differs, so do the same.
                if key == Key::Sidetone && number(link, Request::Get(key))? == value {
                    self.device.state().values.insert(key, value);
                    return Ok(());
                }
                // Writing the level switches sidetone on by itself, so put it back after.
                let muted = key == Key::SidetoneLevel && number(link, Request::Get(Key::Sidetone))? == 0;
                let sent = link.ask(&Request::Set(key, value), REPLY);
                if sent == Err(LinkError::Gone) {
                    return Err(LinkError::Gone);
                }
                let now = settle(&value, || number(link, Request::Get(key)))?;
                self.device.state().values.insert(key, now);
                if muted && number(link, Request::Get(Key::Sidetone))? != 0 {
                    link.ask(&Request::Set(Key::Sidetone, 0), REPLY)?;
                    settle(&0, || number(link, Request::Get(Key::Sidetone)))?;
                }
                if now != value {
                    return Err(LinkError::Refused(if key == Key::MicLevel {
                        "The headset only accepts mic volume while the mic is in use.".into()
                    } else {
                        format!("{} did not change on the headset.", key.name())
                    }));
                }
            }
            Want::Active(slot) => {
                let sent = link.ask(&Request::Select(slot), REPLY);
                if sent == Err(LinkError::Gone) {
                    return Err(LinkError::Gone);
                }
                let now = settle(&(slot as u16), || number(link, Request::ActiveSlot))? as u8;
                self.device.state().active = Some(now);
                if now != slot {
                    return Err(LinkError::Refused("The headset did not switch presets.".into()));
                }
            }
            Want::Band(slot, i, band) => self.write_band(link, slot, i, band)?,
        }
        Ok(())
    }

    fn write_band(&mut self, link: &mut dyn Port, slot: u8, i: u8, band: Band) -> Result<(), LinkError> {
        if !USER_SLOTS.contains(&slot) {
            return Err(LinkError::Refused("Built-in presets cannot be changed.".into()));
        }
        if !self.backed_up.contains(&slot) {
            let original = self.device.state().slots[slot as usize];
            let saved = original.ok_or("not loaded".to_string()).and_then(|b| (self.backup)(slot, &b));
            if let Err(why) = saved {
                self.device.state().queue.retain(|w| !matches!(w, Want::Band(s, ..) if *s == slot));
                return Err(LinkError::Refused(format!("Nothing was changed, because the backup failed: {why}")));
            }
            self.backed_up.push(slot);
        }
        let sent = link.ask(&Request::WriteBand(slot, i, band), REPLY);
        if sent == Err(LinkError::Gone) {
            return Err(LinkError::Gone);
        }
        let more = {
            let mut state = self.device.state();
            if let Some(bands) = &mut state.slots[slot as usize] {
                bands[i as usize] = band;
            }
            state.queue.iter().any(|w| matches!(w, Want::Band(s, ..) if *s == slot))
        };
        if more && sent.is_ok() {
            return Ok(());
        }
        // Last edit in this burst, so check the whole slot once.
        let Some(expected) = self.device.state().slots[slot as usize] else { return Ok(()) };
        let stored = settle(&expected, || bands(link, slot))?;
        let mut state = self.device.state();
        state.slots[slot as usize] = Some(stored);
        if expected != stored {
            return Err(LinkError::Refused("The headset stored something different. Showing what it has now.".into()));
        }
        Ok(())
    }
}

/// A pretend headset for `--demo` and tests.
pub struct Sim {
    values: BTreeMap<Key, u16>,
    active: u8,
    slots: Vec<Bands>,
    delay: Duration,
    /// Requests that change something, for tests.
    pub writes: Arc<Mutex<Vec<Request>>>,
    pub silent: bool,
    /// Time before an acknowledged change shows up in reads.
    pub lag: Duration,
    late: Vec<(Instant, Request)>,
    pub lossy: bool,
    tracking: Option<Instant>,
}

impl Default for Sim {
    fn default() -> Self {
        let p = Band::peak;
        let with = |list: &[Band]| {
            let mut bands = crate::eq::flat();
            bands[..list.len()].copy_from_slice(list);
            bands
        };
        let mut slots = vec![
            with(&[p(40., 1., 0.)]),
            with(&[p(40., 1., 0.), p(6500., 3., 3.), p(9500., 3., 3.), p(12000., 3., 2.)]),
            with(&[p(45., 0.8, 6.)]),
            with(&[p(45., 0.8, 6.), p(6500., 2., 2.), p(9500., 3., 2.), p(12000., 3., 2.)]),
        ];
        let shelf = |hz, gain| Band { kind: crate::eq::Kind::LowShelf, hz, q: 0.5, gain };
        let game = [shelf(30., 6.), shelf(90., -10.), p(4000., 3., 4.), p(6000., 3., 3.), p(8000., 6., -5.), p(11000., 2., 2.)];
        slots.push(with(&game));
        let mut steps = game.to_vec();
        steps.insert(2, p(110., 3., 8.));
        slots.push(with(&steps));
        slots.push(crate::eq::starters()[1].bands);
        slots.extend([crate::eq::flat(); 3]);
        let values = [
            (Key::Anc, 1),
            (Key::ChatMix, 10),
            (Key::Sidetone, 1),
            (Key::SidetoneLevel, 9),
            (Key::MicLevel, 15),
            (Key::MicFilter, 1),
            (Key::Prompts, 2),
            (Key::AutoOff, 10),
        ];
        Sim {
            values: values.into(),
            active: 6,
            slots,
            delay: Duration::from_millis(12),
            writes: Default::default(),
            silent: false,
            lag: Duration::from_millis(80),
            late: vec![],
            lossy: false,
            tracking: None,
        }
    }
}

impl Port for Sim {
    fn ask(&mut self, request: &Request, _: Duration) -> Result<Reply, LinkError> {
        std::thread::sleep(self.delay);
        request.report().ok_or_else(|| LinkError::Refused("Value out of range".into()))?;
        if self.silent && *request != Request::DongleVersion {
            return Err(LinkError::Silent);
        }
        if let Request::HeadTracking(on) = request {
            self.tracking = on.then(Instant::now);
        }
        if matches!(request, Request::Set(..) | Request::Select(_) | Request::WriteBand(..) | Request::HeadTracking(_)) {
            self.writes.lock().unwrap().push(*request);
            if !self.lossy {
                self.late.push((Instant::now() + self.lag, *request));
            }
            return Ok(Reply::Done);
        }
        while self.late.first().is_some_and(|(at, _)| *at <= Instant::now()) {
            match self.late.remove(0).1 {
                Request::Set(k, v) => {
                    self.values.insert(k, v);
                    if k == Key::SidetoneLevel {
                        self.values.insert(Key::Sidetone, 1);
                    }
                }
                Request::Select(s) => self.active = s,
                Request::WriteBand(s, i, b) => self.slots[s as usize][i as usize] = b,
                _ => {}
            }
        }
        Ok(match *request {
            Request::Get(k) => Reply::Value(self.values[&k]),
            Request::SidetoneMax => Reply::Value(31),
            Request::MicMuted => Reply::Value(255),
            Request::Battery => Reply::Value(78),
            Request::HeadsetVersion | Request::DongleVersion => Reply::Text("v1.0.5.7".into()),
            Request::ActiveSlot => Reply::Value(self.active as u16),
            Request::ReadSlot(s) => Reply::Bands(Box::new(self.slots[s as usize])),
            Request::Set(..) | Request::Select(_) | Request::WriteBand(..) | Request::HeadTracking(_) => Reply::Done,
        })
    }
    fn pose(&mut self, _: Duration) -> Result<Option<Quat>, LinkError> {
        std::thread::sleep(Duration::from_millis(16));
        Ok(self.tracking.map(|t| {
            let t = t.elapsed().as_secs_f32();
            let wave = |speed: f32, size: f32| (t * speed).sin() * size;
            let turn = Quat::about([0.0, 0.0, 1.0], wave(0.9, -0.7));
            turn.then(Quat::about([1.0, 0.0, 0.0], wave(1.3, 0.25))).then(Quat::about([0.0, 1.0, 0.0], wave(0.7, 0.2)))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rig {
        device: Device,
        writes: Arc<Mutex<Vec<Request>>>,
        backups: Arc<Mutex<Vec<(u8, Bands)>>>,
    }

    fn rig(edit: impl Fn(&mut Sim) + Send + 'static, backup_ok: bool) -> Rig {
        let writes: Arc<Mutex<Vec<Request>>> = Default::default();
        let backups: Arc<Mutex<Vec<(u8, Bands)>>> = Default::default();
        let device = Device(Arc::new((Mutex::new(State::new()), Condvar::new())));
        let (w, b) = (writes.clone(), backups.clone());
        let mut worker = Worker {
            device: device.clone(),
            wake: Arc::new(|| {}),
            backup: Box::new(move |s, bands| {
                b.lock().unwrap().push((s, *bands));
                if backup_ok { Ok(()) } else { Err("disk full".into()) }
            }),
            backed_up: vec![],
            tracking: false,
        };
        let connect: Connect = Box::new(move || {
            let mut sim = Sim { writes: w.clone(), delay: Duration::from_millis(1), ..Default::default() };
            edit(&mut sim);
            Ok(Box::new(sim))
        });
        std::thread::spawn(move || worker.run(connect));
        Rig { device, writes, backups }
    }

    fn until(device: &Device, test: impl Fn(&State) -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !test(&device.state()) {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn settled(s: &State) -> bool {
        s.wanted().next().is_none()
    }

    #[test]
    fn loading_never_writes() {
        let r = rig(|_| {}, true);
        until(&r.device, |s| s.status == Status::Ready && s.dongle_version.is_some());
        let s = r.device.state();
        assert_eq!((s.active(), s.battery, s.setting(Key::Anc)), (Some(6), Some(78), Some(1)));
        assert!((0..SLOTS).all(|i| s.slot(i).is_some()));
        assert!(r.writes.lock().unwrap().is_empty());
    }

    #[test]
    fn a_long_drag_sends_few_writes_and_ends_on_the_last_value() {
        let r = rig(|s| s.delay = Duration::from_millis(5), true);
        until(&r.device, |s| s.status == Status::Ready);
        let original = r.device.state().slot(7).unwrap();
        for i in 0..200 {
            r.device.want([Want::Band(7, 3, Band::peak(300. + i as f32, 1., 4.))]);
            // The UI must show the newest value at once.
            assert_eq!(r.device.state().slot(7).unwrap()[3].hz, 300. + i as f32);
            std::thread::sleep(Duration::from_micros(200));
        }
        until(&r.device, settled);
        assert_eq!(r.device.state().slot(7).unwrap()[3], Band::peak(499., 1., 4.));
        assert!(r.writes.lock().unwrap().len() < 60);
        assert_eq!(*r.backups.lock().unwrap(), vec![(7, original)]);
        assert!(r.device.state().errors.is_empty());
    }

    #[test]
    fn settings_and_presets_are_confirmed() {
        let r = rig(|_| {}, true);
        until(&r.device, |s| s.status == Status::Ready);
        r.device.want([Want::Setting(Key::Anc, 2), Want::Active(2), Want::Setting(Key::Sidetone, 1)]);
        until(&r.device, settled);
        let s = r.device.state();
        assert_eq!((s.setting(Key::Anc), s.active()), (Some(2), Some(2)));
        // Sidetone already matched, so nothing was sent for it.
        assert_eq!(*r.writes.lock().unwrap(), vec![Request::Set(Key::Anc, 2), Request::Select(2)]);
    }

    #[test]
    fn presets_follow_the_anc_mode() {
        let r = rig(|_| {}, true);
        until(&r.device, |s| s.status == Status::Ready);
        let mut link = Link { slots: [Some(2), None, Some(7)], ..Default::default() };
        link.begin(Some(1), Some(6));
        r.device.state().link = Some(link);
        let anc = |v| {
            r.device.want([Want::Setting(Key::Anc, v)]);
            until(&r.device, |s| settled(s) && s.link.as_ref().unwrap().mode == Some(v) && s.link.as_ref().unwrap().active == s.active);
            r.device.state().active()
        };
        assert_eq!(anc(0), Some(2));
        // Picking another preset makes it this mode's choice.
        r.device.want([Want::Active(3)]);
        until(&r.device, |s| settled(s) && s.link.as_ref().unwrap().slots[0] == Some(3));
        assert_eq!(anc(2), Some(7));
        assert_eq!(anc(1), Some(6));
        assert_eq!(anc(0), Some(3));
        assert_eq!(r.device.state().link.as_ref().unwrap().slots, [Some(3), Some(6), Some(7)]);
    }

    #[test]
    fn link_rules() {
        let mut l = Link { slots: [Some(2), None, None], ..Default::default() };
        // ANC was switched on while the app was closed.
        assert_eq!(l.step(0, 6, false), Some(2));
        // The switch failed, so the old preset must not replace the choice.
        assert_eq!((l.step(0, 6, false), l.slots[0]), (None, Some(2)));
        // A mode without a choice takes what is playing.
        assert_eq!((l.step(1, 2, false), l.slots[1]), (None, Some(2)));
        // A preset picked together with the mode wins.
        assert_eq!(l.step(0, 2, true), None);
        assert_eq!((l.step(0, 9, false), l.slots[0]), (None, Some(9)));
        // Damaged settings are ignored.
        l.slots[2] = Some(200);
        assert_eq!((l.step(2, 9, false), l.step(7, 9, false)), (None, None));
    }

    #[test]
    fn tracking_runs_only_while_wanted() {
        let r = rig(|_| {}, true);
        until(&r.device, |s| s.status == Status::Ready);
        assert!(r.device.state().pose.is_none());
        r.device.set_track(true);
        until(&r.device, |s| s.pose.is_some());
        r.device.set_track(false);
        until(&r.device, |s| s.pose.is_none());
        r.device.set_track(true);
        until(&r.device, |s| s.pose.is_some());
        r.device.finish(Duration::from_secs(1));
        let want = [true, false, true, false].map(Request::HeadTracking);
        let end = Instant::now() + Duration::from_secs(2);
        while r.writes.lock().unwrap().len() < 4 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*r.writes.lock().unwrap(), want);
    }

    #[test]
    fn changing_the_level_leaves_sidetone_off() {
        let r = rig(|s| { s.values.insert(Key::Sidetone, 0); }, true);
        until(&r.device, |s| s.status == Status::Ready);
        r.device.want([Want::Setting(Key::SidetoneLevel, 4)]);
        until(&r.device, settled);
        assert_eq!(r.device.state().setting(Key::SidetoneLevel), Some(4));
        assert_eq!(r.writes.lock().unwrap().last(), Some(&Request::Set(Key::Sidetone, 0)));
    }

    #[test]
    fn a_failed_backup_blocks_the_write() {
        let r = rig(|_| {}, false);
        until(&r.device, |s| s.status == Status::Ready);
        r.device.write_slot(8, &crate::eq::starters()[2].bands);
        until(&r.device, settled);
        until(&r.device, |s| !s.errors.is_empty());
        assert!(r.writes.lock().unwrap().is_empty());
        assert_eq!(r.device.state().slot(8), Some(crate::eq::flat()));
    }

    #[test]
    fn lost_writes_are_reported_and_the_real_value_shown() {
        let r = rig(|s| s.lossy = true, true);
        until(&r.device, |s| s.status == Status::Ready);
        r.device.want([Want::Band(9, 0, Band::peak(50., 1., 3.))]);
        until(&r.device, |s| settled(s) && s.errors.len() == 1);
        assert_eq!(r.device.state().slot(9), Some(crate::eq::flat()));
        r.device.want([Want::Setting(Key::MicLevel, 3)]);
        until(&r.device, |s| settled(s) && s.errors.len() == 2);
        assert_eq!(r.device.state().setting(Key::MicLevel), Some(15));
    }

    #[test]
    fn factory_slots_are_never_written() {
        let r = rig(|_| {}, true);
        until(&r.device, |s| s.status == Status::Ready);
        r.device.want([Want::Band(2, 0, Band::peak(50., 1., 3.))]);
        until(&r.device, |s| settled(s) && !s.errors.is_empty());
        assert!(r.writes.lock().unwrap().is_empty() && r.backups.lock().unwrap().is_empty());
    }

    #[test]
    fn a_silent_headset_is_reported_as_off() {
        let r = rig(|s| s.silent = true, true);
        until(&r.device, |s| s.status == Status::HeadsetOff);
        r.device.want([Want::Active(3)]);
        assert!(settled(&r.device.state()));
        assert_eq!(r.device.state().dongle_version.as_deref(), Some("v1.0.5.7"));
    }

    /// Switches tracking on, prints 20 seconds of orientation, and switches it off on the REAL headset:
    /// `cargo test live_head -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_head() {
        let mut link = connect_hid().expect("headset");
        let on = link.ask(&Request::HeadTracking(true), REPLY);
        println!("on: {on:?}");
        let start = Instant::now();
        let mut failed = None;
        while on.is_ok() && failed.is_none() && start.elapsed() < Duration::from_secs(20) {
            match link.pose(Duration::from_millis(100)) {
                Ok(Some(q)) => println!("{:.3} {:?}", start.elapsed().as_secs_f32(), q.0),
                Ok(None) => {}
                Err(e) => failed = Some(e),
            }
        }
        let off = link.ask(&Request::HeadTracking(false), REPLY);
        println!("off: {off:?}");
        // Nothing may arrive once it is off.
        std::thread::sleep(Duration::from_millis(500));
        while let Ok(Some(_)) = link.pose(Duration::from_millis(30)) {}
        let after = link.pose(Duration::from_secs(1));
        println!("after: {after:?}");
        assert!(on.is_ok() && off.is_ok() && failed.is_none() && after == Ok(None));
    }

    /// Changes and restores every setting on the REAL headset. Lower the volume first:
    /// `cargo test live_ -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_round_trip() {
        let wake: Wake = Arc::new(|| {});
        let device = Device::start(None, wake, Box::new(|slot, b| {
            println!("backup of slot {slot}: {}", crate::eq::to_json(b).replace(['\n', ' '], ""));
            Ok(())
        }));
        let end = Instant::now() + Duration::from_secs(12);
        while device.state().status != Status::Ready {
            assert!(Instant::now() < end, "not ready: {:?}", device.state().status);
            std::thread::sleep(Duration::from_millis(20));
        }
        type Snapshot = (Vec<Option<u16>>, Option<u8>, Vec<Option<Bands>>);
        let snapshot = |d: &Device| -> Snapshot {
            let s = d.state();
            (Key::ALL.iter().map(|k| s.setting(*k)).collect(), s.active(), (0..SLOTS).map(|i| s.slot(i)).collect())
        };
        let before = snapshot(&device);
        println!("before: {:?} active {:?}", before.0, before.1);
        let mut failed = vec![];
        let mut run = |name: String, wants: Vec<Want>| {
            let t = Instant::now();
            device.want(wants);
            while device.state().wanted().next().is_some() && t.elapsed() < Duration::from_secs(8) {
                std::thread::sleep(Duration::from_millis(2));
            }
            std::thread::sleep(Duration::from_millis(5));
            let errors = std::mem::take(&mut device.state().errors);
            println!("{} {name} ({} ms) {errors:?}", if errors.is_empty() { "ok  " } else { "FAIL" }, t.elapsed().as_millis());
            if !errors.is_empty() {
                failed.push(name);
            }
        };
        for (i, key) in Key::ALL.into_iter().enumerate() {
            let Some(old) = before.0[i] else { continue };
            let new = match key {
                Key::Anc | Key::MicFilter => (old + 1) % 3,
                Key::Sidetone => 1 - old,
                Key::AutoOff => if old == 15 { 30 } else { 15 },
                _ => if old > 3 { old - 1 } else { old + 1 },
            };
            run(format!("{key:?} {old} -> {new}"), vec![Want::Setting(key, new)]);
            run(format!("{key:?} back to {old}"), vec![Want::Setting(key, old)]);
        }
        let first = before.1.unwrap();
        for slot in [0, 1, 9] {
            run(format!("preset {slot}"), vec![Want::Active(slot)]);
        }
        let original = before.2[9].unwrap();
        for i in 0..30 {
            device.want([Want::Band(9, 3, Band::peak(250. + 5. * i as f32, 1.2, -0.1 * i as f32))]);
            std::thread::sleep(Duration::from_millis(16));
        }
        run("EQ 4 drag".into(), vec![]);
        println!("     ended on {:?}", device.state().slot(9).unwrap()[3]);
        run("EQ 4 restore".into(), (0..BANDS).map(|i| Want::Band(9, i as u8, original[i])).collect());
        run(format!("preset back to {first}"), vec![Want::Active(first)]);
        device.finish(Duration::from_secs(2));
        // Compare with a fresh read, since one setting can change another.
        std::thread::sleep(Duration::from_millis(500));
        let again = Device::start(None, Arc::new(|| {}), Box::new(|_, _| Err("read only".into())));
        let end = Instant::now() + Duration::from_secs(12);
        while again.state().status != Status::Ready && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(snapshot(&again), before);
        println!("a fresh read matches the start");
        // Refused by the headset unless the mic is in use.
        failed.retain(|f| !f.starts_with("MicLevel"));
        assert!(failed.is_empty(), "{failed:?}");
    }
}

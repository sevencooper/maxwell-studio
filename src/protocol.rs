//! Packets for the Maxwell 2 ANC. Everything sent to the headset is built by `Request::packet`,
//! so commands outside this list cannot be sent. See docs/protocol.md.
use crate::eq::{Band, Bands, Kind, BANDS};
use crate::head::Quat;

pub const VID: u16 = 0x3329;
pub const DONGLE: u16 = 0x4BA9;
pub const REPORT: usize = 62;
pub const USER_SLOTS: std::ops::Range<u8> = 6..10;
pub const SLOTS: u8 = 10;
pub const AUTO_OFF_MINUTES: [u16; 11] = [5, 10, 15, 30, 45, 60, 90, 120, 240, 360, 0];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Anc {
    On,
    Transparency,
    Off,
}

impl Anc {
    pub const ALL: [Anc; 3] = [Anc::On, Anc::Transparency, Anc::Off];
    fn from_code(v: u8) -> Option<Self> {
        Self::ALL.get(v as usize).copied()
    }
}

/// One adjustable setting. `Key` identifies it, `value` is the raw number on the wire.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Key {
    Anc,
    ChatMix,
    Sidetone,
    SidetoneLevel,
    MicLevel,
    MicFilter,
    Prompts,
    /// Minutes, 0 is never.
    AutoOff,
}

impl Key {
    pub const ALL: [Key; 8] = [
        Key::Anc,
        Key::ChatMix,
        Key::Sidetone,
        Key::SidetoneLevel,
        Key::MicLevel,
        Key::MicFilter,
        Key::Prompts,
        Key::AutoOff,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Key::Anc => "Noise cancelling",
            Key::ChatMix => "Game and chat balance",
            Key::Sidetone => "Sidetone",
            Key::SidetoneLevel => "Sidetone level",
            Key::MicLevel => "Mic volume",
            Key::MicFilter => "Mic noise filter",
            Key::Prompts => "Announcement volume",
            Key::AutoOff => "Auto power off",
        }
    }
    fn accepts(self, v: u16) -> bool {
        match self {
            Key::Anc | Key::MicFilter => v <= 2,
            Key::Sidetone => v <= 1,
            Key::ChatMix => v <= 20,
            Key::SidetoneLevel => v <= 31,
            Key::MicLevel | Key::Prompts => v <= 15,
            Key::AutoOff => AUTO_OFF_MINUTES.contains(&v),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Request {
    Get(Key),
    Set(Key, u16),
    SidetoneMax,
    MicMuted,
    Battery,
    HeadsetVersion,
    DongleVersion,
    ActiveSlot,
    Select(u8),
    ReadSlot(u8),
    WriteBand(u8, u8, Band),
    /// Stream head orientation. Read it with `pose`.
    HeadTracking(bool),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Reply {
    Value(u16),
    Bands(Box<Bands>),
    Text(String),
    Done,
}

impl Request {
    /// RACE command, payload.
    fn body(&self) -> Option<(u16, Vec<u8>)> {
        use Key::*;
        Some(match *self {
            Request::Get(Anc) => (0x2E30, vec![0x02]),
            Request::Get(ChatMix) => (0x2C83, vec![0x0B, 0]),
            Request::Get(Sidetone) => (0x2C83, vec![0x07, 0]),
            Request::Get(AutoOff) => (0x2C83, vec![0x01, 0]),
            Request::Get(k) => (0x0901, vec![enum_key(k)?, 0]),
            Request::Set(k, v) if !k.accepts(v) => return None,
            Request::Set(Anc, v) => (0x2E30, vec![0x01, v as u8]),
            Request::Set(ChatMix, v) => (0x2C82, vec![0x0B, 0, v as u8]),
            Request::Set(Sidetone, v) => (0x2C82, vec![0x07, 0, v as u8]),
            Request::Set(AutoOff, v) => {
                let [lo, hi] = (v * 60).to_le_bytes();
                let on = (v != 0) as u8;
                (0x2C82, vec![0x01, 0, on, 0, lo, hi, on, 0, lo, hi])
            }
            Request::Set(k, v) => (0x0900, vec![enum_key(k)?, 0, v as u8]),
            Request::HeadTracking(on) => (0x0900, vec![0x2E, 0, if on { 0x80 } else { 0 }]),
            Request::SidetoneMax => (0x0901, vec![0x2D, 0]),
            Request::MicMuted => (0x0901, vec![0x22, 0]),
            Request::Battery => (0x0CD6, vec![0]),
            Request::HeadsetVersion | Request::DongleVersion => (0x1C07, vec![0]),
            Request::ActiveSlot => (0x2E30, vec![0x0D]),
            Request::Select(slot) if slot < SLOTS => (0x2E30, vec![0x0C, slot]),
            // Keep the count at ten. The firmware does not check it and has room for exactly ten.
            Request::ReadSlot(slot) if slot < SLOTS => (0x2E30, vec![0x32, slot, BANDS as u8]),
            Request::WriteBand(slot, i, b) if USER_SLOTS.contains(&slot) && (i as usize) < BANDS && b.valid() => {
                let mut data = vec![0x0B, slot, i, b.kind.code()];
                for v in [b.hz, b.gain, b.q] {
                    data.extend(v.to_le_bytes());
                }
                (0x2E30, data)
            }
            _ => return None,
        })
    }

    /// The full HID output report. None if a value is out of range.
    pub fn report(&self) -> Option<[u8; REPORT]> {
        let (cmd, data) = self.body()?;
        let mut out = [0u8; REPORT];
        out[0] = 6;
        out[1] = 6 + data.len() as u8;
        out[2] = self.route();
        out[3..5].copy_from_slice(&[5, 0x5A]);
        out[5..7].copy_from_slice(&(2 + data.len() as u16).to_le_bytes());
        out[7..9].copy_from_slice(&cmd.to_le_bytes());
        out[9..9 + data.len()].copy_from_slice(&data);
        Some(out)
    }

    pub fn route(&self) -> u8 {
        if *self == Request::DongleVersion { 0 } else { 0x80 }
    }

    /// Interpret one packet. None means it belongs to something else and should be skipped.
    pub fn parse(&self, p: &[u8]) -> Option<Result<Reply, String>> {
        let (cmd, sent) = self.body()?;
        if p.len() < 7 || p[0] != 5 || p[4..6] != cmd.to_le_bytes() {
            return None;
        }
        // Battery and version arrive in a later notification.
        let late = matches!(self, Request::Battery | Request::HeadsetVersion | Request::DongleVersion);
        if p[1] != if late { 0x5D } else { 0x5B } {
            return None;
        }
        let d = &p[6..];
        let at = |i: usize| d.get(i).copied();
        let status = match cmd {
            0x0900 | 0x0901 => (d.first() == Some(&sent[0])).then(|| at(2))?,
            0x2C82 | 0x2C83 => (at(1) == Some(sent[0])).then(|| at(0))?,
            0x2E30 => {
                if d[0] != sent[0] {
                    return None;
                }
                match self {
                    Request::ReadSlot(_) => Some(0),
                    // Second byte is a status, and the last one a result for writes.
                    Request::Get(_) | Request::ActiveSlot => at(1),
                    _ => at(1).zip(at(2)).map(|(a, b)| a | b),
                }
            }
            _ => at(0),
        };
        Some(match status {
            None => Err("Reply was cut short".into()),
            Some(0) => self.value(d).ok_or_else(|| "Unexpected reply".into()),
            Some(code) => Err(format!("The headset refused the command (code {code})")),
        })
    }

    fn value(&self, d: &[u8]) -> Option<Reply> {
        let byte = |i: usize| d.get(i).map(|v| Reply::Value(*v as u16));
        match *self {
            Request::Set(..) | Request::Select(_) | Request::WriteBand(..) | Request::HeadTracking(_) => Some(Reply::Done),
            Request::Get(Key::AutoOff) => {
                let secs = u16::from_le_bytes([*d.get(5)?, *d.get(6)?]);
                Some(Reply::Value(if *d.get(3)? == 0 { 0 } else { secs / 60 }))
            }
            Request::Get(Key::MicLevel) => byte(6),
            Request::Get(Key::Anc) => {
                Anc::from_code(*d.get(2)?)?;
                byte(2)
            }
            Request::ActiveSlot => (*d.get(2)? < SLOTS).then(|| byte(2))?,
            Request::Get(_) | Request::SidetoneMax | Request::MicMuted => byte(3),
            Request::Battery => (*d.get(2)? <= 100).then(|| byte(2))?,
            Request::HeadsetVersion | Request::DongleVersion => {
                let text = d.get(3..3 + *d.get(2)? as usize)?;
                Some(Reply::Text(String::from_utf8_lossy(text).into_owned()))
            }
            Request::ReadSlot(_) => parse_bands(&d[1..]).map(|b| Reply::Bands(Box::new(b))),
        }
    }
}

/// Head orientation from input report 10: w, x, y, z.
pub fn pose(report: &[u8]) -> Option<Quat> {
    if report.len() < 17 || report[0] != 10 {
        return None;
    }
    Quat::checked(std::array::from_fn(|i| f32::from_le_bytes(report[1 + i * 4..5 + i * 4].try_into().unwrap())))
}

fn enum_key(k: Key) -> Option<u8> {
    Some(match k {
        Key::Prompts => 0x20,
        Key::MicFilter => 0x24,
        Key::SidetoneLevel => 0x2C,
        Key::MicLevel => 0x35,
        _ => return None,
    })
}

fn parse_bands(d: &[u8]) -> Option<Bands> {
    if d.len() != BANDS * 14 {
        return None;
    }
    let mut out: [Option<Band>; BANDS] = [None; BANDS];
    for r in d.chunks_exact(14) {
        let f = |i: usize| f32::from_le_bytes(r[i..i + 4].try_into().unwrap());
        let band = Band { kind: Kind::from_code(r[1])?, hz: f(2), q: f(6), gain: f(10) };
        if ![band.hz, band.q, band.gain].iter().all(|v| v.is_finite()) {
            return None;
        }
        *out.get_mut(r[0] as usize)? = Some(band);
    }
    let all: Option<Vec<Band>> = out.into_iter().collect();
    all?.try_into().ok()
}

/// Joins 59-byte HID chunks back into complete packets.
#[derive(Default)]
pub struct Stream(Vec<u8>);

impl Stream {
    pub fn feed(&mut self, report: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        let bad = || "Malformed HID report".to_string();
        let n = *report.get(1).ok_or_else(bad)? as usize;
        if report[0] != 7 || n > 59 || report.len() < n + 3 {
            return Err(bad());
        }
        self.0.extend(&report[3..3 + n]);
        let mut out = vec![];
        while self.0.len() >= 4 {
            let len = 4 + u16::from_le_bytes([self.0[2], self.0[3]]) as usize;
            if self.0[0] != 5 || !(6..=1024).contains(&len) {
                self.0.clear();
                return Err(bad());
            }
            if self.0.len() < len {
                break;
            }
            out.push(self.0.drain(..len).collect());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }
    fn sends(r: Request, want: &str) {
        let want = hex(want);
        let got = r.report().unwrap();
        assert_eq!(got[..want.len()], want[..], "{r:?}");
        assert!(got[want.len()..].iter().all(|b| *b == 0));
    }
    fn reads(r: Request, packet: &str) -> Reply {
        r.parse(&hex(packet)).expect("matched").expect("ok")
    }

    #[test]
    fn requests_match_the_official_app() {
        // Captured with USBPcap from Audeze.exe.
        let band = Band::peak(1000., f32::from_le_bytes([0xe1, 0x7a, 0xb4, 0x3f]), -3.);
        sends(Request::WriteBand(6, 5, band), "06 16 80 05 5a 12 00 30 2e 0b 06 05 06 00 00 7a 44 00 00 40 c0 e1 7a b4 3f");
        // Constants disassembled from Audeze.exe 1.2.48.
        sends(Request::Set(Key::Anc, 2), "06 08 80 05 5a 04 00 30 2e 01 02");
        sends(Request::Get(Key::Anc), "06 07 80 05 5a 03 00 30 2e 02");
        sends(Request::Set(Key::ChatMix, 10), "06 09 80 05 5a 05 00 82 2c 0b 00 0a");
        sends(Request::Set(Key::Sidetone, 1), "06 09 80 05 5a 05 00 82 2c 07 00 01");
        sends(Request::Set(Key::SidetoneLevel, 9), "06 09 80 05 5a 05 00 00 09 2c 00 09");
        sends(Request::Set(Key::MicFilter, 1), "06 09 80 05 5a 05 00 00 09 24 00 01");
        sends(Request::Set(Key::MicLevel, 15), "06 09 80 05 5a 05 00 00 09 35 00 0f");
        sends(Request::Set(Key::Prompts, 2), "06 09 80 05 5a 05 00 00 09 20 00 02");
        sends(Request::Set(Key::AutoOff, 10), "06 10 80 05 5a 0c 00 82 2c 01 00 01 00 58 02 01 00 58 02");
        sends(Request::Set(Key::AutoOff, 0), "06 10 80 05 5a 0c 00 82 2c 01 00 00 00 00 00 00 00 00 00");
        sends(Request::Get(Key::MicLevel), "06 08 80 05 5a 04 00 01 09 35 00");
        sends(Request::DongleVersion, "06 07 00 05 5a 03 00 07 1c 00");
        sends(Request::Select(2), "06 08 80 05 5a 04 00 30 2e 0c 02");
        sends(Request::HeadTracking(true), "06 09 80 05 5a 05 00 00 09 2e 00 80");
        sends(Request::HeadTracking(false), "06 09 80 05 5a 05 00 00 09 2e 00 00");
        sends(Request::ReadSlot(9), "06 09 80 05 5a 05 00 30 2e 32 09 0a");
    }

    #[test]
    fn replies_recorded_from_the_headset() {
        let v = Reply::Value;
        assert_eq!(reads(Request::Get(Key::Prompts), "05 5b 06 00 01 09 20 00 00 02"), v(2));
        assert_eq!(reads(Request::Get(Key::MicFilter), "05 5b 06 00 01 09 24 00 00 01"), v(1));
        assert_eq!(reads(Request::Get(Key::SidetoneLevel), "05 5b 06 00 01 09 2c 00 00 09"), v(9));
        assert_eq!(reads(Request::SidetoneMax, "05 5b 06 00 01 09 2d 00 00 1f"), v(31));
        assert_eq!(reads(Request::MicMuted, "05 5b 06 00 01 09 22 00 00 ff"), v(255));
        assert_eq!(reads(Request::Get(Key::MicLevel), "05 5b 09 00 01 09 35 00 00 ff ff ff 0f"), v(15));
        assert_eq!(reads(Request::Get(Key::AutoOff), "05 5b 0d 00 83 2c 00 01 00 01 00 58 02 01 00 58 02"), v(10));
        assert_eq!(reads(Request::Get(Key::Sidetone), "05 5b 06 00 83 2c 00 07 00 00"), v(0));
        assert_eq!(reads(Request::Get(Key::ChatMix), "05 5b 06 00 83 2c 00 0b 00 0a"), v(10));
        assert_eq!(reads(Request::Get(Key::Anc), "05 5b 05 00 30 2e 02 00 01"), v(1));
        assert_eq!(reads(Request::Battery, "05 5d 05 00 d6 0c 00 00 1a"), v(26));
        let version = "05 5d 0d 00 07 1c 00 00 08 76 31 2e 30 2e 35 2e 37";
        assert_eq!(reads(Request::HeadsetVersion, version), Reply::Text("v1.0.5.7".into()));
        assert_eq!(reads(Request::WriteBand(6, 0, crate::eq::flat()[0]), "05 5b 05 00 30 2e 0b 00 00"), Reply::Done);
    }

    #[test]
    fn head_orientation() {
        let p = hex("0a 00 00 00 00 00 00 80 3f 00 00 00 00 00 00 00 00");
        assert_eq!(pose(&p), Some(Quat([0.0, 1.0, 0.0, 0.0])));
        assert_eq!(pose(&p[..16]), None);
        let mut other = p.clone();
        other[0] = 7;
        assert_eq!(pose(&other), None);
        assert_eq!(pose(&[10; 17]), None);
    }

    #[test]
    fn unrelated_and_failed_replies() {
        let get = Request::Get(Key::Prompts);
        assert_eq!(get.parse(&hex("05 5b 06 00 01 09 24 00 00 02")), None);
        assert_eq!(get.parse(&hex("05 5b 05 00 30 2e 02 00 01")), None);
        assert!(get.parse(&hex("05 5b 06 00 01 09 20 00 01 02")).unwrap().is_err());
        assert!(get.parse(&hex("05 5b 04 00 01 09 20 00")).unwrap().is_err());
        assert_eq!(Request::Battery.parse(&hex("05 5b 03 00 d6 0c 00")), None);
        assert!(Request::Select(3).parse(&hex("05 5b 05 00 30 2e 0c 00 01")).unwrap().is_err());
    }

    #[test]
    fn out_of_range_requests_cannot_be_built() {
        let good = Band::peak(1000., 1., 0.);
        for slot in (0..6).chain(10..=255) {
            assert!(Request::WriteBand(slot, 0, good).report().is_none());
        }
        assert!(Request::WriteBand(6, 10, good).report().is_none());
        assert!(Request::WriteBand(6, 0, Band::peak(1000., 1., 12.1)).report().is_none());
        assert!(Request::Select(10).report().is_none());
        assert!(Request::ReadSlot(10).report().is_none());
        for (k, v) in [(Key::Anc, 3), (Key::ChatMix, 21), (Key::SidetoneLevel, 32), (Key::Prompts, 16), (Key::AutoOff, 7)] {
            assert!(Request::Set(k, v).report().is_none());
        }
    }

    #[test]
    fn chunks_are_joined() {
        let mut packet = vec![5, 0x5B, 143, 0, 0x30, 0x2E, 0x32];
        for (i, b) in crate::eq::flat().iter().enumerate() {
            packet.extend([i as u8, b.kind.code()]);
            for v in [b.hz, b.q, b.gain] {
                packet.extend(v.to_le_bytes());
            }
        }
        let mut stream = Stream::default();
        let mut got = vec![];
        for chunk in packet.chunks(59) {
            let mut r = vec![7, chunk.len() as u8, 0x80];
            r.extend(chunk);
            r.resize(62, 0xAA);
            got.extend(stream.feed(&r).unwrap());
        }
        assert_eq!(got, vec![packet.clone()]);
        assert_eq!(reads_bands(&got[0]), crate::eq::flat());
        assert!(stream.feed(&[7, 60, 0]).is_err());
        assert!(stream.feed(&[7, 4, 0, 9, 9, 9, 9]).is_err());
    }
    fn reads_bands(p: &[u8]) -> Bands {
        match Request::ReadSlot(6).parse(p).unwrap().unwrap() {
            Reply::Bands(b) => *b,
            other => panic!("{other:?}"),
        }
    }
}

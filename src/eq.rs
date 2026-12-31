//! EQ bands, the response model behind the graph, and profile import/export.
use serde::{Deserialize, Serialize};

pub const BANDS: usize = 10;
pub const MIN_HZ: f32 = 20.0;
pub const MAX_HZ: f32 = 20_000.0;
pub const MAX_GAIN: f32 = 12.0;
pub const MIN_Q: f32 = 0.1;
pub const MAX_Q: f32 = 10.0;
const RATE: f64 = 48_000.0;
pub const DEFAULT_HZ: [f32; BANDS] = [32., 64., 125., 250., 500., 1000., 2000., 4000., 8000., 16000.];

/// Filter codes used by the headset. Shelf names were deduced from the built-in presets and
/// confirmed by ear, not measured.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Kind {
    Unused,
    LowShelf,
    HighShelf,
    Peak,
}

impl Kind {
    pub fn code(self) -> u8 {
        match self {
            Kind::Unused => 1,
            Kind::LowShelf => 4,
            Kind::HighShelf => 5,
            Kind::Peak => 6,
        }
    }
    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => Kind::Unused,
            4 => Kind::LowShelf,
            5 => Kind::HighShelf,
            6 => Kind::Peak,
            _ => return None,
        })
    }
    pub fn label(self) -> &'static str {
        match self {
            Kind::Unused => "Off",
            Kind::LowShelf => "Low shelf",
            Kind::HighShelf => "High shelf",
            Kind::Peak => "Peak",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Band {
    pub kind: Kind,
    pub hz: f32,
    pub q: f32,
    pub gain: f32,
}

pub type Bands = [Band; BANDS];

impl Band {
    pub const fn peak(hz: f32, q: f32, gain: f32) -> Self {
        Band { kind: Kind::Peak, hz, q, gain }
    }
    /// True if the band changes the sound.
    pub fn audible(&self) -> bool {
        self.kind != Kind::Unused && self.gain.abs() >= 0.05
    }
    pub fn clamped(mut self) -> Self {
        let fix = |v: f32, lo: f32, hi: f32, or: f32| if v.is_finite() { v.clamp(lo, hi) } else { or };
        self.hz = fix(self.hz, MIN_HZ, MAX_HZ, 1000.0);
        self.q = fix(self.q, MIN_Q, MAX_Q, 1.0);
        self.gain = fix(self.gain, -MAX_GAIN, MAX_GAIN, 0.0);
        self
    }
    pub fn valid(&self) -> bool {
        *self == self.clamped()
    }

    /// Magnitude in dB of an ideal digital filter at 48 kHz (RBJ cookbook).
    pub fn response(&self, hz: f32) -> f32 {
        if !self.audible() {
            return 0.0;
        }
        self.coefficients().db(hz)
    }

    pub fn coefficients(&self) -> Biquad {
        let w = 2.0 * std::f64::consts::PI * self.hz as f64 / RATE;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * self.q.max(0.05) as f64);
        let a = 10f64.powf(self.gain as f64 / 40.0);
        let (b, d) = match self.kind {
            Kind::Unused => ([1., 0., 0.], [1., 0., 0.]),
            Kind::Peak => (
                [1. + alpha * a, -2. * cos, 1. - alpha * a],
                [1. + alpha / a, -2. * cos, 1. - alpha / a],
            ),
            Kind::LowShelf | Kind::HighShelf => {
                let s = if self.kind == Kind::LowShelf { 1. } else { -1. };
                let r = 2. * a.sqrt() * alpha;
                let (p, m) = (a + 1., a - 1.);
                (
                    [a * (p - s * m * cos + r), s * 2. * a * (m - s * p * cos), a * (p - s * m * cos - r)],
                    [p + s * m * cos + r, -s * 2. * (m + s * p * cos), p + s * m * cos - r],
                )
            }
        };
        Biquad { b, a: d }
    }
}

#[derive(Clone, Copy)]
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 3],
}

impl Biquad {
    pub fn db(&self, hz: f32) -> f32 {
        let w = 2.0 * std::f64::consts::PI * hz as f64 / RATE;
        let (c1, c2) = (w.cos(), (2. * w).cos());
        let power = |k: &[f64; 3]| {
            k[0] * k[0] + k[1] * k[1] + k[2] * k[2] + 2. * (k[0] * k[1] + k[1] * k[2]) * c1 + 2. * k[0] * k[2] * c2
        };
        (10.0 * (power(&self.b).max(1e-18) / power(&self.a).max(1e-18)).log10()) as f32
    }
}

pub fn flat() -> Bands {
    std::array::from_fn(|i| Band::peak(DEFAULT_HZ[i], if i == 0 || i == 9 { 1.0 } else { 1.41 }, 0.0))
}

#[cfg(test)]
pub fn total(bands: &Bands, hz: f32) -> f32 {
    bands.iter().map(|b| b.response(hz)).sum()
}

/// `n` log-spaced frequencies across the audible range.
pub fn sweep(n: usize) -> impl Iterator<Item = f32> {
    (0..n).map(move |i| MIN_HZ * (MAX_HZ / MIN_HZ).powf(i as f32 / (n - 1) as f32))
}

pub fn curve(bands: &Bands, n: usize) -> Vec<f32> {
    let active: Vec<Biquad> = bands.iter().filter(|b| b.audible()).map(Band::coefficients).collect();
    sweep(n).map(|hz| active.iter().map(|c| c.db(hz)).sum()).collect()
}

/// Highest point of the modeled curve, never below 0.
pub fn peak(bands: &Bands) -> f32 {
    curve(bands, 240).into_iter().fold(0.0, f32::max)
}

pub struct Starter {
    pub name: &'static str,
    pub about: &'static str,
    pub bands: Bands,
}

/// Starting points. Only the first is neutral, the rest are labeled as approximate.
pub fn starters() -> Vec<Starter> {
    let build = |list: &[(usize, Band)]| {
        let mut bands = flat();
        for (i, b) in list {
            bands[*i] = *b;
        }
        bands
    };
    let p = Band::peak;
    let low = |hz, q, gain| Band { kind: Kind::LowShelf, hz, q, gain };
    vec![
        Starter { name: "Flat", about: "All ten bands at 0 dB", bands: flat() },
        Starter {
            name: "Match Maxwell 2, ANC on",
            about: "Closer to the regular model on its 5.9.1 firmware: more deep bass, softer upper mids. Fitted to GadgetryTech's measurements",
            bands: build(&[
                (0, low(66., 0.9, 5.1)),
                (2, p(127., 0.93, -1.9)),
                (6, p(1640., 2.19, 3.9)),
                (7, p(3520., 0.78, -5.5)),
                (8, p(5260., 3.0, 3.4)),
                (9, p(7560., 3.0, 1.2)),
            ]),
        },
        Starter {
            name: "Match Maxwell 2, ANC off",
            about: "The same idea for listening with ANC off, which measures differently",
            bands: build(&[
                (0, low(67., 0.9, 5.8)),
                (2, p(160., 1.42, -1.4)),
                (6, p(1550., 2.95, 2.2)),
                (7, p(4100., 0.59, -1.9)),
                (8, p(5480., 3.0, 2.4)),
                (9, p(7410., 1.53, 1.3)),
            ]),
        },
        Starter {
            name: "Warmth, ANC on",
            about: "Modest bass lift with softer treble. Chosen by ear, not measured",
            bands: build(&[(0, p(36., 0.75, 1.5)), (7, p(5200., 1.6, -1.5)), (8, p(9200., 1.1, -1.0))]),
        },
        Starter {
            name: "Warmth, ANC off",
            about: "A lighter version for listening without ANC",
            bands: build(&[(0, p(36., 0.75, 1.0)), (7, p(5200., 1.6, -1.0)), (8, p(9200., 1.1, -1.0))]),
        },
    ]
}

pub struct Imported {
    pub bands: Bands,
    pub notes: Vec<String>,
}

/// The profile file layout.
#[derive(Serialize, Deserialize)]
struct FileBand {
    band: usize,
    filter_type: u8,
    hz: f32,
    q: f32,
    gain_db: f32,
}

#[derive(Serialize, Deserialize)]
struct FileProfile {
    pid: String,
    bands: Vec<FileBand>,
}

pub fn to_json(bands: &Bands) -> String {
    let rows = bands.iter().enumerate();
    let bands = rows
        .map(|(band, b)| FileBand { band, filter_type: b.kind.code(), hz: b.hz, q: b.q, gain_db: b.gain })
        .collect();
    serde_json::to_string_pretty(&FileProfile { pid: "0x4ba9".into(), bands }).expect("plain data")
}

pub fn from_json(text: &str) -> Result<Imported, String> {
    let file: FileProfile = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| "This JSON file is not a Maxwell EQ profile".to_string())?;
    if file.pid != "0x4ba9" || file.bands.len() != BANDS {
        return Err("Expected a Maxwell 2 ANC profile with ten bands".into());
    }
    let mut bands = flat();
    for (i, row) in file.bands.iter().enumerate() {
        let kind = Kind::from_code(row.filter_type).ok_or(format!("Band {} uses an unknown filter", i + 1))?;
        let band = Band { kind, hz: row.hz, q: row.q, gain: row.gain_db };
        if row.band != i || !band.valid() {
            return Err(format!("Band {} is out of range", i + 1));
        }
        bands[i] = band;
    }
    Ok(Imported { bands, notes: vec![] })
}

pub fn to_apo(bands: &Bands) -> String {
    let mut out = format!("Preamp: {:.1} dB\n", -peak(bands));
    for (i, b) in bands.iter().filter(|b| b.audible()).enumerate() {
        let kind = match b.kind {
            Kind::LowShelf => "LSC",
            Kind::HighShelf => "HSC",
            _ => "PK",
        };
        out += &format!("Filter {}: ON {kind} Fc {:.0} Hz Gain {:.1} dB Q {:.2}\n", i + 1, b.hz, b.gain, b.q);
    }
    out
}

/// Equalizer APO / AutoEQ "ParametricEQ.txt".
pub fn from_apo(text: &str) -> Result<Imported, String> {
    let mut found: Vec<Band> = vec![];
    let mut notes = vec![];
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").replace(':', " ").replace(',', ".");
        let words: Vec<String> = line.split_whitespace().map(str::to_ascii_lowercase).collect();
        let after = |key: &str| {
            let at = words.iter().position(|w| w == key)?;
            words.get(at + 1)?.trim_end_matches("db").trim_end_matches("hz").parse::<f32>().ok().filter(|v| v.is_finite())
        };
        match words.first().map(String::as_str) {
            Some("preamp") => {
                let db = words.get(1).and_then(|w| w.trim_end_matches("db").parse::<f32>().ok()).unwrap_or(0.0);
                if db < -0.05 {
                    notes.push(format!("The file asks for {db:.1} dB of preamp. Lower your volume by about that much."));
                }
            }
            Some("filter") if words.iter().any(|w| w == "on") => {
                let kind = if words.iter().any(|w| w == "pk" || w == "peq") {
                    Kind::Peak
                } else if words.iter().any(|w| ["lsc", "ls", "lsq"].contains(&w.as_str())) {
                    Kind::LowShelf
                } else if words.iter().any(|w| ["hsc", "hs", "hsq"].contains(&w.as_str())) {
                    Kind::HighShelf
                } else {
                    return Err(format!("Line {}: only peak and shelf filters are supported", n + 1));
                };
                let (Some(hz), Some(gain)) = (after("fc"), after("gain")) else {
                    return Err(format!("Line {}: missing frequency or gain", n + 1));
                };
                let q = after("q").unwrap_or(0.71);
                let band = Band { kind, hz, q, gain };
                if !band.valid() {
                    notes.push(format!("Filter at {hz:.0} Hz was limited to the headset's range."));
                }
                found.push(band.clamped());
            }
            _ => {}
        }
    }
    if found.is_empty() {
        return Err("No filters found in this file".into());
    }
    if found.len() > BANDS {
        return Err(format!("This file has {} filters. The headset has ten bands.", found.len()));
    }
    found.sort_by(|a, b| a.hz.total_cmp(&b.hz));
    let mut bands = flat();
    bands[..found.len()].copy_from_slice(&found);
    Ok(Imported { bands, notes })
}

pub fn import(text: &str) -> Result<Imported, String> {
    if text.trim_start_matches('\u{feff}').trim_start().starts_with('{') {
        from_json(text)
    } else {
        from_apo(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MATCH: [(f32, f32, f32); 7] = [(50., 4.7, 5.2), (125., -1.9, -1.1), (250., -0.9, -0.6), (1000., -0.3, -0.2), (3150., -4.5, -1.1), (6300., -0.9, 0.9), (8000., -0.2, 0.4)];

    fn near(a: f32, b: f32, tol: f32) {
        assert!((a - b).abs() < tol, "{a} vs {b}");
    }

    #[test]
    fn filter_shapes() {
        let p = Band::peak(1000., 1.41, 6.);
        near(p.response(1000.), 6., 0.01);
        near(p.response(20.), 0., 0.05);
        let low = Band { kind: Kind::LowShelf, hz: 200., q: 0.7, gain: -8. };
        near(low.response(20.), -8., 0.1);
        near(low.response(200.), -4., 0.1);
        near(low.response(15000.), 0., 0.05);
        let high = Band { kind: Kind::HighShelf, hz: 3000., q: 0.7, gain: 5. };
        near(high.response(20000.), 5., 0.1);
        near(high.response(30.), 0., 0.05);
    }

    #[test]
    fn curve_equals_sum() {
        let bands = starters()[1].bands;
        for (hz, db) in sweep(50).zip(curve(&bands, 50)) {
            near(db, total(&bands, hz), 1e-3);
        }
    }

    #[test]
    fn match_profiles_follow_the_measurements() {
        // Regular model minus ANC model, 1/3-octave smoothed. Deep bass is capped at 6 dB.
        let (on, off) = (starters()[1].bands, starters()[2].bands);
        for (hz, a, b) in MATCH {
            near(total(&on, hz), a, 0.8);
            near(total(&off, hz), b, 0.8);
        }
        assert!(peak(&on) < 6.1 && peak(&off) < 6.1);
    }

    #[test]
    fn json_round_trip_and_python_files() {
        let bands = starters()[3].bands;
        assert_eq!(from_json(&to_json(&bands)).unwrap().bands, bands);
        let py = include_str!("../testdata/warmth-anc-on.json");
        assert_eq!(from_json(py).unwrap().bands, bands);
        assert!(from_json("{}").is_err());
    }

    #[test]
    fn apo_import() {
        let text = "Preamp: -6.2 dB\nFilter 1: ON PK Fc 3000 Hz Gain -4.5 dB Q 2.00\nFilter 2: ON PK Fc 105 Hz Gain 5.0 dB Q 0.70\nFilter 3: OFF PK Fc 1 Hz Gain 0 dB Q 1";
        let got = from_apo(text).unwrap();
        assert_eq!(got.bands[0], Band::peak(105., 0.7, 5.));
        assert_eq!(got.bands[1], Band::peak(3000., 2., -4.5));
        assert_eq!(got.bands[2].gain, 0.);
        assert_eq!(got.notes.len(), 1);
        let shelf = "Filter 1: ON LSC Fc 105 Hz Gain 5.0 dB Q 0.70";
        assert_eq!(from_apo(shelf).unwrap().bands[0].kind, Kind::LowShelf);
        assert!(from_apo(&"Filter: ON PK Fc 100 Hz Gain 1 dB Q 1\n".repeat(11)).is_err());
        assert!(from_apo("hello").is_err());
        let back = from_apo(&to_apo(&starters()[4].bands)).unwrap();
        assert_eq!(back.bands[0].hz, 36.);
    }

    #[test]
    fn hostile_numbers_are_clamped() {
        assert!(Band::peak(f32::NAN, f32::INFINITY, -99.).clamped().valid());
        assert!(!Band::peak(f32::NAN, 1., 0.).valid());
    }
}

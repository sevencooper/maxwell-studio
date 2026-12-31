//! Live spectrum of what the PC is playing, taken from the default output with WASAPI loopback.
//! Samples are analysed in memory and discarded.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

pub const POINTS: usize = 160;
const FFT: usize = 8192;
const RATE: usize = 48_000;
/// Displayed range in dBFS.
const FLOOR: f32 = -90.0;
const CEILING: f32 = -18.0;

#[derive(Clone)]
pub struct Spectrum {
    levels: Arc<Mutex<[f32; POINTS]>>,
    on: Arc<AtomicBool>,
}

impl Spectrum {
    pub fn start(wake: crate::device::Wake) -> Self {
        let s = Spectrum { levels: Arc::new(Mutex::new([0.0; POINTS])), on: Default::default() };
        #[cfg(windows)]
        {
            let me = s.clone();
            std::thread::Builder::new()
                .name("spectrum".into())
                .spawn(move || {
                    loop {
                        if !me.on.load(Relaxed) {
                            std::thread::park();
                            continue;
                        }
                        let _ = capture(&me, &wake);
                        *me.levels.lock().unwrap() = [0.0; POINTS];
                        // The output device may have changed or be missing.
                        std::thread::park_timeout(std::time::Duration::from_secs(1));
                    }
                })
                .map(|h| *THREAD.lock().unwrap() = Some(h.thread().clone()))
                .ok();
        }
        #[cfg(not(windows))]
        let _ = wake;
        s
    }
    pub fn set_on(&self, on: bool) {
        if self.on.swap(on, Relaxed) != on
            && let Some(t) = THREAD.lock().unwrap().as_ref()
        {
            t.unpark();
        }
    }
    /// Levels from 0 to 1 at log-spaced frequencies. None while silent.
    pub fn levels(&self) -> Option<[f32; POINTS]> {
        let l = *self.levels.lock().unwrap();
        l.iter().any(|v| *v > 0.004).then_some(l)
    }
    /// A fixed music-like shape for screenshots.
    pub fn demo(&self) {
        let mut l = self.levels.lock().unwrap();
        for (i, v) in l.iter_mut().enumerate() {
            let x = i as f32 / POINTS as f32;
            let wobble = (i as f32 * 0.9).sin() * 0.05 + (i as f32 * 0.37).cos() * 0.06 + (i as f32 * 2.1).sin() * 0.02;
            *v = ((0.78 - x * 0.55) * (1.0 - (-x * 14.0).exp() * 0.7) + wobble).clamp(0.0, 1.0);
        }
    }
}

static THREAD: Mutex<Option<std::thread::Thread>> = Mutex::new(None);

pub struct Analyzer {
    fft: Arc<dyn realfft::RealToComplex<f32>>,
    window: Vec<f32>,
    input: Vec<f32>,
    out: Vec<realfft::num_complex::Complex<f32>>,
    pub ring: std::collections::VecDeque<f32>,
}

impl Analyzer {
    pub fn new() -> Self {
        let fft = realfft::RealFftPlanner::new().plan_fft_forward(FFT);
        let turn = std::f32::consts::TAU / FFT as f32;
        Analyzer {
            window: (0..FFT).map(|i| 0.5 - 0.5 * (i as f32 * turn).cos()).collect(),
            input: vec![0.0; FFT],
            out: fft.make_output_vec(),
            ring: std::iter::repeat_n(0.0, FFT).collect(),
            fft,
        }
    }
    pub fn push(&mut self, sample: f32) {
        self.ring.pop_front();
        self.ring.push_back(sample);
    }
    pub fn analyze(&mut self) -> [f32; POINTS] {
        for ((x, s), w) in self.input.iter_mut().zip(&self.ring).zip(&self.window) {
            *x = s * w;
        }
        let _ = self.fft.process(&mut self.input, &mut self.out);
        // A full-scale sine reads 0 dB.
        let scale = 4.0 / FFT as f32;
        let power = |bin: usize| (self.out[bin].norm() * scale).powi(2);
        let edge = |i: f32| 20.0 * 1000f32.powf(i / POINTS as f32) * FFT as f32 / RATE as f32;
        std::array::from_fn(|i| {
            let (lo, hi) = (edge(i as f32), edge(i as f32 + 1.0));
            let p = if hi - lo < 1.5 {
                // Fewer bins than points down here, so interpolate.
                let mid = (lo + hi) / 2.0;
                let k = mid.floor();
                power(k as usize) * (1.0 - mid + k) + power(k as usize + 1) * (mid - k)
            } else {
                let bins = lo as usize..(hi as usize).min(FFT / 2);
                bins.map(power).fold(0.0, f32::max)
            };
            // Tilt by 3 dB per octave so typical music looks level.
            let tilt = 3.0 * ((i as f32 + 0.5) / POINTS as f32 * 1000f32.log2() - 5.64);
            let db = 10.0 * p.max(1e-12).log10() + tilt;
            ((db - FLOOR) / (CEILING - FLOOR)).clamp(0.0, 1.0)
        })
    }
}

#[cfg(windows)]
fn capture(me: &Spectrum, wake: &crate::device::Wake) -> Result<(), Box<dyn std::error::Error>> {
    use wasapi::*;
    let _ = initialize_mta();
    let enumerator = DeviceEnumerator::new()?;
    let device = enumerator.get_default_device(&Direction::Render)?;
    let id = device.get_id()?;
    let mut client = device.get_iaudioclient()?;
    let format = WaveFormat::new(32, 32, &SampleType::Float, RATE, 2, None);
    let mode = StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: 2_000_000 };
    // Capturing from a render device is a loopback.
    client.initialize_client(&format, &Direction::Capture, &mode)?;
    let reader = client.get_audiocaptureclient()?;
    client.start_stream()?;
    let mut analyzer = Analyzer::new();
    let mut bytes = std::collections::VecDeque::new();
    let mut shown = [0f32; POINTS];
    let mut tick = 0u32;
    while me.on.load(Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(33));
        while reader.get_next_packet_size()?.unwrap_or(0) > 0 {
            reader.read_from_device_to_deque(&mut bytes)?;
        }
        let frames = bytes.len() / 8;
        let mut loud = false;
        for frame in bytes.make_contiguous()[..frames * 8].chunks_exact(8) {
            let s = |i: usize| f32::from_le_bytes(frame[i..i + 4].try_into().unwrap());
            let mono = (s(0) + s(4)) / 2.0;
            loud |= mono.abs() > 1e-5;
            analyzer.push(mono);
        }
        bytes.clear();
        let target = if loud { analyzer.analyze() } else { [0.0; POINTS] };
        let was = shown.iter().any(|v| *v > 0.004);
        for (v, t) in shown.iter_mut().zip(target) {
            *v += (t - *v) * if t > *v { 0.55 } else { 0.16 };
        }
        // Silence costs nothing: no redraw once the trace has faded.
        if loud || was {
            *me.levels.lock().unwrap() = shown;
            wake();
        }
        tick += 1;
        if tick % 60 == 0 && enumerator.get_default_device(&Direction::Render)?.get_id()? != id {
            break;
        }
    }
    client.stop_stream()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_lands_in_the_right_place() {
        for hz in [60f32, 1000., 9000.] {
            let mut a = Analyzer::new();
            for n in 0..FFT {
                a.push(0.1 * (n as f32 * std::f32::consts::TAU * hz / RATE as f32).sin());
            }
            let l = a.analyze();
            let top = (0..POINTS).max_by(|a, b| l[*a].total_cmp(&l[*b])).unwrap();
            let want = (hz / 20.0).log10() / 3.0 * POINTS as f32;
            assert!((top as f32 - want).abs() < 3.0, "{hz}: {top} vs {want}");
        }
        assert!(Analyzer::new().analyze().iter().all(|v| *v == 0.0));
    }
}

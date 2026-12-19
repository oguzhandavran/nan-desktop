//! Audio visualizer for the media panel: the default output's monitor read
//! with `parec`, a 1024-point FFT, log-spaced bands with fast rise and slow
//! fall. Runs only while someone looks at it (the panel touches it every frame).

use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const BANDS: usize = 32;
const N: usize = 1024;
const RATE: f32 = 48_000.0;

pub struct Viz {
    pub bands: [f32; BANDS],
    running: bool,
    seen: Instant,
}

impl Default for Viz {
    fn default() -> Self {
        Self { bands: [0.0; BANDS], running: false, seen: Instant::now() }
    }
}

pub type Slot = Arc<Mutex<Viz>>;

/// Called while the panel is drawn; starts capture if it is not running.
pub fn touch(slot: &Slot) {
    let start = {
        let mut v = slot.lock().unwrap();
        v.seen = Instant::now();
        !std::mem::replace(&mut v.running, true)
    };
    if start {
        let slot = slot.clone();
        std::thread::spawn(move || {
            if let Err(e) = capture(&slot) {
                tracing::debug!("visualizer: {e}");
            }
            let mut v = slot.lock().unwrap();
            v.running = false;
            v.bands = [0.0; BANDS];
        });
    }
}

fn capture(slot: &Slot) -> std::io::Result<()> {
    let mut child = std::process::Command::new("parec")
        .args([
            "--device=@DEFAULT_MONITOR@",
            "--raw",
            "--format=float32le",
            "--rate=48000",
            "--channels=1",
            "--latency-msec=20",
            "--client-name=nande-visualizer",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let mut out = child.stdout.take().ok_or_else(|| std::io::Error::other("no stdout"))?;
    let window: Vec<f32> = (0..N).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / N as f32).cos()).collect();
    let edges = band_edges();
    let mut samples = vec![0f32; N];
    let mut buf = vec![0u8; N / 2 * 4];
    let result = loop {
        // half a window per read: ~94 updates a second, overlapping
        if let Err(e) = out.read_exact(&mut buf) {
            break Err(e);
        }
        samples.copy_within(N / 2.., 0);
        for (i, c) in buf.chunks_exact(4).enumerate() {
            samples[N / 2 + i] = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        }
        let mut re: Vec<f32> = samples.iter().zip(&window).map(|(s, w)| s * w).collect();
        let mut im = vec![0f32; N];
        fft(&mut re, &mut im);
        let mut v = slot.lock().unwrap();
        if v.seen.elapsed() > Duration::from_secs(1) {
            break Ok(());
        }
        for b in 0..BANDS {
            let (lo, hi) = (edges[b], edges[b + 1].max(edges[b] + 1));
            let peak = (lo..hi).map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt()).fold(0.0, f32::max);
            // dB over a 60 dB range; full scale sine ~ N/4
            let db = 20.0 * (peak / (N as f32 / 4.0)).max(1e-9).log10();
            let level = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
            let cur = &mut v.bands[b];
            *cur = if level > *cur { level } else { (*cur - 0.012).max(level) };
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    result
}

/// FFT bin edges for BANDS log-spaced bands from 40 Hz to 16 kHz.
fn band_edges() -> Vec<usize> {
    let (f0, f1) = (40.0f32, 16_000.0f32);
    // at least one bin per band, so the low bands do not repeat each other
    let mut edges: Vec<usize> = Vec::with_capacity(BANDS + 1);
    for i in 0..=BANDS {
        let f = f0 * (f1 / f0).powf(i as f32 / BANDS as f32);
        let bin = ((f / RATE * N as f32).round() as usize).clamp(1, N / 2);
        let min = edges.last().map_or(1, |e| e + 1);
        edges.push(bin.max(min).min(N / 2));
    }
    edges
}

/// In-place radix-2 FFT.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (ang * k as f32).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fft_finds_a_sine() {
        let n = super::N;
        let mut re: Vec<f32> = (0..n).map(|i| (2.0 * std::f32::consts::PI * 64.0 * i as f32 / n as f32).sin()).collect();
        let mut im = vec![0.0; n];
        super::fft(&mut re, &mut im);
        let mag: Vec<f32> = (0..n / 2).map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt()).collect();
        let peak = mag.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
        assert_eq!(peak, 64);
    }

    #[test]
    fn bands_increase() {
        let e = super::band_edges();
        assert!(e.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(e.len(), super::BANDS + 1);
    }
}

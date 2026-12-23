//! Frame times for `nande msg perf` (tools/bench.py reads them): how long
//! each output frame took to build and submit, the last few thousand kept.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

const KEEP: usize = 8192;

static FRAMES: Mutex<VecDeque<f32>> = Mutex::new(VecDeque::new());

/// One frame took `d`.
pub fn frame(d: Duration) {
    let mut f = FRAMES.lock().unwrap();
    if f.len() >= KEEP {
        f.pop_front();
    }
    f.push_back(d.as_secs_f32() * 1000.0);
}

pub fn reset() {
    FRAMES.lock().unwrap().clear();
}

/// The value at share `q` (0..=1) of sorted samples.
fn quantile(sorted: &[f32], q: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f32 * q).round() as usize]
}

pub fn report() -> serde_json::Value {
    let mut v: Vec<f32> = FRAMES.lock().unwrap().iter().copied().collect();
    v.sort_by(f32::total_cmp);
    let mean = if v.is_empty() { 0.0 } else { v.iter().sum::<f32>() / v.len() as f32 };
    let r = |x: f32| (x as f64 * 1000.0).round() / 1000.0;
    serde_json::json!({
        "frames": v.len(),
        "frame_ms_mean": r(mean),
        "frame_ms_p50": r(quantile(&v, 0.5)),
        "frame_ms_p95": r(quantile(&v, 0.95)),
        "frame_ms_p99": r(quantile(&v, 0.99)),
        "frame_ms_max": r(v.last().copied().unwrap_or(0.0)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantiles() {
        let v: Vec<f32> = (1..=100).map(|x| x as f32).collect();
        assert_eq!(quantile(&v, 0.5), 51.0);
        assert_eq!(quantile(&v, 0.99), 99.0);
        assert_eq!(quantile(&[], 0.5), 0.0);
    }
}

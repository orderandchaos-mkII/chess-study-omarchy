//! Synthesized muted-wood piece placement sounds (zero external audio files).

use std::f64::consts::TAU;

/// Generates a soft, brief muted-wood placement tap (mono PCM16) at `sample_rate`.
pub fn synthesize_move_tap(sample_rate: u32) -> Vec<i16> {
    if sample_rate == 0 {
        return Vec::new();
    }
    let duration_secs = 0.038;
    let len = (f64::from(sample_rate) * duration_secs).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let t = i as f64 / f64::from(sample_rate);
        // Fast attack (0.8 ms) and warm exponential wooden decay.
        let attack = (t / 0.0008).min(1.0);
        let body = (-t * 140.0).exp() * (TAU * 235.0 * t).sin() * 0.62;
        let click = (-t * 360.0).exp() * (TAU * 690.0 * t).sin() * 0.28;
        let air = (-t * 520.0).exp() * (TAU * 1380.0 * t).sin() * 0.10;
        let env = attack * (1.0 - (i as f64 / len as f64).powi(4));
        let sample = (body + click + air) * env * 0.55;
        out.push(
            (sample * f64::from(i16::MAX))
                .round()
                .clamp(-32767.0, 32767.0) as i16,
        );
    }
    out
}

/// Generates a slightly deeper wood capture tap (mono PCM16) at `sample_rate`.
pub fn synthesize_capture_tap(sample_rate: u32) -> Vec<i16> {
    if sample_rate == 0 {
        return Vec::new();
    }
    let duration_secs = 0.048;
    let len = (f64::from(sample_rate) * duration_secs).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let t = i as f64 / f64::from(sample_rate);
        let attack = (t / 0.0006).min(1.0);
        let thump = (-t * 115.0).exp() * (TAU * 185.0 * t).sin() * 0.58;
        let knock = (-t * 280.0).exp() * (TAU * 540.0 * t).sin() * 0.30;
        let second = if t > 0.009 {
            let dt = t - 0.009;
            (-dt * 260.0).exp() * (TAU * 420.0 * dt).sin() * 0.22
        } else {
            0.0
        };
        let env = attack * (1.0 - (i as f64 / len as f64).powi(4));
        let sample = (thump + knock + second) * env * 0.65;
        out.push(
            (sample * f64::from(i16::MAX))
                .round()
                .clamp(-32767.0, 32767.0) as i16,
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_and_capture_taps_are_bounded_and_decay_cleanly() {
        let tap = synthesize_move_tap(44_100);
        let cap = synthesize_capture_tap(44_100);
        assert!(tap.len() > 1000 && cap.len() > tap.len());
        let peak_tap = tap.iter().map(|s| s.unsigned_abs()).max().unwrap();
        let peak_cap = cap.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(peak_tap > 1000 && peak_tap < 28_000);
        assert!(peak_cap > peak_tap && peak_cap < 30_000);
        assert!(tap.last().unwrap().unsigned_abs() < 64);
        assert!(cap.last().unwrap().unsigned_abs() < 64);
        assert!(synthesize_move_tap(0).is_empty());
    }
}

use crate::Frame;
use rustfft::{num_complex::Complex32, Fft, FftPlanner};
use std::collections::VecDeque;
use std::sync::Arc;

pub const DELAY_S: f32 = 0.080;

/// A centered Blackman-windowed sinc. Calibrate the ideal cutoff at 103.2 Hz
/// so the windowed filter is -3 dB at 100 Hz (and roughly -70 dB by 120 Hz).
fn taps(sr: f32, radius: usize) -> Vec<f32> {
    use std::f64::consts::PI;
    let fc = 103.2 / sr as f64;
    let weights: Vec<_> = (0..=2 * radius).map(|j| {
        let k = (j as i64 - radius as i64) as f64;
        let x = PI * k / radius as f64;
        let window = 0.42 + 0.5 * x.cos() + 0.08 * (2.0 * x).cos();
        let sinc = if k == 0.0 { 2.0 * fc } else { (2.0 * PI * fc * k).sin() / (PI * k) };
        sinc * window
    }).collect();
    let sum: f64 = weights.iter().sum();
    weights.into_iter().map(|v| (v / sum) as f32).collect()
}

struct Filter {
    sr: f32,
    radius: usize,
    block: usize,
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    spectrum: Vec<Complex32>,
    buf: Vec<Complex32>,
    scratch: Vec<Complex32>,
}

impl Filter {
    fn new(sr: f32) -> Self {
        // The audio engine normally runs at >= 8 kHz. Bound memory for bad host rates.
        let sr = if sr.is_finite() { sr.clamp(1000.0, 768_000.0) } else { 48_000.0 };
        let radius = (sr * DELAY_S).round() as usize;
        let fft_len = (2 * radius + (sr * 0.025).ceil() as usize).next_power_of_two();
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(fft_len);
        let inverse = planner.plan_fft_inverse(fft_len);
        let mut scratch = vec![Complex32::default(); forward.get_inplace_scratch_len().max(inverse.get_inplace_scratch_len())];
        let mut spectrum = vec![Complex32::default(); fft_len];
        for (bin, weight) in spectrum.iter_mut().zip(taps(sr, radius)) {
            bin.re = weight / fft_len as f32;
        }
        forward.process_with_scratch(&mut spectrum, &mut scratch);
        Self {
            sr, radius, block: fft_len - 2 * radius, forward, inverse, spectrum,
            buf: vec![Complex32::default(); fft_len], scratch,
        }
    }

    /// Linear convolution via overlap-save. Discard the first 2*radius output
    /// samples and associate each survivor with its *center* input sample.
    /// Stereo pairs share one complex FFT, without mixing the channels.
    fn for_range(&mut self, src: &[Frame], a: usize, b: usize, mut emit: impl FnMut(Frame)) {
        fn finite(v: f32) -> f32 { if v.is_finite() { v } else { 0.0 } }
        let r = self.radius;
        let mut side = Vec::new();
        for start in (a..b).step_by(self.block) {
            let count = (b - start).min(self.block);
            let input_start = start as isize - r as isize;
            let valid = count + 2 * r;
            side.clear();
            let mut has_sc = false;
            for (i, dst) in self.buf.iter_mut().take(valid).enumerate() {
                let f = src.get((input_start + i as isize) as usize);
                *dst = f.map_or(Complex32::default(), |f| Complex32::new(finite(f.l), finite(f.r)));
                let sc = f.map_or(Complex32::default(), |f| Complex32::new(finite(f.sl), finite(f.sr)));
                has_sc |= sc.re != 0.0 || sc.im != 0.0;
                side.push(sc);
            }
            self.buf[valid..].fill(Complex32::default());
            self.process();
            let frames = (0..count).map(|i| {
                let c = self.buf[2 * r + i];
                Frame { l: c.re, r: c.im, sl: 0.0, sr: 0.0, beat: src[start + i].beat }
            });
            if has_sc {
                let mut result: Vec<_> = frames.collect();
                self.buf[..valid].copy_from_slice(&side);
                self.buf[valid..].fill(Complex32::default());
                self.process();
                for (i, mut f) in result.drain(..).enumerate() {
                    let c = self.buf[2 * r + i];
                    f.sl = c.re;
                    f.sr = c.im;
                    emit(f);
                }
            } else {
                frames.for_each(&mut emit);
            }
        }
    }

    fn process(&mut self) {
        self.forward.process_with_scratch(&mut self.buf, &mut self.scratch);
        for (v, h) in self.buf.iter_mut().zip(&self.spectrum) { *v *= h; }
        self.inverse.process_with_scratch(&mut self.buf, &mut self.scratch);
    }
}

#[derive(Default)]
pub struct SubView {
    filter: Option<Filter>,
    live: VecDeque<Frame>,
    /// Global position of the next centered sample to calculate.
    next: u64,
    frozen: Option<Vec<Frame>>,
}

impl SubView {
    pub fn clear_frozen(&mut self) { self.frozen = None; }

    pub fn clear_live(&mut self) {
        self.live.clear();
        self.next = 0;
    }

    fn filter(&mut self, sr: f32) -> &mut Filter {
        if self.filter.as_ref().is_none_or(|f| (f.sr - sr).abs() > 0.5) {
            self.filter = Some(Filter::new(sr));
        }
        self.filter.as_mut().unwrap()
    }

    pub fn live(&mut self, src: &[Frame], total: u64, sr: f32) -> (&[Frame], usize) {
        let r = self.filter(sr).radius;
        let start = total - src.len() as u64;
        let end = start + src.len().saturating_sub(r) as u64;
        // If rolling history no longer contains the required left wing,
        // move to the first valid center instead of inventing audio.
        let valid_start = if start == 0 { 0 } else { start + r as u64 };
        if self.next < start || self.next > end {
            self.live.clear();
            self.next = valid_start.min(end);
        }
        let have_from = self.next - self.live.len() as u64;
        let trim = start.saturating_sub(have_from).min(self.live.len() as u64) as usize;
        self.live.drain(..trim);
        if end > self.next {
            let begin = self.next.max(valid_start);
            if begin > self.next { self.live.clear(); }
            self.filter.as_mut().unwrap().for_range(src, (begin - start) as usize, (end - start) as usize, |f| self.live.push_back(f));
        }
        self.next = end;
        (self.live.make_contiguous(), r)
    }

    pub fn frozen(&mut self, src: &[Frame], sr: f32) -> &[Frame] {
        if self.frozen.is_none() {
            let mut dst = Vec::with_capacity(src.len());
            self.filter(sr).for_range(src, 0, src.len(), |f| dst.push(f));
            self.frozen = Some(dst);
        }
        self.frozen.as_deref().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn response_is_symmetric_and_100_hz_is_minus_three_db() {
        for sr in [44_100., 48_000., 96_000., 192_000.] {
            let r = (sr * DELAY_S).round() as usize;
            let h = taps(sr, r);
            assert!(h.iter().zip(h.iter().rev()).all(|(a,b)| a == b));
            let response = |hz: f32| h.iter().enumerate().map(|(i, v)| {
                *v * (TAU * hz * (i as isize - r as isize) as f32 / sr).cos()
            }).sum::<f32>();
            assert!((response(0.) - 1.).abs() < 1e-5);
            assert!((response(55.) - 1.).abs() < 0.001);
            assert!((response(100.) - 10f32.powf(-3. / 20.)).abs() < 0.006);
            assert!(response(120.).abs() < 0.0005);
            assert!(response(200.).abs() < 0.0001);
        }
    }

    #[test]
    fn keeps_impulse_center_sample_and_sidechain_independent_across_blocks() {
        let mut f = Filter::new(48_000.);
        let k = f.block + 3;
        let mut src = vec![Frame::default(); k * 2];
        src[k].l = 1.;
        src[k].sr = -0.8;
        src[k].beat = 12.;
        let mut dst = Vec::new();
        f.for_range(&src, 0, src.len(), |x| dst.push(x));
        assert_eq!(dst.len(), src.len());
        let peak = dst.iter().enumerate().max_by(|(_, a), (_, b)| a.l.total_cmp(&b.l)).unwrap().0;
        assert_eq!(peak, k);
        assert_eq!(dst[k].beat, 12.);
        for i in 0..dst.len() {
            assert!(dst[i].r.abs() < 1e-6 && dst[i].sl.abs() < 1e-6);
            assert!((dst[i].l * -0.8 - dst[i].sr).abs() < 1e-6);
        }
        for offset in [1, 10, 1000] {
            assert!((dst[k - offset].l - dst[k + offset].l).abs() < 1e-6);
        }
    }

    #[test]
    fn live_waits_for_future_samples_and_matches_a_capture_when_ring_rolls() {
        let sr = 48_000.;
        let mut mode = SubView::default();
        let r = (sr * DELAY_S).round() as usize;
        let src: Vec<_> = (0..24_000).map(|i| Frame {
            l: (i as f32 / sr * TAU * 55.).sin(),
            beat: i as f64,
            ..Frame::default()
        }).collect();
        assert!(mode.live(&src[..r], r as u64, sr).0.is_empty());
        let (initial, delay) = mode.live(&src[..12_000], 12_000, sr);
        assert_eq!(delay, r);
        assert_eq!(initial.len(), 12_000 - r);
        let (rolling, _) = mode.live(&src[4000..], src.len() as u64, sr);
        assert_eq!(rolling.first().unwrap().beat, 4000.);
        assert_eq!(rolling.last().unwrap().beat, (src.len() - r - 1) as f64);
        assert!(rolling.iter().all(|f| (f.l - src[f.beat as usize].l).abs() < 0.001));
        mode.clear_live();
        let (after_toggle, _) = mode.live(&src[7000..], src.len() as u64, sr);
        assert_eq!(after_toggle.first().unwrap().beat, (7000 + r) as f64);
        let (tiny, _) = mode.live(&src[23_999..], src.len() as u64, sr);
        assert!(tiny.is_empty());
    }
}

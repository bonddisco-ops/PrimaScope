use rustfft::{num_complex::Complex32, Fft, FftPlanner};
use serde::{Deserialize, Serialize};
use std::{f64::consts::TAU, sync::Arc};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Density { Third, #[default] Sixth, Twelfth, TwentyFourth }

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Speed { Fast, #[default] Medium, Slow }

impl Speed {
    pub fn seconds(self) -> f32 {
        match self { Self::Fast => 0.04, Self::Medium => 0.18, Self::Slow => 0.65 }
    }
}

impl Density {
    fn bands_per_octave(self) -> usize {
        match self { Self::Third => 3, Self::Sixth => 6, Self::Twelfth => 12, Self::TwentyFourth => 24 }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FftPoint { pub hz: f32, pub db: f32 }

#[derive(Clone, Copy, Debug)]
pub struct Band { pub hz: f32, pub left: f32, pub right: f32, pub cross: f32 }

struct Bandpass {
    b: f64, a1: f64, a2: f64,
    z1: [f64; 2], z2: [f64; 2],
    moments: [f64; 3],
    blend: f64,
}

impl Bandpass {
    fn new(hz: f64, sample_rate: f64, width_octaves: f64) -> Self {
        // Constant-peak-gain bandpass with bilinear bandwidth correction.
        // Use double precision to keep the lowest bands stable at high rates.
        let w = TAU * hz / sample_rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin * (std::f64::consts::LN_2 * 0.5 * width_octaves * w / sin).sinh();
        let a0 = 1.0 + alpha;
        let tau = (3.0 / hz).max(0.095);
        Self {
            b: alpha / a0, a1: -2.0 * cos / a0, a2: (1.0 - alpha) / a0,
            z1: [0.0; 2], z2: [0.0; 2], moments: [0.0; 3],
            blend: -(-1.0 / (sample_rate * tau)).exp_m1(),
        }
    }

    fn clear(&mut self) {
        self.z1 = [0.0; 2]; self.z2 = [0.0; 2]; self.moments = [0.0; 3];
    }

    fn feed(&mut self, input: &[[f32; 2]], band: &mut Band) {
        let (mut l1, mut r1) = (self.z1[0], self.z1[1]);
        let (mut l2, mut r2) = (self.z2[0], self.z2[1]);
        let [mut ll, mut rr, mut lr] = self.moments;
        for &[l, r] in input {
            let bl = self.b * l as f64;
            let br = self.b * r as f64;
            let yl = bl + l1;
            let yr = br + r1;
            l1 = l2 - self.a1 * yl;
            r1 = r2 - self.a1 * yr;
            l2 = -bl - self.a2 * yl;
            r2 = -br - self.a2 * yr;
            ll += self.blend * (yl * yl - ll);
            rr += self.blend * (yr * yr - rr);
            lr += self.blend * (yl * yr - lr);
        }
        let flush = |x: f64| if x.abs() < 1e-30 { 0.0 } else { x };
        self.z1 = [flush(l1), flush(r1)]; self.z2 = [flush(l2), flush(r2)];
        self.moments = [flush(ll), flush(rr), flush(lr)];
        band.left = self.moments[0] as f32;
        band.right = self.moments[1] as f32;
        band.cross = self.moments[2] as f32;
    }
}

#[inline]
fn clean(v: f32) -> f32 { if v.is_finite() { v.clamp(-64.0, 64.0) } else { 0.0 } }

struct Spectrum {
    plan: Arc<dyn Fft<f32>>,
    ring: Vec<Complex32>, work: Vec<Complex32>, scratch: Vec<Complex32>,
    window: Vec<f32>, gain: f32,
    points: Vec<FftPoint>,
    next: usize, filled: usize, since_transform: usize,
}

fn fft_len(rate: f32) -> usize {
    ((rate * 0.27) as usize).next_power_of_two().clamp(256, 131_072)
}

impl Spectrum {
    fn new(rate: f32) -> Self {
        let n = fft_len(rate);
        let plan = FftPlanner::new().plan_fft_forward(n);
        let scratch = vec![Complex32::default(); plan.get_inplace_scratch_len()];
        let window: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (TAU * i as f64 / n as f64).cos() as f32).collect();
        let gain = 2.0 / window.iter().sum::<f32>();
        let points: Vec<_> = (1..n / 2).map(|k| FftPoint { hz: k as f32 * rate / n as f32, db: -140.0 }).collect();
        Self { plan, ring: vec![Complex32::default(); n], work: vec![Complex32::default(); n],
            scratch, window, gain, points, next: 0, filled: 0, since_transform: 0 }
    }

    fn clear(&mut self) {
        self.next = 0; self.filled = 0; self.since_transform = 0;
        for point in &mut self.points { point.db = -140.0; }
    }

    fn feed(&mut self, input: &[[f32; 2]]) {
        let n = self.ring.len();
        let hop = n / 8;
        for &[l, r] in input {
            self.ring[self.next] = Complex32::new(l, r);
            self.next = (self.next + 1) & (n - 1);
            self.filled = (self.filled + 1).min(n);
            self.since_transform += 1;
            if self.filled == n && self.since_transform >= hop {
                self.since_transform = 0;
                self.transform();
            }
        }
    }

    fn transform(&mut self) {
        let n = self.ring.len();
        for (i, out) in self.work.iter_mut().enumerate() {
            *out = self.ring[(self.next + i) & (n - 1)] * self.window[i];
        }
        self.plan.process_with_scratch(&mut self.work, &mut self.scratch);
        let scale = self.gain * self.gain * 0.25;
        for (j, point) in self.points.iter_mut().enumerate() {
            let k = j + 1;
            // Packing L+iR into one FFT: mirror powers sum to twice the individual
            // channel powers. Averaging those powers doesn't cancel anti-phase audio.
            let p = scale * (self.work[k].norm_sqr() + self.work[n - k].norm_sqr());
            point.db = 10.0 * p.max(1e-14).log10();
        }
    }
}

pub struct Analyzer {
    rate: f32, density: Density,
    spectrum: Option<Spectrum>,
    bands: Vec<Band>, filters: Vec<Bandpass>,
    sanitized: Vec<[f32; 2]>,
    fft_running: bool, bank_running: bool,
}

impl Analyzer {
    pub fn new(sample_rate: f32) -> Self {
        let rate = if sample_rate.is_finite() { sample_rate.clamp(1000.0, 384_000.0) } else { 48_000.0 };
        let mut analyzer = Self { rate, density: Density::default(), spectrum: None, bands: Vec::new(), filters: Vec::new(),
            sanitized: Vec::new(), fft_running: false, bank_running: false };
        analyzer.rebuild_bands();
        analyzer
    }

    pub fn set_density(&mut self, density: Density) {
        if density != self.density { self.density = density; self.rebuild_bands(); }
    }

    fn rebuild_bands(&mut self) {
        self.bands.clear(); self.filters.clear();
        let width = 1.0 / self.density.bands_per_octave() as f64;
        let rate = self.rate as f64;
        let max_center = 20_000.0_f64.min(rate * 0.49 / 2.0_f64.powf(width * 0.5));
        let first = ((20.0_f64 / 1000.0).log2() / width).ceil() as i32;
        let last = ((max_center / 1000.0).log2() / width).floor() as i32;
        for k in first..=last {
            let hz = 1000.0 * 2.0_f64.powf(k as f64 * width);
            self.bands.push(Band { hz: hz as f32, left: 0.0, right: 0.0, cross: 0.0 });
            self.filters.push(Bandpass::new(hz, rate, width));
        }
    }

    pub fn feed(&mut self, input: &[[f32; 2]], fft: bool, bank: bool) {
        if fft || bank {
            self.sanitized.clear();
            self.sanitized.extend(input.iter().map(|&[l,r]| [clean(l),clean(r)]));
        }
        if fft {
            let spectrum = self.spectrum.get_or_insert_with(|| Spectrum::new(self.rate));
            if !self.fft_running { spectrum.clear(); }
            spectrum.feed(&self.sanitized);
        }
        if bank {
            for (filter, band) in self.filters.iter_mut().zip(&mut self.bands) {
                if !self.bank_running { filter.clear(); }
                filter.feed(&self.sanitized, band);
            }
        }
        self.fft_running = fft;
        self.bank_running = bank;
    }

    pub fn fft_hop(&self) -> usize { fft_len(self.rate) / 8 }

    pub fn fft_ready(&self) -> bool {
        self.spectrum.as_ref().is_some_and(|s| s.filled == s.ring.len())
    }

    pub fn fft(&self) -> &[FftPoint] { self.spectrum.as_ref().map_or(&[], |s| &s.points) }
    pub fn bands(&self) -> &[Band] { &self.bands }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tone(rate: f32, hz: f32, n: usize, right: f32) -> Vec<[f32; 2]> {
        (0..n).map(|i| {
            let x = (TAU * i as f64 * hz as f64 / rate as f64).sin() as f32;
            [x, x * right]
        }).collect()
    }

    #[test]
    fn density_increases_and_low_tone_peaks_in_the_correct_band() {
        let mut a = Analyzer::new(48_000.0);
        let counts = [Density::Third, Density::Sixth, Density::Twelfth, Density::TwentyFourth].map(|d| { a.set_density(d); a.bands().len() });
        assert!(counts[0] > 25 && counts[0] < counts[1] && counts[1] < counts[2] && counts[2] < counts[3]);
        let target = a.bands().iter().min_by(|x,y| (x.hz-50.0).abs().total_cmp(&(y.hz-50.0).abs())).unwrap().hz;
        let signal = tone(48_000.0, target, 48_000, 1.0);
        for block in signal.chunks(511) { a.feed(block, false, true); }
        let peak = a.bands().iter().max_by(|x,y| x.left.total_cmp(&y.left)).unwrap();
        assert_eq!(peak.hz, target);
        assert!(peak.left > 0.40 && peak.left < 0.60, "{peak:?}");
        assert!((peak.cross - peak.left).abs() < 1e-6);
    }

    #[test]
    fn stereo_moments_distinguish_anti_phase_and_one_channel_even_at_high_rate() {
        let mut a = Analyzer::new(96_000.0);
        a.feed(&tone(96_000.0, 1000.0, 48_000, -1.0), true, true);
        let b = a.bands().iter().find(|b| b.hz == 1000.0).unwrap();
        assert!(b.left > 0.45 && b.right > 0.45);
        assert!((b.cross + b.left).abs() < 1e-6);
        let f = a.fft().iter().max_by(|l, r| l.db.total_cmp(&r.db)).unwrap();
        assert!((f.hz - 1000.0).abs() < 4.0 && f.db > -1.5, "{f:?}");
        a.feed(&[], false, false);
        a.feed(&tone(96_000.0, 1000.0, 48_000, 0.0), false, true);
        let b = a.bands().iter().find(|b| b.hz == 1000.0).unwrap();
        assert!(b.left > 0.45 && b.right == 0.0 && b.cross == 0.0);
    }

    #[test]
    fn silence_and_bad_input_produce_finite_readings() {
        let mut a = Analyzer::new(48_000.0);
        a.feed(&vec![[f32::NAN, f32::INFINITY]; 24_000], true, true);
        assert!(a.fft().iter().all(|x| x.db.is_finite() && x.db <= -139.0));
        assert!(a.bands().iter().all(|x| x.left == 0.0 && x.right == 0.0 && x.cross == 0.0));
    }
}

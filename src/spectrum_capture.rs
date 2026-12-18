use crate::analyzer::FftPoint;
use serde::{Deserialize, Serialize};

const MIN_DB: f32 = -180.;
const MAX_DB: f32 = 72.;
const BINS: usize = (MAX_DB - MIN_DB) as usize + 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot { pub points: Vec<CapturePoint>, pub frames: u32 }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CapturePoint { pub hz: f32, pub p10: f32, pub p90: f32, pub peak: f32 }

struct Histogram { hz: f32, bins: [u32; BINS], min: f32, peak: f32 }

impl Histogram {
    fn new(hz: f32) -> Self {
        Self { hz, bins: [0; BINS], min: f32::INFINITY, peak: f32::NEG_INFINITY }
    }

    fn add(&mut self, db: f32) {
        self.bins[(db.clamp(MIN_DB, MAX_DB) - MIN_DB).round() as usize] += 1;
        self.min = self.min.min(db);
        self.peak = self.peak.max(db);
    }

    fn at(&self, rank: u32) -> f32 {
        let mut total = 0;
        for (i, &count) in self.bins.iter().enumerate() {
            total += count;
            if total > rank { return (MIN_DB + i as f32).clamp(self.min, self.peak); }
        }
        self.peak
    }

    fn quantile(&self, fraction: f64, frames: u32) -> f32 {
        let rank = f64::from(frames - 1) * fraction;
        let low = self.at(rank.floor() as u32);
        let high = self.at(rank.ceil() as u32);
        low + rank.fract() as f32 * (high - low)
    }
}

/// Fixed-memory streaming statistics on one frequency grid. The caller excludes
/// fully silent audio frames; quiet individual frequency bands still count.
#[derive(Default)]
pub struct Capture { hist: Vec<Histogram>, frames: u32 }

impl Capture {
    pub fn new() -> Self { Self::default() }

    pub fn push(&mut self, points: &[FftPoint]) {
        if points.is_empty() || points.len() > 4096 || self.frames == u32::MAX
            || points.iter().any(|p| !p.hz.is_finite() || p.hz <= 0. || !p.db.is_finite())
        { return; }
        if self.frames == 0 {
            if !points.windows(2).all(|w| w[0].hz < w[1].hz) { return; }
            self.hist = points.iter().map(|p| Histogram::new(p.hz)).collect();
        } else if self.hist.len() != points.len() || self.hist.iter().zip(points)
            .any(|(h, p)| (h.hz - p.hz).abs() > h.hz * 1e-6) { return; }
        for (h, p) in self.hist.iter_mut().zip(points) { h.add(p.db); }
        self.frames += 1;
    }

    pub fn finish(self) -> Option<Snapshot> {
        (self.frames > 0).then(|| Snapshot {
            frames: self.frames,
            points: self.hist.into_iter().map(|h| CapturePoint {
                hz: h.hz, p10: h.quantile(0.1, self.frames), p90: h.quantile(0.9, self.frames), peak: h.peak,
            }).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn percentile_span_does_not_confuse_one_peak_for_sustained_level() {
        let mut c = Capture::new();
        for db in [-60.,-60.,-60.,-60.,-44.,-44.,-44.,-44.,-44.,-44.,-44.,-44.,-44.,-2.17] {
            c.push(&[FftPoint { hz: 50., db }, FftPoint { hz: 1000., db: -90. }]);
        }
        c.push(&[FftPoint { hz: 50., db: 50. }]); // mismatched grid ignored
        let s = c.finish().unwrap();
        assert_eq!(s.frames, 14);
        assert_eq!(s.points[0], CapturePoint { hz:50., p10:-60., p90:-44., peak:-2.17 });
        assert_eq!(s.points[1].p10, -90.);
    }
    #[test]
    fn empty_capture_with_bad_values_is_not_saved() {
        let mut c = Capture::new();
        c.push(&[FftPoint { hz: 40., db: f32::NAN }]);
        assert!(c.finish().is_none());
    }
}

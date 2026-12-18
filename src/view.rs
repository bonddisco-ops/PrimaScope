use crate::Frame;
use std::ops::Range;

pub const BARS: [u32; 5] = [1, 2, 4, 8, 16];
pub const MILLIS: [f32; 12] = [5., 10., 20., 50., 100., 250., 500., 1000., 2000., 4000., 8000., 16_000.];
const MAX_HISTORY: usize = 1 << 23;
const FILTER_MARGIN: f32 = 0.18;

pub fn bar_seconds(bars: u32, bpm: f32, quarter_beats_per_bar: f32) -> Option<f32> {
    (bpm.is_finite() && bpm > 0.0 && quarter_beats_per_bar.is_finite() && quarter_beats_per_bar > 0.0)
        .then(|| bars as f32 * quarter_beats_per_bar * 60.0 / bpm)
}

pub fn history_capacity(sr: f32, bpm: f32, beats: f32) -> usize {
    // Keep the longest offered scale, not just the selected scale. Cap memory
    // at about 192 MiB of live input (unusually long spans begin with blank history).
    let seconds = bar_seconds(16, bpm, beats).unwrap_or(0.0).max(16.0);
    ((sr * (seconds + FILTER_MARGIN)).ceil() as usize).clamp(1, MAX_HISTORY)
}

#[derive(Default)]
pub struct History {
    storage: Vec<Frame>,
    head: usize,
}

impl History {
    pub fn len(&self) -> usize { self.storage.len() - self.head }
    pub fn slice(&self) -> &[Frame] { &self.storage[self.head..] }
    pub fn push(&mut self, f: Frame) { self.storage.push(f); }
    pub fn clear(&mut self) { self.storage.clear(); self.head = 0; }
    pub fn drop_front(&mut self, count: usize) {
        self.head += count.min(self.len());
        if self.head > 16_384 && self.head >= self.storage.len() / 8 {
            self.storage.copy_within(self.head.., 0);
            self.storage.truncate(self.len());
            self.head = 0;
        }
    }
}

/// Keep the display's exact visible span (including any blank left margin)
/// and an extra FIR wing either side. Coordinates in the snapshot are relative
/// to the stored samples, not the width of the original history buffer.
pub fn freeze_window(raw_len: usize, visible_samples: usize, display_delay: usize, margin: usize)
    -> (Range<usize>, f64, f64)
{
    let end = raw_len.saturating_sub(display_delay);
    let visible_start = end as f64 - visible_samples as f64;
    let storage_start = (visible_start as usize).saturating_sub(margin);
    let storage_end = end.saturating_add(margin).min(raw_len);
    (storage_start..storage_end, visible_start - storage_start as f64, (raw_len - storage_start) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_windows_follow_tempo_and_signature() {
        assert_eq!(BARS.map(|b| bar_seconds(b, 120., 4.).unwrap()), [2., 4., 8., 16., 32.]);
        assert_eq!(bar_seconds(4, 120., 3.5), Some(7.));
        assert_eq!(bar_seconds(1, 0., 4.), None);
        assert!(history_capacity(96_000., 120., 4.) >= 96_000 * 32);
    }

    #[test]
    fn freeze_preserves_sub_alignment_and_blank_startup_history() {
        let (r, x, now) = freeze_window(96_000, 48_000, 3840, 3840);
        assert_eq!(r, 40_320..96_000);
        assert_eq!(x, 3840.);
        assert_eq!(now - x - 48_000., 3840.);
        let (r, x, now) = freeze_window(3000, 6000, 0, 3840);
        assert_eq!(r, 0..3000);
        assert_eq!(x, -3000.);
        assert_eq!(now - x, 6000.);
    }
}

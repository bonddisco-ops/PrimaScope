//! Reduce the waveform to screen resolution without dropping one-sample peaks.

pub fn column_range(start: f64, samples_per_column: f64, column: usize, len: usize) -> (usize, usize) {
    let a = (start + column as f64 * samples_per_column).ceil() as usize;
    let b = (start + (column + 1) as f64 * samples_per_column).ceil() as usize;
    (a.min(len), b.min(len))
}

fn value(f: &impl Fn(usize) -> f32, i: usize) -> f32 {
    let x = f(i);
    if x.is_finite() { x } else { 0.0 }
}

/// Emit the first sample, both polarity extremes in time order, and the final
/// sample of each bucket. Including both edges joins adjacent buckets faithfully.
pub fn column_trace(
    a: usize, b: usize, f: &impl Fn(usize) -> f32, mut push: impl FnMut(usize, f32),
) {
    if a >= b {
        return;
    }
    let first = value(f, a);
    let mut lo = (a, first);
    let mut hi = lo;
    let mut last = lo;
    for i in a + 1..b {
        last = (i, value(f, i));
        if last.1 < lo.1 { lo = last; }
        if last.1 > hi.1 { hi = last; }
    }
    let ext = if lo.0 < hi.0 { [lo, hi] } else { [hi, lo] };
    let mut prev = None;
    for (i, x) in [(a, first), ext[0], ext[1], last] {
        if prev != Some(i) {
            push(i, x);
            prev = Some(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_both_polarities_and_peak_order() {
        let samples = [0.1, 0.9, 0.0, -0.8, 0.2, 0.1];
        let mut points = Vec::new();
        column_trace(0, samples.len(), &|i| samples[i], |i, v| points.push((i, v)));
        assert_eq!(points, [(0, 0.1), (1, 0.9), (3, -0.8), (5, 0.1)]);
    }

    #[test]
    fn fractional_view_has_no_duplicated_or_missing_samples() {
        let ranges: Vec<_> = (0..4).map(|c| column_range(0.25, 2.5, c, 10)).collect();
        assert_eq!(ranges, [(1, 3), (3, 6), (6, 8), (8, 10)]);
        assert_eq!(column_range(0.1, 0.25, 0, 4), (1, 1));
    }

    #[test]
    fn retains_terminal_impulse_and_handles_nonfinite_input() {
        let samples = [f32::NAN, 0.0, -1.0];
        let mut points = Vec::new();
        column_trace(0, samples.len(), &|i| samples[i], |i, v| points.push((i, v)));
        assert_eq!(points, [(0, 0.0), (2, -1.0)]);
    }
}

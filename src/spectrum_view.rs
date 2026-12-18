use crate::analyzer::{Band, FftPoint};
use crate::style::*;
use nih_plug_egui::egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};

const MIN_DB: f32 = -100.0;
const MAX_DB: f32 = 6.0;
const FULL_TICKS: [f32; 10] = [20., 50., 100., 200., 500., 1000., 2000., 5000., 10000., 20000.];
const LOW_TICKS: [f32; 7] = [20., 30., 40., 60., 80., 100., 200.];

fn frequency(hz: f32) -> String {
    if hz >= 1000.0 {
        format!("{:.1} kHz", hz / 1000.0)
    } else if hz < 100.0 {
        format!("{hz:.1} Hz")
    } else {
        format!("{hz:.0} Hz")
    }
}

fn band_db(b: &Band) -> f32 {
    10.0 * ((b.left + b.right) * 0.5).max(1.0e-12).log10()
}

pub enum Display<'a> {
    Fft(&'a [FftPoint]),
    Bank(&'a [Band]),
}

/// Reduce at the display pixel density without hiding peaks that share a pixel.
fn fft_trace(fft: &[FftPoint], x: impl Fn(f32) -> f32, y: impl Fn(f32) -> f32, lo: f32, hi: f32) -> Vec<Pos2> {
    let mut points: Vec<Pos2> = Vec::new();
    for p in fft.iter().filter(|p| p.hz >= lo && p.hz <= hi && p.db.is_finite()) {
        let pos = Pos2::new(x(p.hz), y(p.db));
        if let Some(last) = points.last_mut().filter(|last| last.x.floor() == pos.x.floor()) {
            if pos.y < last.y { *last = pos; }
        } else {
            points.push(pos);
        }
    }
    points
}

pub fn draw(ui: &mut Ui, board: Rect, trace: Display<'_>, low: bool) {
    screen(ui, board);
    let plot = Rect::from_min_max(board.min + Vec2::new(56.0, 42.0), board.max - Vec2::new(26.0, 34.0));
    let p = ui.painter();
    let ink = p.with_clip_rect(plot);
    let lo = 20.0_f32;
    let hi = if low { 200.0 } else { 20_000.0 };
    let log_span = (hi / lo).ln();
    let x = |hz: f32| plot.left() + plot.width() * (hz / lo).ln() / log_span;
    let y = |db: f32| plot.bottom() - plot.height() * ((db - MIN_DB) / (MAX_DB - MIN_DB)).clamp(0.0, 1.0);
    let title = match &trace { Display::Fft(_) => "FFT SPECTRUM", Display::Bank(_) => "FILTER BANK SPECTRUM" };
    label(ui, Pos2::new(plot.left(), board.top() + 21.0), Align2::LEFT_CENTER, title, 12.0, TEXT);
    label(ui, Pos2::new(plot.right(), board.top() + 21.0), Align2::RIGHT_CENTER,
        if low { "LOW FOCUS  /  20–200 Hz" } else { "MAIN INPUT  /  20 Hz–20 kHz" }, 11.0, TEXT_DIM);
    p.rect_filled(plot, 0.0, Color32::from_rgb(17, 17, 21));
    let grid = Color32::from_rgb(38, 36, 43);
    for db in [-100.0_f32, -80., -60., -40., -20., 0.] {
        let yy = y(db);
        p.line_segment([Pos2::new(plot.left(), yy), Pos2::new(plot.right(), yy)], Stroke::new(1.0_f32, grid));
        p.text(Pos2::new(plot.left() - 9.0, yy), Align2::RIGHT_CENTER, format!("{db:.0}"), FontId::monospace(10.0), TEXT_DIM);
    }
    p.text(Pos2::new(plot.left() - 9.0, plot.top() - 10.0), Align2::RIGHT_CENTER, if matches!(&trace, Display::Bank(_)) { "RMS" } else { "dBFS" }, FontId::monospace(9.0), TEXT_DIM);
    let ticks: &[f32] = if low { &LOW_TICKS } else { &FULL_TICKS };
    for &hz in ticks {
        let xx = x(hz);
        p.line_segment([Pos2::new(xx, plot.top()), Pos2::new(xx, plot.bottom())], Stroke::new(1.0_f32, grid));
        let text = if hz >= 1000.0 { format!("{}k", (hz / 1000.0) as u32) } else { format!("{}", hz as u32) };
        p.text(Pos2::new(xx, plot.bottom() + 14.0), Align2::CENTER_CENTER, text, FontId::monospace(10.0), TEXT_DIM);
    }
    match &trace {
        Display::Fft(fft) => {
            let points = fft_trace(fft, x, y, lo, hi);
            let backdrop = alpha(PINK, 0.085);
            let mut mesh = nih_plug_egui::egui::Mesh::default();
            for pair in points.windows(2) {
                let [a, b] = [pair[0], pair[1]];
                let i = mesh.vertices.len() as u32;
                for v in [a, b, Pos2::new(b.x, plot.bottom()), Pos2::new(a.x, plot.bottom())] {
                    mesh.colored_vertex(v, backdrop);
                }
                mesh.add_triangle(i, i + 1, i + 2);
                mesh.add_triangle(i, i + 2, i + 3);
            }
            if !mesh.vertices.is_empty() { ink.add(Shape::mesh(mesh)); }
            if points.len() >= 2 { ink.add(Shape::line(points, Stroke::new(1.35_f32, PINK))); }
        }
        Display::Bank(bands) => {
            for (i, band) in bands.iter().enumerate() {
                if band.hz < lo || band.hz > hi { continue; }
                let xx = x(band.hz);
                let previous = i.checked_sub(1).map(|j| x(bands[j].hz));
                let next = bands.get(i + 1).map(|b| x(b.hz));
                let span = next.map(|v| v - xx).or_else(|| previous.map(|v| xx - v)).unwrap_or(4.0);
                let yy = y(band_db(band));
                if yy >= plot.bottom() { continue; }
                let half = (span * 0.41).max(1.0);
                let r = Rect::from_min_max(Pos2::new(xx - half, yy), Pos2::new(xx + half, plot.bottom()));
                ink.rect_filled(r, 1.0, alpha(PINK, 0.29));
                ink.line_segment([r.left_top(), r.right_top()], Stroke::new(1.2_f32, PINK));
            }
        }
    }
    let resp = ui.interact(plot, ui.id().with("spectrum-hover"), Sense::hover());
    if let Some(pointer) = resp.hover_pos() {
        let hz = lo * (log_span * ((pointer.x - plot.left()) / plot.width())).exp();
        let chosen = match &trace {
            Display::Fft(fft) => fft.iter().filter(|b| b.hz >= lo && b.hz <= hi)
                .min_by(|a,b| (a.hz - hz).abs().total_cmp(&(b.hz - hz).abs())).map(|b| (b.hz,b.db)),
            Display::Bank(bands) => bands.iter().filter(|b| b.hz >= lo && b.hz <= hi)
                .min_by(|a,b| (a.hz / hz).ln().abs().total_cmp(&(b.hz / hz).ln().abs())).map(|b| (b.hz,band_db(b))),
        };
        if let Some((hz,db)) = chosen.filter(|(_, db)| db.is_finite() && *db > MIN_DB) {
            let xx = x(hz);
            ink.line_segment([Pos2::new(xx, plot.top()), Pos2::new(xx, plot.bottom())],
                Stroke::new(1.0_f32, alpha(TEXT, 0.32)));
            ink.circle_filled(Pos2::new(xx, y(db)), 3.0, PINK);
            info_box(ui, pointer, board, &[(frequency(hz), TEXT), (format!("{db:.1} dBFS"), PINK)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pixel_reduction_keeps_the_highest_peak() {
        let points = [FftPoint{hz:100.1, db:-36.},FftPoint{hz:100.3, db:-6.},FftPoint{hz:100.8, db:-20.}];
        let p = fft_trace(&points, |x| x, |db| -db, 20., 200.);
        assert_eq!(p, [Pos2::new(100.3,6.)]);
    }
}

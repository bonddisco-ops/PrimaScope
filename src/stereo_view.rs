use crate::{analyzer::Band, style::*};
use nih_plug_egui::egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};

const LOW: f32 = 20.0;
const HIGH: f32 = 20_000.0;
const TICKS: [f32; 9] = [20., 100., 200., 500., 1000., 2000., 5000., 10000., 20000.];
const GRID: Color32 = Color32::from_rgb(38, 39, 45);
const AXIS: Color32 = Color32::from_rgb(85, 85, 94);

#[derive(Clone, Copy, Debug)]
struct Stats { width: f32, corr: Option<f32>, mid: f32, mono_db: f32, opacity: f32, warning: bool }

fn stats(band: &Band) -> Stats {
    let l = if band.left.is_finite() { band.left.max(0.) } else { 0. };
    let r = if band.right.is_finite() { band.right.max(0.) } else { 0. };
    let total = l + r;
    if !total.is_finite() || total <= 0. {
        return Stats { width: 0., corr: None, mid: 0., mono_db: f32::NEG_INFINITY, opacity: 0., warning: false };
    }
    let root = l.sqrt() * r.sqrt();
    let cross = if band.cross.is_finite() { band.cross.clamp(-root, root) } else { 0. };
    let balance = (2. * root / total).clamp(0., 1.);
    let level_db = 10. * (total * 0.5).log10();
    let opacity = ((level_db + 90.) / 42.).clamp(0., 1.);
    let corr = (balance > 0.025 && opacity > 0.).then(|| (cross / root).clamp(-1., 1.));
    // This intentionally does not mistake one-sided panning for width.
    let width = corr.map_or(0., |rho| balance * ((1. - rho) * 0.5).sqrt());
    // Mean per-channel stereo power is (L²+R²)/2. Mono output power
    // relative to it is M/(M+S), using M=(L+R)/2 and S=(L-R)/2.
    let mid = (0.5 + cross / total).clamp(0., 1.);
    let mono_db = 10. * mid.log10();
    let warning = level_db > -64. && corr.is_some_and(|rho| rho < -0.20) && mono_db < -4.;
    Stats { width, corr, mid, mono_db, opacity, warning }
}

fn unit_frequency(hz: f32) -> f32 {
    (hz.clamp(LOW, HIGH) / LOW).ln() / (HIGH / LOW).ln()
}

fn frequency_text(hz: f32) -> String {
    if hz >= 1000. { format!("{:.2} kHz", hz / 1000.) } else { format!("{hz:.1} Hz") }
}

struct Point { y: f32, stats: Stats, hz: f32 }

pub fn draw(ui: &mut Ui, rect: Rect, bands: &[Band]) {
    if rect.width() < 220. || rect.height() < 140. { return; }
    screen(ui, rect);
    let p = ui.painter().with_clip_rect(rect.shrink(2.0));
    let graph = Rect::from_min_max(rect.min + Vec2::new(65., 46.), rect.max - Vec2::new(25., 37.));
    let cx = graph.center().x;
    let span = graph.width() * 0.46;
    let y_of = |hz| graph.bottom() - unit_frequency(hz) * graph.height();
    let text = |pos, align, value: &str, size, color| p.text(pos, align, value, FontId::monospace(size), color);
    text(rect.min + Vec2::new(21., 14.), Align2::LEFT_TOP, "STEREO WIDTH", 12., TEXT);
    text(Pos2::new(cx, graph.top() - 10.), Align2::CENTER_BOTTOM, "MONO", 10., TEXT_DIM);

    for i in [0.5_f32, 1.0] {
        for x in [cx - i * span, cx + i * span] {
            p.line_segment([Pos2::new(x, graph.top()), Pos2::new(x, graph.bottom())], Stroke::new(1.0_f32, GRID));
        }
    }
    for hz in TICKS {
        let y = y_of(hz);
        let tick = if hz >= 1000. { format!("{}k", hz / 1000.) } else { format!("{hz:.0}") };
        p.line_segment([Pos2::new(graph.left(), y), Pos2::new(graph.right(), y)], Stroke::new(1.0_f32, GRID));
        text(Pos2::new(graph.left() - 9., y), Align2::RIGHT_CENTER, &tick, 11., TEXT_DIM);
    }

    let mut points: Vec<_> = bands.iter()
        .filter(|b| b.hz.is_finite() && (LOW..=HIGH).contains(&b.hz))
        .map(|b| Point { y: y_of(b.hz), stats: stats(b), hz: b.hz }).collect();
    points.sort_unstable_by(|a, b| a.hz.total_cmp(&b.hz));
    let tip = |pt: &Point, side: f32| Pos2::new(cx + side * pt.stats.width * span, pt.y);
    for pair in points.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let activity = (a.stats.opacity + b.stats.opacity) * 0.5;
        if activity <= 0. || a.y == b.y { continue; }
        let base = if a.stats.warning || b.stats.warning { AMBER } else { PINK };
        let [al, ar, bl, br] = [tip(a, -1.), tip(a, 1.), tip(b, -1.), tip(b, 1.)];
        if a.stats.width > 0. || b.stats.width > 0. {
            p.add(Shape::convex_polygon(vec![al, bl, br, ar], alpha(base, 0.24 * activity), Stroke::NONE));
        }
        let edge = Stroke::new(1.35_f32, alpha(base, 0.94 * activity));
        p.line_segment([al, bl], edge);
        if al != ar || bl != br { p.line_segment([ar, br], edge); }
    }
    p.line_segment([Pos2::new(cx, graph.top()), Pos2::new(cx, graph.bottom())], Stroke::new(1.0_f32, alpha(AXIS, 0.66)));
    text(Pos2::new(graph.left(), graph.bottom() + 16.), Align2::LEFT_CENTER, "WIDER ←  |  → WIDER", 10., TEXT_DIM);
    text(Pos2::new(graph.right(), graph.bottom() + 16.), Align2::RIGHT_CENTER, "NEGATIVE CORRELATION", 10., AMBER);
    if points.iter().all(|pt| pt.stats.opacity == 0.) {
        text(graph.center() + Vec2::new(0., 17.), Align2::CENTER_CENTER, "PLAY AUDIO TO VIEW STEREO WIDTH", 11., TEXT_DIM);
    }
    let response = ui.interact(graph, ui.id().with("stereo-profile"), Sense::hover());
    if let Some(mouse) = response.hover_pos() {
        if let Some(pt) = points.iter().min_by(|a, b| (a.y - mouse.y).abs().total_cmp(&(b.y - mouse.y).abs())) {
            if (pt.y - mouse.y).abs() > graph.height() * 0.035 { return; }
            p.line_segment([Pos2::new(graph.left(), pt.y), Pos2::new(graph.right(), pt.y)], Stroke::new(1.0_f32, AXIS));
            let s = pt.stats;
            let accent = if s.warning { AMBER } else { PINK };
            let mut lines = vec![(frequency_text(pt.hz), accent)];
            if s.opacity == 0. {
                lines.push(("NO MEASURABLE SIGNAL".into(), TEXT_DIM));
            } else {
                p.circle_filled(tip(pt, -1.), 2.5, accent);
                if s.width > 0. { p.circle_filled(tip(pt, 1.), 2.5, accent); }
                lines.push((format!("MID {:>3.0}%   SIDE {:>3.0}%", 100. * s.mid, 100. * (1. - s.mid)), TEXT));
                lines.push((s.corr.map_or_else(|| "CORRELATION  —".into(), |r| format!("CORRELATION  {r:+.2}")), TEXT));
                let mono = if s.mono_db.is_finite() { format!("{:.1} dB", s.mono_db) } else { "−∞ dB".into() };
                lines.push((format!("MONO FOLD    {mono}"), if s.warning { AMBER } else { TEXT }));
            }
            info_box(ui, mouse, rect, &lines);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn point(left: f32, right: f32, cross: f32) -> Stats { stats(&Band { hz: 1000., left, right, cross }) }
    #[test]
    fn distinguishes_width_cancellation_and_pan() {
        let mono = point(0.1, 0.1, 0.1);
        assert!(mono.width < 0.001 && mono.mono_db.abs() < 0.001 && !mono.warning);
        let wide = point(0.1, 0.1, 0.);
        assert!(wide.width > 0.65 && !wide.warning && (wide.mono_db + 3.0103).abs() < 0.001);
        let side = point(0.1, 0.1, -0.1);
        assert!(side.width > 0.999 && side.corr.unwrap() < -0.999 && side.warning && side.mid < 0.001);
        let panned = point(0.1, 0., 0.);
        assert_eq!(panned.width, 0.);
        assert!(panned.corr.is_none() && !panned.warning);
    }
    #[test]
    fn quiet_bands_do_not_flash_phase_warnings() {
        let quiet = point(1e-10, 1e-10, -1e-10);
        assert_eq!(quiet.opacity, 0.);
        assert!(!quiet.warning);
        assert_eq!(point(0., 0., 0.).width, 0.);
        assert!(!point(f32::NAN, 0., f32::INFINITY).warning);
    }
    #[test]
    fn frequency_axis_is_bounded_and_logarithmic() {
        assert_eq!(unit_frequency(5.), 0.);
        assert_eq!(unit_frequency(25_000.), 1.);
        assert!((unit_frequency(200.) - 1. / 3.).abs() < 0.00001);
        assert!((unit_frequency(2000.) - 2. / 3.).abs() < 0.00001);
    }
}

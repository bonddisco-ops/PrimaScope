use crate::analyzer::FftPoint;
use crate::spectrum_capture::Snapshot;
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

pub fn draw(ui: &mut Ui, board: Rect, trace: &[FftPoint], bank: bool, low: bool, snapshot: Option<&Snapshot>) {
    screen(ui, board);
    let plot = Rect::from_min_max(board.min + Vec2::new(56.0, 42.0), board.max - Vec2::new(26.0, 34.0));
    let p = ui.painter();
    let ink = p.with_clip_rect(plot);
    let lo = 20.0_f32;
    let hi = if low { 200.0 } else { 20_000.0 };
    let log_span = (hi / lo).ln();
    let x = |hz: f32| plot.left() + plot.width() * (hz / lo).ln() / log_span;
    let y = |db: f32| plot.bottom() - plot.height() * ((db - MIN_DB) / (MAX_DB - MIN_DB)).clamp(0.0, 1.0);
    let title=if bank {"FILTER BANK SPECTRUM"}else{"FFT SPECTRUM"};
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
    p.text(Pos2::new(plot.left() - 9.0, plot.top() - 10.0), Align2::RIGHT_CENTER, if bank { "RMS" } else { "dBFS" }, FontId::monospace(9.0), TEXT_DIM);
    let ticks: &[f32] = if low { &LOW_TICKS } else { &FULL_TICKS };
    for &hz in ticks {
        let xx = x(hz);
        p.line_segment([Pos2::new(xx, plot.top()), Pos2::new(xx, plot.bottom())], Stroke::new(1.0_f32, grid));
        let text = if hz >= 1000.0 { format!("{}k", (hz / 1000.0) as u32) } else { format!("{}", hz as u32) };
        p.text(Pos2::new(xx, plot.bottom() + 14.0), Align2::CENTER_CENTER, text, FontId::monospace(10.0), TEXT_DIM);
    }
    let bar_half = |i:usize,hz:f32| {
        let xx=x(hz);
        trace.get(i+1).map(|b| x(b.hz)-xx)
            .or_else(|| i.checked_sub(1).map(|j|xx-x(trace[j].hz))).unwrap_or(4.).mul_add(0.42,0.).max(0.75)
    };
    if bank {
        for (i,b) in trace.iter().enumerate() {
            if b.hz<lo || b.hz>hi {continue;}
            let xx=x(b.hz); let yy=y(b.db);
            if yy>=plot.bottom() {continue;}
            let half=bar_half(i,b.hz);
            let r=Rect::from_min_max(Pos2::new(xx-half,yy),Pos2::new(xx+half,plot.bottom()));
            ink.rect_filled(r,0.,alpha(PINK,0.19));
            ink.line_segment([r.left_top(),r.right_top()],Stroke::new(3.0_f32,alpha(PINK,0.085)));
            ink.line_segment([r.left_top(),r.right_top()],Stroke::new(1.05_f32,PINK));
        }
    } else {
        let points=fft_trace(trace,x,y,lo,hi);
        let mut mesh=nih_plug_egui::egui::Mesh::default();
        let backdrop=alpha(PINK,0.085);
        for pair in points.windows(2) {
            let (a,b)=(pair[0],pair[1]);
            let i=mesh.vertices.len() as u32;
            for v in [a,b,Pos2::new(b.x,plot.bottom()),Pos2::new(a.x,plot.bottom())] {mesh.colored_vertex(v,backdrop);}
            mesh.add_triangle(i,i+1,i+2);
            mesh.add_triangle(i,i+2,i+3);
        }
        if !mesh.vertices.is_empty() {ink.add(Shape::mesh(mesh));}
        if points.len()>=2 {
            ink.add(Shape::line(points.clone(),Stroke::new(4.4_f32,alpha(PINK,0.075))));
            ink.add(Shape::line(points,Stroke::new(1.35_f32,PINK)));
        }
    }
    // A captured reference uses the same axis as the live analyzer. Its
    // cyan corridor is the inner 80% of measured levels, not a fill to zero.
    if let Some(shot)=snapshot {
        let cyan=Color32::from_rgb(139,194,234);
        if bank {
            for (i,p) in shot.points.iter().enumerate() {
                if p.hz<lo || p.hz>hi || p.peak<=MIN_DB {continue;}
                let xx=x(p.hz);
                let width=shot.points.get(i+1).map(|b|x(b.hz)-xx)
                    .or_else(||i.checked_sub(1).map(|j|xx-x(shot.points[j].hz))).unwrap_or(4.);
                let half=(width*0.36).max(0.7);
                ink.rect_filled(Rect::from_min_max(Pos2::new(xx-half,y(p.p90)),Pos2::new(xx+half,y(p.p10))),
                    0.,alpha(cyan,0.29));
                ink.line_segment([Pos2::new(xx-half,y(p.peak)),Pos2::new(xx+half,y(p.peak))],
                    Stroke::new(0.9_f32,alpha(cyan,0.88)));
            }
        } else {
            let mut mesh=nih_plug_egui::egui::Mesh::default();
            let mut peaks=Vec::new();
            for pair in shot.points.windows(2) {
                let (a,b)=(&pair[0],&pair[1]);
                if b.hz<lo || a.hz>hi || a.peak.max(b.peak)<=MIN_DB {continue;}
                let (xa,xb)=(x(a.hz),x(b.hz));
                let i=mesh.vertices.len() as u32;
                for pos in [Pos2::new(xa,y(a.p90)),Pos2::new(xb,y(b.p90)),
                            Pos2::new(xb,y(b.p10)),Pos2::new(xa,y(a.p10))] {
                    mesh.colored_vertex(pos,alpha(cyan,0.23));
                }
                mesh.add_triangle(i,i+1,i+2); mesh.add_triangle(i,i+2,i+3);
                peaks.push([Pos2::new(xa,y(a.peak)),Pos2::new(xb,y(b.peak))]);
            }
            if !mesh.indices.is_empty() {ink.add(Shape::mesh(mesh));}
            for line in peaks {ink.line_segment(line,Stroke::new(1.1_f32,alpha(cyan,0.85)));}
        }
        label(ui,Pos2::new(plot.center().x,board.top()+21.),Align2::CENTER_CENTER,
            "CAPTURE  /  SHADE: 10–90%   LINE: PEAK",10.,cyan);
    }
    let resp = ui.interact(plot, ui.id().with("spectrum-hover"), Sense::hover());
    if let Some(pointer) = resp.hover_pos() {
        let hz = lo * (log_span * ((pointer.x - plot.left()) / plot.width())).exp();
        let chosen=trace.iter().filter(|p| p.hz>=lo && p.hz<=hi)
            .min_by(|a,b|(a.hz/hz).ln().abs().total_cmp(&(b.hz/hz).ln().abs()));
        let captured=snapshot.and_then(|s|s.points.iter().filter(|p|p.hz>=lo&&p.hz<=hi)
            .min_by(|a,b|(a.hz/hz).ln().abs().total_cmp(&(b.hz/hz).ln().abs())));
        if chosen.is_some() || captured.is_some() {
            let xx=x(hz);
            ink.line_segment([Pos2::new(xx,plot.top()),Pos2::new(xx,plot.bottom())],
                Stroke::new(1.0_f32,alpha(TEXT,0.32)));
            let label_hz=chosen.map(|p|p.hz).or_else(||captured.map(|p|p.hz)).unwrap_or(hz);
            let mut lines=vec![(frequency(label_hz),TEXT)];
            if let Some(p)=chosen.filter(|p|p.db>MIN_DB) {
                ink.circle_filled(Pos2::new(x(p.hz),y(p.db)),2.5,PINK);
                lines.push((format!("LIVE       {:.1} dBFS",p.db),PINK));
            }
            if let Some(p)=captured {
                let cyan=Color32::from_rgb(139,194,234);
                lines.push((format!("CAP PEAK   {:.1} dBFS",p.peak),cyan));
                lines.push((format!("CAP 10–90  {:.1} … {:.1}",p.p10,p.p90),cyan));
                lines.push((format!("SPAN       {:.1} dB",p.p90-p.p10),TEXT_DIM));
            }
            info_box(ui,pointer,board,&lines);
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

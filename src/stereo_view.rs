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
    let graph = Rect::from_min_max(rect.min + Vec2::new(62., 46.), rect.max - Vec2::new(62., 37.));
    let cx = graph.center().x;
    let span = graph.width() * 0.48;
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
        text(Pos2::new(graph.right() + 10., y), Align2::LEFT_CENTER, &tick, 11., TEXT_DIM);
    }

    let mut points: Vec<_> = bands.iter()
        .filter(|b| b.hz.is_finite() && (LOW..=HIGH).contains(&b.hz))
        .map(|b| Point { y: y_of(b.hz), stats: stats(b), hz: b.hz }).collect();
    points.sort_unstable_by(|a, b| a.hz.total_cmp(&b.hz));
    let tip = |pt: &Point, side: f32| Pos2::new(cx + side * pt.stats.width * span, pt.y);
    // Shape-preserving cubic interpolation: no new peaks between measured bands.
    let slopes: Vec<f32> = (0..points.len()).map(|i| {
        if i == 0 || i + 1 == points.len() { return 0.; }
        let (a,b,c) = (&points[i-1], &points[i], &points[i+1]);
        let (h0,h1) = (a.y - b.y, b.y - c.y);
        if h0 <= 0. || h1 <= 0. { return 0.; }
        let d0 = (b.stats.width-a.stats.width)/h0;
        let d1 = (c.stats.width-b.stats.width)/h1;
        if d0*d1 <= 0. { return 0.; }
        let (w0,w1) = (2.*h1+h0, h1+2.*h0);
        (w0+w1)/(w0/d0+w1/d1)
    }).collect();
    let mut fill = nih_plug_egui::egui::Mesh::default();
    let mut edges = Vec::with_capacity(points.len()*6);
    for (i, pair) in points.windows(2).enumerate() {
        let (a,b) = (&pair[0],&pair[1]);
        let (x0,x1) = (a.stats.width,b.stats.width);
        let h = a.y-b.y;
        if h <= 0. || a.stats.opacity+b.stats.opacity == 0. { continue; }
        let mut previous: Option<(Pos2,Pos2,f32)> = None;
        for j in 0..=6 {
            let t = j as f32/6.;
            let t2=t*t; let t3=t2*t;
            let width=((2.*t3-3.*t2+1.)*x0+(t3-2.*t2+t)*slopes[i]*h
                +(-2.*t3+3.*t2)*x1+(t3-t2)*slopes[i+1]*h).clamp(x0.min(x1),x0.max(x1));
            let activity=(1.-t)*a.stats.opacity+t*b.stats.opacity;
            let y=a.y-t*h;
            let l=Pos2::new(cx-width*span,y);
            let r=Pos2::new(cx+width*span,y);
            if let Some((pl,pr,pa))=previous {
                let warns=if j<=3 { a.stats.warning } else { b.stats.warning };
                let color=if warns { AMBER } else { PINK };
                let v=fill.vertices.len() as u32;
                for (pos,age) in [(pl,pa),(l,activity),(r,activity),(pr,pa)] {
                    fill.colored_vertex(pos,alpha(color,0.17*age));
                }
                fill.add_triangle(v,v+1,v+2);
                fill.add_triangle(v,v+2,v+3);
                edges.push((pl,pr,l,r,color,(pa+activity)*0.5));
            }
            previous=Some((l,r,activity));
        }
    }
    if !fill.indices.is_empty() { p.add(Shape::mesh(fill)); }
    // Draw continuous paths, not hundreds of overlapping capped segments.
    // Quantize opacity only for the edge so a weak band can still fade out.
    let mut offset = 0;
    while offset < edges.len() {
        let (a,b,c,d,col,opacity)=edges[offset];
        let bucket=(opacity*12.).round();
        let (mut left,mut right)=(vec![a,c],vec![b,d]);
        let mut end=offset+1;
        while let Some(&(p1,p2,q1,q2,ink,level))=edges.get(end) {
            if ink!=col || (level*12.).round()!=bucket
                || (p1-*left.last().unwrap()).length_sq()>0.01
                || (p2-*right.last().unwrap()).length_sq()>0.01 {break;}
            left.push(q1); right.push(q2); end+=1;
        }
        for (width,level) in [(5.5_f32,0.07),(2.65_f32,0.15),(1.05_f32,0.88)] {
            let stroke=Stroke::new(width,alpha(col,(bucket/12.)*level));
            p.add(Shape::line(left.clone(),stroke));
            if left!=right {p.add(Shape::line(right.clone(),stroke));}
        }
        offset=end;
    }
    p.line_segment([Pos2::new(cx, graph.top()), Pos2::new(cx, graph.bottom())], Stroke::new(1.2_f32, alpha(TEXT_DIM, 0.85)));
    text(Pos2::new(graph.left(), graph.bottom() + 16.), Align2::LEFT_CENTER, "WIDER ←  |  → WIDER", 10., TEXT_DIM);
    text(Pos2::new(graph.right(), graph.bottom() + 16.), Align2::RIGHT_CENTER, "MONO LOSS", 10., AMBER);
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

const CORR_SAMPLES: usize = 50;

#[derive(Default)]
pub struct CorrelationHistory {
    hz: Vec<f32>,
    frames: std::collections::VecDeque<Vec<Option<f32>>>,
    range: Vec<Option<(f32, f32)>>,
}

fn reliable_correlation(s: Stats) -> Option<f32> {
    if s.opacity >= 0.50 { s.corr } else { None }
}

fn percentiles(v: &mut [f32], needed: usize) -> Option<(f32, f32)> {
    if v.len() < needed { return None; }
    v.sort_unstable_by(f32::total_cmp);
    let at = |q: f32| {
        let idx=q*(v.len()-1) as f32;
        let (a,b)=(idx.floor() as usize,idx.ceil() as usize);
        v[a]+idx.fract()*(v[b]-v[a])
    };
    Some((at(0.1),at(0.9)))
}

impl CorrelationHistory {
    pub fn push(&mut self, bands: &[Band]) {
        if self.hz.len()!=bands.len() || self.hz.iter().zip(bands)
            .any(|(hz,b)|hz.to_bits()!=b.hz.to_bits()) {
            self.hz=bands.iter().map(|b|b.hz).collect();
            self.frames.clear();
            self.range=vec![None; bands.len()];
        }
        let mut frame = if self.frames.len()==CORR_SAMPLES { self.frames.pop_front().unwrap() } else { Vec::with_capacity(bands.len()) };
        frame.clear();
        frame.extend(bands.iter().map(|b|reliable_correlation(stats(b))));
        self.frames.push_back(frame);
        let needed=(self.frames.len()/4).max(5);
        let mut scratch=Vec::with_capacity(self.frames.len());
        for (i,dst) in self.range.iter_mut().enumerate() {
            scratch.clear();
            scratch.extend(self.frames.iter().filter_map(|v|v[i]));
            *dst=percentiles(&mut scratch,needed);
        }
    }

    fn bounds(&self, i: usize, hz: f32) -> Option<(f32,f32)> {
        if self.hz.get(i).map(|f|f.to_bits())!=Some(hz.to_bits()) { return None; }
        self.range.get(i).copied().flatten()
    }
}

pub fn draw_correlation(ui: &mut Ui, rect: Rect, bands: &[Band], history: &CorrelationHistory) {
    if rect.width()<220. || rect.height()<140. { return; }
    screen(ui,rect);
    let p=ui.painter().with_clip_rect(rect.shrink(2.));
    let graph=Rect::from_min_max(rect.min+Vec2::new(57.,47.),rect.max-Vec2::new(38.,51.));
    let x_of=|hz|graph.left()+unit_frequency(hz)*graph.width();
    let y_of=|v:f32|graph.center().y-graph.height()*0.5*v.clamp(-1.,1.);
    let label=|pos, align, value:&str, size,color|p.text(pos,align,value,FontId::monospace(size),color);
    label(rect.min+Vec2::new(21.,14.),Align2::LEFT_TOP,"STEREO CORRELATION",12.,TEXT);
    for v in [-1.0_f32,-0.5,0.,0.5,1.] {
        let y=y_of(v);
        let ink=if v==0. { alpha(TEXT_DIM,0.85) } else { GRID };
        p.line_segment([Pos2::new(graph.left(),y),Pos2::new(graph.right(),y)],Stroke::new(1.0_f32,ink));
        let value=if v==0. {"0".into()} else {format!("{v:+.1}")};
        label(Pos2::new(graph.left()-9.,y),Align2::RIGHT_CENTER,&value,11.,TEXT_DIM);
    }
    for hz in TICKS {
        let x=x_of(hz);
        let tick=if hz>=1000. { format!("{}k",hz/1000.) } else { format!("{hz:.0}") };
        p.line_segment([Pos2::new(x,graph.top()),Pos2::new(x,graph.bottom())],Stroke::new(1.0_f32,GRID));
        label(Pos2::new(x,graph.bottom()+8.),Align2::CENTER_TOP,&tick,11.,TEXT_DIM);
    }
    let pts:Vec<_>=bands.iter().enumerate().filter(|(_,b)|(LOW..=HIGH).contains(&b.hz))
        .map(|(i,b)|(x_of(b.hz),b.hz,reliable_correlation(stats(b)),history.bounds(i,b.hz))).collect();
    let clipped=p.with_clip_rect(graph.expand(1.));
    let color=|v:f32|if v<0. {AMBER}else{PINK};
    for pair in pts.windows(2) {
        let [(xa,_,a,ea),(xb,_,b,eb)]=[pair[0],pair[1]];
        let (Some(a),Some(b))=(a,b) else {continue;};
        if xb<=xa {continue;}
        if let (Some((a0,a1)),Some((b0,b1)))=(ea,eb) {
            for pos in [true,false] {
                let clip=|v:f32|if pos {v.max(0.)} else {v.min(0.)};
                let (a0,a1,b0,b1)=(clip(a0),clip(a1),clip(b0),clip(b1));
                if a1-a0<0.002 && b1-b0<0.002 {continue;}
                clipped.add(Shape::convex_polygon(vec![
                    Pos2::new(xa,y_of(a1)),Pos2::new(xb,y_of(b1)),Pos2::new(xb,y_of(b0)),Pos2::new(xa,y_of(a0)),
                ],alpha(if pos { PINK } else { AMBER },0.19),Stroke::NONE));
            }
        }
        let line=|p1,p2,col| {
            clipped.line_segment([p1,p2],Stroke::new(4.5_f32,alpha(col,0.09)));
            clipped.line_segment([p1,p2],Stroke::new(1.35_f32,col));
        };
        let (start,end)=(Pos2::new(xa,y_of(a)),Pos2::new(xb,y_of(b)));
        if a*b<0. {
            let zero=Pos2::new(xa+(xb-xa)*a/(a-b),y_of(0.));
            line(start,zero,color(a)); line(zero,end,color(b));
        } else { line(start,end,color(a+b)); }
    }
    label(Pos2::new(graph.left(),rect.bottom()-16.),Align2::LEFT_CENTER,"LINE · LIVE",10.,TEXT_DIM);
    label(Pos2::new(graph.right(),rect.bottom()-16.),Align2::RIGHT_CENTER,"SHADE · RECENT RANGE",10.,TEXT_DIM);
    if pts.iter().all(|pt|pt.2.is_none()) {
        label(graph.center()+Vec2::new(0.,18.),Align2::CENTER_CENTER,"NO MEASURABLE STEREO SIGNAL",11.,TEXT_DIM);
    }
    if let Some(mouse)=ui.interact(graph,ui.id().with("stereo-correlation"),Sense::hover()).hover_pos() {
        if let Some(&(x,hz,c,range))=pts.iter().min_by(|a,b|(a.0-mouse.x).abs().total_cmp(&(b.0-mouse.x).abs())) {
            if (x-mouse.x).abs()>graph.width()*0.035 {return;}
            let mut lines=vec![(frequency_text(hz),TEXT)];
            if let Some(v)=c {
                p.line_segment([Pos2::new(x,graph.top()),Pos2::new(x,graph.bottom())],Stroke::new(1.0_f32,AXIS));
                p.circle_filled(Pos2::new(x,y_of(v)),2.8,color(v));
                lines.push((format!("CORRELATION {v:+.2}"),color(v)));
                if let Some((a,b))=range {lines.push((format!("RECENT {a:+.2} … {b:+.2}"),TEXT_DIM));}
            } else {lines.push(("INSUFFICIENT STEREO SIGNAL".into(),TEXT_DIM));}
            info_box(ui,mouse,rect,&lines);
        }
    }
}

#[cfg(test)]
mod correlation_tests {
    use super::*;
    #[test]
    fn range_rejects_isolated_outlier_and_ages_out_in_silence() {
        let mut h=CorrelationHistory::default();
        let band=|cross|Band{hz:200.,left:0.1,right:0.1,cross};
        for _ in 0..20 {h.push(&[band(0.02)]);}
        h.push(&[band(-0.10)]);
        let (a,b)=h.bounds(0,200.).unwrap();
        assert!((a-0.2).abs()<1e-5 && (b-0.2).abs()<1e-5);
        for _ in 0..CORR_SAMPLES {h.push(&[Band{hz:200.,left:0.,right:0.,cross:0.}]);}
        assert!(h.bounds(0,200.).is_none());
        h.push(&[Band{hz:120.,left:0.1,right:0.,cross:0.}]);
        assert!(h.bounds(0,200.).is_none() && h.bounds(0,120.).is_none());
    }
}

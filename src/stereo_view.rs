use crate::{analyzer::Band, style::*};
use crate::plot_render::{gradient_strip, mix, smooth_points, soft_trace, surface, GRID_MAJOR, GRID_REST, MARK, ROSE};
use nih_plug_egui::egui::{Align2, Color32, FontId, Mesh, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};

const LOW: f32 = 20.0;
const HIGH: f32 = 20_000.0;
const TICKS: [f32; 9] = [20., 100., 200., 500., 1000., 2000., 5000., 10000., 20000.];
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
    surface(ui, rect);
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
            p.line_segment([Pos2::new(x, graph.top()), Pos2::new(x, graph.bottom())], Stroke::new(1.0_f32, GRID_REST));
        }
    }
    for hz in TICKS {
        let y = y_of(hz);
        let tick = if hz >= 1000. { format!("{}k", hz / 1000.) } else { format!("{hz:.0}") };
        p.line_segment([Pos2::new(graph.left(), y), Pos2::new(graph.right(), y)], Stroke::new(1.0_f32, GRID_REST));
        text(Pos2::new(graph.right() + 10., y), Align2::LEFT_CENTER, &tick, 11., MARK);
    }

    let mut points: Vec<_> = bands.iter()
        .filter(|b| b.hz.is_finite() && (LOW..=HIGH).contains(&b.hz))
        .map(|b| Point { y: y_of(b.hz), stats: stats(b), hz: b.hz }).collect();
    points.sort_unstable_by(|a, b| a.hz.total_cmp(&b.hz));
    let tip = |pt: &Point, side: f32| Pos2::new(cx + side * pt.stats.width * span, pt.y);
    let mut fill=Mesh::default();
    let mut left=Vec::new();
    let mut right=Vec::new();
    // Invert the frequency-height mapping only for curve tessellation.
    // Known mono and quiet bands stay at the center, without animation.
    let raw:Vec<_>=points.iter().map(|pt|Pos2::new(graph.bottom()-pt.y,pt.stats.width)).collect();
    for run in raw.split_inclusive(|p| !p.x.is_finite()) {
        let bins=smooth_points(run,2.8);
        let mut previous: Option<[(Pos2,Color32);7]>=None;
        for pt in bins {
            let yy=graph.bottom()-pt.x;
            let idx=points.partition_point(|a|a.y>yy);
            let (a,b)=match (idx.checked_sub(1).and_then(|j|points.get(j)),points.get(idx)) {
                (Some(a),Some(b))=>(a,b),
                (Some(a),None)=>(a,a),
                (None,Some(b))=>(b,b),
                _=>continue,
            };
            let t=((a.y-yy)/(a.y-b.y).max(1e-6)).clamp(0.,1.);
            let activity=a.stats.opacity*(1.-t)+b.stats.opacity*t;
            // Amber fades within the half-step belonging to a warning band,
            // not across the whole chart's horizontal width as a flat stripe.
            let warning=match(a.stats.warning,b.stats.warning) {
                (true,true)=>1.,
                (true,false)=>(1.-2.*t).clamp(0.,1.),
                (false,true)=>(2.*t-1.).clamp(0.,1.),
                _=>0.,
            };
            let color=mix(ROSE,AMBER,warning*warning*(3.-2.*warning));
            let radius=pt.y*span;
            let section=[(-1.,0.17),(-0.83,0.103),(-0.55,0.048),(0.,0.022),
                (0.55,0.048),(0.83,0.103),(1.,0.17)].map(|(x,l)| {
                (Pos2::new(cx+radius*x,yy),alpha(color,activity*l))
            });
            if let Some(old)=previous {gradient_strip(&mut fill,&old,&section);}
            previous=Some(section);
            left.push((Pos2::new(cx-radius,yy),color,activity));
            right.push((Pos2::new(cx+radius,yy),color,activity));
        }
    }
    if !fill.indices.is_empty() {p.add(Shape::mesh(fill));}
    soft_trace(&p,&left,3.45);
    if left.iter().zip(&right).any(|(a,b)|a.0!=b.0) {soft_trace(&p,&right,3.45);}
    p.line_segment([Pos2::new(cx, graph.top()), Pos2::new(cx, graph.bottom())], Stroke::new(1.25_f32, alpha(MARK, 0.81)));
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

fn corr_sign_paths(points:&[Pos2],zero:f32)->Vec<(bool,Vec<Pos2>)> {
    fn append(out:&mut Vec<(bool,Vec<Pos2>)>,pos:bool,a:Pos2,b:Pos2) {
        if a==b {return;}
        if let Some((sign,line))=out.last_mut() {
            if *sign==pos&&line.last().copied()==Some(a) {line.push(b);return;}
        }
        out.push((pos,vec![a,b]));
    }
    let mut out=Vec::new();
    for pair in points.windows(2) {
        let (a,b)=(pair[0],pair[1]);
        let (sa,sb)=(zero-a.y,zero-b.y);
        if sa*sb<0. {
            let mid=Pos2::new(a.x+(b.x-a.x)*sa/(sa-sb),zero);
            append(&mut out,sa>0.,a,mid);append(&mut out,sb>0.,mid,b);
        } else {append(&mut out,sa+sb>=0.,a,b);}
    }
    out
}

fn corr_gradient_ribbon(mesh:&mut Mesh,top:&[Pos2],bottom:&[Pos2],zero:f32) {
    fn at(points:&[Pos2],x:f32)->f32 {
        let i=points.partition_point(|p|p.x<x);
        if i==0 {return points[0].y;}
        if i==points.len() {return points[i-1].y;}
        let (a,b)=(points[i-1],points[i]);
        a.y+(b.y-a.y)*((x-a.x)/(b.x-a.x).max(f32::EPSILON)).clamp(0.,1.)
    }
    let mut xs:Vec<_>=top.iter().chain(bottom).map(|p|p.x).collect();
    for edge in [top,bottom] {
        for pair in edge.windows(2) {
            let (a,b)=(pair[0],pair[1]);
            if (a.y-zero)*(b.y-zero)<0. {xs.push(a.x+(b.x-a.x)*(zero-a.y)/(b.y-a.y));}
        }
    }
    xs.sort_unstable_by(f32::total_cmp);
    xs.dedup_by(|a,b|(*a-*b).abs()<0.0001);
    for pos in [true,false] {
        let col=if pos {ROSE}else{AMBER};
        let limit=|y:f32|if pos {y.min(zero)}else{y.max(zero)};
        let mut previous: Option<[(Pos2,Color32);5]>=None;
        for &x in &xs {
            let (a,b)=(at(top,x),at(bottom,x));
            let (a,b)=(limit(a.min(b)),limit(a.max(b)));
            let section=[(0.,0.025),(0.22,0.086),(0.5,0.13),(0.78,0.086),(1.,0.024)]
                .map(|(t,l)|(Pos2::new(x,a+(b-a)*t),alpha(col,l)));
            if let Some(old)=previous {gradient_strip(mesh,&old,&section);}
            previous=Some(section);
        }
    }
}

pub fn draw_correlation(ui: &mut Ui, rect: Rect, bands: &[Band], history: &CorrelationHistory) {
    if rect.width()<220. || rect.height()<140. { return; }
    surface(ui,rect);
    let p=ui.painter().with_clip_rect(rect.shrink(2.));
    let graph=Rect::from_min_max(rect.min+Vec2::new(57.,47.),rect.max-Vec2::new(38.,51.));
    let x_of=|hz|graph.left()+unit_frequency(hz)*graph.width();
    let y_of=|v:f32|graph.center().y-graph.height()*0.5*v.clamp(-1.,1.);
    let label=|pos, align, value:&str, size,color|p.text(pos,align,value,FontId::monospace(size),color);
    label(rect.min+Vec2::new(21.,14.),Align2::LEFT_TOP,"STEREO CORRELATION",12.,TEXT);
    for v in [-1.0_f32,-0.5,0.,0.5,1.] {
        let y=y_of(v);
        let ink=if v==0. {GRID_MAJOR}else{GRID_REST};
        p.line_segment([Pos2::new(graph.left(),y),Pos2::new(graph.right(),y)],Stroke::new(1.0_f32,ink));
        let value=if v==0. {"0".into()} else {format!("{v:+.1}")};
        label(Pos2::new(graph.left()-9.,y),Align2::RIGHT_CENTER,&value,11.,MARK);
    }
    for hz in TICKS {
        let x=x_of(hz);
        let tick=if hz>=1000. { format!("{}k",hz/1000.) } else { format!("{hz:.0}") };
        p.line_segment([Pos2::new(x,graph.top()),Pos2::new(x,graph.bottom())],Stroke::new(1.0_f32,GRID_REST));
        label(Pos2::new(x,graph.bottom()+8.),Align2::CENTER_TOP,&tick,11.,MARK);
    }
    let pts:Vec<_>=bands.iter().enumerate().filter(|(_,b)|(LOW..=HIGH).contains(&b.hz))
        .map(|(i,b)|(x_of(b.hz),b.hz,reliable_correlation(stats(b)),history.bounds(i,b.hz))).collect();
    let clipped=p.with_clip_rect(graph.expand(1.));
    let color=|v:f32|if v<0. {AMBER}else{ROSE};
    let zero=y_of(0.);
    let mut ribbon=Mesh::default();
    // The measured samples are retained; absent bands have no curve.
    for run in pts.split(|p|p.2.is_none()||p.3.is_none()).filter(|r|r.len()>1) {
        let top:Vec<_>=run.iter().map(|p|Pos2::new(p.0,y_of(p.3.unwrap().1))).collect();
        let bottom:Vec<_>=run.iter().map(|p|Pos2::new(p.0,y_of(p.3.unwrap().0))).collect();
        corr_gradient_ribbon(&mut ribbon,&smooth_points(&top,2.75),&smooth_points(&bottom,2.75),zero);
    }
    if !ribbon.indices.is_empty() {clipped.add(Shape::mesh(ribbon));}
    p.line_segment([Pos2::new(graph.left(),zero),Pos2::new(graph.right(),zero)],
        Stroke::new(1.1_f32,alpha(MARK,0.70)));
    for run in pts.split(|p|p.2.is_none()).filter(|r|!r.is_empty()) {
        let measured:Vec<_>=run.iter().map(|p|Pos2::new(p.0,y_of(p.2.unwrap()))).collect();
        if measured.len()==1 {
            clipped.circle_filled(measured[0],1.4,color(zero-measured[0].y));
            continue;
        }
        for (pos,line) in corr_sign_paths(&smooth_points(&measured,2.5),zero) {
            let col=if pos {ROSE}else{AMBER};
            let line:Vec<_>=line.into_iter().map(|p|(p,col,0.95)).collect();
            soft_trace(&clipped,&line,3.2);
        }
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

    #[test]
    fn line_crosses_zero_without_shifting_measured_points() {
        let p=[Pos2::new(0.,1.),Pos2::new(2.,-1.),Pos2::new(4.,-2.)];
        let paths=corr_sign_paths(&p,0.);
        assert_eq!(paths,vec![(false,vec![p[0],Pos2::new(1.,0.)]),(true,vec![Pos2::new(1.,0.),p[1],p[2]])]);
    }

}

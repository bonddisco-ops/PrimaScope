use crate::analyzer::FftPoint;
use crate::plot_render::*;
use crate::spectrum_capture::Snapshot;
use crate::style::{alpha, info_box, label, TEXT, TEXT_DIM};
use nih_plug_egui::egui::{Align2, Color32, FontId, Mesh, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};

const MIN_DB: f32 = -100.0;
const MAX_DB: f32 = 6.0;
const FULL_TICKS: [f32; 10] = [20.,50.,100.,200.,500.,1000.,2000.,5000.,10000.,20000.];
const LOW_TICKS: [f32; 7] = [20.,30.,40.,60.,80.,100.,200.];

fn frequency(hz: f32) -> String {
    if hz>=1000. {format!("{:.2} kHz",hz/1000.)} else {format!("{hz:.1} Hz")}
}

/// Keep an actual measured bin per occupied column, never a smoothed sample.
/// The highest visible peak survives and receives the same hover marker.
fn fft_columns(fft: &[FftPoint], x: impl Fn(f32)->f32, lo:f32, hi:f32)->Vec<FftPoint> {
    let mut points:Vec<FftPoint>=Vec::new();
    for &p in fft.iter().filter(|p|p.hz>=lo&&p.hz<=hi&&p.db.is_finite()) {
        if let Some(last)=points.last_mut().filter(|last| x(last.hz).floor()==x(p.hz).floor()) {
            if p.db>last.db {*last=p;}
        } else {points.push(p);}
    }
    points
}

fn level_section(x:f32, top:f32, bottom:f32, color:Color32)->[(Pos2,Color32);4] {
    [(0.,0.125),(0.17,0.073),(0.58,0.023),(1.,0.)].map(|(s,a)|
        (Pos2::new(x,top+(bottom-top)*s),alpha(color,a)))
}

fn reference_section(x:f32, top:f32, bottom:f32)->[(Pos2,Color32);5] {
    let (top,bottom)=(top.min(bottom),top.max(bottom));
    [(0.,0.11),(0.24,0.14),(0.54,0.09),(0.82,0.047),(1.,0.018)].map(|(s,a)|
        (Pos2::new(x,top+(bottom-top)*s),alpha(REFERENCE,a)))
}

pub fn draw(ui:&mut Ui, board:Rect, trace:&[FftPoint], bank:bool, low:bool, snapshot:Option<&Snapshot>) {
    surface(ui,board);
    let plot=Rect::from_min_max(board.min+Vec2::new(61.,46.),board.max-Vec2::new(38.,40.));
    let p=ui.painter();
    let ink=p.with_clip_rect(plot);
    let lo=20.0_f32;
    let hi=if low {200.0}else{20_000.0};
    let log_span=(hi/lo).ln();
    let x=|hz:f32|plot.left()+plot.width()*(hz/lo).ln()/log_span;
    let y=|db:f32|plot.bottom()-plot.height()*((db-MIN_DB)/(MAX_DB-MIN_DB)).clamp(0.,1.);
    let title=if bank {"FILTER BANK SPECTRUM"}else{"FFT SPECTRUM"};
    label(ui,Pos2::new(plot.left(),board.top()+21.),Align2::LEFT_CENTER,title,12.,TEXT);
    label(ui,Pos2::new(plot.right(),board.top()+21.),Align2::RIGHT_CENTER,
        if low {"LOW FOCUS  /  20–200 Hz"}else{"MAIN INPUT  /  20 Hz–20 kHz"},11.,TEXT_DIM);

    // Secondary grid rules stay behind the data; zero is one restrained landmark.
    for db in [-100.0_f32,-80.,-60.,-40.,-20.,0.] {
        let yy=y(db);
        p.line_segment([Pos2::new(plot.left(),yy),Pos2::new(plot.right(),yy)],
            Stroke::new(1.0_f32,if db==0. {GRID_MAJOR}else{GRID_REST}));
        p.text(Pos2::new(plot.left()-10.,yy),Align2::RIGHT_CENTER,format!("{db:.0}"),
            FontId::monospace(11.),MARK);
    }
    p.text(Pos2::new(plot.left()-10.,plot.top()-12.),Align2::RIGHT_CENTER,
        if bank {"RMS"}else{"dBFS"},FontId::monospace(10.),MARK);
    let ticks:&[f32]=if low {&LOW_TICKS}else{&FULL_TICKS};
    for &hz in ticks {
        let xx=x(hz);
        p.line_segment([Pos2::new(xx,plot.top()),Pos2::new(xx,plot.bottom())],
            Stroke::new(1.0_f32,if hz==100.||hz==1000.||hz==10000. {GRID_MAJOR}else{GRID_REST}));
        let text=if hz>=1000. {format!("{}k",(hz/1000.) as u32)}else{format!("{}",hz as u32)};
        p.text(Pos2::new(xx,plot.bottom()+15.),Align2::CENTER_CENTER,text,FontId::monospace(11.),MARK);
    }

    // Captured material is a quieter, cooler layer beneath the live signal.
    if let Some(shot)=snapshot {
        let mut ribbon=Mesh::default();
        if bank {
            for (i,b) in shot.points.iter().enumerate() {
                if b.hz<lo||b.hz>hi||b.peak<=MIN_DB {continue;}
                let xx=x(b.hz);
                let step=shot.points.get(i+1).map(|z|x(z.hz)-xx)
                    .or_else(||i.checked_sub(1).map(|j|xx-x(shot.points[j].hz))).unwrap_or(4.);
                let half=(step*0.34).max(0.7);
                gradient_strip(&mut ribbon,&reference_section(xx-half,y(b.p90),y(b.p10)),
                    &reference_section(xx+half,y(b.p90),y(b.p10)));
                ink.line_segment([Pos2::new(xx-half,y(b.peak)),Pos2::new(xx+half,y(b.peak))],
                    Stroke::new(1.0_f32,alpha(REFERENCE,0.68)));
            }
        } else {
            // Same measured frequencies in all three curves; interpolation adds
            // antialiasable geometry, not peaks or extra analysis information.
            let valid=shot.points.iter().filter(|q|q.hz>0.&&q.hz.is_finite()&&q.peak.is_finite());
            let valid:Vec<_>=valid.collect();
            let curve=|level:fn(&crate::spectrum_capture::CapturePoint)->f32| {
                smooth_points(&valid.iter().map(|q|Pos2::new(x(q.hz),y(level(q)))).collect::<Vec<_>>(),2.4)
            };
            let top=curve(|q|q.p90);
            let bottom=curve(|q|q.p10);
            for (a,b) in top.windows(2).zip(bottom.windows(2)) {
                if a[1].x<plot.left()||a[0].x>plot.right() {continue;}
                gradient_strip(&mut ribbon,&reference_section(a[0].x,a[0].y,b[0].y),
                    &reference_section(a[1].x,a[1].y,b[1].y));
            }
            if !ribbon.indices.is_empty() {ink.add(Shape::mesh(std::mem::take(&mut ribbon)));}
            let peaks:Vec<_>=curve(|q|q.peak).into_iter().map(|p|(p,REFERENCE,0.68)).collect();
            soft_trace(&ink,&peaks,2.3);
        }
        if !ribbon.indices.is_empty() {ink.add(Shape::mesh(ribbon));}
        label(ui,Pos2::new(plot.center().x,board.top()+21.),Align2::CENTER_CENTER,
            "CAPTURE  /  SHADE: 10–90%   LINE: PEAK",10.,REFERENCE);
    }

    let visible=if bank {Vec::new()} else {fft_columns(trace,x,lo,hi)};
    if bank {
        let mut body=Mesh::default();
        for (i,b) in trace.iter().enumerate() {
            if b.hz<lo||b.hz>hi {continue;}
            let xx=x(b.hz);let yy=y(b.db);
            if yy>=plot.bottom() {continue;}
            let step=trace.get(i+1).map(|z|x(z.hz)-xx)
                .or_else(||i.checked_sub(1).map(|j|xx-x(trace[j].hz))).unwrap_or(4.);
            let half=(step*0.40).max(0.7);
            gradient_strip(&mut body,&level_section(xx-half,yy,plot.bottom(),ROSE),
                &level_section(xx+half,yy,plot.bottom(),ROSE));
            ink.line_segment([Pos2::new(xx-half,yy),Pos2::new(xx+half,yy)],Stroke::new(1.1_f32,alpha(ROSE,0.88)));
        }
        if !body.indices.is_empty() {ink.add(Shape::mesh(body));}
    } else {
        let points=smooth_points(&visible.iter().map(|q|Pos2::new(x(q.hz),y(q.db))).collect::<Vec<_>>(),2.4);
        let mut body=Mesh::default();
        for pair in points.windows(2) {
            gradient_strip(&mut body,&level_section(pair[0].x,pair[0].y,plot.bottom(),ROSE),
                &level_section(pair[1].x,pair[1].y,plot.bottom(),ROSE));
        }
        if !body.indices.is_empty() {ink.add(Shape::mesh(body));}
        // The standard joined AA stroke handles dense FFT turnarounds
        // without overlapping the gradient ribbon at adjacent thin spikes.
        if points.len()>1 {
            ink.add(Shape::line(points.clone(),Stroke::new(2.8_f32,alpha(ROSE,0.052))));
            ink.add(Shape::line(points,Stroke::new(1.15_f32,alpha(ROSE,0.91))));
        }
    }

    if let Some(pointer)=ui.interact(plot,ui.id().with("spectrum-hover"),Sense::hover()).hover_pos() {
        let hz=lo*(log_span*((pointer.x-plot.left())/plot.width())).exp();
        let bins=if bank {trace}else{visible.as_slice()};
        let chosen=bins.iter().filter(|p|p.hz>=lo&&p.hz<=hi)
            .min_by(|a,b|(a.hz/hz).ln().abs().total_cmp(&(b.hz/hz).ln().abs()));
        let captured=snapshot.and_then(|s|s.points.iter().filter(|p|p.hz>=lo&&p.hz<=hi)
            .min_by(|a,b|(a.hz/hz).ln().abs().total_cmp(&(b.hz/hz).ln().abs())));
        if let Some(f)=chosen.map(|p|p.hz).or_else(||captured.map(|p|p.hz)) {
            let xx=x(f);
            ink.line_segment([Pos2::new(xx,plot.top()),Pos2::new(xx,plot.bottom())],Stroke::new(1.0_f32,alpha(TEXT,0.38)));
            let mut lines=vec![(frequency(f),TEXT)];
            if let Some(p)=chosen.filter(|p|p.db>MIN_DB) {
                ink.circle_filled(Pos2::new(x(p.hz),y(p.db)),2.65,ROSE);
                lines.push((format!("LIVE       {:.1} dBFS",p.db),ROSE));
            }
            if let Some(p)=captured {
                if (p.hz/f-1.).abs()>0.005 {lines.push((format!("CAPTURE    {}",frequency(p.hz)),REFERENCE));}
                if p.peak>MIN_DB {ink.circle_stroke(Pos2::new(x(p.hz),y(p.peak)),2.6,Stroke::new(1.1_f32,REFERENCE));}
                lines.push((format!("CAP PEAK   {:.1} dBFS",p.peak),REFERENCE));
                lines.push((format!("CAP 10–90  {:.1} … {:.1}",p.p10,p.p90),REFERENCE));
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
    fn pixel_reduction_keeps_the_exact_peak_for_the_hover_dot() {
        let points=[FftPoint{hz:100.1,db:-36.},FftPoint{hz:100.3,db:-6.},FftPoint{hz:100.8,db:-20.}];
        let p=fft_columns(&points,|x|x,20.,200.);
        assert_eq!(p.len(),1);
        assert_eq!((p[0].hz,p[0].db),(100.3,-6.));
    }
}

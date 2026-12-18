//! Presentation-only plot primitives. All coordinates passed to the hover
//! and measurement code still come directly from the analyzer.
use crate::style::{alpha, screen};
use nih_plug_egui::egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, Ui, Vec2};

pub const GRID_MAJOR: Color32 = Color32::from_rgb(46, 45, 53);
pub const GRID_REST: Color32 = Color32::from_rgb(34, 33, 40);
pub const MARK: Color32 = Color32::from_rgb(171, 166, 181);
pub const ROSE: Color32 = Color32::from_rgb(240, 125, 167);
pub const REFERENCE: Color32 = Color32::from_rgb(126, 173, 204);

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t=t.clamp(0.,1.);
    let f=|a:u8,b:u8|(a as f32+(b as f32-a as f32)*t).round() as u8;
    Color32::from_rgb(f(a.r(),b.r()),f(a.g(),b.g()),f(a.b(),b.b()))
}

/// Place two equally spaced cross-sections into a single vertex-colored strip.
pub fn gradient_strip(mesh: &mut Mesh, a: &[(Pos2, Color32)], b: &[(Pos2, Color32)]) {
    if a.len()!=b.len() || a.len()<2 {return;}
    let start=mesh.vertices.len() as u32;
    for (&(pa,ca), &(pb,cb)) in a.iter().zip(b) {
        mesh.colored_vertex(pa,ca);
        mesh.colored_vertex(pb,cb);
    }
    for i in 0..a.len() as u32 - 1 {
        let j=start+2*i;
        mesh.add_triangle(j,j+1,j+3);
        mesh.add_triangle(j,j+3,j+2);
    }
}

/// Subtle raised bevel around a progressively darker, non-flat screen.
pub fn surface(ui: &Ui, rect: Rect) {
    screen(ui,rect);
    let inner=rect.shrink(3.0);
    if inner.width()<32. || inner.height()<32. {return;}
    let mut mesh=Mesh::default();
    let row=|t:f32, outer:u8, center:u8| {
        let y=inner.top()+t*inner.height();
        [0.,0.25,0.65,1.].map(|s| {
            let v=if s==0. || s==1. {outer}else{center};
            (Pos2::new(inner.left()+s*inner.width(),y),Color32::from_rgb(v,v,v+4))
        })
    };
    let rows=[row(0.,17,23),row(0.14,16,19),row(0.60,12,15),row(1.,11,14)];
    for p in rows.windows(2) {gradient_strip(&mut mesh,&p[0],&p[1]);}
    ui.painter().add(Shape::mesh(mesh));
}

/// Piecewise cubic Hermite interpolation with monotonic tangents and clamped
/// segment extrema. Every original vertex, including a narrow peak, is kept.
pub fn smooth_points(points: &[Pos2], step: f32) -> Vec<Pos2> {
    if points.len()<3 {return points.to_vec();}
    let step=step.max(0.75);
    let slope=|i:usize| {
        if i==0 || i+1==points.len() {return 0.;}
        let (a,b,c)=(points[i-1],points[i],points[i+1]);
        let (h0,h1)=(b.x-a.x,c.x-b.x);
        if h0<=0. || h1<=0. {return 0.;}
        let (d0,d1)=((b.y-a.y)/h0,(c.y-b.y)/h1);
        if !d0.is_finite() || !d1.is_finite() || d0*d1<=0. {return 0.;}
        let (a,b)=(2.*h1+h0,h1+2.*h0);
        (a+b)/(a/d0+b/d1)
    };
    let slopes: Vec<_>=(0..points.len()).map(slope).collect();
    let mut out=Vec::with_capacity(points.len());
    out.push(points[0]);
    for (i,p) in points.windows(2).enumerate() {
        let (a,b)=(p[0],p[1]);
        let h=b.x-a.x;
        let count=((h/step).ceil() as usize).clamp(1,64);
        for j in 1..count {
            let t=j as f32/count as f32;
            let t2=t*t; let t3=t2*t;
            let y=((2.*t3-3.*t2+1.)*a.y+(t3-2.*t2+t)*h*slopes[i]
                +(-2.*t3+3.*t2)*b.y+(t3-t2)*h*slopes[i+1]).clamp(a.y.min(b.y),a.y.max(b.y));
            out.push(Pos2::new(a.x+h*t,y));
        }
        out.push(b);
    }
    out
}

/// A single continuous antialiased ribbon prevents bright caps at each sample.
/// The pink core stays narrow even though the outer falloff spans a few pixels.
pub fn soft_trace(p: &Painter, points: &[(Pos2,Color32,f32)], width: f32) {
    if points.len()<2 {return;}
    let row=|i:usize| {
        let (pos,color,opacity)=points[i];
        let tangent=points[(i+1).min(points.len()-1)].0-points[i.saturating_sub(1)].0;
        let direction=if tangent.length_sq()>1e-9 {tangent.normalized()} else {Vec2::X};
        let normal=Vec2::new(-direction.y,direction.x)*width;
        [(-1.,0.),(-0.54,0.075),(-0.23,0.33),(-0.09,0.92),(0.09,0.92),(0.23,0.33),(0.54,0.075),(1.,0.)]
            .map(|(t,a)|(pos+normal*t,alpha(color,a*opacity)))
    };
    let mut mesh=Mesh::default();
    let mut a=row(0);
    for i in 1..points.len() {
        let b=row(i);
        gradient_strip(&mut mesh,&a,&b);
        a=b;
    }
    p.add(Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drawing_keeps_exact_vertices_and_never_adds_extrema() {
        let input=[Pos2::new(0.,4.),Pos2::new(100.,48.),Pos2::new(205.,2.),Pos2::new(276.,18.)];
        let output=smooth_points(&input,2.);
        assert!(input.iter().all(|p|output.contains(p)));
        for segment in input.windows(2) {
            for p in output.iter().filter(|p|(segment[0].x..=segment[1].x).contains(&p.x)) {
                assert!((segment[0].y.min(segment[1].y)..=segment[0].y.max(segment[1].y)).contains(&p.y));
            }
        }
    }
}

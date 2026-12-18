use nih_plug::prelude::*;
use nih_plug_egui::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect,
    Response, Sense, Shape, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
};
use std::f32::consts::PI;

pub const PINK: Color32 = Color32::from_rgb(230, 118, 157);
pub const PINK_DIM: Color32 = Color32::from_rgb(158, 81, 111);
pub const CYAN: Color32 = Color32::from_rgb(124, 200, 207);
pub const AMBER: Color32 = Color32::from_rgb(223, 177, 112);
pub const TEXT: Color32 = Color32::from_rgb(215, 213, 220);
pub const TEXT_DIM: Color32 = Color32::from_rgb(151, 149, 159);
pub const SCREEN_BG: Color32 = Color32::from_rgb(14, 14, 17);

pub fn alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

pub fn metal_texture(ctx: &egui::Context) -> TextureHandle {
    let (w, h) = (512usize, 512usize);
    let mut seed = 0x1234_5678u32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed as f32 / u32::MAX as f32) - 0.5
    };
    // Fine bead-blasted grain; broad lighting is painted separately.
    let mut pixels = Vec::with_capacity(w * h);
    for _ in 0..h {
        for _x in 0..w {
            let v = (34.0 + rnd() * 7.0) as u8;
            pixels.push(Color32::from_rgb(v, v, v.saturating_add(2)));
        }
    }
    let img = ColorImage { size: [w, h], pixels };
    ctx.load_texture("metal", img, TextureOptions::LINEAR_REPEAT)
}

pub fn logo_texture(ctx: &egui::Context) -> Option<TextureHandle> {
    let bytes: &[u8] = include_bytes!("../assets/logo.png");
    let decoder = png::Decoder::new(bytes);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let img = ColorImage::from_rgba_unmultiplied(
        [info.width as usize, info.height as usize],
        &buf[..info.buffer_size()],
    );
    Some(ctx.load_texture("logo", img, TextureOptions::LINEAR))
}

pub fn draw_background(ui: &Ui, rect: Rect, metal: &TextureHandle) {
    let p = ui.painter();
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(rect.width() / 512.0, rect.height() / 512.0));
    p.image(metal.id(), rect, uv, Color32::WHITE);
    let mut light = egui::Mesh::default();
    for (pos, color) in [
        (rect.left_top(), alpha(Color32::WHITE, 0.045)),
        (rect.right_top(), alpha(Color32::BLACK, 0.13)),
        (rect.right_bottom(), alpha(Color32::BLACK, 0.47)),
        (rect.left_bottom(), alpha(Color32::BLACK, 0.25)),
    ] {
        light.colored_vertex(pos, color);
    }
    light.add_triangle(0, 1, 2);
    light.add_triangle(0, 2, 3);
    p.add(Shape::mesh(light));
    let header = Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.top() + 65.0));
    p.rect_filled(header, 0.0, Color32::from_rgb(20, 20, 23));
    p.line_segment([header.left_bottom(), header.right_bottom()], Stroke::new(1.0_f32, Color32::from_rgb(53, 51, 57)));
}

pub fn panel(ui: &Ui, rect: Rect, radius: f32) {
    let p = ui.painter();
    p.rect_filled(rect.translate(Vec2::new(0.0, 2.0)), radius, alpha(Color32::BLACK, 0.64));
    p.rect_filled(rect, radius, Color32::from_rgb(24, 24, 28));
    p.rect_stroke(rect, radius, Stroke::new(1.0_f32, Color32::from_rgb(55, 53, 61)), StrokeKind::Inside);
}

pub fn screen(ui: &Ui, rect: Rect) {
    let p = ui.painter();
    p.rect_filled(rect.expand(3.0), 11.0, Color32::from_rgb(55, 53, 60));
    p.rect_filled(rect.expand(1.0), 9.0, Color32::from_rgb(8, 8, 10));
    p.rect_filled(rect, 8.0, SCREEN_BG);
    p.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, Color32::from_rgb(35, 34, 40)), StrokeKind::Inside);
}

/// Compact Outlaw-style button. Active state uses an inset accent, not a glow.
pub fn pill(ui: &mut Ui, rect: Rect, text: &str, active: bool) -> Response {
    let resp = ui.interact(rect, ui.id().with(("pill", rect.min.x as i32, rect.min.y as i32)), Sense::click());
    let p = ui.painter();
    let r = 5.0;
    let hovered = resp.hovered() || resp.has_focus();
    let fill = match (active, hovered) {
        (true, true) => Color32::from_rgb(66, 42, 55),
        (true, false) => Color32::from_rgb(50, 33, 43),
        (false, true) => Color32::from_rgb(45, 44, 50),
        (false, false) => Color32::from_rgb(26, 26, 30),
    };
    p.rect_filled(rect.translate(Vec2::new(0.0, 1.0)), r, alpha(Color32::BLACK, 0.65));
    p.rect_filled(rect, r, fill);
    p.rect_stroke(rect, r, Stroke::new(1.0_f32, if active { PINK_DIM } else { Color32::from_rgb(60, 58, 66) }), StrokeKind::Inside);
    let color = if active { Color32::from_rgb(251, 175, 201) } else if hovered { Color32::WHITE } else { TEXT };
    p.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), color);
    resp
}

pub fn label(ui: &Ui, pos: Pos2, align: Align2, text: &str, size: f32, color: Color32) -> Rect {
    ui.painter().text(pos, align, text, FontId::proportional(size), color)
}

pub fn value_pill(ui: &Ui, center: Pos2, text: &str, color: Color32) {
    let p = ui.painter();
    let galley = p.layout_no_wrap(text.to_owned(), FontId::monospace(11.0), color);
    let size = galley.size() + Vec2::new(14.0, 6.0);
    let rect = Rect::from_center_size(center, size);
    p.rect_filled(rect, 4.0, Color32::from_rgba_unmultiplied(10, 10, 12, 230));
    p.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, alpha(color, 0.24)), StrokeKind::Inside);
    p.galley(rect.min + Vec2::new(7.0, 3.0), galley, color);
}

/// Tooltip-style box with several lines, kept inside `bounds`.
pub fn info_box(ui: &Ui, anchor: Pos2, bounds: Rect, lines: &[(String, Color32)]) {
    let p = ui.painter();
    let galleys: Vec<_> = lines
        .iter()
        .map(|(t, c)| p.layout_no_wrap(t.clone(), FontId::monospace(11.5), *c))
        .collect();
    let w = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + 16.0;
    let h = galleys.iter().map(|g| g.size().y + 2.0).sum::<f32>() + 10.0;
    let mut min = anchor + Vec2::new(16.0, 16.0);
    if min.x + w > bounds.right() - 4.0 {
        min.x = anchor.x - w - 16.0;
    }
    if min.y + h > bounds.bottom() - 4.0 {
        min.y = anchor.y - h - 16.0;
    }
    let rect = Rect::from_min_size(min, Vec2::new(w, h));
    p.rect_filled(rect, CornerRadius::same(8), Color32::from_rgba_unmultiplied(12, 12, 14, 235));
    p.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0_f32, Color32::from_rgb(65, 62, 71)), StrokeKind::Inside);
    let mut y = rect.top() + 5.0;
    for g in galleys {
        let gh = g.size().y;
        p.galley(Pos2::new(rect.left() + 8.0, y), g, Color32::WHITE);
        y += gh + 2.0;
    }
}

fn arc_points(c: Pos2, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    let steps = (((a1 - a0).abs() / (PI / 48.0)).ceil() as usize).max(2);
    (0..=steps)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / steps as f32;
            c + Vec2::new(a.cos(), a.sin()) * r
        })
        .collect()
}

const KNOB_START: f32 = PI * 0.75;
const KNOB_SWEEP: f32 = PI * 1.5;

#[derive(Clone, Copy)]
pub enum KnobDrag {
    Normalized,
    /// Ratio is most useful near 1:1. A logarithmic mouse taper puts its
    /// first 0.1 step within about 4 pixels, without changing host automation.
    Ratio,
}

impl KnobDrag {
    fn position(self, param: &FloatParam) -> f32 {
        match self {
            Self::Normalized => param.unmodulated_normalized_value(),
            Self::Ratio => param.unmodulated_plain_value().max(1.0).ln() / 20.0_f32.ln(),
        }
    }

    fn value(self, position: f32, param: &FloatParam) -> f32 {
        let normalized = match self {
            Self::Normalized => position,
            Self::Ratio => param.preview_normalized(20.0_f32.powf(position)),
        };
        param.preview_plain(normalized)
    }
}

/// Machined rim, dark cap and fine position mark.
pub fn knob(ui: &mut Ui, center: Pos2, radius: f32, name: &str, param: &FloatParam, taper: KnobDrag, setter: &ParamSetter) {
    let hit = Rect::from_center_size(center, Vec2::splat(radius * 2.4));
    let resp = ui.interact(hit, ui.id().with(("knob", name)), Sense::click_and_drag());

    // Keep a continuous target for the gesture. Reading back the
    // snapped automation value every frame discards small deltas near steps.
    let drag_id = resp.id.with("continuous-drag");
    if resp.double_clicked_by(egui::PointerButton::Primary) {
        setter.begin_set_parameter(param);
        setter.set_parameter(param, param.default_plain_value());
        setter.end_set_parameter(param);
    } else {
        if resp.drag_started_by(egui::PointerButton::Primary) {
            setter.begin_set_parameter(param);
            ui.data_mut(|d| d.insert_temp(drag_id, taper.position(param)));
        }
        if resp.dragged_by(egui::PointerButton::Primary) {
            let fine = ui.input(|i| i.modifiers.shift);
            let delta = -resp.drag_delta().y / if fine { 1200.0 } else { 220.0 };
            let target = ui.data_mut(|d| {
                let previous = d.get_temp::<f32>(drag_id).unwrap_or_else(|| taper.position(param));
                let next = (previous + delta).clamp(0.0, 1.0);
                d.insert_temp(drag_id, next);
                next
            });
            let value = taper.value(target, param);
            if value != param.unmodulated_plain_value() {
                setter.set_parameter(param, value);
            }
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) {
            ui.data_mut(|d| d.remove::<f32>(drag_id));
            setter.end_set_parameter(param);
        }
    }

    let norm = param.unmodulated_normalized_value();
    let p = ui.painter();
    let ring_r = radius + 6.0;
    p.add(Shape::line(arc_points(center, ring_r, KNOB_START, KNOB_START + KNOB_SWEEP), Stroke::new(2.0_f32, Color32::from_rgb(59, 56, 64))));
    if norm > 0.002 {
        p.add(Shape::line(arc_points(center, ring_r, KNOB_START, KNOB_START + KNOB_SWEEP * norm), Stroke::new(1.6_f32, PINK)));
    }

    p.circle_filled(center + Vec2::new(0.0, 3.0), radius + 1.5, alpha(Color32::BLACK, 0.72));
    p.circle_filled(center, radius, Color32::from_rgb(34, 34, 39));
    p.circle_stroke(center, radius, Stroke::new(1.0_f32, Color32::from_rgb(74, 72, 80)));
    for i in 0..64 {
        let a = i as f32 / 64.0 * PI * 2.0;
        let dir = Vec2::new(a.cos(), a.sin());
        let shade = (55.0 - dir.y * 17.0) as u8;
        p.line_segment([center + dir * (radius - 3.8), center + dir * (radius - 1.5)], Stroke::new(0.65_f32, Color32::from_gray(shade)));
    }
    let cap = radius - 5.5;
    p.circle_filled(center, cap + 1.0, Color32::from_rgb(12, 12, 15));
    let mut face = egui::Mesh::default();
    face.colored_vertex(center, Color32::from_rgb(39, 38, 44));
    for i in 0..=64 {
        let a = i as f32 / 64.0 * PI * 2.0;
        let dir = Vec2::new(a.cos(), a.sin());
        let v = (36.0 - dir.y * 14.0 - dir.x * 5.0) as u8;
        face.colored_vertex(center + dir * cap, Color32::from_rgb(v, v, v + 5));
        if i > 0 {
            face.add_triangle(0, i, i + 1);
        }
    }
    p.add(Shape::mesh(face));
    let a = KNOB_START + KNOB_SWEEP * norm;
    let dir = Vec2::new(a.cos(), a.sin());
    p.line_segment([center + dir * (cap - 8.0), center + dir * (cap - 2.5)], Stroke::new(1.6_f32, TEXT));

    label(ui, center + Vec2::new(0.0, ring_r + 17.0), Align2::CENTER_CENTER, name, 11.0, TEXT);
    let active = resp.hovered() || resp.dragged();
    value_pill(ui, center + Vec2::new(0.0, ring_r + 38.0), &param.to_string(), if active { Color32::WHITE } else { TEXT_DIM });
}

#[cfg(test)]
mod knob_tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MockHost {
        values: Mutex<Vec<f32>>,
    }
    impl GuiContext for MockHost {
        fn plugin_api(&self) -> PluginApi { PluginApi::Clap }
        fn request_resize(&self) -> bool { false }
        unsafe fn raw_begin_set_parameter(&self, _: ParamPtr) {}
        unsafe fn raw_set_parameter_normalized(&self, _: ParamPtr, value: f32) {
            self.values.lock().unwrap().push(value);
        }
        unsafe fn raw_end_set_parameter(&self, _: ParamPtr) {}
        fn get_state(&self) -> PluginState { unreachable!() }
        fn set_state(&self, _: PluginState) {}
    }

    #[test]
    fn ratio_leaves_one_to_one_after_small_mouse_movements() {
        let ratio = FloatParam::new("Ratio", 1.0,
            FloatRange::Skewed { min: 1.0, max: 20.0, factor: FloatRange::skew_factor(-1.5) })
            .with_step_size(0.1);
        assert_eq!(KnobDrag::Ratio.value(0.0, &ratio), 1.0);
        assert!(KnobDrag::Ratio.value(4.0 / 220.0, &ratio) > 1.0);
        let ctx = egui::Context::default();
        let host = MockHost::default();
        let mut tick = 0;
        let mut frame = |events| {
            tick += 1;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(300.0))),
                time: Some(tick as f64 / 60.0),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    knob(ui, Pos2::new(150.0, 140.0), 25.0, "RATIO", &ratio, KnobDrag::Ratio,
                        &ParamSetter::new(&host));
                });
            });
        };
        let p = Pos2::new(150.0, 140.0);
        frame(vec![]);
        frame(vec![egui::Event::PointerMoved(p), egui::Event::PointerButton {
            pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE,
        }]);
        // Each frame's movement is too small on its own to advance a snapped step.
        for step in 1..=14 {
            frame(vec![egui::Event::PointerMoved(p - Vec2::new(0.0, step as f32))]);
        }
        assert!(host.values.lock().unwrap().iter().any(|&n| ratio.preview_plain(n) >= 1.1));
    }
}

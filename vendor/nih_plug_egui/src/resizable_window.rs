//! Resizable window wrapper for Egui editor.

use egui_baseview::egui::emath::GuiRounding;
use egui_baseview::egui::{InnerResponse, UiBuilder};

use crate::egui::{pos2, CentralPanel, Context, Id, Rect, Response, Sense, Ui, Vec2};
use crate::EguiState;

/// Adds a corner to the plugin window that can be dragged in order to resize it.
/// Resizing happens through plugin API, hence a custom implementation is needed.
pub struct ResizableWindow {
    id: Id,
    min_size: Vec2,
}

impl ResizableWindow {
    pub fn new(id_source: impl std::hash::Hash) -> Self {
        Self {
            id: Id::new(id_source),
            min_size: Vec2::splat(16.0),
        }
    }

    /// Won't shrink to smaller than this
    #[inline]
    pub fn min_size(mut self, min_size: impl Into<Vec2>) -> Self {
        self.min_size = min_size.into();
        self
    }

    pub fn show<R>(
        self,
        context: &Context,
        egui_state: &EguiState,
        add_contents: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<R> {
        CentralPanel::default().frame(crate::egui::Frame::NONE).show(context, move |ui| {
            let ui_rect = ui.clip_rect();
            let mut content_ui =
                ui.new_child(UiBuilder::new().max_rect(ui_rect).layout(*ui.layout()));

            let ret = add_contents(&mut content_ui);

            let corner_size = Vec2::splat(ui.visuals().resize_corner_size);
            let corner_rect = Rect::from_min_size(ui_rect.max - corner_size, corner_size);

            let corner_response = ui.interact(corner_rect, self.id.with("corner"), Sense::drag())
                .on_hover_and_drag_cursor(crate::egui::CursorIcon::ResizeNwSe);
            let offset_id = corner_response.id.with("resize-offset");
            if corner_response.drag_started() {
                let press = ui.input(|i| i.pointer.press_origin());
                if let Some(press) = press {
                    ui.data_mut(|d| d.insert_temp(offset_id, ui_rect.max - press));
                }
            }
            if corner_response.dragged() {
                if let Some(pointer_pos) = corner_response.interact_pointer_pos() {
                    let offset = ui.data(|d| d.get_temp::<Vec2>(offset_id)).unwrap_or(Vec2::ZERO);
                    let desired_size = (pointer_pos - ui_rect.min + offset)
                        .max(self.min_size)
                        .min(Vec2::new(2800.0, 1800.0));
                    egui_state.set_requested_size((desired_size.x.round() as u32, desired_size.y.round() as u32));
                }
            }
            if corner_response.drag_stopped() {
                ui.data_mut(|d| d.remove::<Vec2>(offset_id));
            }

            paint_resize_corner(&content_ui, &corner_response);

            ret
        })
    }
}

pub fn paint_resize_corner(ui: &Ui, response: &Response) {
    let stroke = ui.style().interact(response).fg_stroke;

    let painter = ui.painter();
    let rect = response.rect.translate(-Vec2::splat(2.0)); // move away from the corner
    let cp = rect.max.round_to_pixels(painter.pixels_per_point());

    let mut w = 2.0;

    while w <= rect.width() && w <= rect.height() {
        painter.line_segment([pos2(cp.x - w, cp.y), pos2(cp.x, cp.y - w)], stroke);
        w += 4.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::egui::{Event, Modifiers, PointerButton, Pos2, RawInput};

    #[test]
    fn corner_drag_requests_larger_native_dimensions_without_jump() {
        let ctx = Context::default();
        let state = EguiState::from_size(1100, 760);
        let mut tick = 0;
        let mut frame = |events| {
            tick += 1;
            let _ = ctx.run(RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100.0, 760.0))),
                time: Some(tick as f64 / 60.0),
                events,
                ..Default::default()
            }, |ctx| {
                ResizableWindow::new("grip-test").min_size(Vec2::new(950.0, 560.0)).show(ctx, &state, |_| {});
            });
        };
        let p = Pos2::new(1094.0, 754.0);
        frame(vec![]);
        frame(vec![Event::PointerMoved(p), Event::PointerButton {
            pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE,
        }]);
        frame(vec![Event::PointerMoved(p + Vec2::new(100.0, 70.0))]);
        assert_eq!(state.requested_size.load(), Some((1200, 830)));
        // The GUI must not commit the size by itself before the host approves it.
        assert_eq!(state.size(), (1100, 760));
    }
}

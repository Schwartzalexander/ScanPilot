//! Consistent, font-independent title-bar controls.
use crate::ui_text::tr;
use eframe::egui;

pub(super) const CONTROL_HEIGHT: f32 = 26.0;

pub(super) fn title_text(text: &str) -> egui::RichText {
    egui::RichText::new(text).size(18.0)
}

pub(super) fn title_spacing(ui: &mut egui::Ui) {
    ui.spacing_mut().interact_size.y = CONTROL_HEIGHT;
    ui.spacing_mut().button_padding.y = 2.0;
}

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Minimize,
    Maximize,
    Restore,
    Close,
    Pause(bool),
}

pub(super) fn button(ui: &mut egui::Ui, icon: Icon, label: &str) -> egui::Response {
    let size = match icon {
        Icon::Pause(_) => egui::vec2(28.0, CONTROL_HEIGHT),
        _ => egui::vec2(36.0, CONTROL_HEIGHT),
    };
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let visuals = ui.style().interact(&response);
    let paused = matches!(icon, Icon::Pause(true));
    let close_hover =
        matches!(icon, Icon::Close) && (response.hovered() || response.is_pointer_button_down_on());
    let fill = if close_hover {
        egui::Color32::from_rgb(196, 43, 52)
    } else if paused {
        egui::Color32::from_rgb(242, 176, 52)
    } else if response.hovered() || response.has_focus() {
        visuals.bg_fill
    } else {
        ui.visuals().widgets.inactive.weak_bg_fill
    };
    ui.painter().rect_filled(rect.shrink(1.0), 5.0, fill);
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.shrink(1.0),
            5.0,
            ui.visuals().selection.stroke,
            egui::StrokeKind::Inside,
        );
    }
    let color = if close_hover {
        egui::Color32::WHITE
    } else if paused {
        egui::Color32::from_rgb(46, 32, 8)
    } else {
        ui.visuals().text_color()
    };
    let stroke = egui::Stroke::new(1.5_f32, color);
    let r = egui::Rect::from_center_size(rect.center(), egui::vec2(12.0, 12.0));
    match icon {
        Icon::Minimize => {
            ui.painter().hline(r.x_range(), r.center().y, stroke);
        }
        Icon::Maximize => {
            ui.painter()
                .rect_stroke(r, 0.0, stroke, egui::StrokeKind::Inside);
        }
        Icon::Restore => {
            let front = r.translate(egui::vec2(-1.5, 1.5)).shrink(1.5);
            let back = front.translate(egui::vec2(3.0, -3.0));
            ui.painter()
                .line_segment([back.left_top(), back.right_top()], stroke);
            ui.painter()
                .line_segment([back.right_top(), back.right_bottom()], stroke);
            ui.painter()
                .rect_stroke(front, 0.0, stroke, egui::StrokeKind::Inside);
        }
        Icon::Close => {
            ui.painter()
                .line_segment([r.left_top(), r.right_bottom()], stroke);
            ui.painter()
                .line_segment([r.right_top(), r.left_bottom()], stroke);
        }
        Icon::Pause(_) => {
            for x in [-3.5, 3.5] {
                ui.painter().rect_filled(
                    egui::Rect::from_center_size(
                        r.center() + egui::vec2(x, 0.0),
                        egui::vec2(3.0, 14.0),
                    ),
                    1.0,
                    color,
                );
            }
        }
    }
    response
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn window_controls(ui: &mut egui::Ui, ctx: &egui::Context) -> [egui::Rect; 3] {
    ui.spacing_mut().item_spacing.x = 0.0;
    let close = button(ui, Icon::Close, tr("Close window"));
    if close.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    let maximize = button(
        ui,
        if maximized {
            Icon::Restore
        } else {
            Icon::Maximize
        },
        tr(if maximized {
            "Restore window"
        } else {
            "Maximize window"
        }),
    );
    if maximize.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
    let minimize = button(ui, Icon::Minimize, tr("Minimize window"));
    if minimize.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }
    [close.rect, maximize.rect, minimize.rect]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_controls_have_identical_sizes_and_touch_the_right_edge() {
        let ctx = egui::Context::default();
        for width in [760.0, 1440.0] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 600.0),
                )),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::TopBottomPanel::top("test-title")
                    .frame(egui::Frame::NONE.inner_margin(3))
                    .show(ctx, |ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let [close, maximize, minimize] = window_controls(ui, ctx);
                            assert_eq!(close.size(), egui::vec2(36.0, CONTROL_HEIGHT));
                            assert_eq!(close.size(), maximize.size());
                            assert_eq!(close.size(), minimize.size());
                            assert_eq!(close.right(), width - 3.0);
                            assert_eq!(close.left(), maximize.right());
                            assert_eq!(maximize.left(), minimize.right());
                            assert_eq!(close.top(), minimize.top());
                        });
                    });
            });
        }
    }

    #[test]
    fn title_text_and_all_buttons_share_height_and_vertical_alignment() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::TopBottomPanel::top("title-alignment").show(ctx, |ui| {
                title_spacing(ui);
                ui.horizontal(|ui| {
                    let menu = ui.menu_button(title_text("ScanPilot").strong(), |_| {});
                    let inbox = ui.selectable_label(true, title_text("Posteingang"));
                    let archive = ui.selectable_label(false, title_text("Archiv"));
                    let test = ui.selectable_label(false, title_text("Testmodus"));
                    let pause = button(ui, Icon::Pause(false), "Pause");
                    let paused = button(ui, Icon::Pause(true), "Resume");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let controls = window_controls(ui, ctx);
                        for rect in [
                            menu.response.rect,
                            inbox.rect,
                            archive.rect,
                            test.rect,
                            pause.rect,
                            paused.rect,
                        ]
                        .into_iter()
                        .chain(controls)
                        {
                            assert_eq!(rect.height(), CONTROL_HEIGHT);
                            assert_eq!(rect.center().y, pause.rect.center().y);
                        }
                    });
                });
            });
        });
    }
}

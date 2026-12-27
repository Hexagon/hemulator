//! The column of icons at the left edge, and the panel next to it

use super::theme::{self, icons};
use crate::commands::Command;
use crate::settings::SidePanel;
use egui::{vec2, Align2, Button, FontId, Layout, Rect, Response, RichText, ScrollArea, Sense};
use egui::{Role, Stroke, StrokeKind, Ui, WidgetInfo};

pub const WIDTH: f32 = 46.0;

/// An icon for a view. A line at the edge marks the open one.
fn view_button(ui: &mut Ui, icon: &str, name: &str, open: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(WIDTH, WIDTH), Sense::click());
    let kind = Role::Button;
    response.widget_info(|| WidgetInfo::selected(kind, ui.is_enabled(), open, name));
    let color = if open {
        theme::ACCENT
    } else if response.hovered() || response.has_focus() {
        theme::STRONG
    } else {
        theme::DIM
    };
    let font = FontId::proportional(24.0);
    let painter = ui.painter();
    painter.text(rect.center(), Align2::CENTER_CENTER, icon, font, color);
    if open {
        let line = Rect::from_min_size(rect.min, vec2(2.0, rect.height()));
        painter.rect_filled(line, 0.0, theme::ACCENT);
    }
    focus_ring(ui, &response);
    response.on_hover_text(name)
}

/// Show which control the keys go to.
fn focus_ring(ui: &Ui, response: &Response) {
    if response.has_focus() {
        let stroke = Stroke::new(1.0, theme::STRONG);
        let kind = StrokeKind::Inside;
        ui.painter().rect_stroke(response.rect, 0.0, stroke, kind);
    }
}

/// Returns what the user picked.
pub fn icon_bar(ui: &mut Ui, open: SidePanel, bottom_panel: bool) -> Option<Command> {
    let mut command = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    if view_button(ui, icons::BOOKS, "Library", false).clicked() {
        command = Some(Command::Library);
    }
    for (panel, icon, name) in [
        (SidePanel::Machine, icons::STACK, "Machine"),
        (
            SidePanel::SaveStates,
            icons::CLOCK_COUNTER_CLOCKWISE,
            "Save States",
        ),
    ] {
        let is_open = open == panel;
        if view_button(ui, icon, name, is_open).clicked() {
            let next = if is_open { SidePanel::Hidden } else { panel };
            command = Some(Command::ShowSidePanel(next));
        }
    }
    if view_button(ui, icons::BUG, "Inspector", bottom_panel).clicked() {
        command = Some(Command::ToggleInspector);
    }
    if ui.available_height() > WIDTH * 2.0 {
        ui.with_layout(Layout::bottom_up(egui::Align::Min), |ui| {
            if view_button(ui, icons::GEAR, "Settings", false).clicked() {
                command = Some(Command::Settings);
            }
            let name = "Input Configuration";
            if view_button(ui, icons::GAME_CONTROLLER, name, false).clicked() {
                command = Some(Command::ConfigureInput);
            }
        });
    }
    command
}

/// Heading of the panel
pub fn title(ui: &mut Ui, text: &str) {
    ui.add_space(9.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.label(RichText::new(text.to_uppercase()).size(11.5));
    });
    ui.add_space(8.0);
}

/// A part of the panel that opens and closes with its heading
pub fn section(ui: &mut Ui, open: &mut bool, name: &str, contents: impl FnOnce(&mut Ui)) {
    let size = vec2(ui.available_width(), 24.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let kind = Role::Button;
    response.widget_info(|| WidgetInfo::selected(kind, ui.is_enabled(), *open, name));
    if response.clicked() {
        *open = !*open;
    }
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 0.0, theme::SELECTED);
    }
    painter.hline(rect.x_range(), rect.top(), Stroke::new(1.0, theme::LINE));
    let caret = if *open {
        icons::CARET_DOWN
    } else {
        icons::CARET_RIGHT
    };
    painter.text(
        rect.left_center() + vec2(8.0, 0.0),
        Align2::LEFT_CENTER,
        format!("{caret}  {}", name.to_uppercase()),
        FontId::proportional(11.5),
        theme::STRONG,
    );
    focus_ring(ui, &response);
    if *open {
        let margin = egui::Margin {
            left: 14,
            right: 10,
            top: 4,
            bottom: 10,
        };
        egui::Frame::new().inner_margin(margin).show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui);
        });
    }
}

/// The save slots of the running game. Returns what the user picked.
pub fn save_states(ui: &mut Ui, slots: Option<&[Option<String>]>) -> Option<Command> {
    title(ui, "Save States");
    let mut command = None;
    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            let margin = egui::Margin::symmetric(14, 0);
            egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                let Some(slots) = slots else {
                    let text = "Start a game or a computer with a disk to save its state here.";
                    ui.label(RichText::new(text).weak());
                    return;
                };
                for (slot, time) in (1..).zip(slots) {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icons::CLOCK_COUNTER_CLOCKWISE).color(
                            if time.is_some() {
                                theme::VIOLET
                            } else {
                                theme::DIM
                            },
                        ));
                        ui.label(format!("Slot {slot}"));
                        let buttons = Layout::right_to_left(egui::Align::Center);
                        ui.with_layout(buttons, |ui| {
                            let load = ui.add_enabled(time.is_some(), Button::new("Load"));
                            if load.clicked() {
                                command = Some(Command::LoadState(slot));
                            }
                            if ui.button("Save").clicked() {
                                command = Some(Command::SaveState(slot));
                            }
                        });
                    });
                    let time = time.as_deref().unwrap_or("empty");
                    ui.label(RichText::new(time).weak().small());
                    ui.add_space(6.0);
                }
            });
        });
    command
}

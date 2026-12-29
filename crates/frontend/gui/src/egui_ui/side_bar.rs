//! The column of icons at the left edge, and the panel next to it

use super::inspector_tabs::InspectorTab;
use super::theme::{self, icons};
use crate::commands::Command;
use crate::settings::SidePanel;
use egui::{vec2, Align2, Button, FontId, Layout, Rect, Response, RichText, ScrollArea, Sense};
use egui::{Role, Stroke, Ui, WidgetInfo};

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
    response.on_hover_text(name)
}

/// What the window shows, which the icons mark
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    pub panel: SidePanel,
    /// The library, with nothing beside it
    pub library: bool,
    /// The same for the settings
    pub settings: bool,
}

/// An icon for a panel. A click on that of the open one closes it.
fn panel_button(ui: &mut Ui, shown: Shown, panel: SidePanel) -> Option<Command> {
    let (icon, name) = match panel {
        SidePanel::SaveStates => (icons::CLOCK_COUNTER_CLOCKWISE, "Save States"),
        SidePanel::Debugger => (icons::BUG, "Debugger"),
        SidePanel::Input => (icons::GAME_CONTROLLER, "Input Configuration"),
        SidePanel::Machine | SidePanel::Hidden | SidePanel::Unset => (icons::STACK, "Machine"),
    };
    let is_open = shown.panel == panel;
    let next = if is_open { SidePanel::Hidden } else { panel };
    let clicked = view_button(ui, icon, name, is_open).clicked();
    clicked.then_some(Command::ShowSidePanel(next))
}

/// Returns what the user picked.
pub fn icon_bar(ui: &mut Ui, shown: Shown) -> Option<Command> {
    let mut command = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    if view_button(ui, icons::BOOKS, "Library", shown.library).clicked() {
        command = Some(Command::Library);
    }
    for panel in [
        SidePanel::Machine,
        SidePanel::SaveStates,
        SidePanel::Debugger,
    ] {
        command = command.or(panel_button(ui, shown, panel));
    }
    if ui.available_height() > WIDTH * 2.0 {
        ui.with_layout(Layout::bottom_up(egui::Align::Min), |ui| {
            if view_button(ui, icons::GEAR, "Settings", shown.settings).clicked() {
                command = Some(Command::Settings);
            }
            let picked = panel_button(ui, shown, SidePanel::Input);
            command = picked.or(command.take());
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

/// What the user picked in the panel for the debugger
pub enum DebuggerAction {
    Run(Command),
    ShowTab(InspectorTab),
}

/// Controls for the debugger. The inspector shows what they do. `open` is its tab in
/// front, if it is shown. `is_paused` is `None` without a machine.
pub fn debugger(
    ui: &mut Ui,
    tabs: &[InspectorTab],
    open: Option<&InspectorTab>,
    is_beside: bool,
    is_paused: Option<bool>,
) -> Option<DebuggerAction> {
    title(ui, "Debugger");
    let mut action = None;
    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            let margin = egui::Margin::symmetric(14, 0);
            egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let pause = (icons::PAUSE, "Pause", Command::Pause);
                    let resume = (icons::PLAY, "Resume", Command::Resume);
                    let step = (icons::SKIP_FORWARD, "Step", Command::Step);
                    for ((icon, name, command), fits) in [
                        (pause, is_paused == Some(false)),
                        (resume, is_paused == Some(true)),
                        (step, is_paused == Some(true)),
                    ] {
                        let button = Button::new(format!("{icon}  {name}"));
                        if ui.add_enabled(fits, button).clicked() {
                            action = Some(DebuggerAction::Run(command));
                        }
                    }
                });
                if is_paused.is_none() {
                    let text = "Open a game or start a system to debug it.";
                    ui.label(RichText::new(text).weak());
                }
                ui.add_space(10.0);
                let mut is_shown = open.is_some();
                if ui.checkbox(&mut is_shown, "Show the inspector").changed() {
                    action = Some(DebuggerAction::Run(Command::ToggleInspector));
                }
                let mut is_beside = is_beside;
                if ui.checkbox(&mut is_beside, "Beside the picture").changed() {
                    action = Some(DebuggerAction::Run(Command::MoveInspector));
                }
                ui.add_space(10.0);
                ui.strong("Views");
                for tab in tabs {
                    let button = Button::selectable(open == Some(tab), tab.title());
                    let size = vec2(ui.available_width(), 0.0);
                    if ui.add(button.min_size(size)).clicked() {
                        action = Some(DebuggerAction::ShowTab(tab.clone()));
                    }
                }
            });
        });
    action
}

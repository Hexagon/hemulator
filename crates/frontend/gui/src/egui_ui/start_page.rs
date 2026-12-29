//! Pages with a few large buttons: that of a library in which there is nothing yet, and
//! that of a system without its cartridge

use crate::commands::Command;
use crate::shortcuts;
use egui::{vec2, Button, RichText, ScrollArea, Ui};

const BUTTON_WIDTH: f32 = 300.0;

/// Centered column that fits small windows: it scrolls if it has to.
fn page(ui: &mut Ui, contents: impl FnOnce(&mut Ui, f32)) {
    let height = ui.available_height();
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(height * 0.06);
                contents(ui, height);
            });
        });
}

fn wide_button(ui: &mut Ui, button: Button) -> egui::Response {
    let width = BUTTON_WIDTH.min(ui.available_width());
    ui.add(button.min_size(vec2(width, 34.0)))
}

/// The library of a new user. Returns what the user picked.
pub fn start_page(ui: &mut Ui) -> Option<Command> {
    let mut action = None;
    page(ui, |ui, height| {
        let icon = (height * 0.25).clamp(64.0, 200.0);
        ui.add(
            egui::Image::new(egui::include_image!("../../../../../assets/icon_256.png"))
                .fit_to_exact_size(vec2(icon, icon)),
        );
        ui.add_space(height * 0.02);
        ui.label(
            RichText::new("Multi-System Console Emulator")
                .size(18.0)
                .weak(),
        );
        ui.add_space(height * 0.04);

        for (text, hover, command) in [
            (
                "Open Game...",
                "Load a ROM, disk or CD image. The system is detected.",
                Command::OpenGame,
            ),
            (
                "Open Project...",
                "Load a saved .hemu project",
                Command::OpenProject,
            ),
            (
                "New Machine...",
                "Choose a system, and see what it needs",
                Command::NewMachine,
            ),
            (
                "Add Folder...",
                "Show the games in a folder here, with pictures",
                Command::AddLibraryFolder,
            ),
        ] {
            let button = Button::new(RichText::new(text).size(16.0))
                .shortcut_text(shortcuts::label(&command, None));
            if wide_button(ui, button).on_hover_text(hover).clicked() {
                action = Some(command);
            }
            ui.add_space(4.0);
        }

        ui.add_space(height * 0.03);
        let text = "The games that you open will be here the next time, and those in the \
                    folders that you add. The files stay where they are.";
        let width = (BUTTON_WIDTH * 1.4).min(ui.available_width());
        ui.allocate_ui(vec2(width, 0.0), |ui| ui.weak(text));
    });
    action
}

/// Page of a system that waits for its cartridge. Returns whether to pick one.
pub fn cartridge_page(ui: &mut Ui, system_name: &str) -> bool {
    let mut clicked = false;
    page(ui, |ui, height| {
        ui.add_space(height * 0.15);
        ui.heading(RichText::new(system_name).size(32.0).strong());
        ui.add_space(height * 0.03);
        ui.label(
            RichText::new("Load a cartridge to start emulation")
                .size(18.0)
                .weak(),
        );
        ui.add_space(height * 0.08);
        let button = Button::new(RichText::new("Select Cartridge...").size(16.0));
        clicked = wide_button(ui, button).clicked();
    });
    clicked
}

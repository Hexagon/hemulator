//! What the emulator tab shows while there is no picture: the start page and, for a
//! system without its cartridge, a page to pick one.

use super::menu_bar::MenuAction;
use crate::shortcuts::{self, Command};
use egui::{vec2, Align, Button, Layout, RichText, ScrollArea, Ui};

const BUTTON_WIDTH: f32 = 300.0;
/// Files on the start page. The File menu has all of them.
const RECENT_FILES: usize = 5;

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

/// Page without a system. Returns what the user picked.
pub fn start_page(ui: &mut Ui, recent_files: &[String]) -> Option<MenuAction> {
    let mut action = None;
    page(ui, |ui, height| {
        let icon = (height * 0.25).clamp(64.0, 200.0);
        ui.add(
            egui::Image::new(egui::include_image!("../../../../../assets/icon_256.png"))
                .fit_to_exact_size(vec2(icon, icon))
                .corner_radius(10.0),
        );
        ui.add_space(height * 0.02);
        ui.label(
            RichText::new("Multi-System Console Emulator")
                .size(18.0)
                .weak(),
        );
        ui.add_space(height * 0.04);

        for (text, hover, command, picked) in [
            (
                "Open Game...",
                "Load a ROM, disk or CD image. The system is detected.",
                Command::OpenGame,
                MenuAction::NewProjectAutoDetect,
            ),
            (
                "Open Project...",
                "Load a saved .hemu project",
                Command::OpenProject,
                MenuAction::OpenProject,
            ),
        ] {
            let button = Button::new(RichText::new(text).size(16.0))
                .shortcut_text(shortcuts::label(command, None));
            if wide_button(ui, button).on_hover_text(hover).clicked() {
                action = Some(picked);
            }
            ui.add_space(4.0);
        }
        let button = Button::new(RichText::new("New PC...").size(16.0)).shortcut_text("");
        let hover = "Set up a PC for DOS or Windows, with a hard disk";
        if wide_button(ui, button).on_hover_text(hover).clicked() {
            action = Some(MenuAction::NewPc);
        }

        ui.add_space(height * 0.03);
        if recent_files.is_empty() {
            ui.label(RichText::new("File > New Project starts a system without a game").weak());
            return;
        }
        ui.label(RichText::new("Recent Files").strong());
        ui.add_space(4.0);
        let width = BUTTON_WIDTH.min(ui.available_width());
        for path in recent_files.iter().take(RECENT_FILES) {
            let name = std::path::Path::new(path)
                .file_name()
                .map_or(path.as_str().into(), |n| n.to_string_lossy());
            ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Center), |ui| {
                let button = Button::new(name).truncate().frame(false);
                if ui.add(button).on_hover_text(path).clicked() {
                    action = Some(MenuAction::OpenRecentFile(path.clone()));
                }
            });
        }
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

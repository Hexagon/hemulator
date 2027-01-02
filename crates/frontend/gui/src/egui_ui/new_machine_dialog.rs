//! The guide for a new machine: choose a system, and see what it needs.

use super::theme::icons;
use crate::commands::Command;
use crate::pc_presets::PcKind;
use egui::{Align2, Button, Context, RichText, ScrollArea, Ui, Window};
use emu_core::{MountKind, MountPointInfo};
use emu_frontend::create_system;
use emu_frontend::rom_detect::{Kind, SystemType};
use emu_frontend::settings::Settings;

const SET_UP: &str = "Set Up PC...";

#[derive(Default)]
pub struct NewMachineDialog {
    open: bool,
    /// The chosen system, and what can be put in it
    chosen: Option<(SystemType, Vec<MountPointInfo>)>,
}

impl NewMachineDialog {
    pub fn open(&mut self) {
        self.open = true;
    }

    /// Returns what the user wants to start.
    pub fn show(&mut self, ctx: &Context) -> Option<Command> {
        if !self.open {
            return None;
        }
        let mut open = true;
        let mut command = None;
        Window::new("New Machine")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(560.0)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                // The button below stays in sight in a small window.
                ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height((ctx.content_rect().height() - 150.0).max(100.0))
                    .show(ui, |ui| {
                        self.systems(ui);
                        ui.separator();
                        self.needs(ui);
                    });
                ui.separator();
                command = self.buttons(ui);
            });
        self.open = open && command.is_none();
        command
    }

    fn systems(&mut self, ui: &mut Ui) {
        ui.columns_const(|columns: &mut [Ui; 4]| {
            for (ui, kind) in columns.iter_mut().zip(Kind::ALL) {
                ui.label(RichText::new(kind.name()).strong());
                let systems = SystemType::ALL.into_iter();
                for system in systems.filter(|system| system.kind() == kind) {
                    let chosen = self.chosen.as_ref().map(|(system, _)| *system);
                    let label = ui.selectable_label(chosen == Some(system), system.name());
                    if label.on_hover_text(system.description()).clicked() {
                        let machine = create_system(system, &Settings::default());
                        self.chosen = Some((system, machine.mount_points()));
                    }
                }
            }
        });
    }

    fn needs(&self, ui: &mut Ui) {
        let Some((system, mounts)) = &self.chosen else {
            ui.weak("Choose a system to see what it needs.");
            return;
        };
        ui.label(RichText::new(system.description()).strong());
        if *system == SystemType::PC {
            ui.label("Everything is built in. A guide helps you to choose the hardware, a hard disk and what to install from.");
            return;
        }
        if *system == SystemType::PC64 {
            ui.label("For modern Linux, on the processor of your computer. A guide helps you to choose a hard disk and what to install from.");
            return;
        }
        for mount in mounts {
            let endings: Vec<_> = mount.extensions.iter().map(|e| format!(".{e}")).collect();
            let endings = endings.join(" ");
            let need = match mount.required {
                true => "needed",
                false if mount.kind == MountKind::Save => continue,
                false => "optional",
            };
            ui.label(format!("{}: {need}, {endings}", mount.name));
        }
    }

    fn buttons(&self, ui: &mut Ui) -> Option<Command> {
        let system = self.chosen.as_ref().map(|(system, _)| *system);
        let (text, command) = match system {
            Some(SystemType::PC) => (SET_UP, Some(Command::SetUpPc(PcKind::Classic))),
            Some(SystemType::PC64) => (SET_UP, Some(Command::SetUpPc(PcKind::Pc64))),
            system => (
                "Start",
                system.map(|system| Command::NewSystem(system.name().to_string())),
            ),
        };
        let mut picked = None;
        ui.horizontal(|ui| {
            let button = Button::new(format!("{}  {text}", icons::PLAY));
            if ui.add_enabled(command.is_some(), button).clicked() {
                picked = command;
            }
            let text = "Open Game...";
            let hover = "The system is found from the file";
            if ui.button(text).on_hover_text(hover).clicked() {
                picked = Some(Command::OpenGame);
            }
        });
        picked
    }
}

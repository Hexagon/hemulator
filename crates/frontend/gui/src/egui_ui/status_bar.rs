//! Bottom status bar

use super::theme::{self, icons};
use egui::Ui;
use emu_core::emulation::EmulationInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageType {
    Info,
    Success,
    Warning,
    Error,
}

pub struct StatusBarWidget {
    pub message: String,
    pub message_type: MessageType,
    pub fps: f32,
    pub show_fps: bool,
    pub show_emulation: bool,
    /// How the running system is emulated (shown on the right).
    pub emulation: EmulationInfo,
}

impl StatusBarWidget {
    pub fn new() -> Self {
        Self {
            message: String::new(),
            message_type: MessageType::Info,
            fps: 0.0,
            show_fps: true,
            show_emulation: false,
            emulation: EmulationInfo::default(),
        }
    }

    pub fn set_message(&mut self, msg: String) {
        self.message = msg;
        self.message_type = MessageType::Info;
    }

    pub fn set_info(&mut self, msg: String) {
        self.message = msg;
        self.message_type = MessageType::Info;
    }

    pub fn set_success(&mut self, msg: String) {
        self.message = msg;
        self.message_type = MessageType::Success;
    }

    pub fn set_warning(&mut self, msg: String) {
        self.message = msg;
        self.message_type = MessageType::Warning;
    }

    pub fn set_error(&mut self, msg: String) {
        self.message = msg;
        self.message_type = MessageType::Error;
    }

    pub fn set_fps(&mut self, fps: f32) {
        self.fps = fps;
    }

    pub fn ui(&self, ui: &mut Ui) {
        ui.visuals_mut().override_text_color = Some(theme::STRONG);
        // Right side first, so the status message gets the remaining width
        // and is truncated instead of overlapping it.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if self.show_fps && self.fps > 0.0 {
                ui.label(format!("FPS: {:.1}", self.fps));
            }
            let summary = self.emulation.summary();
            if self.show_emulation && !summary.is_empty() {
                ui.label(summary).on_hover_ui(|ui| {
                    emulation_details_ui(ui, "status_emulation_grid", &self.emulation)
                });
                ui.separator();
            }

            // Left side - status message with color coding
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if !self.message.is_empty() {
                    let (icon, color) = match self.message_type {
                        MessageType::Info => (icons::INFO, theme::STRONG),
                        MessageType::Success => (icons::CHECK_CIRCLE, theme::STRONG),
                        MessageType::Warning => (icons::WARNING, theme::AMBER),
                        MessageType::Error => (icons::X_CIRCLE, theme::RED),
                    };
                    // Colors cannot be read on the blue of the bar
                    let background = if color == theme::STRONG {
                        theme::STATUS
                    } else {
                        theme::PANEL
                    };
                    let text = egui::RichText::new(format!("{icon}  {}", self.message));
                    egui::Frame::new()
                        .fill(background)
                        .inner_margin(egui::Margin::symmetric(4, 0))
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(text.color(color)).truncate())
                                .on_hover_text(&self.message);
                        });
                } else {
                    ui.label("Ready");
                }
            });
        });
    }
}

/// Per-component table of how a system is emulated, with a legend.
pub fn emulation_details_ui(ui: &mut Ui, id_salt: &str, info: &EmulationInfo) {
    use emu_core::emulation::Level;
    egui::Grid::new(id_salt)
        .num_columns(3)
        .spacing([10.0, 2.0])
        .show(ui, |ui| {
            for c in &info.components {
                ui.label(c.role.as_ref());
                ui.label(egui::RichText::new(c.chip.as_ref()).strong());
                let method = match c.execution {
                    Some(e) => format!("{} · {}", c.level.label(), e.label()),
                    None => c.level.label().to_string(),
                };
                let color = match c.level {
                    Level::Lle => theme::GREEN,
                    Level::Hle => theme::AMBER,
                    Level::Stub => theme::RED,
                };
                let text = if c.note.is_empty() {
                    method
                } else {
                    format!("{} ({})", method, c.note)
                };
                ui.colored_label(color, text);
                ui.end_row();
            }
        });
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new(
            "LLE: hardware modelled, original code/firmware runs on it\n\
             HLE: emulator implements the behaviour/firmware itself\n\
             Stub: not emulated yet\n\
             Interpreter / JIT: how guest code is executed (JIT = recompiled to native code)",
        )
        .weak()
        .small(),
    );
}

impl Default for StatusBarWidget {
    fn default() -> Self {
        Self::new()
    }
}

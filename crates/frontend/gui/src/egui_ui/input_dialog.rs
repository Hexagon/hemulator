//! Input configuration dialog: bind keyboard keys and gamepad buttons/axes
//! to the virtual controller of each player, for all systems or for the
//! current system only.

use crate::input::{button_label, buttons_for_system, VirtualButton};
use crate::input_mapper::{CaptureBaseline, CapturedInput};
use crate::settings::{BindingScope, InputConfig, PLAYERS};
use crate::window_backend::{Key, WindowBackend};

/// Which device a capture binds
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureKind {
    Keyboard,
    Gamepad,
}

/// Dialog state (lives in `EguiApp`)
#[derive(Default)]
pub struct InputDialog {
    pub open: bool,
    player: usize,
    /// Bind for the current system only (otherwise for all systems)
    system_only: bool,
    capturing: Option<(VirtualButton, CaptureKind)>,
    baseline: Option<CaptureBaseline>,
}

impl InputDialog {
    pub fn open(&mut self, system: Option<&str>) {
        self.open = true;
        // Systems with their own built-in layout are edited per system
        self.system_only = matches!(system, Some("n64" | "megadrive" | "colecovision" | "chip8"));
        self.capturing = None;
    }

    /// Waiting for a key/button to bind (emulator input is paused meanwhile)
    pub fn is_capturing(&self) -> bool {
        self.capturing.is_some()
    }

    fn scope(&self, system: Option<&str>) -> BindingScope {
        match system {
            Some(id) if self.system_only => BindingScope::System(id.to_string()),
            _ => BindingScope::AllSystems,
        }
    }

    /// Complete a pending capture from the current device state. Call once
    /// per frame after events are polled. Returns true when `cfg` changed.
    pub fn poll_capture(
        &mut self,
        window: &dyn WindowBackend,
        cfg: &mut InputConfig,
        system: Option<&str>,
    ) -> bool {
        let Some((button, kind)) = self.capturing else {
            self.baseline = None;
            return false;
        };
        let baseline = self
            .baseline
            .get_or_insert_with(|| CaptureBaseline::take(window));
        if window.is_key_pressed(Key::Escape, false) {
            self.capturing = None;
            self.baseline = None;
            return false;
        }
        let Some(input) = baseline.poll(window) else {
            return false;
        };
        let scope = self.scope(system);
        let o = cfg.bindings.overrides_mut(&scope, self.player);
        match (kind, input) {
            (CaptureKind::Keyboard, CapturedInput::Key(k)) => {
                o.keys.insert(button, vec![k]);
            }
            (CaptureKind::Gamepad, CapturedInput::Pad(p)) => {
                o.pad.insert(button, vec![p]);
            }
            // Wrong device for this cell: keep waiting
            _ => return false,
        }
        self.capturing = None;
        self.baseline = None;
        true
    }

    /// Draw the dialog. `pads` are the connected gamepads in assignment
    /// order. Returns true when `cfg` changed.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        cfg: &mut InputConfig,
        system: Option<&str>,
        pads: &[(u32, String)],
    ) -> bool {
        if !self.open {
            return false;
        }
        let mut changed = false;
        let mut open = self.open;
        egui::Window::new("🎮 Input Configuration")
            .open(&mut open)
            .resizable(true)
            .default_width(460.0)
            .show(ctx, |ui| {
                changed |= self.contents(ui, cfg, system, pads);
            });
        if !open {
            self.capturing = None;
        }
        self.open = open;
        changed
    }

    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        cfg: &mut InputConfig,
        system: Option<&str>,
        pads: &[(u32, String)],
    ) -> bool {
        let mut changed = false;

        ui.horizontal(|ui| {
            ui.label("Player:");
            for p in 0..PLAYERS {
                if ui
                    .selectable_label(self.player == p, format!("{}", p + 1))
                    .clicked()
                {
                    self.player = p;
                    self.capturing = None;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Applies to:");
            if ui
                .selectable_label(!self.system_only, "All systems")
                .clicked()
            {
                self.system_only = false;
                self.capturing = None;
            }
            if let Some(id) = system {
                if ui
                    .selectable_label(self.system_only, format!("{} only", id.to_uppercase()))
                    .clicked()
                {
                    self.system_only = true;
                    self.capturing = None;
                }
            }
        });

        ui.separator();
        ui.horizontal(|ui| {
            changed |= ui
                .checkbox(&mut cfg.bindings.gamepad_enabled, "Use gamepads")
                .changed();
            ui.label("Dead zone:");
            changed |= ui
                .add(egui::Slider::new(&mut cfg.bindings.deadzone, 0.0..=0.6).step_by(0.05))
                .changed();
        });
        match pads.get(self.player) {
            Some((_, name)) => {
                ui.label(format!("Gamepad for player {}: {}", self.player + 1, name));
            }
            None => {
                ui.label(
                    egui::RichText::new(format!(
                        "No gamepad for player {} ({} connected; gamepads are assigned to players in connection order)",
                        self.player + 1,
                        pads.len()
                    ))
                    .italics(),
                );
            }
        }
        ui.separator();

        let scope = self.scope(system);
        let shown_system = match &scope {
            BindingScope::System(id) => Some(id.as_str()),
            BindingScope::AllSystems => None,
        };
        let effective = cfg.resolve(shown_system, self.player);
        let buttons = buttons_for_system(system.unwrap_or(""));

        egui::ScrollArea::vertical()
            .max_height(520.0)
            .show(ui, |ui| {
                egui::Grid::new("input_bindings")
                    .num_columns(4)
                    .striped(true)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        ui.strong("Button");
                        ui.strong("Keyboard");
                        ui.strong("Gamepad");
                        ui.label("");
                        ui.end_row();
                        for b in buttons {
                            ui.label(button_label(system.unwrap_or(""), b));
                            for kind in [CaptureKind::Keyboard, CaptureKind::Gamepad] {
                                let text = if self.capturing == Some((b, kind)) {
                                    match kind {
                                        CaptureKind::Keyboard => "Press a key… (Esc)".to_string(),
                                        CaptureKind::Gamepad => "Press a button… (Esc)".to_string(),
                                    }
                                } else {
                                    let names: Vec<String> = match kind {
                                        CaptureKind::Keyboard => {
                                            effective.keys.get(&b).cloned().unwrap_or_default()
                                        }
                                        CaptureKind::Gamepad => effective
                                            .pad
                                            .get(&b)
                                            .map(|v| v.iter().map(|p| p.label()).collect())
                                            .unwrap_or_default(),
                                    };
                                    if names.is_empty() {
                                        "—".to_string()
                                    } else {
                                        names.join(", ")
                                    }
                                };
                                if ui
                                    .button(text)
                                    .on_hover_text("Click, then press the key or button to bind")
                                    .clicked()
                                {
                                    self.capturing = Some((b, kind));
                                    self.baseline = None;
                                }
                            }
                            if ui
                                .small_button("Clear")
                                .on_hover_text("Unbind keyboard and gamepad")
                                .clicked()
                            {
                                let o = cfg.bindings.overrides_mut(&scope, self.player);
                                o.keys.insert(b, Vec::new());
                                o.pad.insert(b, Vec::new());
                                changed = true;
                            }
                            ui.end_row();
                        }
                    });
            });

        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .button("Reset to defaults")
                .on_hover_text("Remove your changes for this player and scope")
                .clicked()
            {
                cfg.bindings.reset(&scope, self.player);
                self.capturing = None;
                changed = true;
            }
        });
        changed
    }
}

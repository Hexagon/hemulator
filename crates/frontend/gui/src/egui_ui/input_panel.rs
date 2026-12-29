//! Panel for the input configuration: bind keyboard keys and gamepad buttons/axes
//! to the virtual controller of each player, for all systems or for the
//! current system only.

use super::side_bar;
use super::theme::icons;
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

/// What the panel shows and changes
pub struct InputView<'a> {
    pub cfg: &'a mut InputConfig,
    /// `None` without a system with buttons
    pub system: Option<&'a str>,
    /// The connected gamepads in the order of the players
    pub pads: &'a [(u32, String)],
    /// The user has changed `cfg`.
    pub changed: bool,
}

/// State of the panel (lives in `EguiApp`)
#[derive(Default)]
pub struct InputPanel {
    /// The one that the rest is about
    system: Option<String>,
    player: usize,
    /// Bind for the current system only (otherwise for all systems)
    system_only: bool,
    capturing: Option<(VirtualButton, CaptureKind)>,
    baseline: Option<CaptureBaseline>,
}

impl InputPanel {
    fn set_system(&mut self, system: Option<&str>) {
        if self.system.as_deref() == system {
            return;
        }
        self.system = system.map(String::from);
        // Systems with their own built-in layout are edited per system
        self.system_only = matches!(system, Some("n64" | "megadrive" | "colecovision" | "chip8"));
        self.stop_capture();
    }

    /// Do not wait for a key any more, since the panel is closed.
    pub fn stop_capture(&mut self) {
        self.capturing = None;
        self.baseline = None;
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

    pub fn ui(&mut self, ui: &mut egui::Ui, view: &mut InputView) {
        self.set_system(view.system);
        side_bar::title(ui, "Input Configuration");
        egui::ScrollArea::both()
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                let margin = egui::Margin::symmetric(14, 0);
                egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                    view.changed |= self.contents(ui, view.cfg, view.system, view.pads);
                });
            });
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
        let gamepads = &mut cfg.bindings.gamepad_enabled;
        changed |= ui.checkbox(gamepads, "Use gamepads").changed();
        ui.horizontal(|ui| {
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

        let hint = "Click, then press the key or button to bind. Esc leaves it as it is.";
        // The names of gamepad buttons get what the other columns leave.
        let gamepad_width = (ui.available_width() - 173.0).max(70.0);
        egui::Grid::new("input_bindings")
            .num_columns(4)
            .striped(true)
            .spacing([6.0, 4.0])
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
                                CaptureKind::Keyboard => "Press a key…".to_string(),
                                CaptureKind::Gamepad => "Press a button…".to_string(),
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
                        let (button, hint) = match kind {
                            CaptureKind::Keyboard => (ui.button(text), hint.to_string()),
                            CaptureKind::Gamepad => {
                                let hint = format!("{text}\n{hint}");
                                let button = ui.scope(|ui| {
                                    ui.set_max_width(gamepad_width);
                                    ui.add(egui::Button::new(text).truncate())
                                });
                                (button.inner, hint)
                            }
                        };
                        if button.on_hover_text(hint).clicked() {
                            self.capturing = Some((b, kind));
                            self.baseline = None;
                        }
                    }
                    let clear = ui.add(egui::Button::new(icons::X).frame(false));
                    let name = "Unbind keyboard and gamepad";
                    clear.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                    if clear.on_hover_text(name).clicked() {
                        let o = cfg.bindings.overrides_mut(&scope, self.player);
                        o.keys.insert(b, Vec::new());
                        o.pad.insert(b, Vec::new());
                        changed = true;
                    }
                    ui.end_row();
                }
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

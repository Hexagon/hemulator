//! Reads physical input devices through `WindowBackend` and resolves them to
//! virtual controller state ([`PadState`]) using [`PlayerBindings`].
//!
//! Gamepads are handled through SDL's GameController API, so buttons and
//! axes are addressed by their standard names ("a", "leftshoulder",
//! "lefttrigger", …) regardless of the controller brand.
// TODO: Raw joysticks without a GameController mapping cannot be bound yet
// (see TODO.md)

#[cfg(test)]
use crate::input::VirtualButton;
use crate::input::{PadInput, PadState, PlayerBindings};
use crate::window_backend::{key_to_string, string_to_key, Key, WindowBackend};
#[cfg(test)]
use std::collections::BTreeMap;

/// SDL GameController button id for a standard button name
pub fn pad_button_id(name: &str) -> Option<u8> {
    sdl2::controller::Button::from_string(name).map(|b| b as u8)
}

/// SDL GameController axis id for a standard axis name
pub fn pad_axis_id(name: &str) -> Option<u8> {
    sdl2::controller::Axis::from_string(name).map(|a| a as u8)
}

/// Standard name of an SDL GameController button id
pub fn pad_button_name(id: u8) -> Option<String> {
    ALL_PAD_BUTTONS
        .iter()
        .find(|b| **b as u8 == id)
        .map(|b| b.string())
}

/// Standard name of an SDL GameController axis id
pub fn pad_axis_name(id: u8) -> Option<String> {
    ALL_PAD_AXES
        .iter()
        .find(|a| **a as u8 == id)
        .map(|a| a.string())
}

const ALL_PAD_BUTTONS: [sdl2::controller::Button; 15] = [
    sdl2::controller::Button::A,
    sdl2::controller::Button::B,
    sdl2::controller::Button::X,
    sdl2::controller::Button::Y,
    sdl2::controller::Button::Back,
    sdl2::controller::Button::Guide,
    sdl2::controller::Button::Start,
    sdl2::controller::Button::LeftStick,
    sdl2::controller::Button::RightStick,
    sdl2::controller::Button::LeftShoulder,
    sdl2::controller::Button::RightShoulder,
    sdl2::controller::Button::DPadUp,
    sdl2::controller::Button::DPadDown,
    sdl2::controller::Button::DPadLeft,
    sdl2::controller::Button::DPadRight,
];

const ALL_PAD_AXES: [sdl2::controller::Axis; 6] = [
    sdl2::controller::Axis::LeftX,
    sdl2::controller::Axis::LeftY,
    sdl2::controller::Axis::RightX,
    sdl2::controller::Axis::RightY,
    sdl2::controller::Axis::TriggerLeft,
    sdl2::controller::Axis::TriggerRight,
];

/// Value (0.0..=1.0) of one gamepad input, with dead zone applied to axes
pub fn pad_input_value(
    window: &dyn WindowBackend,
    pad: u32,
    input: &PadInput,
    deadzone: f32,
) -> f32 {
    match input {
        PadInput::Button(name) => match pad_button_id(name) {
            Some(id) if window.gamepad_button_down(pad, id) => 1.0,
            _ => 0.0,
        },
        PadInput::Axis { axis, positive } => {
            let Some(id) = pad_axis_id(axis) else {
                return 0.0;
            };
            let raw = window.gamepad_axis_value(pad, id) as f32;
            let v = if *positive {
                raw / 32767.0
            } else {
                -raw / 32768.0
            };
            apply_deadzone(v, deadzone)
        }
    }
}

/// Rescale `v` so that values inside the dead zone read 0 and full
/// deflection still reads 1.
pub fn apply_deadzone(v: f32, deadzone: f32) -> f32 {
    let dz = deadzone.clamp(0.0, 0.95);
    if v <= dz {
        0.0
    } else {
        ((v - dz) / (1.0 - dz)).min(1.0)
    }
}

/// Resolve one player's virtual controller from the keyboard and (optionally)
/// the gamepad with SDL instance id `pad`.
pub fn read_pad_state(
    window: &dyn WindowBackend,
    bindings: &PlayerBindings,
    pad: Option<u32>,
    deadzone: f32,
) -> PadState {
    let mut state = PadState::default();
    for (button, keys) in &bindings.keys {
        if keys
            .iter()
            .filter_map(|k| string_to_key(k))
            .any(|k| window.is_key_down(k))
        {
            state.feed(*button, 1.0);
        }
    }
    if let Some(pad) = pad {
        for (button, inputs) in &bindings.pad {
            for input in inputs {
                state.feed(*button, pad_input_value(window, pad, input, deadzone));
            }
        }
    }
    state
}

/// A physical input captured while the user rebinds a button
#[derive(Debug, Clone, PartialEq)]
pub enum CapturedInput {
    Key(String),
    Pad(PadInput),
}

/// Snapshot of gamepad state, used to detect a *new* press while capturing
#[derive(Debug, Clone, Default)]
pub struct CaptureBaseline {
    buttons: Vec<(u32, u8)>,
    axes: Vec<(u32, u8, i16)>,
}

impl CaptureBaseline {
    pub fn take(window: &dyn WindowBackend) -> Self {
        let mut b = Self::default();
        for (pad, _) in window.gamepads() {
            for btn in ALL_PAD_BUTTONS {
                if window.gamepad_button_down(pad, btn as u8) {
                    b.buttons.push((pad, btn as u8));
                }
            }
            for axis in ALL_PAD_AXES {
                b.axes
                    .push((pad, axis as u8, window.gamepad_axis_value(pad, axis as u8)));
            }
        }
        b
    }

    /// Next key press or gamepad button/axis movement since the baseline.
    /// Escape is not captured (it cancels the capture).
    pub fn poll(&self, window: &dyn WindowBackend) -> Option<CapturedInput> {
        for key in Key::ALL {
            if key != Key::Escape && window.is_key_pressed(key, false) {
                return Some(CapturedInput::Key(key_to_string(key)));
            }
        }
        for (pad, _) in window.gamepads() {
            for btn in ALL_PAD_BUTTONS {
                let id = btn as u8;
                if window.gamepad_button_down(pad, id) && !self.buttons.contains(&(pad, id)) {
                    return Some(CapturedInput::Pad(PadInput::Button(btn.string())));
                }
            }
            for axis in ALL_PAD_AXES {
                let id = axis as u8;
                let v = window.gamepad_axis_value(pad, id);
                let base = self
                    .axes
                    .iter()
                    .find(|(p, a, _)| *p == pad && *a == id)
                    .map(|(_, _, v)| *v)
                    .unwrap_or(0);
                if (v as i32).abs() > 20000 && (base as i32).abs() < 12000 {
                    return Some(CapturedInput::Pad(PadInput::Axis {
                        axis: axis.string(),
                        positive: v > 0,
                    }));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::builtin_system_bindings;
    use crate::input::default_pad_bindings;
    use std::collections::HashMap;

    /// Window backend stand-in with scripted keyboard and one gamepad
    #[derive(Default)]
    struct FakeWindow {
        keys: Vec<Key>,
        buttons: Vec<u8>,
        axes: HashMap<u8, i16>,
    }

    impl WindowBackend for FakeWindow {
        fn is_open(&self) -> bool {
            true
        }
        fn is_key_down(&self, key: Key) -> bool {
            self.keys.contains(&key)
        }
        fn is_key_pressed(&self, key: Key, _: bool) -> bool {
            self.keys.contains(&key)
        }
        fn update_with_buffer(
            &mut self,
            _: &[u32],
            _: usize,
            _: usize,
        ) -> Result<(), Box<dyn std::error::Error>> {
            Ok(())
        }
        fn get_size(&self) -> (usize, usize) {
            (0, 0)
        }
        fn poll_events(&mut self) {}
        fn name(&self) -> &str {
            "fake"
        }
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn gamepads(&self) -> Vec<(u32, String)> {
            vec![(7, "Xbox Controller".to_string())]
        }
        fn gamepad_button_down(&self, pad: u32, button: u8) -> bool {
            pad == 7 && self.buttons.contains(&button)
        }
        fn gamepad_axis_value(&self, pad: u32, axis: u8) -> i16 {
            if pad == 7 {
                self.axes.get(&axis).copied().unwrap_or(0)
            } else {
                0
            }
        }
    }

    fn n64_bindings() -> PlayerBindings {
        let mut b = PlayerBindings {
            keys: BTreeMap::new(),
            pad: default_pad_bindings(),
        };
        b.overlay(&builtin_system_bindings("n64", 0));
        b
    }

    #[test]
    fn gamepad_drives_n64_controller() {
        let w = FakeWindow {
            buttons: vec![pad_button_id("a").unwrap(), pad_button_id("start").unwrap()],
            axes: HashMap::from([
                (pad_axis_id("leftx").unwrap(), 32767),
                (pad_axis_id("lefty").unwrap(), -16384),
                (pad_axis_id("lefttrigger").unwrap(), 30000),
            ]),
            ..Default::default()
        };
        let st = read_pad_state(&w, &n64_bindings(), Some(7), 0.25);
        assert!(st.pressed(VirtualButton::A));
        assert!(st.pressed(VirtualButton::Start));
        assert!(st.pressed(VirtualButton::Z));
        assert!(!st.pressed(VirtualButton::B));
        // Stick is proportional; the d-pad is not driven by the stick on N64
        assert!(!st.pressed(VirtualButton::Right));
        let (x, y) = st.n64_stick();
        assert!(x > 60, "x = {}", x);
        assert!(y > 20 && y < 40, "y = {}", y);
        // Without a gamepad assigned nothing is pressed
        let st = read_pad_state(&w, &n64_bindings(), None, 0.25);
        assert_eq!(st, PadState::default());
    }

    #[test]
    fn keyboard_and_left_stick_drive_dpad() {
        let mut b = PlayerBindings {
            keys: BTreeMap::new(),
            pad: default_pad_bindings(),
        };
        b.keys.insert(VirtualButton::A, vec!["Z".to_string()]);
        let w = FakeWindow {
            keys: vec![Key::Z],
            axes: HashMap::from([(pad_axis_id("leftx").unwrap(), -32768)]),
            ..Default::default()
        };
        let st = read_pad_state(&w, &b, Some(7), 0.25);
        assert_eq!(st.standard_u8(), 0x01 | 0x40); // A + Left
    }

    #[test]
    fn capture_detects_new_button_and_axis() {
        let mut w = FakeWindow {
            buttons: vec![pad_button_id("a").unwrap()],
            ..Default::default()
        };
        let base = CaptureBaseline::take(&w);
        // Already held button is ignored
        assert_eq!(base.poll(&w), None);
        w.buttons.push(pad_button_id("rightshoulder").unwrap());
        assert_eq!(
            base.poll(&w),
            Some(CapturedInput::Pad(PadInput::button("rightshoulder")))
        );
        w.buttons.clear();
        w.axes.insert(pad_axis_id("righttrigger").unwrap(), 32000);
        assert_eq!(
            base.poll(&w),
            Some(CapturedInput::Pad(PadInput::axis("righttrigger", true)))
        );
        w.keys.push(Key::Key5);
        assert_eq!(base.poll(&w), Some(CapturedInput::Key("5".to_string())));
    }

    #[test]
    fn names_round_trip() {
        for name in ["a", "b", "x", "y", "back", "start", "leftshoulder", "dpup"] {
            let id = pad_button_id(name).unwrap();
            assert_eq!(pad_button_name(id).as_deref(), Some(name));
        }
        for name in [
            "leftx",
            "lefty",
            "rightx",
            "righty",
            "lefttrigger",
            "righttrigger",
        ] {
            let id = pad_axis_id(name).unwrap();
            assert_eq!(pad_axis_name(id).as_deref(), Some(name));
        }
    }

    #[test]
    fn deadzone_rescales() {
        assert_eq!(apply_deadzone(0.2, 0.25), 0.0);
        assert!((apply_deadzone(0.625, 0.25) - 0.5).abs() < 1e-6);
        assert_eq!(apply_deadzone(1.0, 0.25), 1.0);
    }
}

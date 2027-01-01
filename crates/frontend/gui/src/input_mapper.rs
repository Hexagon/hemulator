//! The keys and gamepads of the window, for [`emu_frontend::controls`] and for the user
//! who binds a button.
//!
//! Gamepads are handled through SDL's GameController API, so buttons and
//! axes are addressed by their standard names ("a", "leftshoulder",
//! "lefttrigger", …) regardless of the controller brand.
// TODO: Raw joysticks without a GameController mapping cannot be bound yet
// (see TODO.md)

use crate::input::PadInput;
use crate::window_backend::{key_to_string, Key, WindowBackend};
use emu_frontend::controls::InputDevices;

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

/// The keys and gamepads of the window
pub struct WindowDevices<'a>(pub &'a dyn WindowBackend);

impl InputDevices for WindowDevices<'_> {
    fn is_key_down(&self, key: Key) -> bool {
        self.0.is_key_down(key)
    }

    fn gamepads(&self) -> Vec<u32> {
        self.0.gamepads().into_iter().map(|(id, _)| id).collect()
    }

    fn pad_button(&self, pad: u32, name: &str) -> bool {
        pad_button_id(name).is_some_and(|id| self.0.gamepad_button_down(pad, id))
    }

    fn pad_axis(&self, pad: u32, name: &str) -> i16 {
        pad_axis_id(name).map_or(0, |id| self.0.gamepad_axis_value(pad, id))
    }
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
    use crate::input::{default_pad_bindings, PadState, PlayerBindings, VirtualButton};
    use emu_frontend::controls::read_pad_state;
    use std::collections::{BTreeMap, HashMap};

    /// Window backend stand-in with scripted keyboard and one gamepad
    #[derive(Default)]
    struct FakeWindow {
        keys: Vec<Key>,
        buttons: Vec<u8>,
        axes: HashMap<u8, i16>,
    }

    impl WindowBackend for FakeWindow {
        fn is_key_down(&self, key: Key) -> bool {
            self.keys.contains(&key)
        }
        fn is_key_pressed(&self, key: Key, _: bool) -> bool {
            self.keys.contains(&key)
        }
        fn get_size(&self) -> (usize, usize) {
            (0, 0)
        }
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
        let st = read_pad_state(&WindowDevices(&w), &n64_bindings(), Some(7), 0.25);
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
        let st = read_pad_state(&WindowDevices(&w), &n64_bindings(), None, 0.25);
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
        let st = read_pad_state(&WindowDevices(&w), &b, Some(7), 0.25);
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
}

//! From the keys and gamepads of the player to the emulated controllers.
//!
//! Every system goes through the same bindings ([`InputConfig::resolve`]). Only the
//! conversion to the system's controller differs ([`crate::system::Machine::set_pad`]). Where keys and
//! gamepads come from is up to the frontend: a window, or a client on the network.

use crate::input::{PadInput, PadState, PlayerBindings};
use crate::keys::{string_to_key, Key};
use crate::settings::InputConfig;
use crate::EmulatorSystem;

/// The keys and gamepads that a frontend has. Buttons and axes have the names of SDL's
/// GameController, such as "a", "leftshoulder" and "lefttrigger".
pub trait InputDevices {
    fn is_key_down(&self, key: Key) -> bool;

    /// The gamepads, in the order they were connected
    fn gamepads(&self) -> Vec<u32>;

    fn pad_button(&self, pad: u32, name: &str) -> bool;

    /// From -32768 to 32767, triggers from 0
    fn pad_axis(&self, pad: u32, name: &str) -> i16;

    /// Buttons on a touch screen, which are the first player's and need no bindings
    fn touch(&self) -> PadState {
        PadState::default()
    }
}

/// Read the input of all players and feed it to the emulated controllers. Returns how
/// strongly to shake each gamepad, with its slow and fast motor.
pub fn apply(
    sys: &mut EmulatorSystem,
    devices: &dyn InputDevices,
    input: &InputConfig,
) -> Vec<(u32, [u16; 2])> {
    let system = sys.system_name().to_string();
    let pads = if input.bindings.gamepad_enabled {
        devices.gamepads()
    } else {
        Vec::new()
    };
    let mut rumble = Vec::new();
    for port in 0..sys.controller_ports() {
        // TODO: Let the user pin a specific controller to a player (see TODO.md)
        let pad = pads.get(port).copied();
        let bindings = input.resolve(Some(&system), port);
        let mut state = read_pad_state(devices, &bindings, pad, input.bindings.deadzone);
        if port == 0 {
            state.add(&devices.touch());
        }
        // Ports beyond the first count as plugged in when a gamepad is
        // assigned to them (matters for systems that detect controllers)
        let connected = match sys {
            EmulatorSystem::PC(_) => bindings.keys.values().any(|keys| !keys.is_empty()),
            _ => port == 0,
        };
        sys.set_pad(port, &state, connected || pad.is_some());
        rumble.extend(pad.map(|pad| (pad, sys.rumble(port))));
    }
    rumble
}

/// The virtual controller of one player, from the keyboard and from `pad` if there is one.
pub fn read_pad_state(
    devices: &dyn InputDevices,
    bindings: &PlayerBindings,
    pad: Option<u32>,
    deadzone: f32,
) -> PadState {
    let mut state = PadState::default();
    for (button, keys) in &bindings.keys {
        let mut keys = keys.iter().filter_map(|key| string_to_key(key));
        if keys.any(|key| devices.is_key_down(key)) {
            state.feed(*button, 1.0);
        }
    }
    if let Some(pad) = pad {
        for (button, inputs) in &bindings.pad {
            for input in inputs {
                state.feed(*button, pad_input_value(devices, pad, input, deadzone));
            }
        }
    }
    state
}

/// Value of one gamepad input, from 0 to 1, with the dead zone applied to axes
fn pad_input_value(devices: &dyn InputDevices, pad: u32, input: &PadInput, deadzone: f32) -> f32 {
    match input {
        PadInput::Button(name) => f32::from(u8::from(devices.pad_button(pad, name))),
        PadInput::Axis { axis, positive } => {
            let raw = f32::from(devices.pad_axis(pad, axis));
            let value = if *positive {
                raw / 32767.0
            } else {
                -raw / 32768.0
            };
            apply_deadzone(value, deadzone)
        }
    }
}

/// Rescale `v` so that values inside the dead zone read 0 and full
/// deflection still reads 1.
fn apply_deadzone(v: f32, deadzone: f32) -> f32 {
    let dz = deadzone.clamp(0.0, 0.95);
    if v <= dz {
        0.0
    } else {
        ((v - dz) / (1.0 - dz)).min(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::create_system;
    use crate::input::VirtualButton;
    use crate::rom_detect::SystemType;
    use crate::settings::Settings;

    /// Two gamepads, and the first one holds "a" and its stick half to the left
    struct Pads;

    impl InputDevices for Pads {
        fn is_key_down(&self, _: Key) -> bool {
            false
        }

        fn gamepads(&self) -> Vec<u32> {
            vec![4, 9]
        }

        fn pad_button(&self, pad: u32, name: &str) -> bool {
            pad == 4 && name == "a"
        }

        fn pad_axis(&self, pad: u32, name: &str) -> i16 {
            if pad == 4 && name == "leftx" {
                -16384
            } else {
                0
            }
        }
    }

    #[test]
    fn a_gamepad_without_a_window_reaches_its_player() {
        let settings = Settings::default();
        let bindings = settings.input.resolve(Some("n64"), 0);
        let state = read_pad_state(&Pads, &bindings, Some(4), 0.25);
        assert!(state.pressed(VirtualButton::A));
        let (x, y) = state.n64_stick();
        assert!((-40..-20).contains(&x) && y == 0, "{x} {y}");
        let other = read_pad_state(&Pads, &bindings, Some(9), 0.25);
        assert_eq!(other, PadState::default());

        let mut sys = create_system(SystemType::N64, &settings);
        let shaken = apply(&mut sys, &Pads, &settings.input);
        assert_eq!(shaken, [(4, [0, 0]), (9, [0, 0])]);
    }

    #[test]
    fn deadzone_rescales() {
        assert_eq!(apply_deadzone(0.2, 0.25), 0.0);
        assert!((apply_deadzone(0.625, 0.25) - 0.5).abs() < 1e-6);
        assert_eq!(apply_deadzone(1.0, 0.25), 1.0);
    }
}

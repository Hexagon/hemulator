//! What the player does, for the machine

use crate::touch;
use emu_frontend::controls::{self, InputDevices};
use emu_frontend::input::PadState;
use emu_frontend::keys::Key;
use emu_frontend::mouse::{self, Movement, WholeCounts};
use emu_frontend::settings::Settings;
use emu_frontend::{c64, EmulatorSystem, Session};
use emu_stream::{buttons, Input, Pad, Rumble};
use std::collections::{BTreeMap, BTreeSet};

/// Keys, mouse and gamepads of the client
#[derive(Default)]
pub struct Player {
    /// The keys that are down, as virtual keys of Windows
    keys: BTreeSet<u8>,
    pads: BTreeMap<u16, Pad>,
    /// Buttons on the screen of the client
    touch: PadState,
    /// What the mouse holds, and how far it went since the machine was told
    mouse: Movement,
    counts: WholeCounts,
    /// Where the light gun or the pen points, and whether it is pressed
    aim: (Option<[f32; 2]>, bool),
    /// What the gamepads were last told
    rumble: BTreeMap<u16, [u16; 2]>,
}

impl Player {
    /// Something that the player did. It reaches the machine at once.
    pub fn act(&mut self, input: &Input, session: &mut Session, settings: &Settings) {
        let sys = &mut session.sys;
        match input {
            &Input::Key { code, down } => {
                if down {
                    self.keys.insert(code);
                } else {
                    self.keys.remove(&code);
                }
                if let Some((usage, name)) = key(code) {
                    // The joystick keys of a C64 are not typed too
                    let steers = match &*sys {
                        EmulatorSystem::C64(c64) if session.runtime.c64_input.is_joystick(c64) => {
                            let bindings = session.runtime.input(settings).resolve(Some("c64"), 0);
                            name.is_some_and(|key| c64::joystick_keys(&bindings).contains(&key))
                        }
                        _ => false,
                    };
                    if !(down && steers) {
                        type_key(sys, usage.into(), down);
                    }
                }
            }
            Input::Hold { values } => {
                self.touch = PadState::default();
                for (name, value) in values {
                    if let Some(button) = touch::button(name) {
                        self.touch.feed(button, *value);
                    }
                }
            }
            &Input::Pad(pad) => {
                self.pads.insert(pad.index, pad);
                // The mask tells which ones are left
                self.pads
                    .retain(|&index, _| index < 16 && pad.connected >> index & 1 != 0);
            }
            &Input::MouseMove { x, y } => {
                let scale = settings.input.mouse_sensitivity * mouse::speed(sys.system_type());
                self.mouse.motion = [x, y].map(|d| f32::from(d) * scale);
            }
            &Input::MouseButton { button, down } => {
                let place = match button {
                    1 => 0,
                    2 => 2,
                    3 => 1,
                    _ => return,
                };
                self.mouse.buttons[place] = down;
            }
            &Input::Wheel { steps } => self.mouse.wheel = steps.into(),
            &Input::Aim { at, down } => {
                let is_inside = |at: &[f32; 2]| at.iter().all(|at| (0.0..1.0).contains(at));
                self.aim = (at.filter(is_inside), down);
            }
        }
        self.hold(session, settings);
    }

    /// Feed what is held down to the machine. Returns the gamepads to shake differently
    /// than before.
    pub fn hold(&mut self, session: &mut Session, settings: &Settings) -> Vec<Rumble> {
        let changed = self.hold_controllers(session, settings);
        // These add to the buttons of the controllers
        let c64_input = session.runtime.c64_input;
        mouse::apply(&mut session.sys, self.mouse, &mut self.counts, c64_input);
        (self.mouse.motion, self.mouse.wheel) = ([0.0; 2], 0);
        let (at, down) = self.aim;
        let pointer = mouse::Pointer {
            position: at,
            buttons: [down, false, false],
            wheel: 0,
        };
        mouse::aim(&mut session.sys, pointer);
        changed
    }

    fn hold_controllers(&mut self, session: &mut Session, settings: &Settings) -> Vec<Rumble> {
        let input = session.runtime.input(settings).clone();
        if let EmulatorSystem::C64(sys) = &mut session.sys {
            let config = session.runtime.c64_input;
            let pads = if input.bindings.gamepad_enabled {
                self.gamepads()
            } else {
                Vec::new()
            };
            for number in 0..c64::player_count(sys) {
                let mut bindings = input.resolve(Some("c64"), number);
                // The keys belong to the keyboard, unless the project says otherwise
                if !config.is_joystick(sys) {
                    bindings.keys.clear();
                }
                let (pad, deadzone) = (pads.get(number).copied(), input.bindings.deadzone);
                let mut state = controls::read_pad_state(self, &bindings, pad, deadzone);
                if number == 0 {
                    state.add(&self.touch);
                }
                c64::apply(sys, number, &state, config);
            }
            return Vec::new();
        }
        let mut changed = Vec::new();
        for (pad, strength) in controls::apply(&mut session.sys, self, &input) {
            let pad = pad as u16;
            if self.rumble.insert(pad, strength).unwrap_or_default() != strength {
                changed.push(Rumble { pad, strength });
            }
        }
        changed
    }

    /// The player is gone: let go of everything
    pub fn leave(mut self, session: &mut Session, settings: &Settings) {
        for code in std::mem::take(&mut self.keys) {
            let input = Input::Key { code, down: false };
            self.act(&input, session, settings);
        }
        self.mouse = Movement::default();
        self.aim = (None, false);
        self.pads.clear();
        self.touch = PadState::default();
        self.hold(session, settings);
    }
}

/// Press or release a key on the keyboard of a computer. `usage` is its number in the USB
/// standard, which SDL uses too.
fn type_key(sys: &mut EmulatorSystem, usage: u32, down: bool) {
    match sys {
        EmulatorSystem::PC(sys) => sys.key_event_sdl2(usage, down),
        EmulatorSystem::PC64(sys) => sys.key_event(usage, down),
        EmulatorSystem::C64(sys) => sys.key_event(usage, down),
        EmulatorSystem::MSX(sys) => sys.key_event(usage, down),
        EmulatorSystem::Atari800(sys) => sys.key_event(usage, down),
        EmulatorSystem::SG1000(sys) => sys.key_event(usage, down),
        _ => {}
    }
}

impl InputDevices for Player {
    fn is_key_down(&self, wanted: Key) -> bool {
        let mut keys = self.keys.iter().filter_map(|&code| key(code));
        keys.any(|(_, key)| key == Some(wanted))
    }

    fn gamepads(&self) -> Vec<u32> {
        self.pads.keys().map(|&index| index.into()).collect()
    }

    fn pad_button(&self, pad: u32, name: &str) -> bool {
        let bit = match name {
            "a" => buttons::A,
            "b" => buttons::B,
            "x" => buttons::X,
            "y" => buttons::Y,
            "back" => buttons::BACK,
            "guide" => buttons::GUIDE,
            "start" => buttons::START,
            "leftstick" => buttons::LEFT_STICK,
            "rightstick" => buttons::RIGHT_STICK,
            "leftshoulder" => buttons::LEFT_SHOULDER,
            "rightshoulder" => buttons::RIGHT_SHOULDER,
            "dpup" => buttons::UP,
            "dpdown" => buttons::DOWN,
            "dpleft" => buttons::LEFT,
            "dpright" => buttons::RIGHT,
            _ => return false,
        };
        self.pad(pad).is_some_and(|pad| pad.buttons & bit != 0)
    }

    fn pad_axis(&self, pad: u32, name: &str) -> i16 {
        let Some(pad) = self.pad(pad) else {
            return 0;
        };
        // SDL has down as positive
        let down = |up: i16| up.saturating_neg();
        // From 0 to 255 to 0 to 32767
        let trigger = |value: u8| i16::from(value) * 128 + i16::from(value) / 2;
        match name {
            "leftx" => pad.sticks[0][0],
            "lefty" => down(pad.sticks[0][1]),
            "rightx" => pad.sticks[1][0],
            "righty" => down(pad.sticks[1][1]),
            "lefttrigger" => trigger(pad.triggers[0]),
            "righttrigger" => trigger(pad.triggers[1]),
            _ => 0,
        }
    }

    fn touch(&self) -> PadState {
        self.touch
    }
}

impl Player {
    fn pad(&self, index: u32) -> Option<&Pad> {
        self.pads.get(&u16::try_from(index).ok()?)
    }
}

/// From a virtual key of Windows to the number in the USB standard, and to the name that
/// it has in the settings
fn key(code: u8) -> Option<(u8, Option<Key>)> {
    use Key::*;
    const DIGITS: [Key; 10] = [Key1, Key2, Key3, Key4, Key5, Key6, Key7, Key8, Key9, Key0];
    const LETTERS: [Key; 26] = [
        A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    ];
    const FUNCTIONS: [Key; 12] = [F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12];
    let named = |usage, key| Some((usage, Some(key)));
    match code {
        b'0' => named(39, Key0),
        b'1'..=b'9' => named(30 + code - b'1', DIGITS[usize::from(code - b'1')]),
        b'A'..=b'Z' => named(4 + code - b'A', LETTERS[usize::from(code - b'A')]),
        0x70..=0x7b => named(58 + code - 0x70, FUNCTIONS[usize::from(code - 0x70)]),
        0x08 => named(42, Backspace),
        0x09 => named(43, Tab),
        0x0d => named(40, Enter),
        0x1b => named(41, Escape),
        0x20 => named(44, Space),
        0x21 => named(75, PageUp),
        0x22 => named(78, PageDown),
        0x25 => named(80, Left),
        0x26 => named(82, Up),
        0x27 => named(79, Right),
        0x28 => named(81, Down),
        0x10 | 0xa0 => named(225, LeftShift),
        0xa1 => named(229, RightShift),
        0x11 | 0xa2 => named(224, LeftCtrl),
        0xa3 => named(228, RightCtrl),
        0x12 | 0xa4 => named(226, LeftAlt),
        0xa5 => named(230, RightAlt),
        0xba => named(51, Semicolon),
        0xbb => named(46, Equals),
        0xbc => named(54, Comma),
        0xbd => named(45, Minus),
        0xbe => named(55, Period),
        0xbf => named(56, Slash),
        0xc0 => named(53, Backtick),
        0xdb => named(47, LeftBracket),
        0xdc => named(49, Backslash),
        0xdd => named(48, RightBracket),
        0xde => named(52, Apostrophe),
        // Without a name in the settings
        0x13 => Some((72, None)),                      // Pause
        0x14 => Some((57, None)),                      // Caps Lock
        0x23 => Some((77, None)),                      // End
        0x24 => Some((74, None)),                      // Home
        0x2c => Some((70, None)),                      // Print Screen
        0x2d => Some((73, None)),                      // Insert
        0x2e => Some((76, None)),                      // Delete
        0x5b => Some((227, None)),                     // Left Windows
        0x5c => Some((231, None)),                     // Right Windows
        0x5d => Some((101, None)),                     // Menu
        0x60 => Some((98, None)),                      // 0 on the number pad
        0x61..=0x69 => Some((89 + code - 0x61, None)), // 1 to 9 there
        0x6a => Some((85, None)),                      // *
        0x6b => Some((87, None)),                      // +
        0x6d => Some((86, None)),                      // -
        0x6e => Some((99, None)),                      // .
        0x6f => Some((84, None)),                      // /
        0x90 => Some((83, None)),                      // Num Lock
        0x91 => Some((71, None)),                      // Scroll Lock
        0xe2 => Some((100, None)),                     // The one beside the left Shift
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_frontend::input::VirtualButton;
    use emu_frontend::rom_detect::SystemType;

    fn pad(index: u16, connected: u16, buttons: u32) -> Input {
        Input::Pad(Pad {
            index,
            connected,
            buttons,
            triggers: [255, 0],
            sticks: [[0, 32767], [-32768, 0]],
        })
    }

    #[test]
    fn a_gamepad_of_the_client_is_one_of_sdl() {
        let (mut player, mut session) = (Player::default(), Session::new());
        let settings = Settings::default();
        player.act(&pad(0, 3, 0), &mut session, &settings);
        player.act(&pad(1, 3, buttons::B), &mut session, &settings);
        assert_eq!(player.gamepads(), [0, 1]);
        assert!(player.pad_button(1, "b") && !player.pad_button(0, "b"));
        assert_eq!(player.pad_axis(1, "lefty"), -32767);
        assert_eq!(player.pad_axis(1, "rightx"), -32768);
        assert_eq!(player.pad_axis(1, "lefttrigger"), 32767);

        // A is the right one on a controller of the NES
        let bindings = settings.input.resolve(Some("nes"), 0);
        let state = controls::read_pad_state(&player, &bindings, Some(1), 0.25);
        assert!(state.pressed(VirtualButton::A) && state.pressed(VirtualButton::Up));

        // The first one is unplugged
        player.act(&pad(1, 2, 0), &mut session, &settings);
        assert_eq!(player.gamepads(), [1]);
    }

    #[test]
    fn a_stick_on_the_screen_goes_half_way() {
        let (mut player, mut session) = (Player::default(), Session::new());
        let settings = Settings::default();
        let input = |values: &[(&str, f32)]| Input::Hold {
            values: values.iter().map(|(n, v)| (n.to_string(), *v)).collect(),
        };
        let held = input(&[("Z", 1.0), ("StickLeft", 0.5), ("Nothing", 1.0)]);
        player.act(&held, &mut session, &settings);
        let state = player.touch();
        assert!(state.pressed(VirtualButton::Z) && !state.pressed(VirtualButton::A));
        assert_eq!(state.n64_stick(), (-43, 0));
        // The next one has all that is still held
        player.act(&input(&[("A", 1.0)]), &mut session, &settings);
        let state = player.touch();
        assert!(state.pressed(VirtualButton::A) && !state.pressed(VirtualButton::Z));
    }

    #[test]
    fn a_mouse_is_for_every_system_that_has_one() {
        let (mut player, mut session) = (Player::default(), Session::new());
        let settings = Settings::default();
        session.sys = emu_frontend::create_system(SystemType::NDS, &settings);
        assert!(mouse::aims(&session.sys) && !mouse::is_used(&session.sys));
        let aim = |at, down| Input::Aim { at, down };
        player.act(&aim(Some([0.5, 0.9]), true), &mut session, &settings);
        assert_eq!(player.aim, (Some([0.5, 0.9]), true));
        // Beside the picture
        player.act(&aim(Some([0.5, 1.0]), true), &mut session, &settings);
        assert_eq!(player.aim, (None, true));

        // How far it went is for the machine only once, and the button stays
        let (motion, button) = (
            Input::MouseMove { x: 5, y: 0 },
            Input::MouseButton {
                button: 3,
                down: true,
            },
        );
        player.act(&button, &mut session, &settings);
        player.act(&motion, &mut session, &settings);
        assert_eq!(player.mouse.motion, [0.0; 2]);
        assert_eq!(player.mouse.buttons, [false, true, false]);
    }

    #[test]
    fn keys_steer_as_in_the_window() {
        let (mut player, mut session) = (Player::default(), Session::new());
        let settings = Settings::default();
        for (code, name) in [
            (b'Z', Key::Z),
            (b'0', Key::Key0),
            (0x7b, Key::F12),
            (0x26, Key::Up),
        ] {
            let input = |down| Input::Key { code, down };
            player.act(&input(true), &mut session, &settings);
            assert!(player.is_key_down(name));
            player.act(&input(false), &mut session, &settings);
            assert!(!player.is_key_down(name));
        }
    }

    #[test]
    fn every_key_has_its_own_number() {
        let numbers: Vec<u8> = (0..=255).filter_map(key).map(|(usage, _)| usage).collect();
        let different: BTreeSet<u8> = numbers.iter().copied().collect();
        // Shift, Ctrl and Alt come with and without a side
        assert_eq!(numbers.len(), different.len() + 3);
        for name in Key::ALL {
            assert!(
                (0..=255).filter_map(key).any(|(_, key)| key == Some(name)),
                "{name:?}"
            );
        }
    }
}

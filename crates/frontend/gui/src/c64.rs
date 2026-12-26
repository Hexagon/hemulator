//! Commodore 64: finding its ROMs, and keyboard and controllers
//!
//! The keyboard of the host is both the C64's keyboard and, through the
//! controller bindings, a joystick. Joystick keys must not type at the same
//! time, so they go to one of the two.

use crate::archive;
use crate::input::{PadState, PlayerBindings, VirtualButton as V};
use crate::rom_detect::SystemType;
use crate::settings::Settings;
use crate::window_backend::{string_to_key, Key};
use emu_c64::controller::{ControllerKind, DOWN, FIRE, LEFT, RIGHT, UP};
use emu_c64::keyboard::SPACE_BUTTON;
use emu_c64::{media, C64System};
use emu_core::options::OptionValue;
use emu_core::System;
use std::path::{Path, PathBuf};

const ROMS: [&str; 4] = ["KERNAL", "BASIC", "Characters", "Drive"];
/// Folders next to a game in which ROMs are looked for
const ROM_FOLDERS: [&str; 5] = ["", "roms", "bios", "C64", "DRIVES"];
/// Larger files are no ROMs
const MAX_ROM_SIZE: u64 = 0x4000;

/// Turn of a paddle per frame with the stick or key all the way, where 1.0 is
/// from stop to stop
const PADDLE_SPEED: f32 = 1.0 / 45.0;
/// Turn per unit of the host's mouse movement
const PADDLE_MOUSE_SPEED: f32 = 1.0 / 600.0;
/// Steps of the 1351 per frame with the stick or key all the way. Two of them
/// are usually one pixel.
const STICK_MOUSE_SPEED: f32 = 4.0;
/// Steps of the 1351 per unit of the host's mouse movement
const MOUSE_SPEED: f32 = 1.0;

/// What the keys that are bound to the first joystick do
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JoystickKeys {
    /// They type while a program waits for a line of text, and are a joystick
    /// otherwise
    #[default]
    Automatic,
    Joystick,
    Type,
}

impl OptionValue for JoystickKeys {
    fn choices() -> Vec<Self> {
        vec![Self::Automatic, Self::Joystick, Self::Type]
    }

    fn label(self) -> String {
        match self {
            Self::Automatic => "Automatic: type at a prompt",
            Self::Joystick => "Joystick",
            Self::Type => "Type",
        }
        .into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct InputConfig {
    /// The first player has control port 1. Most games use port 2.
    pub swapped: bool,
    pub keys: JoystickKeys,
}

impl InputConfig {
    /// Whether the keys bound to the joystick are one at the moment
    pub fn is_joystick(&self, sys: &C64System) -> bool {
        match self.keys {
            JoystickKeys::Automatic => !sys.is_waiting_for_text(),
            JoystickKeys::Joystick => true,
            JoystickKeys::Type => false,
        }
    }
}

/// A new machine with its media
pub struct Loaded {
    pub system: C64System,
    /// Mount points and files
    pub mounts: Vec<(String, String)>,
    pub message: String,
}

/// Build a machine for a program, disk, tape or cartridge. The ROMs come from
/// the current machine, or from files near the program or near `rom_file`.
pub fn load(
    data: &[u8],
    path: &str,
    rom_file: Option<&str>,
    current: Option<&mut C64System>,
    settings: &Settings,
) -> Result<Loaded, String> {
    let extension = Path::new(path).extension().unwrap_or_default();
    let point = media::mount_point(data, &extension.to_string_lossy())
        .ok_or("not a file for the C64".to_string())?;
    let mut loaded = Loaded {
        system: C64System::new(),
        mounts: Vec::new(),
        message: String::new(),
    };
    match current {
        Some(current) if current.has_system_roms() => {
            // The current machine keeps its ROMs if the file is refused.
            C64System::new()
                .mount(point, data)
                .map_err(|e| e.to_string())?;
            for option in current.machine_options() {
                // They come from the same system, so all of them are known.
                let _ = loaded.system.set_machine_option(option.id, &option.value);
            }
            loaded.system.take_roms(current);
        }
        _ => {
            let saved = settings.machine.get(SystemType::C64.id());
            for (id, value) in saved.into_iter().flatten() {
                if let Err(e) = loaded.system.set_machine_option(id, value) {
                    eprintln!("Machine setting in config.json not used: {e}");
                }
            }
            for near in rom_file.into_iter().chain([path]) {
                mount_roms(&mut loaded, near);
            }
        }
    }
    loaded
        .system
        .mount(point, data)
        .map_err(|e| e.to_string())?;
    loaded.mounts.push((point.to_string(), path.to_string()));
    loaded.message = if loaded.system.has_system_roms() || point == "Cartridge" {
        format!("C64: {point} loaded")
    } else {
        "C64: KERNAL, BASIC and character ROM not found. Put them next to the program, or \
         mount them in the Mounts section"
            .to_string()
    };
    if point == "Disk" && !loaded.system.is_mounted("Drive") {
        loaded
            .message
            .push_str(". Without a 1541 ROM only the first program of the disk is loaded");
    }
    Ok(loaded)
}

/// Mount the ROMs that are in the folder of a file and in some folders in it.
fn mount_roms(loaded: &mut Loaded, near: &str) {
    let folder = archive::folder(Path::new(near));
    let mut files: Vec<PathBuf> = ROM_FOLDERS
        .iter()
        .map(|name| match folder.join(name) {
            path if path.as_os_str().is_empty() => PathBuf::from("."),
            path => path,
        })
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flat_map(|entries| entries.flatten().map(|entry| entry.path()))
        .filter(|path| {
            let info = std::fs::metadata(path);
            info.is_ok_and(|i| i.is_file() && matches!(i.len(), 0x1000 | 0x2000 | MAX_ROM_SIZE))
        })
        .collect();
    // Among versions of the same ROM, the last name is usually the newest
    files.sort();
    for path in files.into_iter().rev() {
        let Ok(data) = std::fs::read(&path) else {
            continue;
        };
        if let Some(id) = media::identify_rom(&data).filter(|id| ROMS.contains(id)) {
            if !loaded.system.is_mounted(id) && loaded.system.mount(id, &data).is_ok() {
                let path = path.to_string_lossy().to_string();
                loaded.mounts.push((id.to_string(), path));
            }
        }
    }
}

/// Keys of the first player's joystick, which do not type while they are one
pub fn joystick_keys(bindings: &PlayerBindings) -> Vec<Key> {
    [V::Up, V::Down, V::Left, V::Right, V::A, V::B]
        .iter()
        .filter_map(|button| bindings.keys.get(button))
        .flatten()
        .filter_map(|name| string_to_key(name))
        .collect()
}

/// Control port (0 or 1) and paddle of each player. A pair of paddles is for
/// two players.
fn players(sys: &C64System, config: InputConfig) -> Vec<(usize, usize)> {
    let first = !config.swapped as usize;
    [first, 1 - first]
        .into_iter()
        .flat_map(|port| {
            let count = match sys.control_port(port).kind() {
                ControllerKind::Paddles => 2,
                _ => 1,
            };
            (0..count).map(move |paddle| (port, paddle))
        })
        .collect()
}

pub fn player_count(sys: &C64System) -> usize {
    players(sys, InputConfig::default()).len()
}

/// Feed one player's controller for a frame.
pub fn apply(sys: &mut C64System, player: usize, pad: &PadState, config: InputConfig) {
    let Some(&(port, paddle)) = players(sys, config).get(player) else {
        return;
    };
    let mut c = sys.control_port(port);
    let switches = |buttons: &[(V, u8)]| {
        let pressed = buttons.iter().filter(|(button, _)| pad.pressed(*button));
        pressed.fold(0, |state, (_, switch)| state | switch)
    };
    // With the stick in one direction, either input is at 1.0 at most
    let axis = |plus: [V; 2], minus: [V; 2]| {
        let [plus, minus] = [plus, minus].map(|[a, b]| pad.value(a).max(pad.value(b)));
        (plus - minus).clamp(-1.0, 1.0)
    };
    let right = axis([V::Right, V::StickRight], [V::Left, V::StickLeft]);
    match c.kind() {
        ControllerKind::Joystick => {
            c.switches = switches(&[
                (V::Up, UP),
                (V::Down, DOWN),
                (V::Left, LEFT),
                (V::Right, RIGHT),
                (V::A, FIRE),
            ]);
        }
        ControllerKind::Paddles => {
            let button = [LEFT, RIGHT][paddle];
            c.switches = c.switches & !button | switches(&[(V::A, button)]);
            c.turn_paddle(paddle, right * PADDLE_SPEED);
        }
        ControllerKind::Mouse => {
            let down = axis([V::Down, V::StickDown], [V::Up, V::StickUp]);
            c.switches = switches(&[(V::A, FIRE), (V::B, UP)]);
            c.move_mouse(right * STICK_MOUSE_SPEED, down * STICK_MOUSE_SPEED);
        }
    }
    let has_joystick = c.kind() == ControllerKind::Joystick;
    sys.set_control_port(port, c);
    // Many games have a second button on the space bar
    if player == 0 {
        sys.key_event(SPACE_BUTTON, has_joystick && pad.pressed(V::B));
    }
}

/// Control port with the controller that the host's mouse moves
fn mouse_port(sys: &C64System, config: InputConfig) -> Option<usize> {
    let mut ports = players(sys, config).into_iter().map(|(port, _)| port);
    ports.find(|&port| sys.control_port(port).kind() != ControllerKind::Joystick)
}

pub fn uses_mouse(sys: &C64System) -> bool {
    mouse_port(sys, InputConfig::default()).is_some()
}

/// Move the first mouse or paddle with the host's mouse. `motion` is to the
/// right and down. Called after [`apply`], as the buttons (left and right) add
/// to those of the player's controller.
pub fn apply_mouse(sys: &mut C64System, motion: [f32; 2], buttons: [bool; 2], config: InputConfig) {
    let Some(port) = mouse_port(sys, config) else {
        return;
    };
    let mut c = sys.control_port(port);
    let [left, right] = buttons.map(|pressed| if pressed { 0xFF } else { 0 });
    if c.kind() == ControllerKind::Paddles {
        c.turn_paddle(0, motion[0] * PADDLE_MOUSE_SPEED);
        c.switches |= left & LEFT;
    } else {
        c.move_mouse(motion[0] * MOUSE_SPEED, motion[1] * MOUSE_SPEED);
        c.switches |= left & FIRE | right & UP;
    }
    sys.set_control_port(port, c);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(buttons: &[V]) -> PadState {
        let mut pad = PadState::default();
        for &button in buttons {
            pad.feed(button, 1.0);
        }
        pad
    }

    #[test]
    fn first_player_has_port_2_unless_swapped() {
        let mut sys = C64System::new();
        let swapped = InputConfig {
            swapped: true,
            ..Default::default()
        };
        assert_eq!(player_count(&sys), 2);
        assert!(!uses_mouse(&sys));
        apply(&mut sys, 0, &pad(&[V::Up, V::A]), InputConfig::default());
        assert_eq!(sys.control_port(1).switches, UP | FIRE);
        apply(&mut sys, 0, &pad(&[V::Left]), swapped);
        assert_eq!(sys.control_port(0).switches, LEFT);
    }

    #[test]
    fn two_players_share_a_pair_of_paddles() {
        let mut sys = C64System::new();
        let config = InputConfig::default();
        sys.set_machine_option("port2", "Paddles").unwrap();
        assert_eq!(player_count(&sys), 3);
        for _ in 0..100 {
            apply(&mut sys, 0, &pad(&[V::Left, V::A]), config);
            apply(&mut sys, 1, &pad(&[V::Right]), config);
        }
        assert_eq!(sys.control_port(1).pots(), [255, 0]);
        assert_eq!(sys.control_port(1).switches, LEFT);
        apply(&mut sys, 0, &pad(&[]), config);
        apply(&mut sys, 1, &pad(&[V::A]), config);
        assert_eq!(sys.control_port(1).switches, RIGHT);
        // The third player has the joystick in the other port
        apply(&mut sys, 2, &pad(&[V::Down]), config);
        assert_eq!(sys.control_port(0).switches, DOWN);
    }

    #[test]
    fn mouse_moves_the_mouse() {
        let mut sys = C64System::new();
        let config = InputConfig::default();
        sys.set_machine_option("port1", "Mouse").unwrap();
        assert!(uses_mouse(&sys));
        apply(&mut sys, 1, &pad(&[]), config);
        apply_mouse(&mut sys, [20.0, -10.0], [true, true], config);
        assert_eq!(sys.control_port(0).pots(), [0x40 + 20, 0x40 + 10]);
        assert_eq!(sys.control_port(0).switches, FIRE | UP);
        apply(&mut sys, 1, &pad(&[]), config);
        assert_eq!(sys.control_port(0).switches, 0);
        // The joystick in the other port is still the first player's
        apply(&mut sys, 0, &pad(&[V::A]), config);
        assert_eq!(sys.control_port(1).switches, FIRE);
    }

    #[test]
    fn roms_are_found_by_their_contents() {
        let folder = std::env::temp_dir().join(format!("hemulator-c64-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("roms")).unwrap();
        let mut basic = vec![0; 0x2000];
        basic[4..12].copy_from_slice(b"CBMBASIC");
        std::fs::write(folder.join("roms").join("anything.rom"), basic).unwrap();
        std::fs::write(folder.join("other.bin"), vec![0; 0x2000]).unwrap();
        let program = folder.join("game.prg").to_string_lossy().to_string();
        let loaded = load(&[1, 8, 0, 0], &program, None, None, &Settings::default()).unwrap();
        let ids: Vec<&str> = loaded.mounts.iter().map(|m| m.0.as_str()).collect();
        assert_eq!(ids, ["BASIC", "Program"]);
        assert!(!loaded.system.has_system_roms());
        assert!(loaded.message.contains("ROM not found"));
        assert!(load(b"?", "readme.txt", None, None, &Settings::default()).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}

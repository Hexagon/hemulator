//! Find out what a program was written for
//!
//! Programs have no header. Known ones are looked up in the CHIP-8 database;
//! of others, the instructions they can reach tell which extensions they use.

use crate::variant::{Chip8Mode, IndexStep, Quirks};
use crate::PROGRAM_START;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

const DATABASE: &str = include_str!("programs.txt");

/// How to run a program
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub mode: Chip8Mode,
    pub quirks: Quirks,
    /// Instructions per frame
    pub speed: u32,
    /// The keypad's keys for the directions and two buttons
    pub keys: GamepadKeys,
    /// Whether the program is in the database
    pub known: bool,
}

/// Keys of the hexadecimal keypad that a program uses like a gamepad
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamepadKeys {
    pub up: Option<u8>,
    pub down: Option<u8>,
    pub left: Option<u8>,
    pub right: Option<u8>,
    pub a: Option<u8>,
    pub b: Option<u8>,
}

impl Default for GamepadKeys {
    /// What Octo, with which most newer programs were made, puts on the arrow
    /// keys and the space bar
    fn default() -> Self {
        Self {
            up: Some(5),
            down: Some(8),
            left: Some(7),
            right: Some(9),
            a: Some(6),
            b: Some(4),
        }
    }
}

impl Profile {
    pub fn of_mode(mode: Chip8Mode) -> Self {
        Self {
            mode,
            quirks: mode.quirks(),
            speed: mode.default_speed(),
            keys: GamepadKeys::default(),
            known: false,
        }
    }

    /// `None` if the program needs a Mega-CHIP, which is not supported
    pub fn of_program(program: &[u8]) -> Option<Self> {
        look_up(program).or_else(|| analyze(program).map(Self::of_mode))
    }
}

fn look_up(program: &[u8]) -> Option<Profile> {
    let hash: String = Sha1::digest(program)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let line = DATABASE.lines().find(|line| line.starts_with(&hash))?;
    parse(line)
}

fn parse(line: &str) -> Option<Profile> {
    let mut fields = line.split(' ').skip(1);
    let mut profile = Profile::of_mode(Chip8Mode::from_id(fields.next()?)?);
    profile.known = true;
    for field in fields {
        let (name, value) = field.split_once('=')?;
        let on = value == "1";
        let quirks = &mut profile.quirks;
        match name {
            "t" => profile.speed = value.parse().ok()?,
            "k" => {
                let mut keys = value.chars().map(|c| c.to_digit(16).map(|key| key as u8));
                let mut next = || keys.next().flatten();
                profile.keys = GamepadKeys {
                    up: next(),
                    down: next(),
                    left: next(),
                    right: next(),
                    a: next(),
                    b: next(),
                };
            }
            "shift" => quirks.shift_in_place = on,
            "wrap" => quirks.wrap_sprites = on,
            "jump" => quirks.jump_with_vx = on,
            "vblank" => quirks.wait_for_vblank = on,
            "logic" => quirks.logic_clears_vf = on,
            "memoryIncrementByX" if on => quirks.index_after_transfer = IndexStep::AtEnd,
            "memoryLeaveIUnchanged" if on => quirks.index_after_transfer = IndexStep::Unchanged,
            "memoryIncrementByX" | "memoryLeaveIUnchanged" => {
                quirks.index_after_transfer = IndexStep::PastEnd
            }
            _ => return None,
        }
    }
    Some(profile)
}

/// Follow the program from its start and look for instructions of the
/// extensions. `None` if it is for the Mega-CHIP.
fn analyze(program: &[u8]) -> Option<Chip8Mode> {
    if program.len() > Chip8Mode::Chip8.memory_size() - PROGRAM_START {
        return Some(Chip8Mode::XoChip);
    }
    let opcode_at = |address: usize| {
        let offset = address.checked_sub(PROGRAM_START)?;
        let bytes = program.get(offset..offset + 2)?;
        Some(u16::from_be_bytes([bytes[0], bytes[1]]))
    };
    if opcode_at(PROGRAM_START) == Some(0x1260) {
        return Some(Chip8Mode::Chip8Hires);
    }

    let mut seen = vec![false; PROGRAM_START + program.len()];
    let mut to_visit = vec![PROGRAM_START];
    let mut found = Chip8Mode::Chip8;
    while let Some(address) = to_visit.pop() {
        let Some(opcode) = opcode_at(address) else {
            continue;
        };
        if std::mem::replace(&mut seen[address], true) {
            continue;
        }
        let target = (opcode & 0xFFF) as usize;
        let next = address + 2;
        match opcode {
            0x00EE | 0x00FD | 0xB000..=0xBFFF => {}
            0x1000..=0x1FFF => to_visit.push(target),
            0x2000..=0x2FFF => to_visit.extend([next, target]),
            0x3000..=0x4FFF | 0x9000..=0x9FFF | 0xE000..=0xEFFF => {
                to_visit.extend([next, next + 2])
            }
            0x5000..=0x5FFF if opcode & 0xF == 0 => to_visit.extend([next, next + 2]),
            _ => to_visit.push(next),
        }
        match opcode {
            0x0011 => return None,
            0x00D1..=0x00DF | 0xF000 | 0xF002 | 0xF101 | 0xF201 | 0xF301 => {
                found = Chip8Mode::XoChip
            }
            0x5000..=0x5FFF if matches!(opcode & 0xF, 2 | 3) => found = Chip8Mode::XoChip,
            0xF000..=0xFFFF if opcode & 0xFF == 0x3A => found = Chip8Mode::XoChip,
            _ if found == Chip8Mode::XoChip => {}
            0x00C1..=0x00CF | 0x00FB..=0x00FF => found = Chip8Mode::SuperChip,
            0xF000..=0xFFFF if matches!(opcode & 0xFF, 0x30 | 0x75 | 0x85) => {
                found = Chip8Mode::SuperChip
            }
            _ => {}
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_database_can_be_read() {
        let lines: Vec<_> = DATABASE.lines().filter(|l| !l.starts_with('#')).collect();
        assert!(lines.len() > 500);
        for line in lines {
            assert!(line.len() > 41 && line.as_bytes()[40] == b' ', "{line}");
            let profile = parse(line).unwrap_or_else(|| panic!("{line}"));
            assert!(profile.speed > 0, "{line}");
        }
    }

    #[test]
    fn database_fields() {
        let profile = parse("0 schip t=200 shift=0 memoryLeaveIUnchanged=0 k=58-97A").unwrap();
        assert_eq!((profile.mode, profile.speed), (Chip8Mode::SuperChip, 200));
        assert!(!profile.quirks.shift_in_place);
        assert!(profile.quirks.jump_with_vx);
        assert_eq!(profile.quirks.index_after_transfer, IndexStep::PastEnd);
        let keys = profile.keys;
        assert_eq!((keys.up, keys.left, keys.b), (Some(5), None, Some(0xA)));
        assert!(parse("0 other").is_none());
    }

    #[test]
    fn instructions_tell_the_mode() {
        let mode = |program: &[u16]| {
            let bytes: Vec<u8> = program.iter().flat_map(|op| op.to_be_bytes()).collect();
            analyze(&bytes).unwrap()
        };
        assert_eq!(mode(&[0x00E0, 0x1202]), Chip8Mode::Chip8);
        assert_eq!(mode(&[0x00FF, 0x1202]), Chip8Mode::SuperChip);
        assert_eq!(mode(&[0x00FF, 0x5122, 0x00C4]), Chip8Mode::XoChip);
        // Data after a jump is not code
        assert_eq!(mode(&[0x1204, 0x00FF, 0x1204]), Chip8Mode::Chip8);
        // Both ways after a condition, and the program goes on after a call
        assert_eq!(mode(&[0x3000, 0x1202, 0xF201]), Chip8Mode::XoChip);
        assert_eq!(
            mode(&[0x2206, 0x00FE, 0x1204, 0x00EE]),
            Chip8Mode::SuperChip
        );
        assert_eq!(mode(&[0x1260]), Chip8Mode::Chip8Hires);
        assert_eq!(analyze(&[0; 3585]), Some(Chip8Mode::XoChip));
        assert_eq!(analyze(&[0x00, 0x11]), None);
    }
}

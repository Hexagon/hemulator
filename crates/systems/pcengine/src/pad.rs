//! The port for control pads, with the multitap for five of them, the mouse and the
//! Memory Base 128

use crate::memory_base::MemoryBase;
use crate::mouse::Mouse;
use emu_core::options::OptionValue;
use serde::{Deserialize, Serialize};

/// Buttons of a pad, for [`crate::PcEngineSystem::set_buttons`]. The two buttons of
/// the first pads are I and II.
pub mod buttons {
    pub const UP: u16 = 0x001;
    pub const RIGHT: u16 = 0x002;
    pub const DOWN: u16 = 0x004;
    pub const LEFT: u16 = 0x008;
    pub const I: u16 = 0x010;
    pub const II: u16 = 0x020;
    pub const SELECT: u16 = 0x040;
    pub const RUN: u16 = 0x080;
    pub const III: u16 = 0x100;
    pub const IV: u16 = 0x200;
    pub const V: u16 = 0x400;
    pub const VI: u16 = 0x800;
}

/// Pads on a multitap
pub const PADS: usize = 5;

/// The kind of all pads
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PadKind {
    #[default]
    TwoButtons,
    /// Avenue Pad 3. A switch on the pad decides whether button III is Select or Run.
    ThreeButtonsSelect,
    ThreeButtonsRun,
    /// Avenue Pad 6. Only a few games know it, and others see buttons that are not
    /// pressed.
    SixButtons,
}

impl OptionValue for PadKind {
    fn choices() -> Vec<Self> {
        vec![
            Self::TwoButtons,
            Self::ThreeButtonsSelect,
            Self::ThreeButtonsRun,
            Self::SixButtons,
        ]
    }

    fn label(self) -> String {
        match self {
            Self::TwoButtons => "2 buttons",
            Self::ThreeButtonsSelect => "3 buttons, III is Select",
            Self::ThreeButtonsRun => "3 buttons, III is Run",
            Self::SixButtons => "6 buttons",
        }
        .into()
    }
}

/// A switch above button I or II of the Turbo Pad: the button fires by itself while it
/// is held. A counter in the pad runs with the CLR line, which most games pulse once per
/// frame, and releases the button half of the time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Turbo {
    #[default]
    Off,
    /// Eight pulses for a shot
    Slow,
    /// Four pulses for a shot
    Fast,
}

impl OptionValue for Turbo {
    fn choices() -> Vec<Self> {
        vec![Self::Off, Self::Slow, Self::Fast]
    }

    fn label(self) -> String {
        match self {
            Self::Off => "Off",
            Self::Slow => "Slow",
            Self::Fast => "Fast",
        }
        .into()
    }
}

impl Turbo {
    /// The switch lets go of the button now.
    fn releases(self, pulses: u8) -> bool {
        match self {
            Self::Off => false,
            Self::Slow => pulses & 4 != 0,
            Self::Fast => pulses & 2 != 0,
        }
    }
}

/// Lines that the console drives
const SELECT: u8 = 1;
const CLEAR: u8 = 2;

/// The pad port with all that is connected to it
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Port {
    pub kind: PadKind,
    /// The switches of buttons I and II on all pads. Not in states of version 0.0.47
    /// and older.
    #[serde(default)]
    pub turbo: [Turbo; 2],
    pub has_multitap: bool,
    pub buttons: [u16; PADS],
    #[serde(default)]
    pub mouse: Mouse,
    /// It is between the console and everything else.
    #[serde(default)]
    pub memory_base: MemoryBase,
    lines: u8,
    /// Pad that the multitap has chosen
    pad: u8,
    /// A pad with six buttons shows the four new ones every second time.
    shows_more: bool,
    /// Pulses of the CLR line, for [`Turbo`]
    #[serde(default)]
    pulses: u8,
}

impl Default for Port {
    fn default() -> Self {
        Self {
            kind: PadKind::default(),
            turbo: [Turbo::Off; 2],
            has_multitap: true,
            buttons: [0; PADS],
            mouse: Mouse::default(),
            memory_base: MemoryBase::default(),
            lines: 0,
            pad: 0,
            shows_more: false,
            pulses: 0,
        }
    }
}

impl Port {
    /// Put the lines back, but keep what is connected.
    pub fn reset(&mut self) {
        self.restore(Self::default());
    }

    /// Continue from a state, with what is connected now.
    pub fn restore(&mut self, state: Self) {
        self.mouse.restore(state.mouse);
        self.memory_base.restore(state.memory_base);
        self.lines = state.lines;
        self.pad = state.pad;
        self.shows_more = state.shows_more;
        self.pulses = state.pulses;
    }

    /// Set the lines to the pads, at a master clock.
    pub fn write(&mut self, val: u8, clock: u64) {
        let rising = val & !self.lines;
        self.lines = val & (SELECT | CLEAR);
        if rising & CLEAR != 0 {
            self.shows_more = !self.shows_more;
            self.pulses = self.pulses.wrapping_add(1);
            self.mouse.clear(clock);
            self.memory_base.clock(val & SELECT != 0);
        }
        if val & CLEAR != 0 {
            self.pad = 0;
        } else if rising & SELECT != 0 && self.pad < PADS as u8 {
            self.pad += 1;
        }
    }

    /// The lower four bits: 0 for a button that is pressed
    pub fn read(&self) -> u8 {
        if let Some(val) = self.memory_base.read() {
            return val;
        }
        let pad = if self.has_multitap { self.pad } else { 0 } as usize;
        let Some(&pressed) = self.buttons.get(pad) else {
            return 0;
        };
        if self.lines & CLEAR != 0 {
            return 0;
        }
        let has_directions = self.lines & SELECT != 0;
        if self.mouse.port.index() == Some(pad) {
            return if has_directions {
                self.mouse.movement()
            } else {
                !((pressed | self.mouse.buttons()) >> 4) as u8 & 0xF
            };
        }
        let third = match self.kind {
            PadKind::ThreeButtonsSelect => buttons::SELECT,
            PadKind::ThreeButtonsRun => buttons::RUN,
            _ => 0,
        };
        let pressed = if pressed & buttons::III != 0 {
            pressed | third
        } else {
            pressed
        };
        let mut pressed = pressed;
        for (switch, button) in self.turbo.into_iter().zip([buttons::I, buttons::II]) {
            if switch.releases(self.pulses) {
                pressed &= !button;
            }
        }
        let shows_more = self.kind == PadKind::SixButtons && self.shows_more;
        let pressed = match (shows_more, has_directions) {
            // All directions at once is what the pad is known by.
            (true, true) => 0xF,
            (true, false) => pressed >> 8,
            (false, true) => Self::possible_directions(pressed),
            (false, false) => pressed >> 4,
        };
        !pressed as u8 & 0xF
    }

    /// The pad cannot be pressed in two opposite directions.
    fn possible_directions(pressed: u16) -> u16 {
        let mut pressed = pressed;
        for both in [buttons::UP | buttons::DOWN, buttons::LEFT | buttons::RIGHT] {
            if pressed & both == both {
                pressed &= !both;
            }
        }
        pressed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mouse::MousePort;

    #[test]
    fn turbo_switches_fire_by_themselves() {
        let mut port = Port {
            turbo: [Turbo::Fast, Turbo::Slow],
            ..Port::default()
        };
        port.buttons[0] = buttons::I | buttons::II | buttons::RUN;
        let read: Vec<u8> = (0..16).map(|_| read_all(&mut port, 1)[0] >> 4).collect();
        assert!(read.iter().all(|val| val & 8 != 0), "RUN has no switch");
        let shots = |button: u8| {
            let pressed = |val: u8| val & button != 0;
            let next = read.iter().skip(1);
            let pairs = read.iter().zip(next);
            pairs.filter(|&(&a, &b)| pressed(a) != pressed(b)).count()
        };
        assert_eq!([shots(1), shots(2)], [8, 4]);
        port.turbo = [Turbo::Off; 2];
        assert!((0..8).all(|_| read_all(&mut port, 1)[0] >> 4 == 0xB));
    }

    /// Read all pads like games do: directions in the lower four bits.
    fn read_all(port: &mut Port, count: usize) -> Vec<u8> {
        port.write(SELECT, 0);
        port.write(SELECT | CLEAR, 0);
        let mut read = Vec::new();
        for _ in 0..count {
            port.write(SELECT, 0);
            let directions = port.read();
            port.write(0, 0);
            read.push(!(directions | port.read() << 4));
        }
        read
    }

    #[test]
    fn five_pads() {
        let mut port = Port {
            buttons: [1, 2, 0x10, 0x80, 0x24],
            ..Port::default()
        };
        for _ in 0..2 {
            // After the last pad all lines are low.
            assert_eq!(read_all(&mut port, 6), [1, 2, 0x10, 0x80, 0x24, 0xFF]);
        }
        port.has_multitap = false;
        assert_eq!(read_all(&mut port, 3), [1; 3]);
        port.write(CLEAR, 0);
        assert_eq!(port.read(), 0);
    }

    #[test]
    fn six_buttons() {
        let mut port = Port {
            kind: PadKind::SixButtons,
            buttons: [buttons::I | buttons::VI, buttons::III, 0, 0, 0],
            ..Port::default()
        };
        assert_eq!(read_all(&mut port, 2), [0x8F, 0x1F]);
        assert_eq!(read_all(&mut port, 2), [0x10, 0]);
        assert_eq!(read_all(&mut port, 2), [0x8F, 0x1F]);
    }

    #[test]
    fn opposite_directions() {
        let mut port = Port::default();
        port.buttons[0] = buttons::UP | buttons::DOWN | buttons::LEFT;
        assert_eq!(read_all(&mut port, 1), [buttons::LEFT as u8]);
    }

    #[test]
    fn three_buttons() {
        for (kind, third) in [
            (PadKind::TwoButtons, 0),
            (PadKind::ThreeButtonsSelect, buttons::SELECT),
            (PadKind::ThreeButtonsRun, buttons::RUN),
        ] {
            let mut port = Port {
                kind,
                buttons: [buttons::I | buttons::III, 0, buttons::II, 0, 0],
                ..Port::default()
            };
            let first = (buttons::I | third) as u8;
            assert_eq!(read_all(&mut port, 3), [first, 0, buttons::II as u8]);
        }
    }

    #[test]
    fn mouse_and_pads() {
        let mut port = Port {
            buttons: [buttons::RIGHT | buttons::RUN, buttons::DOWN, 0, 0, 0],
            ..Port::default()
        };
        port.mouse.port = MousePort::First;
        port.mouse.set_buttons(true, false);
        // The movement is not inverted, unlike the buttons. The pad in its place only has
        // the buttons that the mouse lacks here.
        let mouse = 0x0F | (buttons::RUN | buttons::II) as u8;
        assert_eq!(read_all(&mut port, 2), [mouse, buttons::DOWN as u8]);
        port.mouse.port = MousePort::Second;
        let pad = (buttons::RIGHT | buttons::RUN) as u8;
        assert_eq!(read_all(&mut port, 2), [pad, 0x0F | buttons::II as u8]);
    }

    #[test]
    fn the_memory_base_hides_the_pads() {
        let mut port = Port::default();
        port.buttons[0] = buttons::LEFT | buttons::I;
        port.memory_base.connect(true);
        let mut send = |bit| {
            for lines in [bit, bit | CLEAR, bit] {
                port.write(lines, 0);
            }
            port.read()
        };
        (0..8).for_each(|n| {
            send(0xA8 >> n & 1);
        });
        assert_eq!([send(0), send(1)], [0, 4]);
        // A request without data and the end of it
        (0..31 + 5).for_each(|_| {
            send(0);
        });
        let pad = (buttons::LEFT | buttons::I) as u8;
        assert_eq!(read_all(&mut port, 1), [pad]);
    }
}

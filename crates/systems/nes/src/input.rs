//! What is plugged into the controller ports, or into the expansion port of a
//! Famicom

use emu_core::options::OptionValue;
use emu_core::types::Frame;
use serde::{Deserialize, Serialize};
use std::cell::Cell;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Controllers {
    #[default]
    Pads,
    /// A light gun in port 2. The pad of player 2 goes on beside it, on another
    /// line: some cartridges have a game for the gun and one for two players.
    Zapper,
    /// The knob of Arkanoid in port 2
    Paddle,
    /// The same one for the Famicom, in the expansion port
    FamicomPaddle,
    /// An adapter for four pads
    FourScore,
    /// The one for the Famicom
    FamicomFourPlayers,
    /// A mat with 12 spots to step on, in port 2
    PowerPad,
}

impl OptionValue for Controllers {
    fn choices() -> Vec<Self> {
        vec![
            Self::Pads,
            Self::Zapper,
            Self::Paddle,
            Self::FamicomPaddle,
            Self::FourScore,
            Self::FamicomFourPlayers,
            Self::PowerPad,
        ]
    }

    fn label(self) -> String {
        match self {
            Self::Pads => "Two controllers",
            Self::Zapper => "Light gun (Zapper)",
            Self::Paddle => "Arkanoid controller",
            Self::FamicomPaddle => "Arkanoid controller (Famicom)",
            Self::FourScore => "Four players (Four Score)",
            Self::FamicomFourPlayers => "Four players (Famicom)",
            Self::PowerPad => "Mat (Power Pad)",
        }
        .into()
    }
}

/// Games for the Zapper, in small letters and without other characters
const ZAPPER_GAMES: [&str; 15] = [
    "babyboomer",
    "barkerbill",
    "bayoubilly",
    "chiller",
    "duckhunt",
    "freedomforce",
    "gotchathesport",
    "gumshoe",
    "hogansalley",
    "laserinvasion",
    "mechanizedattack",
    "operationwolf",
    "shootingrange",
    "totheearth",
    "wildgunman",
];

/// Games for the Four Score
const FOUR_PLAYER_GAMES: [&str; 18] = [
    "championshipbowling",
    "gauntletii",
    "gregnorman",
    "harlemglobetrotters",
    "kingsofthebeach",
    "magicjohnson",
    "monstertruckrally",
    "nesplayactionfootball",
    "nightmareonelmstreet",
    "nintendoworldcup",
    "rcproamii",
    "roundball",
    "spotthevideogame",
    "superjeopardy",
    "superspikevball",
    "swordsandserpents",
    "topplayerstennis",
    "usbasketball",
];

/// Games for the Power Pad
const MAT_GAMES: [&str; 8] = [
    "athleticworld",
    "danceaerobics",
    "eggsplode",
    "powerpad",
    "stadiumevents",
    "streetcop",
    "superteamgames",
    "worldclasstrackmeet",
];

impl Controllers {
    /// What a NES 2.0 header says that the game is for, in byte 15
    pub fn from_header(device: u8) -> Option<Self> {
        Some(match device {
            0x01 => Self::Pads,
            0x02 => Self::FourScore,
            0x03 => Self::FamicomFourPlayers,
            0x08 => Self::Zapper,
            // Its two sides have the same switches.
            0x0A | 0x0B => Self::PowerPad,
            0x0F => Self::Paddle,
            0x10 => Self::FamicomPaddle,
            _ => return None,
        })
    }

    /// What a game needs that has this name. Old headers do not say it.
    pub fn from_name(name: &str) -> Option<Self> {
        let mut name = name.to_lowercase();
        name.retain(|c| c.is_ascii_alphanumeric());
        let is_one_of = |games: &[&str]| games.iter().any(|game| name.contains(game));
        if is_one_of(&ZAPPER_GAMES) {
            Some(Self::Zapper)
        } else if is_one_of(&FOUR_PLAYER_GAMES) {
            Some(Self::FourScore)
        } else if is_one_of(&MAT_GAMES) {
            Some(Self::PowerPad)
        } else {
            None
        }
    }

    pub fn has_four_pads(self) -> bool {
        matches!(self, Self::FourScore | Self::FamicomFourPlayers)
    }

    pub fn has_paddle(self) -> bool {
        matches!(self, Self::Paddle | Self::FamicomPaddle)
    }
}

/// The knob gives numbers between these, from left to right.
const KNOB_RANGE: [f32; 2] = [98.0, 242.0];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ports {
    #[serde(skip)]
    pub kind: Controllers,
    /// The buttons of each pad: A, B, Select, Start, up, down, left, right
    #[serde(skip)]
    pads: [u8; 4],
    /// The spots 1 to 12 of the mat that somebody stands on, from bit 0
    #[serde(skip)]
    pub mat: u16,
    /// What the ports send next, from bit 0
    shift: [Cell<u32>; 2],
    /// The same for the expansion port of the Famicom, read together with them, or the
    /// two lines of the mat
    expansion: [Cell<u32>; 2],
    strobe: bool,
    /// Where the light gun points, from the top left corner of the picture
    #[serde(skip)]
    aim: Option<[f32; 2]>,
    /// The trigger of the light gun or the button of the paddle
    #[serde(skip)]
    fire: bool,
    knob: f32,
}

impl Default for Ports {
    fn default() -> Self {
        Self {
            kind: Controllers::Pads,
            pads: [0; 4],
            mat: 0,
            shift: Default::default(),
            expansion: Default::default(),
            strobe: false,
            aim: None,
            fire: false,
            knob: (KNOB_RANGE[0] + KNOB_RANGE[1]) / 2.0,
        }
    }
}

impl Ports {
    pub fn set_pad(&mut self, player: usize, buttons: u8) {
        if let Some(pad) = self.pads.get_mut(player) {
            *pad = buttons;
        }
        if self.strobe {
            self.latch();
        }
    }

    #[cfg(test)]
    pub fn pad(&self, player: usize) -> u8 {
        self.pads[player]
    }

    pub fn aim(&mut self, position: Option<[f32; 2]>, trigger: bool) {
        self.aim = position;
        self.fire = trigger;
    }

    /// Whether the light gun sees light, and its trigger
    pub fn light_gun(&self, is_lit: impl Fn([f32; 2]) -> bool) -> (bool, bool) {
        (self.aim.is_some_and(is_lit), self.fire)
    }

    /// `motion` is in steps of the 144 that the knob has.
    pub fn turn(&mut self, motion: f32, button: bool) {
        self.knob = (self.knob + motion).clamp(KNOB_RANGE[0], KNOB_RANGE[1]);
        self.fire = button;
    }

    /// Continue with what the user does with this one, after a save state
    pub fn keep_input(&mut self, current: &Self) {
        self.kind = current.kind;
        self.pads = current.pads;
        self.mat = current.mat;
        self.aim = current.aim;
        self.fire = current.fire;
    }

    /// A write to $4016
    pub fn write(&mut self, value: u8) {
        let strobe = value & 1 != 0;
        // The buttons that are down at the end of the strobe count.
        if strobe || self.strobe {
            self.latch();
        }
        self.strobe = strobe;
    }

    fn latch(&mut self) {
        // After the buttons there are only ones.
        let alone = |player: usize| 0xFFFF_FF00 | self.pads[player] as u32;
        for port in 0..2 {
            let buttons = match self.kind {
                // Two pads on each port, and then a mark that tells what it is
                Controllers::FourScore => u32::from_le_bytes([
                    self.pads[port],
                    self.pads[port + 2],
                    [0x08, 0x04][port],
                    0xFF,
                ]),
                _ => alone(port),
            };
            self.shift[port].set(buttons);
            self.expansion[port].set(match self.kind {
                Controllers::FamicomFourPlayers => alone(port + 2),
                _ => 0,
            });
        }
        if self.kind.has_paddle() {
            // It sends the highest bit first, and all of them inverted.
            let number = !(self.knob as u8).reverse_bits() as u32;
            self.expansion[1].set(number);
        }
        if self.kind == Controllers::PowerPad {
            const LINES: [&[u8]; 2] = [&[2, 1, 5, 9, 6, 10, 11, 7], &[4, 3, 12, 8]];
            for (line, spots) in self.expansion.iter().zip(LINES) {
                let bits = spots.iter().enumerate();
                let bits = bits.map(|(i, spot)| (self.mat as u32 >> (spot - 1) & 1) << i);
                line.set(bits.sum::<u32>() | u32::MAX << spots.len());
            }
        }
    }

    /// A read of $4016 or $4017: the lines 0 to 4. `is_lit` tells if there is
    /// light where the gun points.
    pub fn read(&self, port: usize, is_lit: impl Fn([f32; 2]) -> bool) -> u8 {
        let next = |line: &Cell<u32>, fill: u32| {
            let bits = line.get();
            if !self.strobe {
                line.set(bits >> 1 | fill << 31);
            }
            bits as u8 & 1
        };
        let pad = next(&self.shift[port], 1);
        if self.kind == Controllers::PowerPad {
            let mat = || next(&self.expansion[0], 1) << 3 | next(&self.expansion[1], 1) << 4;
            return pad | if port == 1 { mat() } else { 0 };
        }
        let extra = next(&self.expansion[port], 0);
        let button = self.fire as u8;
        match (self.kind, port) {
            (Controllers::Zapper, 1) => {
                let is_dark = !self.aim.is_some_and(is_lit);
                pad | (is_dark as u8) << 3 | button << 4
            }
            (Controllers::Paddle, 1) => button << 3 | extra << 4,
            (Controllers::FamicomPaddle, 0) => pad | button << 1,
            _ => pad | extra << 1,
        }
    }
}

/// For how many lines the picture tube shines enough for the Zapper
const AFTERGLOW: usize = 20;
/// How far around the point the Zapper looks
const VIEW: usize = 2;
/// The darkest color that it sees
const LIGHT: u32 = 85;

/// Whether the Zapper sees the picture shine at a point, while the beam is at
/// `line` and `dot`
pub fn sees_light(frame: &Frame, (line, dot): (usize, usize), [x, y]: [f32; 2]) -> bool {
    let inside = |v: f32| (0.0..1.0).contains(&v);
    let (width, height) = (frame.width as usize, frame.height as usize);
    if !inside(x) || !inside(y) {
        return false;
    }
    let x = (x * width as f32) as usize;
    let y = (y * height as f32) as usize;
    let rows = y.saturating_sub(VIEW)..=(y + VIEW).min(height - 1);
    let columns = x.saturating_sub(VIEW)..=(x + VIEW).min(width - 1);
    rows.filter(|&y| line >= y && line - y <= AFTERGLOW)
        .any(|y| {
            let is_drawn = |x: usize| line > y || dot > x;
            columns.clone().filter(|&x| is_drawn(x)).any(|x| {
                let [_, r, g, b] = frame.pixels[y * width + x].to_be_bytes().map(u32::from);
                (r * 299 + g * 587 + b * 114) / 1000 >= LIGHT
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(ports: &Ports, port: usize, line: u8, count: usize) -> Vec<u8> {
        (0..count)
            .map(|_| ports.read(port, |_| false) >> line & 1)
            .collect()
    }

    fn strobe(ports: &mut Ports) {
        ports.write(1);
        ports.write(0);
    }

    #[test]
    fn pads_send_their_buttons_and_then_ones() {
        let mut ports = Ports::default();
        ports.set_pad(0, 0b0000_1001);
        ports.write(1);
        // The first button again and again while the strobe is on
        assert_eq!(read(&ports, 0, 0, 3), [1, 1, 1]);
        ports.set_pad(0, 0b0000_1010);
        ports.write(0);
        assert_eq!(read(&ports, 0, 0, 10), [0, 1, 0, 1, 0, 0, 0, 0, 1, 1]);
        assert_eq!(read(&ports, 1, 0, 9), [0, 0, 0, 0, 0, 0, 0, 0, 1]);
        assert_eq!(read(&ports, 0, 0, 40), [1; 40]);
    }

    #[test]
    fn four_score_sends_two_pads_and_its_mark() {
        let mut ports = Ports {
            kind: Controllers::FourScore,
            ..Default::default()
        };
        for player in 0..4 {
            ports.set_pad(player, 1 << player);
        }
        strobe(&mut ports);
        let ones = |port| {
            let bits = read(&ports, port, 0, 24);
            (0..24).filter(|&i| bits[i] == 1).collect::<Vec<_>>()
        };
        assert_eq!(ones(0), [0, 10, 19]);
        assert_eq!(ones(1), [1, 11, 18]);
        assert_eq!(read(&ports, 0, 0, 1), [1]);
    }

    #[test]
    fn famicom_has_the_other_pads_on_another_line() {
        let mut ports = Ports {
            kind: Controllers::FamicomFourPlayers,
            ..Default::default()
        };
        ports.set_pad(2, 0x81);
        strobe(&mut ports);
        assert_eq!(read(&ports, 0, 1, 8), [1, 0, 0, 0, 0, 0, 0, 1]);
        strobe(&mut ports);
        assert_eq!(read(&ports, 0, 0, 8), [0; 8]);
    }

    #[test]
    fn paddle_sends_its_position() {
        for (kind, line, button) in [
            (Controllers::Paddle, 4, (1, 3)),
            (Controllers::FamicomPaddle, 1, (0, 1)),
        ] {
            let mut ports = Ports {
                kind,
                ..Default::default()
            };
            ports.turn(-500.0, true);
            ports.turn(3.0, true);
            strobe(&mut ports);
            let (port, button_line) = button;
            assert_eq!(read(&ports, port, button_line, 1), [1]);
            strobe(&mut ports);
            let bits = read(&ports, 1, line, 8);
            let number = bits.iter().fold(0, |number, bit| number << 1 | bit);
            assert_eq!(!number, 101);
        }
    }

    #[test]
    fn mat_sends_its_spots_on_two_lines() {
        let mut ports = Ports {
            kind: Controllers::PowerPad,
            mat: 1 << 1 | 1 << 6 | 1 << 11,
            ..Default::default()
        };
        strobe(&mut ports);
        let reads: Vec<u8> = (0..10).map(|_| ports.read(1, |_| false)).collect();
        let first = reads.iter().map(|bits| bits >> 3 & 1);
        assert_eq!(first.collect::<Vec<_>>(), [1, 0, 0, 0, 0, 0, 0, 1, 1, 1]);
        let second = reads.iter().map(|bits| bits >> 4 & 1);
        assert_eq!(second.collect::<Vec<_>>(), [0, 0, 1, 0, 1, 1, 1, 1, 1, 1]);
        assert_eq!(ports.read(0, |_| false), 0);
    }

    #[test]
    fn zapper_sees_what_shines() {
        let mut frame = Frame::new(256, 240);
        frame.pixels[100 * 256 + 50] = 0xFFFF_FFFF;
        frame.pixels[100 * 256 + 200] = 0xFF00_0060; // Too dark
        let at = |x: f32, y: f32| [(x + 0.5) / 256.0, (y + 0.5) / 240.0];
        let sees = |beam, aim| sees_light(&frame, beam, aim);
        assert!(!sees((99, 300), at(50.0, 100.0)));
        assert!(!sees((100, 50), at(50.0, 100.0)));
        assert!(sees((100, 51), at(50.0, 100.0)));
        assert!(sees((120, 0), at(52.0, 98.0)));
        assert!(!sees((121, 0), at(50.0, 100.0)));
        assert!(!sees((101, 0), at(54.0, 100.0)));
        assert!(!sees((101, 0), at(200.0, 100.0)));
        assert!(!sees((101, 0), [1.0, 0.5]));

        let mut ports = Ports {
            kind: Controllers::Zapper,
            ..Default::default()
        };
        ports.set_pad(1, 1);
        ports.aim(Some([0.5; 2]), true);
        strobe(&mut ports);
        assert_eq!(ports.read(1, |_| true), 0x11);
        assert_eq!(ports.read(1, |_| false), 0x18);
        assert_eq!(ports.read(0, |_| true), 0x00);
        ports.aim(None, false);
        strobe(&mut ports);
        assert_eq!(ports.read(1, |_| true), 0x09);
    }

    #[test]
    fn games_are_known_by_name() {
        for (name, kind) in [
            (
                "Super Mario Bros. + Duck Hunt (USA)",
                Some(Controllers::Zapper),
            ),
            ("Hogan's Alley (World).nes", Some(Controllers::Zapper)),
            ("Gauntlet II (USA)", Some(Controllers::FourScore)),
            ("Gauntlet (USA)", None),
            ("World Class Track Meet (USA)", Some(Controllers::PowerPad)),
            ("Super Mario Bros. 3 (Europe)", None),
        ] {
            assert_eq!(Controllers::from_name(name), kind, "{name}");
        }
    }
}

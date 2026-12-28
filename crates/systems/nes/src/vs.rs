//! The Vs. System: arcade machines made of the parts of a NES.
//!
//! They have a slot for coins, eight switches for the owner in place of the settings
//! of a game, a picture chip for an RGB monitor, 2 KB of RAM at $6000 and memory for
//! four screens.

use crate::picture_chip::PictureChip;
use std::cell::Cell;

/// How the controls of the cabinet are connected
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Controls {
    #[default]
    Pads,
    /// The first player has the second port.
    OtherPads,
    /// The left button of the first player is on the second port, and the right one of
    /// the second on the first.
    Pinball,
    LightGun,
}

/// Something in the cabinet that a copy of the ROMs does not have
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Protection {
    #[default]
    None,
    RbiBaseball,
    TkoBoxing,
    SuperXevious,
    /// The fourth bit of each port is always on.
    IceClimber,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Game {
    pub chip: PictureChip,
    pub controls: Controls,
    pub protection: Protection,
    pub place: Place,
}

type Row = (u32, u16, PictureChip, Controls, Protection);

/// What the games need that old headers do not say: the CRC of the program and the
/// patterns, the mapper and the rest of [`Game`]. This follows the public game database
/// of the emulator Mesen.
#[rustfmt::skip]
const GAMES: &[Row] = {
    use Controls as P;
    use PictureChip as C;
    use Protection as Q;
    &[
        // Atari RBI Baseball
        (0xE45485A5, 206, C::Mixed1, P::OtherPads, Q::RbiBaseball),
        // Battle City
        (0x01357944, 99, C::Mixed1, P::OtherPads, Q::None),
        // Castlevania
        (0xFFBEF374, 2, C::Mixed2, P::Pads, Q::None),
        // Clu Clu Land
        (0x0FA322C2, 99, C::Mixed4, P::OtherPads, Q::None),
        // Dr Mario
        (0x2B85420E, 1, C::Mixed3, P::OtherPads, Q::None),
        // Duck Hunt
        (0xABE1A0C2, 99, C::Rgb, P::LightGun, Q::None),
        // Excitebike
        (0xC95321A8, 99, C::Mixed3, P::Pads, Q::None),
        // Excitebike [a1]
        (0xFB0DDDE7, 99, C::Mixed4, P::Pads, Q::None),
        // Freedom Force
        (0x832CF592, 206, C::Mixed1, P::LightGun, Q::None),
        // Golf
        (0xB1C4C508, 99, C::Mixed2, P::OtherPads, Q::None),
        // Gradius
        (0xF735D926, 75, C::Mixed1, P::OtherPads, Q::None),
        // Hogan's Alley
        (0x16AA4E2D, 99, C::Mixed1, P::LightGun, Q::None),
        // Ice Climber
        (0xEF7AF338, 99, C::Mixed4, P::OtherPads, Q::None),
        // Ladies Golf
        (0x63ABF889, 99, C::Mixed2, P::OtherPads, Q::None),
        // Mach Rider
        (0xE8B20197, 99, C::Mixed2, P::Pads, Q::None),
        // Ninja Jajamaru Kun
        (0xC20E9CA7, 99, C::Swapped1, P::OtherPads, Q::None),
        // Pinball
        (0xCA3E9B1A, 99, C::Mixed1, P::Pads, Q::None),
        // Pinball [a1]
        (0x66471EFE, 99, C::Rgb, P::Pinball, Q::None),
        // Platoon
        (0x2019FE65, 67, C::Mixed1, P::Pads, Q::None),
        // Slalom
        (0x9AE2BAA0, 99, C::Mixed2, P::Pads, Q::None),
        // Soccer
        (0x766C2CAC, 99, C::Mixed3, P::OtherPads, Q::None),
        // Star Luster
        (0x159EF3C1, 99, C::Rgb, P::Pads, Q::None),
        // Stroke and Match Golf [!]
        (0x9768E5E0, 99, C::Rgb, P::OtherPads, Q::None),
        // Super Mario Bros
        (0x98E3C75A, 99, C::Mixed4, P::Pads, Q::None),
        // Super Mario Bros [a1]
        (0x7CFF0F84, 99, C::Mixed4, P::Pads, Q::None),
        // Super Sky Kid
        (0x21A653C7, 206, C::Mixed1, P::OtherPads, Q::None),
        // Super Xevious
        (0x12012CD9, 206, C::Mixed1, P::Pads, Q::SuperXevious),
        // TKO Boxing [!]
        (0x52C501D0, 206, C::Mixed3, P::Pads, Q::TkoBoxing),
        // TKO Boxing [a1]
        (0x866F145C, 206, C::Mixed3, P::Pads, Q::TkoBoxing),
        // Tetris
        (0xE9A6F17D, 99, C::Rgb, P::OtherPads, Q::None),
        // Top Gun
        (0x8C0C2DF5, 2, C::Swapped4, P::Pads, Q::None),
        // Copies of others
        (0xB2816BF9, 99, C::Mixed1, P::OtherPads, Q::None),
        (0x31678411, 67, C::Mixed1, P::Pads, Q::None),
        (0xCBA9144D, 99, C::Mixed4, P::Pads, Q::None),
        (0x6B6F2442, 99, C::Rgb, P::OtherPads, Q::None),
        (0x8764C6FA, 206, C::Mixed3, P::Pads, Q::TkoBoxing),
        // Other versions, and games that the list of dumps has no name for
        (0x07A2F3B2, 99, C::Swapped3, P::LightGun, Q::None),
        (0x1CA45A6D, 99, C::Mixed4, P::OtherPads, Q::IceClimber),
        (0x40EF00FE, 99, C::Mixed4, P::Pads, Q::None),
        (0x412E5A0D, 99, C::Swapped3, P::LightGun, Q::None),
        (0x48361E79, 99, C::Mixed2, P::OtherPads, Q::None),
        (0x535E6152, 99, C::Swapped2, P::Pads, Q::None),
        (0x74F713B4, 75, C::Mixed3, P::Pads, Q::None),
        (0x8337E123, 206, C::Mixed1, P::OtherPads, Q::RbiBaseball),
        (0x889A02A9, 99, C::Mixed2, P::OtherPads, Q::None),
        (0x89A2FD37, 99, C::Mixed3, P::OtherPads, Q::None),
        (0xABE8E174, 99, C::Mixed1, P::Pads, Q::None),
        (0xAECA9D42, 99, C::Mixed1, P::OtherPads, Q::None),
        (0xB6AFFFF8, 0, C::Mixed1, P::Pads, Q::None),
        (0xC31845AB, 99, C::Mixed1, P::LightGun, Q::None),
        (0xC492B4D1, 99, C::Mixed1, P::OtherPads, Q::None),
        (0xE26593E1, 99, C::Mixed2, P::OtherPads, Q::None),
        (0xEE8AF512, 75, C::Mixed1, P::OtherPads, Q::None),
        (0xF06FC822, 99, C::Mixed3, P::Pads, Q::None),
    ]
};

/// Games for machines with two computers, as one file with the ROMs of both
#[rustfmt::skip]
const FOR_TWO_COMPUTERS: &[(u32, PictureChip, Controls)] = {
    use Controls as P;
    use PictureChip as C;
    &[
        (0x071CC00B, C::Rgb, P::Pads), (0x1A0E5D4C, C::Mixed3, P::Pads),
        (0x22BD8A28, C::Mixed1, P::Pads), (0x2BF21F5F, C::Mixed2, P::Pads),
        (0x2C1CC6DA, C::Mixed3, P::Pads), (0x30586A4D, C::Mixed4, P::OtherPads),
        (0x38C1D042, C::Mixed1, P::Pads), (0x51C76943, C::Rgb, P::Pads),
        (0x57685E6C, C::Mixed1, P::Pads), (0x5FD6F603, C::Mixed4, P::OtherPads),
        (0x67BAC152, C::Rgb, P::Pads), (0x6B8E7614, C::Mixed1, P::Pads),
        (0x70FFB591, C::Mixed2, P::OtherPads), (0x792CF17F, C::Rgb, P::Pads),
        (0x994A2711, C::Rgb, P::Pads), (0xA21330FE, C::Mixed1, P::Pads),
        (0xA3D60939, C::Mixed1, P::Pads), (0xCD059AEA, C::Rgb, P::Pads),
        (0xF9DB47BD, C::Mixed2, P::OtherPads), (0xFC8E252A, C::Mixed1, P::Pads),
        (0xFCFB4236, C::Mixed1, P::Pads), (0xFD770F82, C::Mixed2, P::Pads),
    ]
};

/// The same games in two files: the ROMs of the first and of the second computer
#[rustfmt::skip]
const HALVES: &[(u32, u32, PictureChip, Controls)] = {
    use Controls as P;
    use PictureChip as C;
    &[
        // Balloon Fight
        (0xD699AE69, 0x672BD0E4, C::Mixed3, P::Pads),
        // Baseball
        (0xFF84F552, 0x3B00B967, C::Mixed1, P::Pads),
        (0x6750CA0F, 0xD319144F, C::Mixed1, P::Pads),
        (0x2B511B51, 0x7712BD99, C::Mixed1, P::Pads),
        // Ice Climber
        (0xCBBEFD1F, 0x32CD7DE2, C::Mixed4, P::OtherPads),
        // Mahjong
        (0x70C7D241, 0x3F3B4285, C::Rgb, P::Pads),
        // Tennis
        (0x1C6BA3B2, 0xBB63540A, C::Rgb, P::Pads),
        // Wrecking Crew
        (0xCE1A8CC7, 0xCF4E0082, C::Mixed2, P::Pads),
    ]
};

/// Whether two files have the ROMs of the first and of the second computer of a game
pub fn are_halves(first: u32, second: u32) -> bool {
    let mut rows = HALVES.iter();
    rows.any(|row| (row.0, row.1) == (first, second))
}

/// Where a computer is
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Place {
    /// The only one of the machine
    #[default]
    Alone,
    /// One of the two in a machine for two games, which work together
    First,
    Second,
}

impl Game {
    /// Look for a game in the list. Gives also its mapper.
    pub fn from_crc(crc: u32) -> Option<(Self, u16)> {
        let single = GAMES.iter().find(|row| row.0 == crc);
        let single = single.map(|&(_, mapper, chip, controls, protection)| {
            let game = Self {
                chip,
                controls,
                protection,
                place: Place::Alone,
            };
            (game, mapper)
        });
        let two = |chip, controls, place| {
            let game = Self {
                chip,
                controls,
                protection: Protection::None,
                place,
            };
            (game, 99)
        };
        single
            .or_else(|| {
                let row = FOR_TWO_COMPUTERS.iter().find(|row| row.0 == crc)?;
                Some(two(row.1, row.2, Place::First))
            })
            .or_else(|| {
                let row = HALVES.iter().find(|row| row.0 == crc || row.1 == crc)?;
                let place = if row.0 == crc {
                    Place::First
                } else {
                    Place::Second
                };
                Some(two(row.2, row.3, place))
            })
    }

    /// Byte 13 of a NES 2.0 header, and the controllers in byte 15
    pub fn from_header(kind: u8, controllers: u8) -> Self {
        let protection = match kind >> 4 {
            1 => Protection::RbiBaseball,
            2 => Protection::TkoBoxing,
            3 => Protection::SuperXevious,
            4 => Protection::IceClimber,
            _ => Protection::None,
        };
        let controls = match controllers {
            5 => Controls::OtherPads,
            6 => Controls::Pinball,
            7 => Controls::LightGun,
            _ => Controls::Pads,
        };
        let place = match kind >> 4 {
            5 | 6 => Place::First,
            _ => Place::Alone,
        };
        Self {
            chip: PictureChip::from_header(kind),
            controls,
            protection,
            place,
        }
    }
}

const A: u8 = 0x01;
const B: u8 = 0x02;
const SELECT: u8 = 0x04;
const START: u8 = 0x08;

/// The slot tells about a coin for this many pictures.
const COIN_FRAMES: u64 = 4;

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Cabinet {
    #[serde(skip)]
    pub game: Game,
    /// The switches for the owner, the first in bit 0
    #[serde(skip)]
    pub switches: u8,
    /// The buttons that the players hold
    #[serde(skip)]
    pressed: [u8; 2],
    /// The picture until which each slot tells about a coin
    coin_until: [u64; 2],
    /// How many numbers the program has read from the protection
    protection_step: Cell<u8>,
    /// The line from this computer to the other one: low is an interrupt there.
    #[serde(default)]
    pub line_out: bool,
    /// The line from the other computer is low.
    #[serde(default)]
    pub has_interrupt: bool,
    /// What an instruction has written to the RAM that both computers have
    #[serde(skip)]
    pub shared_write: Option<(usize, u8)>,
}

impl Cabinet {
    pub fn new(game: Game) -> Self {
        Self {
            game,
            line_out: game.place != Place::First,
            ..Default::default()
        }
    }

    pub fn press_reset(&mut self) {
        self.line_out = self.game.place != Place::First;
    }

    /// Continue with the parts of this one that a save state does not have
    pub fn keep(&mut self, current: &Self) {
        self.game = current.game;
        self.switches = current.switches;
        self.pressed = current.pressed;
    }

    /// The buttons of a player: Select also throws in a coin.
    pub fn press(&mut self, player: usize, buttons: u8, frame: u64) {
        let (Some(pressed), Some(coin)) = (
            self.pressed.get_mut(player),
            self.coin_until.get_mut(player),
        ) else {
            return;
        };
        if buttons & !*pressed & SELECT != 0 {
            *coin = frame + COIN_FRAMES;
        }
        *pressed = buttons;
    }

    /// The buttons that a port sends. The ones to start with are on the cabinet and
    /// always belong to the same port.
    pub fn buttons(&self, port: usize) -> u8 {
        const FOR_START: u8 = SELECT | START;
        let (own, other) = (self.pressed[port], self.pressed[port ^ 1]);
        let move_button = |from: u8, to: u8| if other & from != 0 { to } else { 0 };
        let buttons = match (self.game.controls, port) {
            (Controls::OtherPads, _) => own & FOR_START | other & !FOR_START,
            (Controls::Pinball, 0) => own & !B | move_button(A, B),
            (Controls::Pinball, _) => own & !A | move_button(B, A),
            _ => own,
        };
        // The button for a game with one player is in the place of Select.
        let start = (buttons & START) >> 1 | (buttons & SELECT) << 1;
        let always = match self.game.protection {
            Protection::IceClimber => START,
            _ => 0,
        };
        buttons & !FOR_START | start | always
    }

    /// The buttons and what the light gun sends with them
    pub fn light_gun(&self, is_lit: bool, trigger: bool) -> u8 {
        self.buttons(0) & (SELECT | START) | 0x10 | (is_lit as u8) << 6 | (trigger as u8) << 7
    }

    /// The whole of $4016 or $4017: `line` is the one that the buttons come on.
    pub fn read_port(&self, port: usize, line: u8, frame: u64) -> u8 {
        if port == 1 {
            return line & 1 | self.switches & 0xFC;
        }
        let coins = [0x20, 0x40]
            .iter()
            .zip(self.coin_until)
            .filter(|(_, until)| frame < *until)
            .map(|(bit, _)| bit)
            .sum::<u8>();
        let is_second = self.game.place == Place::Second;
        line & 1 | (self.switches & 3) << 3 | coins | (is_second as u8) << 7
    }

    /// A read from $4020 to $5FFF
    pub fn read_protection(&self, address: u16) -> Option<u8> {
        const RBI_BASEBALL: [u8; 32] = {
            let mut numbers = [0; 32];
            numbers[4] = 0xB4;
            numbers[9] = 0x6F;
            numbers[14] = 0x94;
            numbers
        };
        const TKO_BOXING: [u8; 32] = [
            0xFF, 0xBF, 0xB7, 0x97, 0x97, 0x17, 0x57, 0x4F, 0x6F, 0x6B, 0xEB, 0xA9, 0xB1, 0x90,
            0x94, 0x14, 0x56, 0x4E, 0x6F, 0x6B, 0xEB, 0xA9, 0xB1, 0x90, 0xD4, 0x5C, 0x3E, 0x26,
            0x87, 0x83, 0x13, 0x00,
        ];
        let numbers: &[u8] = match (self.game.protection, address) {
            (Protection::RbiBaseball | Protection::TkoBoxing, 0x5E00) => {
                self.protection_step.set(0);
                return Some(0);
            }
            (Protection::RbiBaseball, 0x5E01) => &RBI_BASEBALL,
            (Protection::TkoBoxing, 0x5E01) => &TKO_BOXING,
            // The game asks for all four and then again. Its writes to other addresses
            // here read them first, so only these count.
            (Protection::SuperXevious, 0x54FF) => return Some(0x05),
            (Protection::SuperXevious, 0x5678) => {
                return Some([0x01, 0x00][self.protection_step.get() as usize & 1]);
            }
            (Protection::SuperXevious, 0x578F) => {
                return Some([0x89, 0xD1][self.protection_step.get() as usize & 1]);
            }
            (Protection::SuperXevious, 0x5567) => &[0x37, 0x3E],
            _ => return None,
        };
        let step = self.protection_step.get() as usize % numbers.len();
        self.protection_step.set(step as u8 + 1);
        Some(numbers[step])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cabinet(controls: Controls) -> Cabinet {
        Cabinet::new(Game {
            controls,
            ..Default::default()
        })
    }

    #[test]
    fn super_xevious_gets_its_answers() {
        let cabinet = Cabinet::new(Game {
            protection: Protection::SuperXevious,
            ..Default::default()
        });
        let ask = || {
            // Before the write to an address it is read.
            assert_eq!(cabinet.read_protection(0x5098), None);
            let addresses = [0x54FF, 0x5678, 0x578F, 0x5567];
            addresses.map(|address| cabinet.read_protection(address).unwrap())
        };
        assert_eq!(ask(), [0x05, 0x01, 0x89, 0x37]);
        assert_eq!(ask(), [0x05, 0x00, 0xD1, 0x3E]);
        assert_eq!(ask(), [0x05, 0x01, 0x89, 0x37]);
    }

    #[test]
    fn select_throws_in_one_coin() {
        let mut cabinet = cabinet(Controls::Pads);
        cabinet.switches = 0b1000_0110;
        for frame in 10..20 {
            cabinet.press(1, SELECT, frame);
        }
        assert_eq!(cabinet.read_port(0, 1, 13), 0x40 | 0x10 | 1);
        assert_eq!(cabinet.read_port(0, 0, 14), 0x10);
        assert_eq!(cabinet.read_port(1, 0, 14), 0x84);
    }

    #[test]
    fn start_stays_at_its_port() {
        let mut cabinet = cabinet(Controls::OtherPads);
        cabinet.press(0, START | A, 0);
        assert_eq!(cabinet.buttons(0), SELECT);
        assert_eq!(cabinet.buttons(1), A);
    }

    #[test]
    fn each_game_is_listed_once() {
        for (i, row) in GAMES.iter().enumerate() {
            assert!(!GAMES[..i].iter().any(|other| other.0 == row.0));
            assert_eq!(Game::from_crc(row.0).unwrap().1, row.1);
        }
        let place = |crc| Game::from_crc(crc).unwrap().0.place;
        assert_eq!(place(FOR_TWO_COMPUTERS[0].0), Place::First);
        assert_eq!(place(HALVES[0].0), Place::First);
        assert_eq!(place(HALVES[0].1), Place::Second);
        assert_eq!(Game::from_crc(1), None);
    }
}

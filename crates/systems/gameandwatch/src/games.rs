//! The known handhelds: which chip they use and how it is wired.
//!
//! A dump of a mask ROM says nothing about the board around the chip, so
//! those facts are listed here. They come from the `hh_sm510` driver in MAME
//! (BSD-3-Clause, copyright hap), as do the set names, file names and
//! checksums.

use crate::cpu::Model;
use crate::input::{buttons::*, key, low, Key, HIGH, NC};
use crate::lcd::Response;

/// A file of a MAME ROM set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RomFile {
    pub name: &'static str,
    pub crc32: u32,
}

/// Placement of the LCD panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Single,
    /// Multi Screen models that open like a clamshell
    Stacked,
    /// Multi Screen models that open like a book
    SideBySide,
}

/// The key matrix of a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inputs {
    pub rows: &'static [[Key; 4]],
    /// The last row is wired to ground and always selected.
    pub last_row_fixed: bool,
    pub ba: Key,
    pub b: Key,
}

/// How the program makes sound, where that is not the usual way for the chip
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Buzzer {
    /// The divider on the SM510 and SM5A, and the melody ROM on the others
    Usual,
    /// The program moves the pin of an SM510 itself.
    Direct,
    /// Besides the melody the program moves S1, and the rows begin at S2. On the board
    /// S1 is louder than R; here they are the same.
    WithS1,
}

/// A handheld.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Game {
    /// MAME set name
    pub set: &'static str,
    pub title: &'static str,
    pub model: Model,
    pub program: RomFile,
    pub melody: Option<RomFile>,
    /// LCD artwork, one file per panel.
    pub screens: &'static [RomFile],
    pub layout: Layout,
    pub inputs: Inputs,
    /// The R pin that drives the buzzer.
    pub piezo_pin: u8,
    pub buzzer: Buzzer,
    pub response: Response,
}

const fn rom(name: &'static str, crc32: u32) -> RomFile {
    RomFile { name, crc32 }
}

/// Values shared by most games.
const DEFAULTS: Game = Game {
    set: "",
    title: "",
    model: Model::Sm510,
    program: rom("", 0),
    melody: None,
    screens: &[],
    layout: Layout::Single,
    inputs: Inputs {
        rows: &[],
        last_row_fixed: false,
        ba: HIGH,
        b: HIGH,
    },
    piezo_pin: 0,
    buzzer: Buzzer::Usual,
    response: Response { on: 8, off: 17 },
};

/// Every supported game. Originals come before their variants.
pub static GAMES: &[Game] = &[
    Game {
        set: "gnw_ball",
        title: "Game & Watch: Ball",
        model: Model::Sm5a,
        program: rom("ac-01", 0xAC94_E6E4),
        screens: &[rom("gnw_ball.svg", 0x7C11_6EAF)],
        inputs: Inputs {
            rows: &[[key(TIME), key(GAME_B), key(GAME_A), NC]],
            last_row_fixed: true,
            ba: low(RIGHT),
            b: low(LEFT),
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_flagman",
        title: "Game & Watch: Flagman",
        model: Model::Sm5a,
        program: rom("fl-02", 0xCC7A_99E4),
        screens: &[rom("gnw_flagman.svg", 0x3AA9_7C65)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(LEFT_UP), key(RIGHT_UP), key(LEFT_DOWN), key(RIGHT_DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_vermin",
        title: "Game & Watch: Vermin",
        model: Model::Sm5a,
        program: rom("mt-03", 0xF849_3177),
        screens: &[rom("gnw_vermin.svg", 0x1BD5_9EF4)],
        inputs: Inputs {
            rows: &[[key(TIME), key(GAME_B), key(GAME_A), NC]],
            last_row_fixed: true,
            ba: low(RIGHT),
            b: low(LEFT),
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_fires",
        title: "Game & Watch: Fire (Silver)",
        model: Model::Sm5a,
        program: rom("rc-04", 0x154E_F27D),
        screens: &[rom("gnw_fires.svg", 0x4F61_F2F8)],
        inputs: Inputs {
            rows: &[[key(TIME), key(GAME_B), key(GAME_A), NC]],
            last_row_fixed: true,
            ba: low(RIGHT),
            b: low(LEFT),
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_judge",
        title: "Game & Watch: Judge (purple version)",
        model: Model::Sm5a,
        program: rom("ip-15", 0xF6ED_6F62),
        screens: &[rom("gnw_judge.svg", 0x7760_E82E)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_manholeg",
        title: "Game & Watch: Manhole (Gold)",
        model: Model::Sm5a,
        program: rom("mh-06", 0xAE52_C425),
        screens: &[rom("gnw_manholeg.svg", 0x4B28_1FF2)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_helmet",
        title: "Game & Watch: Helmet (version CN-17)",
        model: Model::Sm5a,
        program: rom("cn-17", 0x6D25_1E2E),
        screens: &[rom("gnw_helmet.svg", 0x0DCE_1694)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, NC, NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: low(RIGHT),
            b: low(LEFT),
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_lion",
        title: "Game & Watch: Lion",
        model: Model::Sm5a,
        program: rom("ln-08", 0x9677_681D),
        screens: &[rom("gnw_lion.svg", 0xB5A5_A4DC)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_pchute",
        title: "Game & Watch: Parachute",
        model: Model::Sm5a,
        program: rom("pr-21", 0x392B_545E),
        screens: &[rom("gnw_pchute.svg", 0xF30A_0B31)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, NC, NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: key(RIGHT),
            b: key(LEFT),
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_octopus",
        title: "Game & Watch: Octopus",
        model: Model::Sm5a,
        program: rom("oc-22", 0xBD27_781D),
        screens: &[rom("gnw_octopus.svg", 0xEFBD_AA65)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, NC, NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: key(RIGHT),
            b: key(LEFT),
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_popeye",
        title: "Game & Watch: Popeye (Wide Screen)",
        model: Model::Sm5a,
        program: rom("pp-23", 0x4998_7769),
        screens: &[rom("gnw_popeye.svg", 0x4740_BCD5)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, NC, NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: key(RIGHT),
            b: key(LEFT),
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_chef",
        title: "Game & Watch: Chef",
        model: Model::Sm5a,
        program: rom("fp-24", 0x2806_AB39),
        screens: &[rom("gnw_chef.svg", 0xECC1_8D28)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, NC, key(RIGHT), key(LEFT)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_mmouse",
        title: "Game & Watch: Mickey Mouse (Wide Screen)",
        model: Model::Sm5a,
        program: rom("mc-25", 0xCB82_0C32),
        screens: &[rom("gnw_mmouse.svg", 0x60CD_C76A)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_fire",
        title: "Game & Watch: Fire (Wide Screen)",
        model: Model::Sm5a,
        program: rom("fr-27", 0xF4C5_3EF0),
        screens: &[rom("gnw_fire.svg", 0xBE8A_9F05)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, NC, NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: key(RIGHT),
            b: key(LEFT),
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_tbridge",
        title: "Game & Watch: Turtle Bridge",
        model: Model::Sm510,
        program: rom("tl-28", 0x284E_7224),
        screens: &[rom("gnw_tbridge.svg", 0xBF66_CB38)],
        inputs: Inputs {
            rows: &[
                [key(RIGHT), NC, NC, key(LEFT)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        response: Response { on: 25, off: 25 },
        ..DEFAULTS
    },
    Game {
        set: "gnw_fireatk",
        title: "Game & Watch: Fire Attack",
        model: Model::Sm510,
        program: rom("id-29", 0x5F6E_8042),
        screens: &[rom("gnw_fireatk.svg", 0xF9EE_A340)],
        inputs: Inputs {
            rows: &[
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_UP), key(LEFT_DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_stennis",
        title: "Game & Watch: Snoopy Tennis",
        model: Model::Sm510,
        program: rom("sp-30", 0xBA1D_9504),
        screens: &[rom("gnw_stennis.svg", 0x1134_EF9A)],
        inputs: Inputs {
            rows: &[
                [key(DOWN), key(UP), NC, key(A)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_opanic",
        title: "Game & Watch: Oil Panic",
        model: Model::Sm510,
        program: rom("op-51", 0x31C2_88C9),
        screens: &[
            rom("gnw_opanic_top.svg", 0x0E1E_6485),
            rom("gnw_opanic_bottom.svg", 0xAE4F_4F1F),
        ],
        layout: Layout::Stacked,
        inputs: Inputs {
            rows: &[
                [key(RIGHT), NC, NC, key(LEFT)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_dkong",
        title: "Game & Watch: Donkey Kong",
        model: Model::Sm510,
        program: rom("dk-52", 0x5180_CBF8),
        screens: &[
            rom("gnw_dkong_top.svg", 0x16C1_6B84),
            rom("gnw_dkong_bottom.svg", 0x2B71_1E9D),
        ],
        layout: Layout::Stacked,
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, key(A)],
                [key(RIGHT), key(UP), key(LEFT), key(DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_mickdon",
        title: "Game & Watch: Mickey & Donald",
        model: Model::Sm510,
        program: rom("dm-53_565", 0xE21F_C0F5),
        screens: &[
            rom("gnw_mickdon_top.svg", 0x11E0_2FCE),
            rom("gnw_mickdon_bottom.svg", 0xB8CF_63C2),
        ],
        layout: Layout::Stacked,
        inputs: Inputs {
            rows: &[
                [key(RIGHT), key(UP), key(LEFT), key(DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        piezo_pin: 1,
        ..DEFAULTS
    },
    Game {
        set: "gnw_ghouse",
        title: "Game & Watch: Green House",
        model: Model::Sm510,
        program: rom("gh-54", 0x4DF1_2B4D),
        screens: &[
            rom("gnw_ghouse_top.svg", 0x308C_9C86),
            rom("gnw_ghouse_bottom.svg", 0xC07C_6BB8),
        ],
        layout: Layout::Stacked,
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, key(A)],
                [key(RIGHT), key(UP), key(LEFT), key(DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_dkong2",
        title: "Game & Watch: Donkey Kong II",
        model: Model::Sm510,
        program: rom("jr-55_560", 0x46AE_D0AE),
        screens: &[
            rom("gnw_dkong2_top.svg", 0x41BB_5414),
            rom("gnw_dkong2_bottom.svg", 0x3F85_BB01),
        ],
        layout: Layout::Stacked,
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, key(A)],
                [key(RIGHT), key(UP), key(LEFT), key(DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_mario",
        title: "Game & Watch: Mario Bros.",
        model: Model::Sm510,
        program: rom("mw-56", 0x385E_59DA),
        screens: &[
            rom("gnw_mario_left.svg", 0x8EA8_2355),
            rom("gnw_mario_right.svg", 0xCFE8_C0BA),
        ],
        layout: Layout::SideBySide,
        inputs: Inputs {
            rows: &[
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_UP), key(LEFT_DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_rshower",
        title: "Game & Watch: Rain Shower",
        model: Model::Sm510,
        program: rom("lp-57", 0x51A2_C5C4),
        screens: &[
            rom("gnw_rshower_left.svg", 0x8064_93F1),
            rom("gnw_rshower_right.svg", 0xBEAD_097A),
        ],
        layout: Layout::SideBySide,
        inputs: Inputs {
            rows: &[
                [NC, key(TIME), key(A), NC],
                [NC, key(GAME_B), key(GAME_A), key(ALARM)],
                [key(RIGHT), key(UP), key(LEFT), key(DOWN)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_lboat",
        title: "Game & Watch: Life Boat",
        model: Model::Sm510,
        program: rom("tc-58", 0x1F88_F6A2),
        screens: &[
            rom("gnw_lboat_left.svg", 0xA172_7890),
            rom("gnw_lboat_right.svg", 0x7661_9AD3),
        ],
        layout: Layout::SideBySide,
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(RIGHT), NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_pinball",
        title: "Game & Watch: Pinball",
        model: Model::Sm511,
        program: rom("pb-59.program", 0xD29D_AB34),
        melody: Some(rom("pb-59.melody", 0x5C9C_CB55)),
        screens: &[
            rom("gnw_pinball_top.svg", 0xABE3_EDD9),
            rom("gnw_pinball_bottom.svg", 0x1DB4_4191),
        ],
        layout: Layout::Stacked,
        inputs: Inputs {
            rows: &[
                [NC, key(RIGHT), key(LEFT), NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_bjack",
        title: "Game & Watch: Black Jack",
        model: Model::Sm512,
        program: rom("bj-60.program", 0x8E74_F633),
        melody: Some(rom("bj-60.melody", 0x2619_224E)),
        screens: &[
            rom("gnw_bjack_top.svg", 0xD36F_B4E4),
            rom("gnw_bjack_bottom.svg", 0x0488_0AE1),
        ],
        layout: Layout::Stacked,
        inputs: Inputs {
            rows: &[
                [key(LEFT_UP), key(LEFT_DOWN), key(RIGHT_DOWN), key(RIGHT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_squish",
        title: "Game & Watch: Squish",
        model: Model::Sm510,
        program: rom("mg-61", 0x79CD_509C),
        screens: &[
            rom("gnw_squish_top.svg", 0x8D10_B94E),
            rom("gnw_squish_bottom.svg", 0x7F4B_D704),
        ],
        layout: Layout::Stacked,
        inputs: Inputs {
            rows: &[
                [key(DOWN), key(RIGHT), key(UP), key(LEFT)],
                [key(TIME), key(GAME_A), key(GAME_B), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        response: Response { on: 17, off: 17 },
        ..DEFAULTS
    },
    Game {
        set: "gnw_bsweep",
        title: "Game & Watch: Bomb Sweeper",
        model: Model::Sm512,
        program: rom("bd-62.program", 0xF3AC_66EA),
        melody: Some(rom("bd-62.melody", 0xADDC_0368)),
        screens: &[
            rom("gnw_bsweep_top.svg", 0xB2C8_E895),
            rom("gnw_bsweep_bottom.svg", 0x8A97_86CB),
        ],
        layout: Layout::Stacked,
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(RIGHT), key(DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_sbuster",
        title: "Game & Watch: Safe Buster",
        model: Model::Sm511,
        program: rom("jb-63.program", 0x231D_358D),
        melody: Some(rom("jb-63.melody", 0x28CB_2914)),
        screens: &[
            rom("gnw_sbuster_top.svg", 0xADB9_B67F),
            rom("gnw_sbuster_bottom.svg", 0x1254_2C5E),
        ],
        layout: Layout::Stacked,
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(RIGHT), NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_gcliff",
        title: "Game & Watch: Gold Cliff",
        model: Model::Sm512,
        program: rom("mv-64.program", 0x2448_A3BF),
        melody: Some(rom("mv-64.melody", 0xCB93_8709)),
        screens: &[
            rom("gnw_gcliff_top.svg", 0x3BB6_0D8F),
            rom("gnw_gcliff_bottom.svg", 0x1117_041E),
        ],
        layout: Layout::Stacked,
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(RIGHT), key(DOWN)],
                [key(A), NC, NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_zelda",
        title: "Game & Watch: Zelda",
        model: Model::Sm512,
        program: rom("zl-65.program", 0xB96A_A64E),
        melody: Some(rom("zl-65.melody", 0x5E8A_BD36)),
        screens: &[
            rom("gnw_zelda_top.svg", 0xAAAB_1D7E),
            rom("gnw_zelda_bottom.svg", 0x09F0_0D09),
        ],
        layout: Layout::Stacked,
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(RIGHT), key(DOWN)],
                [key(A), NC, NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_dkjr",
        title: "Game & Watch: Donkey Kong Jr. (New Wide Screen)",
        model: Model::Sm510,
        program: rom("dj-101", 0x8DCF_B5D1),
        screens: &[rom("gnw_dkjr.svg", 0xF8B1_8D58)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, key(A)],
                [key(RIGHT), key(UP), key(LEFT), key(DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_mariocm",
        title: "Game & Watch: Mario's Cement Factory (New Wide Screen)",
        model: Model::Sm510,
        program: rom("ml-102_577", 0xC112_8DEA),
        screens: &[rom("gnw_mariocm.svg", 0x32ED_7941)],
        inputs: Inputs {
            rows: &[
                [key(A), key(RIGHT), key(LEFT), NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_manhole",
        title: "Game & Watch: Manhole (New Wide Screen)",
        model: Model::Sm510,
        program: rom("nh-103", 0xEC03_ACF7),
        screens: &[rom("gnw_manhole.svg", 0x774D_806B)],
        inputs: Inputs {
            rows: &[
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_UP), key(LEFT_DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_tfish",
        title: "Game & Watch: Tropical Fish",
        model: Model::Sm510,
        program: rom("tf-104", 0x53CD_E918),
        screens: &[rom("gnw_tfish.svg", 0x6F45_7A30)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(RIGHT), NC, NC],
                [key(TIME), key(GAME_A), key(GAME_B), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_smb",
        title: "Game & Watch: Super Mario Bros. (Crystal Screen)",
        model: Model::Sm511,
        program: rom("ym-801.program", 0x0DFF_3B12),
        melody: Some(rom("ym-801.melody", 0xB48C_6D90)),
        screens: &[rom("gnw_smb.svg", 0x2432_24AC)],
        inputs: Inputs {
            rows: &[
                [key(TIME), key(GAME_A), key(ALARM), NC],
                [key(UP), key(RIGHT), key(DOWN), key(LEFT)],
                [key(A), NC, NC, NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_climber",
        title: "Game & Watch: Climber (Crystal Screen)",
        model: Model::Sm511,
        program: rom("dr-802.program", 0x2ADC_BD6D),
        melody: Some(rom("dr-802.melody", 0xCB6A_873C)),
        screens: &[rom("gnw_climber.svg", 0xA50E_BD1C)],
        inputs: Inputs {
            rows: &[
                [key(TIME), key(GAME_A), key(ALARM), NC],
                [key(UP), key(RIGHT), key(DOWN), key(LEFT)],
                [key(A), NC, NC, NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_bfight",
        title: "Game & Watch: Balloon Fight (Crystal Screen)",
        model: Model::Sm511,
        program: rom("bf-803.program", 0x4C8D_07ED),
        melody: Some(rom("bf-803.melody", 0xFFDD_F9ED)),
        screens: &[rom("gnw_bfight.svg", 0x40D8_1B65)],
        inputs: Inputs {
            rows: &[
                [key(TIME), key(GAME_A), key(ALARM), NC],
                [key(UP), key(RIGHT), key(DOWN), key(LEFT)],
                [key(A), NC, NC, NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_mariotj",
        title: "Game & Watch: Mario The Juggler",
        model: Model::Sm511,
        program: rom("mb-108.program", 0xF711_8BB4),
        melody: Some(rom("mb-108.melody", 0xD8CC_1F74)),
        screens: &[rom("gnw_mariotj.svg", 0x8F1E_6118)],
        inputs: Inputs {
            rows: &[
                [key(RIGHT), NC, NC, key(LEFT)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_mariocmt",
        title: "Game & Watch: Mario's Cement Factory (Table Top, version CM-72)",
        model: Model::Sm511,
        program: rom("cm-72.program", 0xB2AE_4596),
        melody: Some(rom("cm-72.melody", 0xDB4F_0FC1)),
        screens: &[rom("gnw_mariocmt.svg", 0x4F96_9DC7)],
        inputs: Inputs {
            rows: &[
                [key(A), key(RIGHT), key(LEFT), NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_snoopyp",
        title: "Game & Watch: Snoopy (Panorama Screen)",
        model: Model::Sm511,
        program: rom("sm-91.program", 0x893B_D7E3),
        melody: Some(rom("sm-91.melody", 0x0936_0AAF)),
        screens: &[rom("gnw_snoopyp.svg", 0x30CF_A42E)],
        inputs: Inputs {
            rows: &[
                [key(A), key(RIGHT), key(LEFT), NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_popeyep",
        title: "Game & Watch: Popeye (Panorama Screen)",
        model: Model::Sm511,
        program: rom("pg-92.program", 0xF9A2_F181),
        melody: Some(rom("pg-92.melody", 0xCE2A_0E03)),
        screens: &[rom("gnw_popeyep.svg", 0xAD93_AA24)],
        inputs: Inputs {
            rows: &[
                [key(A), key(RIGHT), key(LEFT), NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_dkjrp",
        title: "Game & Watch: Donkey Kong Jr. (Panorama Screen)",
        model: Model::Sm511,
        program: rom("cj-93.program", 0xA2CD_5A91),
        melody: Some(rom("cj-93.melody", 0x3894_6BE7)),
        screens: &[rom("gnw_dkjrp.svg", 0xEB3C_B98B)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, key(A)],
                [key(RIGHT), key(UP), key(LEFT), key(DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_mbaway",
        title: "Game & Watch: Mario's Bombs Away",
        model: Model::Sm511,
        program: rom("tb-94.program", 0x11D1_8A48),
        melody: Some(rom("tb-94.melody", 0x60D9_8353)),
        screens: &[rom("gnw_mbaway.svg", 0x2EC2_F18B)],
        inputs: Inputs {
            rows: &[
                [key(A), key(RIGHT), key(LEFT), NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_mmousep",
        title: "Game & Watch: Mickey Mouse (Panorama Screen)",
        model: Model::Sm511,
        program: rom("dc-95.program", 0x39DD_864A),
        melody: Some(rom("dc-95.melody", 0x6CCD_E8E3)),
        screens: &[rom("gnw_mmousep.svg", 0xBAC1_3689)],
        inputs: Inputs {
            rows: &[
                [NC, key(RIGHT), key(LEFT), NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_ssparky",
        title: "Game & Watch: Spitball Sparky",
        model: Model::Sm510,
        program: rom("bu-201", 0xAE0D_28E7),
        screens: &[rom("gnw_ssparky.svg", 0x66E5_D586)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(RIGHT), key(A), NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_cgrab",
        title: "Game & Watch: Crab Grab",
        model: Model::Sm510,
        program: rom("ud-202", 0x65E9_7963),
        screens: &[rom("gnw_cgrab.svg", 0xD614_78AA)],
        inputs: Inputs {
            rows: &[
                [key(RIGHT), key(UP), key(LEFT), key(DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_boxing",
        title: "Micro Vs. System: Boxing",
        model: Model::Sm511,
        program: rom("bx-301_744.program", 0x0FDF_0303),
        melody: Some(rom("bx-301_744.melody", 0x439D_943D)),
        screens: &[rom("gnw_boxing.svg", 0x306C_733E)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(P2_A), NC],
                [key(A), NC, NC, NC],
                [NC, NC, key(P2_DOWN), key(P2_UP)],
                [key(DOWN), key(UP), NC, NC],
                [NC, NC, key(P2_RIGHT), key(P2_LEFT)],
                [key(RIGHT), key(LEFT), NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_dkong3",
        title: "Micro Vs. System: Donkey Kong 3",
        model: Model::Sm511,
        program: rom("ak-302.program", 0xED59_C15E),
        melody: Some(rom("ak-302.melody", 0x8B8F_3D55)),
        screens: &[rom("gnw_dkong3.svg", 0x980D_2486)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(P2_A), NC],
                [key(A), NC, NC, NC],
                [NC, NC, key(P2_DOWN), key(P2_UP)],
                [key(DOWN), key(UP), NC, NC],
                [NC, NC, key(P2_RIGHT), key(P2_LEFT)],
                [key(RIGHT), key(LEFT), NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_dkhockey",
        title: "Micro Vs. System: Donkey Kong Hockey",
        model: Model::Sm511,
        program: rom("hk-303.program", 0xDC73_EEC7),
        melody: Some(rom("hk-303.melody", 0x3F61_032C)),
        screens: &[rom("gnw_dkhockey.svg", 0x3A57_6C12)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(P2_A), NC],
                [key(A), NC, NC, NC],
                [NC, NC, key(P2_DOWN), key(P2_UP)],
                [key(DOWN), key(UP), NC, NC],
                [NC, NC, key(P2_RIGHT), key(P2_LEFT)],
                [key(RIGHT), key(LEFT), NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "auslalom",
        title: "Autoslalom",
        model: Model::Sm5a,
        program: rom("im-23.bin", 0x3B6E_726F),
        screens: &[rom("auslalom.svg", 0x2F90_FD4C)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT), key(B), key(LEFT), key(A)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "supkubik",
        title: "Superkubiki",
        model: Model::Sm510,
        program: rom("im-20", 0xA490_A1E9),
        screens: &[rom("supkubik.svg", 0x6F58_40BE)],
        inputs: Inputs {
            rows: &[
                [key(TIME), key(ALARM), key(C), NC],
                [key(B), key(LEFT), key(A), key(RIGHT)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "vesarif",
        title: "Vesolaya arifmetika",
        model: Model::Sm511,
        program: rom("vesarif.program", 0xAE90_53EF),
        melody: Some(rom("vesarif.melody", 0x28FB_8872)),
        screens: &[rom("vesarif.svg", 0x2712_1109)],
        inputs: Inputs {
            rows: &[
                [key(GAME_A), key(GAME_B), key(TIME), key(ALARM)],
                [key(LEFT_UP), key(LEFT_DOWN), key(RIGHT_DOWN), key(RIGHT_UP)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_judgeo",
        title: "Game & Watch: Judge (green version)",
        model: Model::Sm5a,
        program: rom("ip-05", 0x1B28_A834),
        screens: &[rom("gnw_judge.svg", 0x7760_E82E)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_helmeto",
        title: "Game & Watch: Helmet (version CN-07)",
        model: Model::Sm5a,
        program: rom("cn-07", 0x30C8_BC90),
        screens: &[rom("gnw_helmet.svg", 0x0DCE_1694)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, NC, NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: low(RIGHT),
            b: low(LEFT),
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_egg",
        title: "Game & Watch: Egg",
        model: Model::Sm5a,
        program: rom("mc-25", 0xCB82_0C32),
        screens: &[rom("gnw_egg.svg", 0x1E46_9FE5)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_smbn",
        title: "Game & Watch: Super Mario Bros. (New Wide Screen)",
        model: Model::Sm511,
        program: rom("ym-105.program", 0x0DFF_3B12),
        melody: Some(rom("ym-105.melody", 0xB48C_6D90)),
        screens: &[rom("gnw_smbn.svg", 0x5808_C793)],
        inputs: Inputs {
            rows: &[
                [key(TIME), key(GAME_A), key(ALARM), NC],
                [key(UP), key(RIGHT), key(DOWN), key(LEFT)],
                [key(A), NC, NC, NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_climbern",
        title: "Game & Watch: Climber (New Wide Screen)",
        model: Model::Sm511,
        program: rom("dr-106.program", 0x2ADC_BD6D),
        melody: Some(rom("dr-106.melody", 0xCB6A_873C)),
        screens: &[rom("gnw_climbern.svg", 0x2DED_966E)],
        inputs: Inputs {
            rows: &[
                [key(TIME), key(GAME_A), key(ALARM), NC],
                [key(UP), key(RIGHT), key(DOWN), key(LEFT)],
                [key(A), NC, NC, NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_bfightn",
        title: "Game & Watch: Balloon Fight (New Wide Screen)",
        model: Model::Sm511,
        program: rom("bf-107.program", 0x4C8D_07ED),
        melody: Some(rom("bf-107.melody", 0xFFDD_F9ED)),
        screens: &[rom("gnw_bfightn.svg", 0xC488_000E)],
        inputs: Inputs {
            rows: &[
                [key(TIME), key(GAME_A), key(ALARM), NC],
                [key(UP), key(RIGHT), key(DOWN), key(LEFT)],
                [key(A), NC, NC, NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_mariocmta",
        title: "Game & Watch: Mario's Cement Factory (Table Top, version CM-72A)",
        model: Model::Sm511,
        program: rom("cm-72a.program", 0xB2AE_4596),
        melody: Some(rom("cm-72a.melody", 0xB6D7_2560)),
        screens: &[rom("gnw_mariocmt.svg", 0x4F96_9DC7)],
        inputs: Inputs {
            rows: &[
                [key(A), key(RIGHT), key(LEFT), NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "gnw_dkcirc",
        title: "Game & Watch: Donkey Kong Circus",
        model: Model::Sm511,
        program: rom("mk-96.program", 0x39DD_864A),
        melody: Some(rom("mk-96.melody", 0x6CCD_E8E3)),
        screens: &[rom("gnw_dkcirc.svg", 0xF857_1437)],
        inputs: Inputs {
            rows: &[
                [NC, key(RIGHT), key(LEFT), NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "taynyoke",
        title: "Tayny okeana",
        model: Model::Sm5a,
        program: rom("im-03.bin", 0xBD27_781D),
        screens: &[rom("taynyoke.svg", 0xDA7A_835E)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, NC, NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: key(RIGHT),
            b: key(LEFT),
        },
        ..DEFAULTS
    },
    Game {
        set: "vespovar",
        title: "Vesyolyy povar",
        model: Model::Sm5a,
        program: rom("im-04.bin", 0x2806_AB39),
        screens: &[rom("vespovar.svg", 0xDCD1_C073)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, NC, key(RIGHT), key(LEFT)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "nupogodi",
        title: "Nu, pogodi!",
        model: Model::Sm5a,
        program: rom("im-02.bin", 0xCB82_0C32),
        screens: &[rom("nupogodi.svg", 0x42CF_B84A)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "ehockey",
        title: "Hockey (Elektronika)",
        model: Model::Sm5a,
        program: rom("im-10.bin", 0xCB82_0C32),
        screens: &[rom("ehockey.svg", 0x98CF_43B0)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "rkosmosa",
        title: "Razvedchiki kosmosa",
        model: Model::Sm5a,
        program: rom("im-13.bin", 0x553E_2B09),
        screens: &[rom("rkosmosa.svg", 0xDC66_32BE)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "okhota",
        title: "Okhota",
        model: Model::Sm5a,
        program: rom("im-16.bin", 0xCB82_0C32),
        screens: &[rom("okhota.svg", 0x7DE7_07C6)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "biathlon",
        title: "Biathlon",
        model: Model::Sm5a,
        program: rom("im-19.bin", 0xCB82_0C32),
        screens: &[rom("biathlon.svg", 0xFADF_729E)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "vfutbol",
        title: "Vesyolye futbolisty",
        model: Model::Sm5a,
        program: rom("im-22.bin", 0xCB82_0C32),
        screens: &[rom("vfutbol.svg", 0x8581_1308)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "krybolov",
        title: "Kot-rybolov (Elektronika)",
        model: Model::Sm5a,
        program: rom("im-32.bin", 0xCB82_0C32),
        screens: &[rom("krybolov.svg", 0x4E3E_70D3)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "kvakazad",
        title: "Kvaka-zadavaka",
        model: Model::Sm5a,
        program: rom("im-33.bin", 0xCB82_0C32),
        screens: &[rom("kvakazad.svg", 0x37B2_7420)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "nochnyev",
        title: "Nochnye vorishki",
        model: Model::Sm5a,
        program: rom("im-49.bin", 0xCB82_0C32),
        screens: &[rom("nochnyev.svg", 0x24A2_87CD)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "kosmicpt",
        title: "Kosmicheskiy polyot",
        model: Model::Sm5a,
        program: rom("im-50.bin", 0xCB82_0C32),
        screens: &[rom("kosmicpt.svg", 0xCCEF_6D27)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "morataka",
        title: "Morskaja ataka",
        model: Model::Sm5a,
        program: rom("im-51.bin", 0xCB82_0C32),
        screens: &[rom("morataka.svg", 0xC235_C56C)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "atakaast",
        title: "Ataka asteroidov",
        model: Model::Sm5a,
        program: rom("im-53.bin", 0xCB82_0C32),
        screens: &[rom("atakaast.svg", 0x3D79_AACC)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "ecircus",
        title: "Circus (Elektronika)",
        model: Model::Sm5a,
        program: rom("ecircus.bin", 0xCB82_0C32),
        screens: &[rom("ecircus.svg", 0x079F_25DB)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "kosmicmt",
        title: "Kosmicheskiy most",
        model: Model::Sm5a,
        program: rom("im-09.bin", 0xF4C5_3EF0),
        screens: &[rom("kosmicmt.svg", 0x9133_24EF)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, NC, NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: key(RIGHT),
            b: key(LEFT),
        },
        ..DEFAULTS
    },
    Game {
        set: "vinnpukh",
        title: "Vinni-Pukh",
        model: Model::Sm511,
        program: rom("vinnpukh.program", 0xA2CD_5A91),
        melody: Some(rom("vinnpukh.melody", 0x3894_6BE7)),
        screens: &[rom("vinnpukh.svg", 0x69C4_E5C5)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, key(A)],
                [key(RIGHT), key(UP), key(LEFT), key(DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    // By Konami. Start is Game A, Select is Game B, Power Off is Time and Sound is
    // Alarm. A second stick is the action buttons.
    Game {
        set: "kdribble",
        title: "Double Dribble (handheld)",
        model: Model::Sm510,
        program: rom("584", 0x1D90_22C8),
        screens: &[rom("kdribble.svg", 0x0EA4_153E)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(DOWN), key(RIGHT)],
                [key(GAME_B), key(ALARM), key(TIME), key(A)],
                [key(GAME_A), NC, NC, NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "kcontra",
        title: "Contra (handheld)",
        model: Model::Sm511,
        program: rom("773.program", 0xBF83_4877),
        melody: Some(rom("773.melody", 0x23D0_2B99)),
        screens: &[rom("kcontra.svg", 0xF1CE_8D19)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), NC, NC, key(RIGHT)],
                [key(GAME_B), key(ALARM), key(TIME), key(A)],
                [key(GAME_A), NC, NC, NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        response: Response { on: 8, off: 20 },
        ..DEFAULTS
    },
    Game {
        set: "ktopgun",
        title: "Top Gun (handheld)",
        model: Model::Sm510,
        program: rom("598", 0x5087_0B35),
        screens: &[rom("ktopgun.svg", 0xF0EB_200F)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(DOWN), key(RIGHT)],
                [key(GAME_B), key(ALARM), key(TIME), key(A)],
                [key(GAME_A), NC, NC, NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "kgradius",
        title: "Gradius (handheld)",
        model: Model::Sm511,
        program: rom("771.program", 0x830C_2AFC),
        melody: Some(rom("771.melody", 0x4C58_6B73)),
        screens: &[rom("kgradius.svg", 0x85DD_296E)],
        inputs: Inputs {
            rows: &[
                [key(GAME_A), key(TIME), key(GAME_B), key(ALARM)],
                [key(UP), key(DOWN), key(A), NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "ktmnt",
        title: "Teenage Mutant Ninja Turtles (handheld)",
        model: Model::Sm511,
        program: rom("774.program", 0xA106_4F87),
        melody: Some(rom("774.melody", 0x8270_D626)),
        screens: &[rom("ktmnt.svg", 0x9F48_C50D)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(DOWN), key(RIGHT)],
                [key(GAME_B), key(ALARM), key(TIME), key(GAME_A)],
                [key(B), key(A), NC, NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "kskatedie",
        title: "Skate or Die (Konami, handheld)",
        model: Model::Sm511,
        program: rom("775.program", 0x067B_11DB),
        melody: Some(rom("775.melody", 0xD8C5_9670)),
        screens: &[rom("kskatedie.svg", 0x34FB_B7B8)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(B), key(RIGHT)],
                [key(TIME), key(ALARM), key(GAME_B), key(GAME_A)],
                [NC, NC, key(A), NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "kbilly",
        title: "The Adventures of Bayou Billy (handheld)",
        model: Model::Sm511,
        program: rom("780.program", 0xB8B1_F734),
        melody: Some(rom("780.melody", 0xCD48_8BEA)),
        screens: &[rom("kbilly.svg", 0xFEC6_7DDF)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(DOWN), key(RIGHT)],
                [key(TIME), key(ALARM), key(GAME_B), key(GAME_A)],
                [NC, key(A), key(B), NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "kbottom9",
        title: "Bottom of the Ninth (handheld)",
        model: Model::Sm511,
        program: rom("779.program", 0x2F56_6534),
        melody: Some(rom("779.melody", 0xEAA2_AA04)),
        screens: &[rom("kbottom9.svg", 0x04A5_0349)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(DOWN), key(RIGHT)],
                [key(TIME), key(ALARM), key(GAME_B), key(GAME_A)],
                [NC, NC, key(A), NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "kloneran",
        title: "The Lone Ranger (handheld)",
        model: Model::Sm511,
        program: rom("781.program", 0x52B9_735F),
        melody: Some(rom("781.melody", 0xA393_DE36)),
        screens: &[rom("kloneran.svg", 0x1FB9_37FF)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(A), NC, key(RIGHT)],
                [key(TIME), key(ALARM), key(GAME_B), key(GAME_A)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "knascar",
        title: "Bill Elliott's NASCAR Racing (handheld)",
        model: Model::Sm511,
        program: rom("783.program", 0x0A08_536A),
        melody: Some(rom("783.melody", 0xFFEE_F4BC)),
        screens: &[rom("knascar.svg", 0xD30F_639A)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(A), key(GAME_B), key(GAME_A)],
                [key(RIGHT), key(B), key(TIME), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "kchqflag",
        title: "Chequered Flag (handheld)",
        model: Model::Sm511,
        program: rom("783.program", 0x0A08_536A),
        melody: Some(rom("783.melody", 0xFFEE_F4BC)),
        screens: &[rom("kchqflag.svg", 0x8D47_7AB1)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(A), key(GAME_B), key(GAME_A)],
                [key(RIGHT), key(B), key(TIME), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "kblades",
        title: "Blades of Steel (handheld)",
        model: Model::Sm511,
        program: rom("782.program", 0x3351_A35D),
        melody: Some(rom("782.melody", 0xE8BF_48BA)),
        screens: &[rom("kblades.svg", 0xF17E_C8BA)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(DOWN), key(RIGHT)],
                [key(TIME), key(ALARM), key(GAME_B), key(GAME_A)],
                [key(A), NC, NC, NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        response: Response { on: 8, off: 25 },
        ..DEFAULTS
    },
    Game {
        set: "knfl",
        title: "NFL Football (Konami, handheld)",
        model: Model::Sm511,
        program: rom("786.program", 0x0535_C565),
        melody: Some(rom("786.melody", 0x6C80_263B)),
        screens: &[rom("knfl.svg", 0x406C_5BED)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(DOWN), key(RIGHT)],
                [key(TIME), key(ALARM), key(GAME_B), key(GAME_A)],
                [key(A), NC, NC, NC],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        response: Response { on: 8, off: 35 },
        ..DEFAULTS
    },
    Game {
        set: "ktmnt3",
        title: "Teenage Mutant Ninja Turtles 3: Shredder's Last Stand (handheld)",
        model: Model::Sm511,
        program: rom("794.program", 0xFCBD_6F79),
        melody: Some(rom("794.melody", 0x9731_C180)),
        screens: &[rom("ktmnt3.svg", 0x7877_C17E)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(GAME_B), key(GAME_A)],
                [key(RIGHT), key(DOWN), key(TIME), key(ALARM)],
                [NC, NC, NC, key(A)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "ktmntbb",
        title: "Teenage Mutant Ninja Turtles: Basketball",
        model: Model::Sm511,
        program: rom("793.program", 0x0973_B329),
        melody: Some(rom("793.melody", 0xCDDE_FB96)),
        screens: &[rom("ktmntbb.svg", 0xCC4B_BFBD)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(DOWN), key(RIGHT)],
                [key(TIME), key(ALARM), key(GAME_B), key(GAME_A)],
                [NC, NC, NC, key(A)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "kbucky",
        title: "Bucky O'Hare (handheld)",
        model: Model::Sm511,
        program: rom("n58.program", 0x7C36_A0C4),
        melody: Some(rom("n58.melody", 0x7E99_E469)),
        screens: &[rom("kbucky.svg", 0x64CD_E7E6)],
        inputs: Inputs {
            rows: &[
                [key(UP), key(A), key(GAME_B), key(GAME_A)],
                [key(DOWN), NC, key(TIME), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "kgarfld",
        title: "Garfield (Konami)",
        model: Model::Sm511,
        program: rom("n62.program", 0x5A76_2049),
        melody: Some(rom("n62.melody", 0x232B_7D55)),
        screens: &[rom("kgarfld.svg", 0xEF2E_5A61)],
        inputs: Inputs {
            rows: &[
                [key(LEFT), key(UP), key(TIME), key(ALARM)],
                [key(RIGHT), key(DOWN), key(GAME_B), key(GAME_A)],
                [NC, NC, NC, key(A)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        response: Response { on: 8, off: 30 },
        ..DEFAULTS
    },
    Game {
        set: "tgaunt",
        title: "Gauntlet (Tiger)",
        model: Model::Sm510,
        program: rom("583", 0x598D_8156),
        screens: &[rom("tgaunt.svg", 0xB2DF_B31B)],
        inputs: Inputs {
            rows: &[
                [key(A), NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(B), key(D), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tddragon",
        title: "Double Dragon (Tiger)",
        model: Model::Sm510,
        program: rom("593", 0x2642_F778),
        screens: &[rom("tddragon.svg", 0xD304_6671)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tsimquest",
        title: "Castlevania II: Simon's Quest (Tiger)",
        model: Model::Sm510,
        program: rom("581", 0xF6BD_105F),
        screens: &[rom("tsimquest.svg", 0xFE59_B341)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tkarnov",
        title: "Karnov (Tiger)",
        model: Model::Sm510,
        program: rom("582", 0xCEE8_5BDD),
        screens: &[rom("tkarnov.svg", 0x9317_066C)],
        inputs: Inputs {
            rows: &[
                [key(UP), NC, NC, NC],
                [key(RIGHT), key(LEFT), NC, NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(A), NC, NC],
                [NC, key(B), key(C), NC],
                [NC, NC, key(GAME_B), NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tvindictr",
        title: "Vindicators (Tiger)",
        model: Model::Sm510,
        program: rom("595", 0xB574_D16F),
        screens: &[rom("tvindictr.svg", 0xFEFE_9F31)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, NC, NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tgaiden",
        title: "Ninja Gaiden (Tiger)",
        model: Model::Sm510,
        program: rom("m82", 0x278E_AFB0),
        screens: &[rom("tgaiden.svg", 0x5845_C630)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tddragon2",
        title: "Double Dragon II: The Revenge (Tiger)",
        model: Model::Sm510,
        program: rom("m84", 0xFE4D_3618),
        screens: &[rom("tddragon2.svg", 0x6244_F507)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tbatman",
        title: "Batman (Tiger)",
        model: Model::Sm510,
        program: rom("597", 0x8B7A_CC97),
        screens: &[rom("tbatman.svg", 0x95AE_104B)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), NC, NC],
                [NC, key(DOWN), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tsharr2",
        title: "Space Harrier II (Tiger)",
        model: Model::Sm510,
        program: rom("m91", 0xB207_AC79),
        screens: &[rom("tsharr2.svg", 0x842F_8F7E)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), NC, NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tstrider",
        title: "Strider (Tiger)",
        model: Model::Sm510,
        program: rom("m92", 0x4B48_8E8F),
        screens: &[rom("tstrider.svg", 0x1276_7799)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tgoldnaxe",
        title: "Golden Axe (Tiger)",
        model: Model::Sm510,
        program: rom("m94", 0xAF18_3FBF),
        screens: &[rom("tgoldnaxe.svg", 0x9C10_97C5)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "trobocop2",
        title: "Robocop 2 (Tiger)",
        model: Model::Sm510,
        program: rom("m96", 0x3704_B60C),
        screens: &[rom("trobocop2.svg", 0x0218_C1D9)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "taltbeast",
        title: "Altered Beast (Tiger)",
        model: Model::Sm510,
        program: rom("m88", 0x1B3D_15E7),
        screens: &[rom("taltbeast.svg", 0xA642_D5F7)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tmegaman3",
        title: "Mega Man 3 (Tiger)",
        model: Model::Sm510,
        program: rom("ma4", 0x851E_F37A),
        screens: &[rom("tmegaman3.svg", 0x770E_9497)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tsf2010",
        title: "Street Fighter 2010: The Final Fight (Tiger)",
        model: Model::Sm510,
        program: rom("ma2", 0x764B_3757),
        screens: &[rom("tsf2010.svg", 0x78F9_6BAD)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(B), NC, NC],
                [key(C), key(A), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tswampt",
        title: "Swamp Thing (Tiger)",
        model: Model::Sm510,
        program: rom("mb0", 0x8433_530C),
        screens: &[rom("tswampt.svg", 0x921E_2B43)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tspidman",
        title: "Spider-Man (Tiger, 1991 version)",
        model: Model::Sm510,
        program: rom("ma5", 0x2624_DAED),
        screens: &[rom("tspidman.svg", 0x6C03_2CE4)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "txmen",
        title: "X-Men (Tiger)",
        model: Model::Sm510,
        program: rom("ma7", 0x6F3F_F34F),
        screens: &[rom("txmen.svg", 0x039B_37BB)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(B), NC, NC],
                [key(C), key(A), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tddragon3",
        title: "Double Dragon 3: The Rosetta Stone (Tiger)",
        model: Model::Sm510,
        program: rom("ma6", 0x8E2D_A0D9),
        screens: &[rom("tddragon3.svg", 0x4C94_D574)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tflash",
        title: "The Flash (Tiger)",
        model: Model::Sm510,
        program: rom("mb5", 0xF7F1_D082),
        screens: &[rom("tflash.svg", 0x8DDB_9391)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, NC, key(LEFT), NC],
                [NC, NC, NC, NC],
                [NC, key(RIGHT), NC, NC],
                [NC, key(A), NC, NC],
                [key(B), NC, NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "trobhood",
        title: "Robin Hood (Tiger)",
        model: Model::Sm510,
        program: rom("583", 0x598D_8156),
        screens: &[rom("trobhood.svg", 0xF4B9_4F32)],
        inputs: Inputs {
            rows: &[
                [key(A), NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(B), key(D), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "trockteer",
        title: "The Rocketeer (Tiger)",
        model: Model::Sm510,
        program: rom("m96", 0x3704_B60C),
        screens: &[rom("trockteer.svg", 0x70FF_1F46)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tbtoads",
        title: "Battletoads (Tiger)",
        model: Model::Sm510,
        program: rom("mb3", 0x8FA4_C55A),
        screens: &[rom("tbtoads.svg", 0xC0FB_C25D)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(B), NC, NC],
                [key(C), key(A), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "thook",
        title: "Hook (Tiger)",
        model: Model::Sm510,
        program: rom("mb7", 0x7EB1_A6E2),
        screens: &[rom("thook.svg", 0xBDDE_FB9B)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(B), NC, NC],
                [key(C), key(A), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tbttf",
        title: "Back to the Future (Tiger)",
        model: Model::Sm510,
        program: rom("mc3", 0x9C37_A23C),
        screens: &[rom("tbttf.svg", 0x1A57_E35A)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "taddams",
        title: "The Addams Family (Tiger)",
        model: Model::Sm510,
        program: rom("mc2", 0xAF33_D432),
        screens: &[rom("taddams.svg", 0x85F1_5123)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "thalone",
        title: "Home Alone (Tiger)",
        model: Model::Sm510,
        program: rom("mc7", 0xECED_A335),
        screens: &[rom("thalone.svg", 0x2479_D88D)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tgaiden3",
        title: "Ninja Gaiden III (Tiger)",
        model: Model::Sm510,
        program: rom("md6", 0x0003_7018),
        screens: &[rom("tgaiden3.svg", 0xC900_6C7B)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "txmenpx",
        title: "X-Men: Project X (Tiger)",
        model: Model::Sm510,
        program: rom("md3", 0x11C2_B09A),
        screens: &[rom("txmenpx.svg", 0xB98F_3134)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "thalone2",
        title: "Home Alone 2: Lost in New York (Tiger)",
        model: Model::Sm510,
        program: rom("md7", 0xAC8A_21E9),
        screens: &[rom("thalone2.svg", 0xD42E_C743)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tsonic",
        title: "Sonic The Hedgehog (Tiger)",
        model: Model::Sm511,
        program: rom("n71.program", 0x44CA_FD68),
        melody: Some(rom("n71.melody", 0xBAE2_58C8)),
        screens: &[rom("tsonic.svg", 0xAC6B_FF26)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), NC, NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::WithS1,
        ..DEFAULTS
    },
    Game {
        set: "trobocop3",
        title: "Robocop 3 (Tiger)",
        model: Model::Sm510,
        program: rom("mc6", 0x07B4_4E4C),
        screens: &[rom("trobocop3.svg", 0xB55C_1440)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tdummies",
        title: "The Incredible Crash Dummies (Tiger)",
        model: Model::Sm510,
        program: rom("me0", 0x29EF_AE4A),
        screens: &[rom("tdummies.svg", 0xB0DB_8655)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tsfight2",
        title: "Street Fighter II (Tiger)",
        model: Model::Sm510,
        program: rom("me1", 0x7338_4E94),
        screens: &[rom("tsfight2.svg", 0x42B8_2C9B)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "twworld",
        title: "Wayne's World (Tiger)",
        model: Model::Sm510,
        program: rom("me7", 0xDCB1_6D98),
        screens: &[rom("twworld.svg", 0x515F_EDE8)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(B), NC, NC],
                [key(C), key(A), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tjpark",
        title: "Jurassic Park (Tiger)",
        model: Model::Sm510,
        program: rom("mf4", 0xF66F_AF73),
        screens: &[rom("tjpark.svg", 0x04D8_5EC6)],
        inputs: Inputs {
            rows: &[
                [key(UP), NC, key(A), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tsonic2",
        title: "Sonic The Hedgehog 2 (Tiger)",
        model: Model::Sm511,
        program: rom("n86.program", 0x7828_74C5),
        melody: Some(rom("n86.melody", 0xC16F_A2B2)),
        screens: &[rom("tsonic2.svg", 0xD2C5_2E67)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), NC, NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::WithS1,
        ..DEFAULTS
    },
    Game {
        set: "tsddragon",
        title: "Super Double Dragon (Tiger)",
        model: Model::Sm510,
        program: rom("mf5", 0x264C_8E82),
        screens: &[rom("tsddragon.svg", 0x0759_388B)],
        inputs: Inputs {
            rows: &[
                [key(A), NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(B), key(D), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tdennis",
        title: "Dennis the Menace (Tiger)",
        model: Model::Sm510,
        program: rom("mf9", 0xD95F_54D5),
        screens: &[rom("tdennis.svg", 0x6E75_12C3)],
        inputs: Inputs {
            rows: &[
                [key(A), NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(B), key(D), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tnmarebc",
        title: "Nightmare Before Christmas (Tiger)",
        model: Model::Sm510,
        program: rom("mg0", 0x5EF2_1421),
        screens: &[rom("tnmarebc.svg", 0x140E_278B)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), NC, NC, NC],
                [key(GAME_B), NC, NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "ttransf2",
        title: "Transformers: Generation 2 (Tiger)",
        model: Model::Sm510,
        program: rom("mg2", 0x65C0_F456),
        screens: &[rom("ttransf2.svg", 0xBD52_7F23)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(C), NC, NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "topaliens",
        title: "Operation: Aliens (Tiger)",
        model: Model::Sm510,
        program: rom("mj1", 0xCCC1_96CF),
        screens: &[rom("topaliens.svg", 0xCBD5_7AB4)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tmkombat",
        title: "Mortal Kombat (Tiger)",
        model: Model::Sm510,
        program: rom("mg6", 0xF637_5DC7),
        screens: &[rom("tmkombat.svg", 0x3BD5_A963)],
        inputs: Inputs {
            rows: &[
                [key(A), NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(B), key(D), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tshadow",
        title: "The Shadow (Tiger)",
        model: Model::Sm510,
        program: rom("mj5", 0x0982_2D73),
        screens: &[rom("tshadow.svg", 0xE62D_E82E)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(B), NC, NC],
                [key(C), key(A), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tskelwarr",
        title: "Skeleton Warriors: The Dark Crusade (Tiger)",
        model: Model::Sm510,
        program: rom("mk0", 0xDC78_27A1),
        screens: &[rom("tskelwarr.svg", 0xEE08_6073)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(B), NC, NC],
                [key(C), key(A), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tbatfor",
        title: "Batman Forever: Double Dose of Doom (Tiger)",
        model: Model::Sm510,
        program: rom("mk3", 0x9993_C382),
        screens: &[rom("tbatfor.svg", 0xD92D_799E)],
        inputs: Inputs {
            rows: &[
                [key(A), NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(B), key(D), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tjdredd",
        title: "Judge Dredd (Tiger)",
        model: Model::Sm510,
        program: rom("mk5", 0x7BEE_E5A7),
        screens: &[rom("tjdredd.svg", 0x0F35_41C6)],
        inputs: Inputs {
            rows: &[
                [key(A), NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(B), key(D), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tapollo13",
        title: "Apollo 13 (Tiger)",
        model: Model::Sm510,
        program: rom("10_07", 0x63D0_DEAA),
        screens: &[rom("tapollo13.svg", 0xF4B9_4141)],
        inputs: Inputs {
            rows: &[
                [key(A), NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(B), key(D), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tgoldeye",
        title: "007: GoldenEye (Tiger)",
        model: Model::Sm510,
        program: rom("10_06", 0xFE05_3EFB),
        screens: &[rom("tgoldeye.svg", 0xC4AD_9836)],
        inputs: Inputs {
            rows: &[
                [key(A), NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(B), key(D), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tkazaam",
        title: "Kazaam (Tiger)",
        model: Model::Sm510,
        program: rom("10_18", 0xAA79_6372),
        screens: &[rom("tkazaam.svg", 0x5EB1_78D4)],
        inputs: Inputs {
            rows: &[
                [key(A), NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(C), NC, NC],
                [key(B), key(D), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tsjam",
        title: "Space Jam (Tiger)",
        model: Model::Sm510,
        program: rom("10_23", 0x6EAA_BFBD),
        screens: &[rom("tsjam.svg", 0x2918_7365)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [key(A), key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tinday",
        title: "Independence Day (Tiger)",
        model: Model::Sm510,
        program: rom("10_16", 0x77C2_C2F7),
        screens: &[rom("tinday.svg", 0x9705_6E62)],
        inputs: Inputs {
            rows: &[
                [key(UP), NC, key(A), NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(B), NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::Direct,
        ..DEFAULTS
    },
    Game {
        set: "tbatmana",
        title: "Batman: The Animated Series (Tiger)",
        model: Model::Sm511,
        program: rom("n81.program", 0xEFB3_F122),
        melody: Some(rom("n81.melody", 0x56BA_8FE5)),
        screens: &[rom("tbatmana.svg", 0x8C72_1273)],
        inputs: Inputs {
            rows: &[
                [NC, NC, key(UP), NC],
                [NC, NC, NC, NC],
                [NC, key(DOWN), NC, NC],
                [NC, key(A), NC, NC],
                [NC, NC, NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::WithS1,
        ..DEFAULTS
    },
    Game {
        set: "tmigmax",
        title: "Mighty Max (Tiger)",
        model: Model::Sm511,
        program: rom("nd1.program", 0x0950_A05E),
        melody: Some(rom("nd1.melody", 0x9F8E_719A)),
        screens: &[rom("tmigmax.svg", 0x4D83_D754)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, NC, NC, NC],
                [NC, key(A), NC, NC],
                [key(B), NC, NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::WithS1,
        ..DEFAULTS
    },
    Game {
        set: "tgargnf",
        title: "Gargoyles: Night Flight (Tiger)",
        model: Model::Sm511,
        program: rom("ne1.program", 0x187B_1F47),
        melody: Some(rom("ne1.melody", 0x840C_FED6)),
        screens: &[rom("tgargnf.svg", 0x7883_D3A7)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, NC, NC, NC],
                [NC, key(A), NC, NC],
                [key(B), NC, NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::WithS1,
        ..DEFAULTS
    },
    Game {
        set: "tsuperman",
        title: "Superman (Tiger)",
        model: Model::Sm511,
        program: rom("ne1.program", 0x187B_1F47),
        melody: Some(rom("ne1.melody", 0x840C_FED6)),
        screens: &[rom("tsuperman.svg", 0xD9A4_A681)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, key(RIGHT), key(LEFT), NC],
                [NC, NC, NC, NC],
                [NC, key(A), NC, NC],
                [key(B), NC, NC, NC],
                [key(GAME_B), NC, NC, NC],
                [NC, NC, NC, key(GAME_A)],
            ],
            last_row_fixed: true,
            ba: low(ALARM),
            b: low(TIME),
        },
        buzzer: Buzzer::WithS1,
        ..DEFAULTS
    },
    Game {
        set: "trsrescue",
        title: "Space Rescue",
        model: Model::Sm510,
        program: rom("0015_224b", 0xF58A_3832),
        screens: &[rom("trsrescue.svg", 0x4075_6FD3)],
        inputs: Inputs {
            rows: &[
                [key(RIGHT), NC, NC, key(LEFT)],
                [key(ALARM), key(GAME_B), key(GAME_A), key(TIME)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "trthuball",
        title: "Thunder Ball (Tronica)",
        model: Model::Sm510,
        program: rom("0015_236d", 0xF58A_3832),
        screens: &[rom("trthuball.svg", 0x3404_CC1D)],
        inputs: Inputs {
            rows: &[
                [key(RIGHT), NC, NC, key(LEFT)],
                [key(ALARM), key(GAME_B), key(GAME_A), key(TIME)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "trsgkeep",
        title: "Super Goal Keeper",
        model: Model::Sm5a,
        program: rom("0132_238a", 0xDB80_F1ED),
        screens: &[rom("trsgkeep.svg", 0x4108_349E)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [key(RIGHT_DOWN), key(RIGHT_UP), key(LEFT_DOWN), key(LEFT_UP)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "trspacmis",
        title: "Space Mission (Tronica)",
        model: Model::Sm5a,
        program: rom("0126_228b", 0x3D31_9537),
        screens: &[rom("trspacmis.svg", 0x45D7_B798)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, NC, NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: low(RIGHT),
            b: low(LEFT),
        },
        ..DEFAULTS
    },
    Game {
        set: "trspider",
        title: "Spider (Tronica)",
        model: Model::Sm5a,
        program: rom("0126_22yc", 0x3D31_9537),
        screens: &[rom("trspider.svg", 0xD3F0_0245)],
        inputs: Inputs {
            rows: &[
                [NC, NC, NC, NC],
                [NC, NC, NC, NC],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: low(RIGHT),
            b: low(LEFT),
        },
        ..DEFAULTS
    },
    Game {
        set: "trdivadv",
        title: "Diver's Adventure",
        model: Model::Sm510,
        program: rom("0029_235d", 0x8977_A1CF),
        screens: &[rom("trdivadv.svg", 0x7270_40F1)],
        inputs: Inputs {
            rows: &[
                [key(UP), key(DOWN), NC, key(LEFT)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
    Game {
        set: "trclchick",
        title: "Clever Chicken",
        model: Model::Sm510,
        program: rom("0029_238c", 0x8977_A1CF),
        screens: &[rom("trclchick.svg", 0xC8E6_7D54)],
        inputs: Inputs {
            rows: &[
                [key(RIGHT), key(LEFT), NC, key(DOWN)],
                [key(TIME), key(GAME_B), key(GAME_A), key(ALARM)],
            ],
            last_row_fixed: false,
            ba: HIGH,
            b: HIGH,
        },
        ..DEFAULTS
    },
];

/// Look up a game by its MAME set name.
pub fn by_set(set: &str) -> Option<&'static Game> {
    GAMES.iter().find(|game| game.set == set)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn table_is_consistent() {
        let sets: HashSet<_> = GAMES.iter().map(|g| g.set).collect();
        assert_eq!(sets.len(), GAMES.len());
        for game in GAMES {
            let panels = if game.layout == Layout::Single { 1 } else { 2 };
            assert_eq!(game.screens.len(), panels, "{}", game.set);
            assert_eq!(game.melody.is_some(), game.model.has_melody_rom());
            let lines = if game.model.is_sm500_type() { 3 } else { 8 };
            assert!(
                (1..=lines).contains(&game.inputs.rows.len()),
                "{}",
                game.set
            );
        }
    }
}

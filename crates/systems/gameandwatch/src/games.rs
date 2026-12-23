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

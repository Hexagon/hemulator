//! Where everything is in memory, and the tables of the library
//!
//! The ROM begins with the library, which is the same in every game, and the game follows
//! at [`GAME`]. The library sees all numbers here by their names.

use super::builtins::NONE;
use crate::video::{default_palette, FONT};

/// Where functions of the library are found, six bytes for each in the order of
/// [`super::builtins::BUILTINS`]
pub const TABLE: u32 = 0x200;
const FONT_AT: u32 = 0x400;
const SINES: u32 = 0x700;
const PALETTE: u32 = 0xB10;
const WAVES: u32 = 0xD10;
const SOUNDS: u32 = 0xDD0;
const LEVELS: u32 = 0xE54;
const NOTES: u32 = 0xE66;
const STEPS: u32 = 0xE80;
pub const LIBRARY: u32 = 0xF00;
pub const GAME: u32 = 0x1_0000;

pub const HEAP: u32 = 0xF8_0000;
const HEAP_END: u32 = 0xFE_F400;
/// Two lists of strips of the drawing layer, one that is shown and one for the next
/// picture. A strip has three words: the line that asks for it as the video chip counts
/// (0 behind the last one), and how far the picture is moved.
pub const STRIPS_1: u32 = 0xFE_F400;
const STRIPS_2: u32 = 0xFE_FA00;
pub const STRIP: i16 = 6;
/// The drawing layer, 32 bytes for each cell
pub const TILES: u32 = 0xFF_0000;
const MAP: u32 = 0xFF_7000;
/// A byte for each cell of the drawing layer: its palette, and bit 7 if there is something
pub const CELLS: u32 = 0xFF_9000;
const SHOWN: u32 = 0xFF_9400;
pub const SPRITES_A: u32 = 0xFF_9600;
pub const SPRITES_B: u32 = 0xFF_9800;
const MARKS: u32 = 0xFF_9A00;
pub const SPRITES: u32 = 0xFF_9E00;
const MY_COLORS: u32 = 0xFF_A200;
const VOICES: u32 = 0xFF_A400;
/// The picture is ready for the next interrupt
pub const READY: u32 = 0xFF_A580;
/// Fields since the last picture
pub const LATE: u32 = 0xFF_A582;
pub const FIELDS: u32 = 0xFF_A584;
pub const SCROLL_A: u32 = 0xFF_A588;
pub const OLD_A: u32 = 0xFF_A58C;
pub const SCROLL_B: u32 = 0xFF_A590;
pub const OLD_B: u32 = 0xFF_A594;
/// The video chip with the drawing layer, and the other one, which has the map
pub const DRAW_CHIP: u32 = 0xFF_A598;
pub const MAP_CHIP: u32 = 0xFF_A59C;
/// The strips that are shown, those for the next picture, and the one that comes next
pub const STRIPS: u32 = 0xFF_A5A0;
pub const NEW_STRIPS: u32 = 0xFF_A5A4;
pub const NEXT_STRIP: u32 = 0xFF_A5A8;
/// The register of the chip with the drawing layer that the program has chosen. An
/// interrupt between two strips has to choose it again.
pub const CHOSEN: u32 = 0xFF_A5AC;
/// Behind the last strip for the next picture
pub const STRIPS_END: u32 = 0xFF_A5B0;
/// Wrapping event counters and optional native RTS callbacks for the cartridge and GSU IRQs.
pub const IRQ_COUNTS: u32 = 0xFF_A5B4;
pub const IRQ_NATIVE: u32 = 0xFF_A5B8;
/// The layers whose pictures are on the chip: eight times an address and the place there
const LAYERS: u32 = 0xFF_A5C0;
pub const LIBRARY_GLOBALS: u32 = 0xFF_A600;
/// Four bytes for each cell of the drawing layer: the letter that was drawn there last, its
/// color, and the color behind it with 256 added. 0 after any other drawing.
pub const LETTERS: u32 = 0xFF_A800;
pub const GAME_GLOBALS: u32 = 0xFF_B600;
pub const GLOBALS_END: u32 = 0xFF_E000;

/// Video memory of both chips: the sprite table, behind the pictures
pub const SPRITE_TABLE: i32 = 0x7F00;
/// Tiles of the drawing layer
pub const FIRST_TILE: i32 = 0x50;
pub const FIRST_WORD: i32 = FIRST_TILE * 16;
/// The empty tile behind those of the drawing layer
const EMPTY_TILE: i32 = FIRST_TILE + 896;
/// First tile of the map, for picture 0
const MAP_TILE: i32 = 0x90;
/// Pictures that fit in the video memory of a chip twice, as sprites and tiles
pub const MOST_PICTURES: usize = 219;

pub const FAULT_OTHER: i32 = 0;
pub const FAULT_NIL: i32 = 1;
pub const FAULT_ZERO: i32 = 2;
pub const FAULT_LOOP: i32 = 3;
pub const FAULT_STACK: i32 = 4;
pub const FAULT_LIST: i32 = 5;

/// All numbers for the library, in one line of its language
pub fn names() -> String {
    let addresses = [
        ("GAME", GAME),
        ("FONT", FONT_AT),
        ("SINES", SINES),
        ("PALETTE", PALETTE),
        ("WAVES", WAVES),
        ("SOUNDS", SOUNDS),
        ("LEVELS", LEVELS),
        ("NOTES", NOTES),
        ("STEPS", STEPS),
        ("HEAP_END", HEAP_END),
        ("TILES", TILES),
        ("MAP", MAP),
        ("CELLS", CELLS),
        ("LETTERS", LETTERS),
        ("SHOWN", SHOWN),
        ("SPRITES_A", SPRITES_A),
        ("SPRITES_B", SPRITES_B),
        ("MARKS", MARKS),
        ("SPRITES", SPRITES),
        ("MY_COLORS", MY_COLORS),
        ("VOICES", VOICES),
        ("READY", READY),
        ("FIELDS", FIELDS),
        ("SCROLL_B", SCROLL_B),
        ("NONE", NONE as u32),
        ("DRAW_CHIP", DRAW_CHIP),
        ("MAP_CHIP", MAP_CHIP),
        ("CHOSEN", CHOSEN),
        ("LAYERS", LAYERS),
        ("STRIPS_1", STRIPS_1),
        ("STRIPS_2", STRIPS_2),
        ("STRIPS", STRIPS),
        ("STRIPS_END", STRIPS_END),
        ("IRQ_COUNTS", IRQ_COUNTS),
        ("IRQ_NATIVE", IRQ_NATIVE),
        ("NEW_STRIPS", NEW_STRIPS),
        ("SPRITE_TABLE", SPRITE_TABLE as u32),
        ("EMPTY_TILE", EMPTY_TILE as u32),
        ("FIRST_TILE", FIRST_TILE as u32),
        ("MAP_TILE", MAP_TILE as u32),
        ("MOST_PICTURES", MOST_PICTURES as u32),
        ("FAULT_NIL", FAULT_NIL as u32),
        ("FAULT_ZERO", FAULT_ZERO as u32),
        ("FAULT_LOOP", FAULT_LOOP as u32),
        ("FAULT_STACK", FAULT_STACK as u32),
        ("FAULT_LIST", FAULT_LIST as u32),
    ];
    let line = addresses.map(|(name, val)| format!("local {name} = 0x{val:X} "));
    line.concat()
}

/// A color as the HuC6260 wants it: three bits each of green, red and blue
pub fn color(rgb: u32) -> u16 {
    let part = |shift: u32| (((rgb >> shift & 0xFF) * 7 + 128) >> 8) as u16;
    part(8) << 6 | part(16) << 3 | part(0)
}

/// Wave, first and last frequency, frames, volume (of 65535) and whether it fades, in the
/// order of [`super::builtins::SOUNDS`]
const EFFECTS: [[u16; 6]; 11] = [
    [0, 260, 720, 10, 0x6000, 1],
    [0, 990, 1980, 8, 0x5000, 1],
    [3, 1100, 180, 8, 0x5000, 1],
    [1, 1800, 300, 12, 0x5000, 1],
    [5, 900, 60, 33, 0xC000, 1],
    [5, 2500, 600, 7, 0x9000, 1],
    [0, 660, 660, 3, 0x5000, 0],
    [2, 520, 1040, 6, 0xA000, 1],
    [2, 300, 1400, 27, 0xA000, 0],
    [0, 620, 70, 42, 0x7000, 1],
    [4, 440, 520, 4, 0xC000, 1],
];

/// The built-in waves without noise, 32 steps from 0 to 31
fn wave(n: usize, step: usize) -> u8 {
    match n {
        0 => (step < 16) as u8 * 31,
        1 => (step < 8) as u8 * 31,
        2 => (if step < 16 { step * 2 } else { 63 - step * 2 }) as u8,
        3 => step as u8,
        4 => {
            let angle = (step as f64 + 0.5) / 32.0 * std::f64::consts::TAU;
            (15.5 + angle.sin() * 15.5).round() as u8
        }
        _ => 16,
    }
}

/// Everything from [`FONT_AT`] to the code
pub fn tables() -> Vec<u8> {
    let mut data = Vec::new();
    // The letters are five dots wide, and get to the middle of their cell.
    let rows = FONT.iter().flat_map(|letter| letter.to_be_bytes());
    data.extend(rows.map(|row| row << 2));
    let mut at = |address: u32, bytes: Vec<u8>| {
        let start = (address - FONT_AT) as usize;
        assert!(data.len() <= start, "the tables overlap");
        data.resize(start, 0);
        data.extend(bytes);
    };
    let sines = (0..=256).flat_map(|step| {
        let angle = step as f64 / 256.0 * std::f64::consts::TAU;
        ((angle.sin() * 65536.0).round() as i32).to_be_bytes()
    });
    at(SINES, sines.collect());
    let colors = default_palette();
    let colors = colors.iter().flat_map(|&rgb| color(rgb).to_be_bytes());
    at(PALETTE, colors.collect());
    let steps = (0..6).flat_map(|n| (0..32).map(move |step| wave(n, step)));
    at(WAVES, steps.collect());
    let effects = EFFECTS.iter().flatten();
    at(SOUNDS, effects.flat_map(|val| val.to_be_bytes()).collect());
    let levels = (0..=16).map(|volume| {
        // Steps of 1.5 dB below the loudest one, 31
        let decibels = 20.0 * (volume as f64 / 16.0).log10();
        (31.0 + decibels / 1.5).round().max(0.0) as u8
    });
    at(LEVELS, levels.collect());
    let notes = (0..12).flat_map(|step| {
        let c1 = 440.0 * 2f64.powf(-45.0 / 12.0);
        let hertz = c1 * 2f64.powf(step as f64 / 12.0);
        ((hertz * 256.0).round() as u16).to_be_bytes()
    });
    at(NOTES, notes.collect());
    at(STEPS, vec![9, 11, 0, 2, 4, 5, 7]);
    at(LIBRARY, Vec::new());
    data
}

pub const TABLES: u32 = FONT_AT;

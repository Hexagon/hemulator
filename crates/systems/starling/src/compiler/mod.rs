//! Compiles games in the language of the Starling-16, a part of Lua, to ROMs
//!
//! The text of a game goes through [`cart`], [`lexer`], [`parser`] and [`types`] to
//! [`codegen`]. The library of the console is compiled the same way, from
//! `library/*.s16`, once in a run of the program; what it needs in assembly is in
//! [`start`].

pub mod asm;
pub mod ast;
pub mod builtins;
pub mod cart;
mod codegen;
pub mod kit;
pub mod layout;

mod lexer;
mod parser;
mod start;
mod types;

use asm::{Asm, Label};
use ast::{Expr, ExprKind};
use builtins::{Kind, BUILTINS, BUTTONS, SOUNDS, WAVES};
use cart::Cartridge;
use codegen::{Codegen, Input, Symbols};
use layout::{GAME, GAME_GLOBALS, LIBRARY_GLOBALS};
use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;

/// Room that has to be left on the stack for the library and an interrupt
const STACK_LIMIT: u32 = layout::GLOBALS_END + 0x400;
/// The first bytes of a ROM file after its vectors
pub const MAGIC: &[u8; 8] = b"STARLING";
pub const MAGIC_AT: usize = 0x100;
/// Bytes of the head of a game, see `library/system.s16`
const HEAD: u32 = 60;
const TITLE_AT: usize = 0x110;
const TITLE_SIZE: usize = 32;

/// A mistake in a game, on a line of it
#[derive(Debug, Clone, PartialEq)]
pub struct CompileError {
    pub line: u32,
    pub message: String,
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for CompileError {}

/// What a program can use by name besides its own variables
#[derive(Default)]
pub struct Names {
    waves: Vec<String>,
    maps: Vec<String>,
    images: Vec<String>,
    layers: Vec<String>,
    tunes: Vec<String>,
    tune_labels: Vec<Label>,
    map_labels: Vec<Label>,
    image_labels: Vec<Label>,
    layer_labels: Vec<Label>,
    /// Functions of the library in assembly
    assembly: Vec<&'static str>,
}

impl Names {
    /// The number that a name in quotes stands for
    fn number(&self, kind: Kind, arg: &Expr) -> Result<i32, CompileError> {
        let own: Vec<(&str, i32)> = match kind {
            Kind::Button => BUTTONS.to_vec(),
            Kind::Sound => SOUNDS.into_iter().zip(0..).collect(),
            Kind::Wave => {
                let own = self.waves.iter().map(String::as_str);
                WAVES.into_iter().chain(own).zip(0..).collect()
            }
            Kind::Image => self.images.iter().map(String::as_str).zip(0..).collect(),
            Kind::Layer => self.layers.iter().map(String::as_str).zip(0..).collect(),
            _ => self.maps.iter().map(String::as_str).zip(0..).collect(),
        };
        if let ExprKind::Str(text) = &arg.kind {
            if let Some((_, number)) = own.iter().find(|(name, _)| **name == **text) {
                return Ok(*number);
            }
        }
        let all: Vec<&str> = own.iter().map(|(name, _)| *name).collect();
        let what = match kind {
            Kind::Button => "a button",
            Kind::Sound => "a sound",
            Kind::Wave => "a wave",
            Kind::Image => "an image",
            Kind::Layer => "a layer",
            _ => "a map",
        };
        Err(CompileError {
            line: arg.line,
            message: format!("this has to be {what} in quotes: {}", all.join(", ")),
        })
    }
}

/// The compiled library
struct Library {
    /// The ROM up to the game
    rom: Vec<u8>,
    symbols: HashMap<String, u32>,
}

const SOURCES: [(&str, &str); 5] = [
    ("system", include_str!("../library/system.s16")),
    ("memory", include_str!("../library/memory.s16")),
    ("math", include_str!("../library/math.s16")),
    ("video", include_str!("../library/video.s16")),
    ("sound", include_str!("../library/sound.s16")),
];

fn library() -> &'static Library {
    static LIBRARY: OnceLock<Library> = OnceLock::new();
    LIBRARY.get_or_init(|| match compile_library() {
        Ok(library) => library,
        Err(error) => panic!("the library: {}", place_in_library(&error)),
    })
}

/// Tell the file and the line in it.
fn place_in_library(error: &CompileError) -> String {
    let mut line = error.line as usize;
    for (name, source) in SOURCES {
        let count = source.lines().count();
        if line <= count {
            return format!("{name}.s16, line {line}: {}", error.message);
        }
        line -= count;
    }
    error.to_string()
}

fn compile_library() -> Result<Library, CompileError> {
    let mut source = layout::names();
    for (_, part) in SOURCES {
        source += part;
    }
    let program = parser::parse(lexer::lex(&source)?)?;
    let names = Names {
        assembly: start::ASSEMBLY.to_vec(),
        ..Names::default()
    };
    let types = types::Types::check(&program, &names, true)?;
    let mut asm = Asm::new(layout::LIBRARY);
    let mut symbols = Symbols::new();
    // The assembly calls functions that come later.
    start::write(&mut asm, &mut symbols);
    let input = Input {
        program: &program,
        types: &types,
        names: &names,
        symbols: &symbols,
        globals: LIBRARY_GLOBALS,
        is_library: true,
    };
    let mut codegen = Codegen::new(&mut asm, input);
    codegen.compile()?;
    let mut addresses = HashMap::new();
    let functions = std::mem::take(&mut codegen.functions);
    for (n, (function, label)) in program.functions.iter().zip(functions).enumerate() {
        // The code outside of the functions gives the variables their values.
        let name = if n == 0 {
            "__set_variables"
        } else {
            &function.name
        };
        if let Some(address) = asm.address(label) {
            addresses.insert(name.to_string(), address);
        }
    }
    let globals = LIBRARY_GLOBALS + program.globals.len() as u32 * 4;
    assert!(globals <= GAME_GLOBALS, "too many variables in the library");
    for (name, label) in &symbols {
        match asm.address(*label) {
            Some(address) => {
                addresses.insert(name.clone(), address);
            }
            None => {
                let address = addresses.get(name);
                let address = address.unwrap_or_else(|| panic!("there is no `{name}`"));
                asm.bind_to(*label, *address);
            }
        }
    }
    asm.finish().expect("the library is small");
    assert!(asm.here() <= GAME, "the library is too big");

    let mut rom = vectors(&addresses);
    rom.resize(MAGIC_AT, 0);
    rom.extend(MAGIC);
    rom.extend(b"DRM1");
    rom.extend(crate::bus::CAPABILITIES.to_be_bytes());
    rom.extend([0, 0]);
    rom.resize(layout::TABLE as usize, 0);
    for builtin in BUILTINS {
        // JMP to the function
        rom.extend(0x4EF9u16.to_be_bytes());
        rom.extend(addresses[builtin.name].to_be_bytes());
    }
    assert!(rom.len() <= layout::TABLES as usize);
    rom.resize(layout::TABLES as usize, 0);
    rom.extend(layout::tables());
    // Variables of the library get their values in the code outside of its functions.
    rom.extend(&asm.code);
    rom.resize(GAME as usize, 0);
    Ok(Library {
        rom,
        symbols: addresses,
    })
}

fn vectors(symbols: &HashMap<String, u32>) -> Vec<u8> {
    let mut vectors = vec![0; 64];
    let other = symbols["__illegal"];
    vectors[2..].fill(other);
    // The stack begins at the end of the RAM, whose address needs 25 bits.
    vectors[0] = 0x100_0000;
    vectors[1] = symbols["__start"];
    vectors[2] = symbols["__bus_error"];
    vectors[3] = symbols["__address_error"];
    vectors[5] = symbols["__zero_exception"];
    vectors[26] = symbols["__expansion_irq"];
    vectors[27] = symbols["__gsu_irq"];
    vectors[28] = symbols["__video2"];
    vectors[30] = symbols["__vblank"];
    vectors.into_iter().flat_map(u32::to_be_bytes).collect()
}

/// Make a ROM of the text of a game.
pub fn compile(text: &str) -> Result<Vec<u8>, CompileError> {
    let cartridge = cart::parse(text)?;
    let program = parser::parse(lexer::lex(&cartridge.code)?)?;
    let globals_end = GAME_GLOBALS + program.globals.len() as u32 * 4;
    if globals_end > layout::GLOBALS_END {
        return Err(CompileError {
            line: 1,
            message: "there are too many variables".into(),
        });
    }
    let library = library();
    let mut asm = Asm::new(GAME);
    let mut symbols = Symbols::new();
    for (name, address) in &library.symbols {
        let label = asm.label();
        asm.bind_to(label, *address);
        symbols.insert(name.clone(), label);
    }
    let own_names = |all: Vec<&String>| all.into_iter().cloned().collect::<Vec<_>>();
    let names = Names {
        waves: own_names(cartridge.waves.iter().map(|(name, _)| name).collect()),
        maps: own_names(cartridge.maps.iter().map(|map| &map.name).collect()),
        layers: own_names(cartridge.layers.iter().map(|layer| &layer.name).collect()),
        images: own_names(cartridge.images.iter().map(|image| &image.name).collect()),
        tunes: own_names(cartridge.tunes.iter().map(|(name, _)| name).collect()),
        tune_labels: cartridge.tunes.iter().map(|_| asm.label()).collect(),
        map_labels: cartridge.maps.iter().map(|_| asm.label()).collect(),
        image_labels: cartridge.images.iter().map(|_| asm.label()).collect(),
        layer_labels: cartridge.layers.iter().map(|_| asm.label()).collect(),
        assembly: Vec::new(),
    };
    let types = types::Types::check(&program, &names, false)?;

    // The head, see `library/system.s16`
    asm.bytes(b"GAME");
    let mut head = [None; 14];
    for slot in &mut head {
        let label = asm.label();
        asm.long_label(label);
        *slot = Some(label);
    }
    let head = head.map(|label| label.expect("all were set"));
    let [init, update, draw, pictures, colors, map, lines, main, heap, roots, waves, end, irq2, irq3] =
        head;

    let input = Input {
        program: &program,
        types: &types,
        names: &names,
        symbols: &symbols,
        globals: GAME_GLOBALS,
        is_library: false,
    };
    let mut codegen = Codegen::new(&mut asm, input);
    codegen.compile()?;
    let functions = std::mem::take(&mut codegen.functions);
    let line_table = std::mem::take(&mut codegen.lines);
    let pointers = codegen.pointers();
    let find = |name: &str| {
        let all = program.functions.iter();
        let n = all.skip(1).position(|function| &*function.name == name);
        n.map(|n| functions[n + 1])
    };
    for (label, name) in [
        (init, "init"),
        (update, "update"),
        (draw, "draw"),
        (irq2, "irq2"),
        (irq3, "irq3"),
    ] {
        let address = find(name).and_then(|function| asm.address(function));
        asm.bind_to(label, address.unwrap_or(0));
    }
    let main_address = asm.address(functions[0]).unwrap_or(0);
    asm.bind_to(main, main_address);
    asm.bind(end);
    asm.bind_to(heap, layout::HEAP);
    write_assets(&mut asm, &cartridge, &names, [pictures, colors, map, waves]);
    asm.align();
    asm.bind(lines);
    for (address, line) in line_table {
        asm.long(address);
        asm.long(line);
    }
    asm.long(0);
    asm.bind(roots);
    pointers.into_iter().for_each(|pointer| asm.long(pointer));
    asm.long(0);
    let too_big = CompileError {
        line: 1,
        message: "the game is too big".into(),
    };
    asm.finish().ok_or(too_big.clone())?;
    if asm.code.len() > crate::bus::ROM_SIZE - GAME as usize {
        return Err(too_big);
    }
    let mut rom = library.rom.clone();
    set_title(&mut rom, &cartridge.title);
    rom.extend(&asm.code);
    Ok(rom)
}

fn write_assets(asm: &mut Asm, cartridge: &Cartridge, names: &Names, labels: [Label; 4]) {
    let [pictures, colors, first_map, waves] = labels;
    asm.align();
    asm.bind(pictures);
    asm.word(cartridge.pictures.len() as u16 - 1);
    for picture in &cartridge.pictures[1..] {
        cart::sprite_words(picture).for_each(|word| asm.word(word));
        cart::tile_words(picture).for_each(|word| asm.word(word));
    }
    asm.bytes(&cartridge.picture_rows);
    asm.align();
    asm.bind(colors);
    for (number, rgb) in &cartridge.colors {
        asm.word(*number as u16);
        asm.word(layout::color(*rgb));
    }
    asm.word(0xFFFF);
    for (map, label) in cartridge.maps.iter().zip(&names.map_labels) {
        asm.align();
        asm.bind(*label);
        asm.word(map.width as u16);
        asm.word(map.rows.len() as u16);
        for row in &map.rows {
            asm.bytes(row);
            asm.bytes(&vec![0; map.width - row.len()]);
        }
    }
    for (layer, label) in cartridge.layers.iter().zip(&names.layer_labels) {
        asm.align();
        asm.bind(*label);
        let words = cart::layer_words(layer);
        words.into_iter().for_each(|word| asm.word(word));
    }
    for (image, label) in cartridge.images.iter().zip(&names.image_labels) {
        asm.align();
        asm.bind(*label);
        let words = cart::image_words(image);
        words.into_iter().for_each(|word| asm.word(word));
    }
    let address = names
        .map_labels
        .first()
        .and_then(|label| asm.address(*label));
    asm.bind_to(first_map, address.unwrap_or(0));
    for ((_, notes), label) in cartridge.tunes.iter().zip(&names.tune_labels) {
        asm.align();
        asm.bind(*label);
        asm.bytes(notes.as_bytes());
        asm.bytes(&[0]);
    }
    asm.align();
    asm.bind(waves);
    for (_, steps) in &cartridge.waves {
        asm.bytes(steps);
    }
}

fn set_title(rom: &mut [u8], title: &str) {
    let title = title.bytes().filter(|byte| (32..127).contains(byte));
    let place = &mut rom[TITLE_AT..TITLE_AT + TITLE_SIZE];
    place
        .iter_mut()
        .zip(title)
        .for_each(|(to, byte)| *to = byte);
}

/// A ROM that shows a mistake on the screen
pub fn error_rom(error: &CompileError) -> Vec<u8> {
    let mut rom = library().rom.clone();
    rom.extend(b"OOPS");
    rom.extend((GAME + HEAD).to_be_bytes());
    rom.extend(error.line.to_be_bytes());
    // Nothing else is in the head.
    rom.resize((GAME + HEAD) as usize, 0);
    let text = error.message.bytes();
    rom.extend(text.map(|byte| if byte == b'`' { b'\'' } else { byte }));
    rom.resize(rom.len() + 64, 0);
    rom
}

/// Whether a file is a ROM, and not the text of a game
pub fn is_rom(data: &[u8]) -> bool {
    data.get(MAGIC_AT..MAGIC_AT + MAGIC.len()) == Some(MAGIC)
}

/// The title in a ROM
pub fn title(rom: &[u8]) -> String {
    let title = rom.get(TITLE_AT..TITLE_AT + TITLE_SIZE).unwrap_or(&[]);
    let title = title.iter().take_while(|byte| **byte != 0);
    title.map(|byte| *byte as char).collect()
}

/// Where a function of the library is
#[cfg(test)]
pub fn address_of(function: &str) -> u32 {
    library().symbols[function]
}

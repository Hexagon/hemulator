//! Everything for a game in C: the header, the addresses of the library, and the art
//!
//! A game in C calls the same library as one in Lua, through the table at
//! [`layout::TABLE`]. `start.s` has the head that [`super::compile`] makes for Lua.

use super::builtins::{Builtin, Gives, Kind, BUILTINS, BUTTONS, SOUNDS, WAVES};
use super::{cart, layout, library, CompileError};
use std::fmt::Write;

/// The files of a new project, with their names
pub fn files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("library.bin", library().rom.clone()),
        ("library.ld", addresses().into_bytes()),
        ("starling.h", header().into_bytes()),
        ("start.s", include_bytes!("../kit/start.s").to_vec()),
        ("game.ld", include_bytes!("../kit/game.ld").to_vec()),
        ("Makefile", include_bytes!("../kit/Makefile").to_vec()),
        ("main.c", include_bytes!("../kit/main.c").to_vec()),
        ("art.s16", include_bytes!("../kit/art.s16").to_vec()),
    ]
}

/// Where the functions are, for the linker
fn addresses() -> String {
    let lines = BUILTINS.iter().zip(0..).map(|(builtin, n)| {
        let address = layout::TABLE + n * 6;
        format!("{} = 0x{address:X};\n", builtin.name)
    });
    let mut text: String = lines.collect();
    for (name, function) in ARITHMETIC {
        let _ = writeln!(text, "{name} = 0x{:X};", library().symbols[function]);
    }
    text
}

/// What a game in C needs besides, and which functions of the library do it
const ARITHMETIC: [(&str, &str); 5] = [
    ("fixed_mul", "__mulf_c"),
    ("fixed_div", "__divf_c"),
    ("library_mul", "__mul"),
    ("library_udiv", "__udiv32"),
    ("library_div", "__div"),
];

fn header() -> String {
    let mut text = String::from(include_str!("../kit/head.h"));
    let mut group = |title: &str, names: Vec<(String, i32)>| {
        let _ = writeln!(text, "/* {title} */\nenum {{");
        for (name, val) in names {
            let _ = writeln!(text, "    {} = {val},", name.to_uppercase());
        }
        text += "};\n\n";
    };
    let buttons = BUTTONS.iter().map(|(name, bit)| {
        // One letter is too short for a name in C.
        let is_letter = name.len() == 1;
        let name = if is_letter {
            format!("button_{name}")
        } else {
            name.to_string()
        };
        (name, *bit)
    });
    group("Buttons", buttons.collect());
    let numbered =
        |names: &[&str]| -> Vec<_> { names.iter().map(|name| name.to_string()).zip(0..).collect() };
    // `select` is a button as well.
    let sounds = numbered(&SOUNDS).into_iter();
    let sounds = sounds.map(|(name, n)| (format!("sound_{name}"), n));
    group("Sounds", sounds.collect());
    group("Waves. Those of @wave follow.", numbered(&WAVES));
    text += "/* The library, as in the Lua guide. All values have to be given. */\n";
    BUILTINS
        .iter()
        .for_each(|builtin| text += &prototype(builtin));
    text += "\n#endif\n";
    text
}

fn prototype(builtin: &Builtin) -> String {
    if builtin.name == "irq_native" {
        return "int irq_native(int level, void (*handler)(void));\n".into();
    }
    let gives = match builtin.gives {
        Gives::Nothing => "void ",
        Gives::Int | Gives::Bool => "int ",
        Gives::Fixed => "fixed ",
        Gives::Str => "const char *",
    };
    let params = builtin.params.iter().map(|param| {
        let kind = match param.kind {
            Kind::Fixed => "fixed ",
            Kind::Str => "const char *",
            Kind::Map => "const struct map *",
            Kind::Image => "const struct image *",
            Kind::Layer => "const struct layer *",
            _ => "int ",
        };
        format!("{kind}{}", param.name)
    });
    let params: Vec<_> = params.collect();
    let params = if params.is_empty() {
        "void".into()
    } else {
        params.join(", ")
    };
    format!("{gives}{}({params});\n", builtin.name)
}

/// The pictures, colors, maps, tunes and waves of a file as assembly for GNU as
pub fn art(text: &str) -> Result<String, CompileError> {
    let cartridge = cart::parse(text)?;
    if let Some(n) = cartridge.code.lines().position(|line| {
        let line = line.trim();
        !line.is_empty() && !line.starts_with("--")
    }) {
        return Err(CompileError {
            line: n as u32 + 1,
            message: "a file with art for C has no program in it".into(),
        });
    }
    let mut out = String::from("    .section .rodata\n    .align 2\n");
    let words = |words: Vec<u16>| -> String {
        let rows = words.chunks(8).map(|row| {
            let row: Vec<_> = row.iter().map(|word| format!("0x{word:04X}")).collect();
            format!("    .word {}\n", row.join(", "))
        });
        rows.collect()
    };
    let label = |name: &str| format!("    .global {name}\n{name}:\n");
    out += &label("art_pictures");
    out += &words(vec![cartridge.pictures.len() as u16 - 1]);
    for picture in &cartridge.pictures[1..] {
        out += &words(cart::sprite_words(picture).collect());
        out += &words(cart::tile_words(picture).collect());
    }
    let rows: Vec<_> = cartridge.picture_rows.iter().map(u8::to_string).collect();
    let _ = writeln!(out, "    .byte {}", rows.join(", "));
    out += "    .align 2\n";
    out += &label("art_colors");
    for (number, rgb) in &cartridge.colors {
        out += &words(vec![*number as u16, layout::color(*rgb)]);
    }
    out += &words(vec![0xFFFF]);
    for map in &cartridge.maps {
        out += "    .align 2\n";
        out += &label(&map.name);
        out += &words(vec![map.width as u16, map.rows.len() as u16]);
        for row in &map.rows {
            let mut row = row.clone();
            row.resize(map.width, 0);
            let row: Vec<_> = row.iter().map(u8::to_string).collect();
            let _ = writeln!(out, "    .byte {}", row.join(", "));
        }
    }
    for layer in &cartridge.layers {
        out += "    .align 2\n";
        out += &label(&layer.name);
        out += &words(cart::layer_words(layer));
    }
    for image in &cartridge.images {
        out += "    .align 2\n";
        out += &label(&image.name);
        out += &words(cart::image_words(image));
    }
    for (name, notes) in &cartridge.tunes {
        out += &label(name);
        let _ = writeln!(out, "    .asciz {notes:?}");
    }
    out += "    .align 2\n";
    out += &label("art_waves");
    for (_, steps) in &cartridge.waves {
        let steps: Vec<_> = steps.iter().map(u8::to_string).collect();
        let _ = writeln!(out, "    .byte {}", steps.join(", "));
    }
    // The first map is there from the start.
    out += "    .global art_map\n";
    let first = cartridge.maps.first().map_or("0", |map| &map.name);
    let _ = writeln!(out, "    .set art_map, {first}");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_has_the_whole_library() {
        let header = header();
        assert!(header.contains("\nvoid cls(int color);\n"), "{header}");
        assert!(header.contains("\nfixed rnd(fixed limit);\n"));
        assert!(header.contains("    SOUND_COIN = 1,\n"));
        assert_eq!(
            addresses().lines().count(),
            BUILTINS.len() + ARITHMETIC.len()
        );
        // Every name has one meaning.
        let words = |line: &str| line.trim().split(" = ").next().map(String::from);
        let names = header.lines().filter(|line| line.starts_with("    "));
        let names: Vec<_> = names.filter_map(words).collect();
        let different: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(names.len(), different.len(), "{names:?}");
        // The table really has a jump at each address.
        let rom = &library().rom;
        for n in 0..BUILTINS.len() {
            let at = layout::TABLE as usize + n * 6;
            assert_eq!(rom[at..at + 2], [0x4E, 0xF9]);
        }
    }

    #[test]
    fn art_becomes_assembly() {
        let art = art(include_str!("../kit/art.s16")).unwrap();
        assert!(art.contains("tune:\n    .asciz \"C4 E4"), "{art}");
        assert!(art.contains("    .set art_map, 0\n"));
        assert!(super::art("x = 1").is_err());
    }
}

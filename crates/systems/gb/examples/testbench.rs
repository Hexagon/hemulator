//! Run test ROMs that tell their result and count those that pass.
//!
//! `testbench [--model dmg|cgb] [--pictures DIR] ROM_OR_DIRECTORY...`
//!
//! Known ways to tell the result:
//! - Mooneye: the instruction `LD B,B` with the first numbers of the Fibonacci
//!   sequence in B, C, D, E, H and L
//! - blargg: a signature and a status at $A000, or a text over the serial port or
//!   on the screen, where the tiles have the numbers of the letters

use emu_core::debug::Debugger;
use emu_core::System;
use emu_gb::{GbSystem, Model};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_FRAMES: usize = 60 * 60;
const LD_B_B: u8 = 0x40;

fn find_roms(path: &Path, roms: &mut Vec<PathBuf>) {
    if path.is_dir() {
        let mut entries: Vec<PathBuf> = fs::read_dir(path)
            .expect("directory")
            .map(|entry| entry.expect("entry").path())
            .collect();
        entries.sort();
        entries.iter().for_each(|entry| find_roms(entry, roms));
    } else if path.extension().is_some_and(|e| e == "gb" || e == "gbc") {
        roms.push(path.to_path_buf());
    }
}

/// Some if the test has ended
fn result(system: &mut GbSystem, text: &mut String) -> Option<bool> {
    let info = system.debug_info();
    let opcode = system.read_memory(info.pc as u32, 1)?[0];
    if opcode == LD_B_B && system.check_breakpoint().is_some() {
        return Some((info.bc, info.de, info.hl) == (0x0305, 0x080D, 0x1522));
    }
    text.push_str(&String::from_utf8_lossy(&system.take_serial_output()));
    let screen = system.read_memory(0x9800, 0x400)?;
    let screen = String::from_utf8_lossy(&screen);
    if text.contains("Passed") || screen.contains("Passed") {
        return Some(true);
    }
    if text.contains("Failed") || screen.contains("Failed") {
        return Some(false);
    }
    let memory = system.read_memory(0xA000, 256)?;
    if memory[1..4] == [0xDE, 0xB0, 0x61] && memory[0] != 0x80 {
        let end = memory.iter().skip(4).position(|&byte| byte == 0)?;
        *text = String::from_utf8_lossy(&memory[4..4 + end]).into_owned();
        return Some(memory[0] == 0);
    }
    None
}

fn run(rom: &Path, model: Option<Model>, pictures: Option<&str>) -> (Option<bool>, String) {
    let data = fs::read(rom).expect("ROM file");
    let mut system = GbSystem::new();
    system.set_model(model);
    system.mount("Cartridge", &data).expect("cartridge");
    // Stop at everything that may be LD B,B.
    for (address, _) in data[..0x8000]
        .iter()
        .enumerate()
        .filter(|(_, &b)| b == LD_B_B)
    {
        system.add_breakpoint(address as u32);
    }
    let mut text = String::new();
    let mut outcome = None;
    let mut frame = None;
    let mut frames = 0;
    while frames < MAX_FRAMES && outcome.is_none() {
        let before = system.get_total_cycles();
        frame = system.step_frame().ok();
        outcome = result(&mut system, &mut text);
        if outcome.is_none() && system.check_breakpoint().is_some() {
            // It was not the end of a test. Go on after the breakpoint.
            let pc = system.debug_info().pc as u32;
            system.remove_breakpoint(pc);
        }
        if system.get_total_cycles() - before > 60_000 {
            frames += 1;
        }
    }
    if let (Some(directory), Some(frame)) = (pictures, frame) {
        // The message appears after the result.
        system.set_breakpoints_enabled(false);
        let frame = (0..5).fold(frame, |_, _| system.step_frame().expect("frame"));
        let mut data = format!("P6 {} {} 255\n", frame.width, frame.height).into_bytes();
        for pixel in frame.pixels {
            data.extend_from_slice(&pixel.to_be_bytes()[1..]);
        }
        let name = rom.file_stem().expect("name").to_string_lossy();
        fs::write(format!("{directory}/{name}.ppm"), data).expect("picture");
    }
    (outcome, text)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut model, mut pictures, mut roms) = (None, None, Vec::new());
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--model" => {
                model = match args.next().as_deref() {
                    Some("dmg") => Some(Model::Dmg),
                    Some("cgb") => Some(Model::Cgb),
                    _ => panic!("the model is dmg or cgb"),
                }
            }
            "--pictures" => pictures = args.next(),
            path => find_roms(Path::new(path), &mut roms),
        }
    }
    let mut passed = 0;
    for rom in &roms {
        let (outcome, text) = run(rom, model, pictures.as_deref());
        let word = match outcome {
            Some(true) => "ok",
            Some(false) => "FAILED",
            None => "NO RESULT",
        };
        passed += (outcome == Some(true)) as usize;
        println!("{word:9} {}", rom.display());
        if outcome != Some(true) && !text.is_empty() {
            println!("{}", text.trim());
        }
    }
    println!("{passed} of {} passed", roms.len());
}

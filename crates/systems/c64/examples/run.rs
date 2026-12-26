//! Runs a program for a while and saves the picture, for development.
//!
//! ```text
//! cargo run --release -p emu_c64 --example run -- --roms <dir> \
//!     [--model <number>] [--frames <count>] [--type <text>]... \
//!     [--key <usage>] [--joystick1|2 <bits>] [--port1|2 <controller>] \
//!     [--move1|2 <x>:<y>] [--picture <png>] \
//!     [--sound <wav>] [--save <file>] [--save-state <file>] \
//!     [--load-state <file>] [--code <address>:<count>] \
//!     [--memory <address>:<count>] [--trace <count>] \
//!     [--drive-code <address>:<count>] [--until-jam <count>] \
//!     [--until <address>] [file]...
//! ```
//!
//! Files are mounted by their extension. `--type` types at the end of the
//! frames so far, and the count starts again: `\n` is the RETURN key. `--key`
//! presses a key by its USB HID usage (F1 is 58). `--joystick1` and
//! `--joystick2` hold directions and fire on a control port from then on:
//! 1 up, 2 down, 4 left, 8 right, 16 fire. `--port1` and `--port2` plug in a
//! joystick, paddles or mouse, and `--move1` and `--move2` move the mouse right
//! and down, or turn the paddles to the right by percents. `--sound` runs 50 frames and saves
//! their sound as a WAV file. `--save` writes a changed disk or tape.
//! `--save-state` and `--load-state` keep the whole machine in a file.
//! `--code` disassembles and `--memory` dumps bytes, both with a hexadecimal
//! address; `--trace` executes instructions and prints them.
//! `--drive-code` disassembles the memory of the disk drive.
//! `--until-jam` runs until an invalid instruction stops the CPU, for ten
//! minutes at most, and prints the last instructions.
//! `--until` runs until the CPU reaches an address and prints the cycle.

use emu_c64::{keyboard, C64System, Model};
use emu_core::debug::Debugger;
use emu_core::disasm_6502::disassemble_6502;
use emu_core::System;
use std::collections::VecDeque;
use std::path::Path;

const ROMS: [(&str, &str); 4] = [
    ("KERNAL", "kernal"),
    ("BASIC", "basic"),
    ("Characters", "char"),
    ("Drive", "dos1541"),
];

fn type_text(system: &mut C64System, text: &str) {
    for c in text.replace("\\n", "\n").chars() {
        let keys = keyboard::keys_for_char(c).unwrap_or_else(|| panic!("cannot type {c:?}"));
        for pressed in [true, false] {
            for &(column, row) in &keys {
                system.set_key(column, row, pressed);
            }
            for _ in 0..3 {
                system.run_frame();
            }
        }
    }
}

fn save_picture(system: &C64System, path: &str) {
    let colors = system.frame_colors();
    let width = emu_c64::vic::FRAME_WIDTH;
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut encoder = png::Encoder::new(file, width as u32, (colors.len() / width) as u32);
    encoder.set_color(png::ColorType::Rgb);
    let data: Vec<u8> = colors
        .iter()
        .flat_map(|&c| emu_c64::vic::PALETTE[c as usize & 15].to_be_bytes()[1..].to_vec())
        .collect();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&data).unwrap();
}

/// Runs 50 frames and saves their sound.
fn save_sound(system: &mut C64System, path: &str) {
    system.get_audio_samples(usize::MAX / 2);
    let mut data = Vec::new();
    for _ in 0..50 {
        system.run_frame();
        for sample in system.get_audio_samples(882) {
            data.extend(sample.to_le_bytes());
        }
    }
    let size = data.len() as u32;
    let mut file = b"RIFF".to_vec();
    file.extend((36 + size).to_le_bytes());
    file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    file.extend(44_100u32.to_le_bytes());
    file.extend(88_200u32.to_le_bytes());
    file.extend(b"\x02\0\x10\0data");
    file.extend(size.to_le_bytes());
    file.extend(data);
    std::fs::write(path, file).unwrap();
}

/// Moves the mouse, or turns the paddles by percents, such as `10:-20`.
fn move_controller(system: &mut C64System, port: usize, text: &str) {
    let (x, y) = text.split_once(':').expect("<x>:<y>");
    let (x, y): (f32, f32) = (x.parse().unwrap(), y.parse().unwrap());
    let mut controller = system.control_port(port);
    controller.move_mouse(x, y);
    controller.turn_paddle(0, x / 100.0);
    controller.turn_paddle(1, y / 100.0);
    system.set_control_port(port, controller);
}

/// The registers and the instruction that comes next
fn describe_instruction(system: &C64System) -> String {
    let line = system.disassemble_instruction(system.get_cpu_state().pc);
    let line = line.map_or(String::new(), |line| line.mnemonic);
    format!("{}  {line}", system.describe_cpu())
}

/// An address and a count, such as `C000:20`
fn range(text: &str) -> (u32, usize) {
    let (address, count) = text.split_once(':').expect("<address>:<count>");
    let address = u32::from_str_radix(address, 16).unwrap();
    (address, count.parse().unwrap())
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut system = C64System::new();
    let mut frames = 0;
    let started = std::time::Instant::now();
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| panic!("{arg} needs a value"));
        match arg.as_str() {
            "--roms" => {
                let files: Vec<_> = std::fs::read_dir(value()).unwrap().flatten().collect();
                for (id, name) in ROMS {
                    let file = files
                        .iter()
                        .find(|f| f.file_name().to_string_lossy().starts_with(name));
                    match file {
                        Some(file) => {
                            let data = std::fs::read(file.path()).unwrap();
                            system.mount(id, &data).unwrap();
                        }
                        None => println!("no {id} ROM"),
                    }
                }
            }
            "--model" => {
                system.set_model(Model::ALL[value().parse::<usize>().unwrap()]);
            }
            "--frames" => {
                let count: u32 = value().parse().unwrap();
                for _ in 0..count {
                    system.run_frame();
                }
                frames += count;
            }
            "--joystick1" => system.set_controller(1, value().parse().unwrap()),
            "--joystick2" => system.set_controller(0, value().parse().unwrap()),
            "--port1" => system.set_machine_option("port1", &value()).unwrap(),
            "--port2" => system.set_machine_option("port2", &value()).unwrap(),
            "--move1" => move_controller(&mut system, 0, &value()),
            "--move2" => move_controller(&mut system, 1, &value()),
            "--key" => {
                let usage = value().parse().unwrap();
                for pressed in [true, false] {
                    system.key_event(usage, pressed);
                    for _ in 0..5 {
                        system.run_frame();
                    }
                }
            }
            "--type" => type_text(&mut system, &value()),
            "--picture" => save_picture(&system, &value()),
            "--sound" => save_sound(&mut system, &value()),
            "--code" => {
                let (address, count) = range(&value());
                for line in system.disassemble_range(address, count) {
                    println!("{:04X}  {}", line.address, line.mnemonic);
                }
            }
            "--drive-code" => {
                let (address, count) = range(&value());
                let drive = system.drive().expect("no drive");
                println!("{:X?} track {}", drive.registers(), drive.track());
                let mut at = address as u16;
                for _ in 0..count {
                    let bytes = [0, 1, 2].map(|n| drive.peek(at.wrapping_add(n)));
                    let Some(line) = disassemble_6502(&bytes, at as u32) else {
                        break;
                    };
                    println!("{at:04X}  {}", line.mnemonic);
                    at = at.wrapping_add(line.len() as u16);
                }
            }
            "--memory" => {
                let (address, count) = range(&value());
                let data = system.read_memory(address, count).unwrap();
                for (n, line) in data.chunks(16).enumerate() {
                    println!("{:04X}  {line:02X?}", address as usize + n * 16);
                }
            }
            "--trace" => {
                for _ in 0..value().parse::<u32>().unwrap() {
                    println!("{}", describe_instruction(&system));
                    system.step_program();
                }
            }
            "--until" => {
                let address = u32::from_str_radix(&value(), 16).unwrap();
                let mut left = 30_000;
                system.step_program();
                while left > 0 && system.get_cpu_state().pc != address {
                    left -= system.step_program() as u32;
                }
                let cycles = system.get_total_cycles();
                println!("{} cycle {cycles}", describe_instruction(&system));
            }
            "--until-jam" => {
                let count = value().parse().unwrap();
                let mut last = VecDeque::new();
                let mut left = 30_000;
                while left > 0 && !system.describe_cpu().ends_with("jammed") {
                    last.push_back(describe_instruction(&system));
                    if last.len() > count {
                        last.pop_front();
                    }
                    left -= system.step_program() as u32;
                }
                for line in last {
                    println!("{line}");
                }
            }
            "--save-state" => {
                std::fs::write(value(), system.save_state().to_string()).unwrap();
            }
            "--load-state" => {
                let text = std::fs::read_to_string(value()).unwrap();
                let state = serde_json::from_str(&text).unwrap();
                system.load_state(&state).unwrap();
            }
            "--save" => {
                let path = value();
                let changed = ["Disk", "Tape"].map(|id| system.modified_media(id));
                match changed.into_iter().flatten().next() {
                    Some(data) => std::fs::write(path, data).unwrap(),
                    None => println!("nothing to save"),
                }
            }
            path => {
                let extension = Path::new(path).extension().unwrap_or_default();
                let extension = extension.to_string_lossy().to_lowercase();
                let points = system.mount_points();
                let point = points
                    .iter()
                    .find(|p| p.extensions.contains(&extension))
                    .expect("unknown extension");
                system
                    .mount(&point.id, &std::fs::read(path).unwrap())
                    .unwrap();
            }
        }
    }
    println!("{}", system.describe_cpu());
    let speed = frames as f64 / started.elapsed().as_secs_f64();
    println!("{frames} frames, {speed:.0} per second");
}

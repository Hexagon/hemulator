//! Runs a program for a while and saves the picture, for development.
//!
//! ```text
//! cargo run --release -p emu_c64 --example run -- --roms <dir> \
//!     [--model <number>] [--frames <count>] [--type <text>]... \
//!     [--key <usage>] [--joystick1|2 <bits>] [--picture <png>] \
//!     [--sound <wav>] [--save <file>] [file]...
//! ```
//!
//! Files are mounted by their extension. `--type` types at the end of the
//! frames so far, and the count starts again: `\n` is the RETURN key. `--key`
//! presses a key by its USB HID usage (F1 is 58). `--joystick1` and
//! `--joystick2` hold directions and fire on a control port from then on:
//! 1 up, 2 down, 4 left, 8 right, 16 fire. `--sound` runs 50 frames and saves
//! their sound as a WAV file. `--save` writes a changed disk or tape.

use emu_c64::{keyboard, C64System, Model};
use emu_core::System;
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

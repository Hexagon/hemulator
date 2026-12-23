//! Run a ROM without the GUI and save pictures and sound, for comparisons with
//! other emulators.
//!
//! `run ROM OUT FRAMES EVERY [--region jp|us|eu] [--input FIRST-LAST:BUTTONS,...]`
//!
//! Every EVERY frames a picture is saved as `OUT-<frame>.ppm`. The sound goes to
//! `OUT.raw` with 16 bits, two channels and 44100 Hz. BUTTONS is a sum of the
//! bits in `emu_megadrive::buttons`.

use emu_core::System;
use emu_megadrive::{MegaDriveSystem, Region};
use std::fs;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [rom, out, frames, every, options @ ..] = args.as_slice() else {
        eprintln!("run ROM OUT FRAMES EVERY [--region jp|us|eu] [--input ...]");
        std::process::exit(1);
    };
    let frames: usize = frames.parse().expect("number of frames");
    let every: usize = every.parse().expect("number of frames");
    let mut system = MegaDriveSystem::new();
    let mut input = Vec::new();
    for option in options.chunks(2) {
        match (option[0].as_str(), option.get(1).map(String::as_str)) {
            ("--region", Some(name)) => system.set_region(Some(match name {
                "jp" => Region::Japan,
                "us" => Region::Americas,
                "eu" => Region::Europe,
                _ => panic!("unknown region"),
            })),
            ("--input", Some(script)) => {
                for part in script.split(',') {
                    let (range, buttons) = part.split_once(':').expect("FIRST-LAST:BUTTONS");
                    let (first, last) = range.split_once('-').expect("FIRST-LAST:BUTTONS");
                    let number = |text: &str| text.parse::<usize>().expect("a number");
                    input.push((number(first)..=number(last), number(buttons) as u16));
                }
            }
            _ => panic!("unknown option"),
        }
    }
    let data = fs::read(rom).expect("ROM file");
    system.mount("cartridge", &data).expect("cartridge");

    let count = (44_100.0 / system.timing().frame_rate_hz()).round() as usize;
    let mut sound = Vec::new();
    let start = std::time::Instant::now();
    for n in 1..=frames {
        let pressed = input
            .iter()
            .filter(|(range, _)| range.contains(&n))
            .fold(0, |pressed, (_, buttons)| pressed | buttons);
        system.set_buttons(0, pressed);
        let frame = system.step_frame().expect("frame");
        for sample in system.get_audio_samples(count) {
            sound.extend(sample.to_le_bytes());
        }
        if n % every == 0 {
            let mut data = format!("P6 {} {} 255\n", frame.width, frame.height).into_bytes();
            for pixel in frame.pixels {
                data.extend_from_slice(&pixel.to_be_bytes()[1..]);
            }
            fs::write(format!("{out}-{n:05}.ppm"), data).expect("picture");
        }
    }
    fs::write(format!("{out}.raw"), sound).expect("sound");
    let speed = frames as f64 / start.elapsed().as_secs_f64();
    println!("{speed:.0} frames per second, {:?}", system.region());
}

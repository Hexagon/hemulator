//! Run a ROM without the GUI and save pictures and sound, for comparisons with
//! other emulators.
//!
//! `run ROM OUT FRAMES EVERY [--model dmg|cgb] [--input FIRST-LAST:BUTTONS,...]
//!  [--memory FILE]`
//!
//! Every EVERY frames a picture is saved as `OUT-<frame>.ppm`. The sound goes to
//! `OUT.raw` with 16 bits, two channels and 44100 Hz. BUTTONS is a sum of the
//! bits in `emu_gb::buttons`. FILE gets the RAM from $C000 to $DFFF at the end.

use emu_core::debug::Debugger;
use emu_core::System;
use emu_gb::{GbSystem, Model};
use std::fs;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [rom, out, frames, every, options @ ..] = args.as_slice() else {
        eprintln!("run ROM OUT FRAMES EVERY [--model dmg|cgb] [--input ...]");
        std::process::exit(1);
    };
    let frames: usize = frames.parse().expect("number of frames");
    let every: usize = every.parse().expect("number of frames");
    let mut system = GbSystem::new();
    let mut input = Vec::new();
    let mut memory = None;
    for option in options.chunks(2) {
        match (option[0].as_str(), option.get(1).map(String::as_str)) {
            ("--model", Some(name)) => system.set_model(Some(match name {
                "dmg" => Model::Dmg,
                "cgb" => Model::Cgb,
                _ => panic!("unknown model"),
            })),
            ("--memory", Some(path)) => memory = Some(path.to_string()),
            ("--input", Some(script)) => {
                for part in script.split(',') {
                    let (range, buttons) = part.split_once(':').expect("FIRST-LAST:BUTTONS");
                    let (first, last) = range.split_once('-').expect("FIRST-LAST:BUTTONS");
                    let number = |text: &str| text.parse::<usize>().expect("a number");
                    input.push((number(first)..=number(last), number(buttons) as u8));
                }
            }
            _ => panic!("unknown option"),
        }
    }
    let data = fs::read(rom).expect("ROM file");
    system.mount("Cartridge", &data).expect("cartridge");

    /// 44100 Hz for 70224 clocks of 4.19 MHz
    const COUNT: usize = 738;
    let mut sound = Vec::new();
    let start = std::time::Instant::now();
    for n in 1..=frames {
        let pressed = input
            .iter()
            .filter(|(range, _)| range.contains(&n))
            .fold(0, |pressed, (_, buttons)| pressed | buttons);
        system.set_buttons(pressed);
        let frame = system.step_frame().expect("frame");
        for sample in system.get_audio_samples(COUNT) {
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
    if let Some(path) = memory {
        let bytes = system.read_memory(0xC000, 0x2000).expect("memory");
        fs::write(path, bytes).expect("memory file");
    }
    let speed = frames as f64 / start.elapsed().as_secs_f64();
    println!("{speed:.0} frames per second, {:?}", system.model());
}

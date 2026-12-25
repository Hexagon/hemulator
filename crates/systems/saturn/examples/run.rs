//! Run a disc without the GUI and save pictures and sound, for comparisons with
//! other emulators.
//!
//! `run DISC OUT FRAMES EVERY [--bios FILE] [--input FIRST-LAST:BUTTONS,...]
//!  [--memory FILE] [--clock SECONDS]`
//!
//! Every EVERY frames a picture is saved as `OUT-<frame>.ppm`. The sound goes to
//! `OUT.raw` with 16 bits, two channels and 44100 Hz. BUTTONS is a sum of the
//! bits in `emu_saturn::smpc::button`, in hexadecimal. The clock counts from 1970. The files for memory
//! get the contents at the end: FILE the high work RAM, FILE.low, FILE.vdp1 and
//! so on the others.

use emu_core::debug::Debugger;
use emu_core::System;
use emu_saturn::SaturnSystem;
use std::fs;
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [disc, out, frames, every, options @ ..] = args.as_slice() else {
        eprintln!("run DISC OUT FRAMES EVERY [--bios FILE] [--input ...]");
        std::process::exit(1);
    };
    let frames: usize = frames.parse().expect("number of frames");
    let every: usize = every.parse().expect("number of frames");
    let mut system = SaturnSystem::new();
    // The same clock in every run
    system.set_clock(852_076_800);
    let mut input = Vec::new();
    let mut memory = None;
    for option in options.chunks(2) {
        match (option[0].as_str(), option.get(1)) {
            ("--bios", Some(path)) => {
                let data = fs::read(path).expect("BIOS file");
                system.mount("bios", &data).expect("BIOS");
            }
            ("--memory", Some(path)) => memory = Some(path),
            ("--clock", Some(seconds)) => system.set_clock(seconds.parse().expect("seconds")),
            ("--input", Some(script)) => {
                for part in script.split(',') {
                    let (range, buttons) = part.split_once(':').expect("FIRST-LAST:BUTTONS");
                    let (first, last) = range.split_once('-').expect("FIRST-LAST:BUTTONS");
                    let number = |text: &str| text.parse::<usize>().expect("a number");
                    let buttons = u16::from_str_radix(buttons, 16).expect("buttons");
                    input.push((number(first)..=number(last), buttons));
                }
            }
            _ => panic!("unknown option"),
        }
    }
    system.insert_disc_path(Path::new(disc)).expect("disc");

    let mut sound = Vec::new();
    let start = std::time::Instant::now();
    for n in 1..=frames {
        if let Some(pad) = system.pad_mut(0) {
            pad.buttons = input
                .iter()
                .filter(|(range, _)| range.contains(&n))
                .fold(0, |pressed, (_, buttons)| pressed | buttons);
        }
        let frame = system.step_frame().expect("frame");
        for sample in system.get_audio_samples(system.audio_buffered_frames()) {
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
    let loudest = sound
        .chunks(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs())
        .max();
    fs::write(format!("{out}.raw"), sound).expect("sound");
    if let Some(path) = memory {
        for (area, addr, size) in [
            ("", 0x0600_0000, 0x10_0000),
            (".low", 0x0020_0000, 0x10_0000),
            (".vdp1", 0x05C0_0000, 0x8_0000),
            (".vdp2", 0x05E0_0000, 0x8_0000),
            (".colors", 0x05F0_0000, 0x1000),
            (".sound", 0x05A0_0000, 0x8_0000),
        ] {
            let bytes = system.read_memory(addr, size).expect("memory");
            fs::write(format!("{path}{area}"), bytes).expect("memory file");
        }
    }
    let speed = frames as f64 / start.elapsed().as_secs_f64();
    println!("{speed:.0} frames per second, loudest sample {loudest:?}");
    println!("master SH-2: pc={:08X}", system.debug_pc());
    println!("{}", system.debug_summary());
}

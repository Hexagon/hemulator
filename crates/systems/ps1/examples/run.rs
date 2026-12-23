//! Run a disc or a PS-X EXE without the GUI and save pictures and sound, for
//! comparisons with other emulators.
//!
//! `run FILE OUT FRAMES EVERY [--bios FILE] [--input FIRST-LAST:BUTTONS,...]
//!  [--memory FILE] [--vram FILE]`
//!
//! Every EVERY frames a picture is saved as `OUT-<frame>.ppm`. The sound goes to
//! `OUT.raw` with 16 bits, two channels and 44100 Hz, the text of the program to
//! the standard output. BUTTONS is a sum of the bits in `emu_ps1::pad::buttons`,
//! in hexadecimal. The files for memory and VRAM get the contents at the end.

use emu_core::debug::Debugger;
use emu_core::System;
use emu_ps1::pad::PadInput;
use emu_ps1::Ps1System;
use std::fs;
use std::path::Path;

const RAM_SIZE: usize = 2 * 1024 * 1024;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [file, out, frames, every, options @ ..] = args.as_slice() else {
        eprintln!("run FILE OUT FRAMES EVERY [--bios FILE] [--input ...]");
        std::process::exit(1);
    };
    let frames: usize = frames.parse().expect("number of frames");
    let every: usize = every.parse().expect("number of frames");
    let mut system = Ps1System::new();
    let mut input = Vec::new();
    let mut memory = None;
    let mut vram = None;
    for option in options.chunks(2) {
        match (option[0].as_str(), option.get(1)) {
            ("--bios", Some(path)) => {
                let data = fs::read(path).expect("BIOS file");
                system.mount("bios", &data).expect("BIOS");
            }
            ("--memory", Some(path)) => memory = Some(path),
            ("--vram", Some(path)) => vram = Some(path),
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
    let data = fs::read(file).expect("file");
    if data.starts_with(b"PS-X EXE") {
        system.sideload_exe(&data).expect("executable");
    } else {
        system.insert_disc_path(Path::new(file)).expect("disc");
        system.reset();
    }

    let mut sound = Vec::new();
    let start = std::time::Instant::now();
    for n in 1..=frames {
        let buttons = input
            .iter()
            .filter(|(range, _)| range.contains(&n))
            .fold(0, |pressed, (_, buttons)| pressed | buttons);
        system.set_pad_input(
            0,
            PadInput {
                buttons,
                ..Default::default()
            },
        );
        let frame = system.step_frame().expect("frame");
        for sample in system.get_audio_samples(system.audio_buffered_frames()) {
            sound.extend(sample.to_le_bytes());
        }
        print!("{}", system.take_tty_output());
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
        let bytes = system.read_memory(0x8000_0000, RAM_SIZE).expect("memory");
        fs::write(path, bytes).expect("memory file");
    }
    if let Some(path) = vram {
        let bytes: Vec<u8> = system.vram().iter().flat_map(|p| p.to_le_bytes()).collect();
        fs::write(path, bytes).expect("VRAM file");
    }
    let speed = frames as f64 / start.elapsed().as_secs_f64();
    println!("\n{speed:.0} frames per second");
    println!("{}", system.debug_summary());
}

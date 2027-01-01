//! How fast a cartridge runs, and a sum over its pictures, sound and memory, to compare two
//! builds. The sum needs a clock that stands still: `faketime -f '@2026-01-01 12:00:00
//! x0.0001'`.
//!
//! `cargo run --release -p emu_nds --example speed -- game.nds 600`

use emu_core::System;
use std::time::{Duration, Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let file = args.next().ok_or("Name a cartridge image")?;
    let frames: usize = args.next().map_or(Ok(600), |n| n.parse())?;
    let mut system = emu_nds::NdsSystem::new();
    system.mount("Cartridge", &std::fs::read(&file)?)?;
    let mut sum = 0xCBF2_9CE4_8422_2325u64;
    let mut add = |value: u64| sum = (sum ^ value).wrapping_mul(0x100_0000_01B3);
    let mut time = Duration::ZERO;
    for n in 0..frames {
        // Buttons and the pen, now here and now there
        let pressed = n > 60 && n / 20 % 2 == 0;
        let buttons = (n / 20 * 7919 % 1024) as u16;
        system.set_buttons(if pressed { buttons } else { 0 }, n / 40 % 5 == 1, false);
        let point = [(n * 37 % 256) as f32, (n * 53 % 192) as f32];
        system.set_pen((n > 60 && n / 30 % 3 == 0).then_some(point));
        let start = Instant::now();
        let frame = system.step_frame()?;
        time += start.elapsed();
        frame.pixels.iter().for_each(|&pixel| add(pixel.into()));
        let samples = system.get_audio_samples(1);
        samples.iter().for_each(|&sample| add(sample as u64));
    }
    system.main_ram().iter().for_each(|&byte| add(byte.into()));
    let rate = frames as f64 / time.as_secs_f64();
    println!("{rate:.1} frames per second, sum {sum:016x}");
    Ok(())
}

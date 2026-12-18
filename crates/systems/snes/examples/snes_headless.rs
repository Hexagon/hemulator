//! Headless SNES runner: runs a ROM for N frames and writes the final frame as PPM.
//! Usage: snes_headless <rom> <frames> <out.ppm>
use emu_core::System;
use emu_snes::SnesSystem;
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = std::fs::read(&args[1]).expect("read rom");
    let frames: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(60);
    let out = args.get(3).cloned().unwrap_or_else(|| "out.ppm".into());
    let mut sys = SnesSystem::new();
    sys.mount("Cartridge", &rom).expect("mount");
    let t = std::time::Instant::now();
    let mut frame = None;
    for _ in 0..frames {
        frame = Some(sys.step_frame().expect("step"));
    }
    let el = t.elapsed();
    eprintln!(
        "{} frames in {:.2?} ({:.1} fps)",
        frames,
        el,
        frames as f64 / el.as_secs_f64()
    );
    // SNES_VRAM=<path>: dump the 64 KB of VRAM after the last frame.
    if let Ok(path) = std::env::var("SNES_VRAM") {
        std::fs::write(path, sys.get_tile_viewer_data().vram).expect("write vram");
    }
    if let Some(f) = frame {
        let mut file = std::fs::File::create(&out).expect("create");
        write!(file, "P6\n{} {}\n255\n", f.width, f.height).unwrap();
        let mut buf = Vec::with_capacity(f.pixels.len() * 3);
        for p in &f.pixels {
            buf.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
        }
        file.write_all(&buf).unwrap();
    }
}

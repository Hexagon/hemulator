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
    // SNES_KEYS="start-end:mask,...": hold controller 1 buttons (hex mask in
    // $4218 order, e.g. 1000 = Start, 8000 = B) during a frame range.
    let keys: Vec<(u32, u32, u16)> = std::env::var("SNES_KEYS")
        .map(|spec| {
            spec.split(',')
                .filter_map(|item| {
                    let (range, mask) = item.split_once(':')?;
                    let (start, end) = range.split_once('-')?;
                    Some((
                        start.parse().ok()?,
                        end.parse().ok()?,
                        u16::from_str_radix(mask, 16).ok()?,
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    // SNES_SHOTS=<n>: also write every n-th frame as <out>.<frame>.ppm.
    let shots: u32 = std::env::var("SNES_SHOTS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    for n in 0..frames {
        let mask = keys
            .iter()
            .filter(|(start, end, _)| (*start..=*end).contains(&n))
            .fold(0, |acc, (_, _, mask)| acc | mask);
        sys.set_controller(0, mask);
        let f = sys.step_frame().expect("step");
        if shots > 0 && n % shots == 0 {
            write_ppm(&format!("{out}.{n}.ppm"), &f);
        }
        frame = Some(f);
    }
    let el = t.elapsed();
    eprintln!(
        "{} frames in {:.2?} ({:.1} fps)",
        frames,
        el,
        frames as f64 / el.as_secs_f64()
    );
    // SNES_VRAM=<path>: the 64 KB of VRAM after the last frame, and the
    // palette in <path>.cgram.
    if let Ok(path) = std::env::var("SNES_VRAM") {
        let data = sys.get_tile_viewer_data();
        std::fs::write(format!("{path}.cgram"), data.cgram).expect("write cgram");
        std::fs::write(path, data.vram).expect("write vram");
    }
    // SNES_STATE=<path>: the whole machine as JSON.
    if let Ok(path) = std::env::var("SNES_STATE") {
        std::fs::write(path, sys.save_state().to_string()).expect("write state");
    }
    if let Some(f) = frame {
        write_ppm(&out, &f);
    }
}

fn write_ppm(path: &str, f: &emu_core::types::Frame) {
    let mut file = std::fs::File::create(path).expect("create");
    write!(file, "P6\n{} {}\n255\n", f.width, f.height).unwrap();
    let mut buf = Vec::with_capacity(f.pixels.len() * 3);
    for p in &f.pixels {
        buf.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
    }
    file.write_all(&buf).unwrap();
}

//! Headless N64 runner: runs a ROM for N frames and writes the final frame as PPM.
//! Usage: n64_headless <rom> <frames> <out.ppm>
use emu_core::System;
use emu_n64::N64System;
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = std::fs::read(&args[1]).expect("read rom");
    let frames: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(60);
    let out = args.get(3).cloned().unwrap_or_else(|| "out.ppm".into());
    let mut sys = N64System::new_for_test();
    sys.mount("Cartridge", &rom).expect("mount");
    let t = std::time::Instant::now();
    let mut frame = None;
    let trace = std::env::var("N64_PC").is_ok();
    for i in 0..frames {
        if trace
            && i % std::env::var("N64_PC")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(30)
                == 0
        {
            eprintln!("frame {} pc={:016X}", i, sys.get_debug_info().pc);
        }
        frame = Some(sys.step_frame().expect("step"));
        print!("{}", sys.take_debug_output());
    }
    let el = t.elapsed();
    eprintln!(
        "{} frames in {:.2?} ({:.1} fps)",
        frames,
        el,
        frames as f64 / el.as_secs_f64()
    );
    if std::env::var("N64_VI").is_ok() {
        let vi = sys.get_vi_inspector_data();
        eprintln!(
            "VI status={:08X} origin={:08X} width={} h_start={:08X} v_start={:08X} x_scale={:08X} y_scale={:08X}",
            vi.status, vi.origin, vi.width, vi.h_start, vi.v_start, vi.x_scale, vi.y_scale
        );
    }
    let f = frame.unwrap();
    let mut file = std::fs::File::create(&out).unwrap();
    write!(file, "P6\n{} {}\n255\n", f.width, f.height).unwrap();
    let mut buf = Vec::with_capacity(f.pixels.len() * 3);
    for p in &f.pixels {
        buf.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
    }
    file.write_all(&buf).unwrap();
}

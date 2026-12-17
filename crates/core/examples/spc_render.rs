//! Render an `.spc` snapshot with the SPC700/S-DSP emulation.
//!
//! Writes raw 32 kHz interleaved stereo little-endian i16 samples to stdout.
//! Useful for comparing the APU against a reference player.
//!
//! Usage: `cargo run --release -p emu_core --example spc_render -- file.spc <samples>`

use std::io::Write;

use emu_core::apu::Spc700;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: spc_render <file.spc> <stereo samples>");
        std::process::exit(1);
    }
    let data = std::fs::read(&args[1]).expect("read spc file");
    let samples: usize = args[2].parse().expect("sample count");

    let mut apu = Spc700::new();
    apu.load_spc(&data).expect("load spc");

    // Optional: dump all 128 DSP registers after every sample (debugging)
    let mut regdump = std::env::var("REGDUMP")
        .ok()
        .map(|p| std::fs::File::create(p).expect("create register dump"));

    let mut out = Vec::with_capacity(samples * 2);
    while out.len() < samples * 2 {
        apu.run_cycles(32);
        let new = apu.take_raw_samples();
        if let Some(f) = regdump.as_mut() {
            for _ in 0..new.len() / 2 {
                let regs: Vec<u8> = (0..128).map(|r| apu.dsp_register(r)).collect();
                f.write_all(&regs).expect("write register dump");
            }
        }
        out.extend(new);
    }
    out.truncate(samples * 2);

    let bytes: Vec<u8> = out.iter().flat_map(|s| s.to_le_bytes()).collect();
    std::io::stdout().write_all(&bytes).expect("write");
}

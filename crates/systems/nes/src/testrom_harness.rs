//! Headless runner for external NES accuracy test ROMs (blargg et al).
//! Run with: NES_TESTROMS="a.nes b.nes" cargo test -p emu_nes --release testrom_harness -- --ignored --nocapture
use crate::NesSystem;
use emu_core::System;

fn screen_text(sys: &NesSystem) -> String {
    let b = sys.cpu.bus().unwrap();
    let mut out = String::new();
    for row in 0..30 {
        let mut line = String::new();
        for col in 0..32 {
            let t = b.ppu.vram[(row * 32 + col) as usize];
            line.push(if (0x20..0x7f).contains(&t) {
                t as char
            } else {
                ' '
            });
        }
        let l = line.trim_end();
        if !l.is_empty() {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

fn wram_status(sys: &NesSystem) -> Option<(u8, String)> {
    let b = sys.cpu.bus().unwrap();
    if b.wram[1] == 0xDE && b.wram[2] == 0xB0 && b.wram[3] == 0x61 {
        let mut s = String::new();
        for i in 4..0x1000 {
            let c = b.wram[i];
            if c == 0 {
                break;
            }
            s.push(c as char);
        }
        Some((b.wram[0], s))
    } else {
        None
    }
}

#[test]
#[ignore]
fn testrom_harness() {
    let list = std::env::var("NES_TESTROMS").unwrap_or_default();
    let frames: u32 = std::env::var("NES_FRAMES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1200);
    for path in list.split_whitespace() {
        let mut sys = NesSystem::default();
        let data = std::fs::read(path).unwrap();
        if let Err(e) = sys.load_rom(&data) {
            println!("=== {path}: LOAD ERROR {e}");
            continue;
        }
        let mut result = None;
        let mut reset_at: Option<u32> = None;
        for f in 0..frames {
            let _ = sys.step_frame();
            if let Some(r) = reset_at {
                if f == r {
                    sys.reset();
                    reset_at = None;
                }
            }
            if let Some((st, txt)) = wram_status(&sys) {
                if st == 0x81 && reset_at.is_none() {
                    reset_at = Some(f + 10);
                } else if st < 0x80 {
                    result = Some((st, txt));
                    break;
                }
            }
        }
        match result {
            Some((st, txt)) => println!("=== {path}: STATUS {st}\n{}", txt.trim_end()),
            None => println!("=== {path}: (screen)\n{}", screen_text(&sys)),
        }
    }
}

/// Capture frames from a game ROM for visual inspection.
/// NES_GAME=path NES_FRAMES=n NES_SHOTS=f1,f2 NES_INPUT="start-end:mask;..." NES_OUT=dir
#[test]
#[ignore]
fn game_capture() {
    let Ok(path) = std::env::var("NES_GAME") else {
        return;
    };
    let frames: u32 = std::env::var("NES_FRAMES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(600);
    let shots: Vec<u32> = std::env::var("NES_SHOTS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let every: u32 = std::env::var("NES_EVERY")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let inputs: Vec<(u32, u32, u8)> = std::env::var("NES_INPUT")
        .unwrap_or_default()
        .split(';')
        .filter_map(|e| {
            let (range, mask) = e.split_once(':')?;
            let (a, b) = range.split_once('-')?;
            Some((
                a.parse().ok()?,
                b.parse().ok()?,
                u8::from_str_radix(mask.trim_start_matches("0x"), 16).ok()?,
            ))
        })
        .collect();
    let out = std::env::var("NES_OUT").unwrap_or("/tmp/shots".into());
    std::fs::create_dir_all(&out).unwrap();
    let mut sys = NesSystem::default();
    sys.load_rom(&std::fs::read(&path).unwrap()).unwrap();
    for f in 0..frames {
        let mask = inputs
            .iter()
            .filter(|(a, b, _)| f >= *a && f < *b)
            .fold(0u8, |m, (_, _, k)| m | k);
        sys.set_controller(0, mask);
        let dbg = std::env::var("NES_DBGF")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            == Some(f);
        let frame = sys.step_frame().unwrap();
        if dbg {
            let b = sys.cpu.bus().unwrap();
            for i in 0..64 {
                let o = &b.ppu.oam[i * 4..i * 4 + 4];
                if o[0] < 0xEF {
                    eprint!("[{i}:y{} t{:02X} a{:02X} x{}] ", o[0], o[1], o[2], o[3]);
                }
            }
            eprintln!();
        }
        if shots.contains(&f) || (every > 0 && f % every == 0) {
            let mut ppm = format!("P6\n{} {}\n255\n", frame.width, frame.height).into_bytes();
            for p in &frame.pixels {
                ppm.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
            }
            std::fs::write(format!("{out}/{f:05}.ppm"), ppm).unwrap();
        }
    }
    let st = sys.get_runtime_stats();
    println!("end pc={:04X} nmis={} irqs={}", st.pc, st.nmis, st.irqs);
}

/// Record the sound of a ROM as a WAV file (44.1 kHz, mono), asking for samples
/// the way the frontend does.
/// NES_GAME=path NES_FRAMES=n NES_INPUT="start-end:mask;..." NES_WAV=file
#[test]
#[ignore]
fn audio_capture() {
    let Ok(path) = std::env::var("NES_GAME") else {
        return;
    };
    let frames: u32 = std::env::var("NES_FRAMES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(600);
    let inputs: Vec<(u32, u32, u8)> = std::env::var("NES_INPUT")
        .unwrap_or_default()
        .split(';')
        .filter_map(|e| {
            let (range, mask) = e.split_once(':')?;
            let (a, b) = range.split_once('-')?;
            Some((
                a.parse().ok()?,
                b.parse().ok()?,
                u8::from_str_radix(mask.trim_start_matches("0x"), 16).ok()?,
            ))
        })
        .collect();
    let out = std::env::var("NES_WAV").unwrap_or("/tmp/nes.wav".into());
    let mut sys = NesSystem::default();
    sys.load_rom(&std::fs::read(&path).unwrap()).unwrap();
    let mut samples: Vec<i16> = Vec::new();
    let mut remainder = 0.0;
    for f in 0..frames {
        let mask = inputs
            .iter()
            .filter(|(a, b, _)| f >= *a && f < *b)
            .fold(0u8, |m, (_, _, k)| m | k);
        sys.set_controller(0, mask);
        sys.step_frame().unwrap();
        let wanted: f64 = 44_100.0 / sys.frame_rate_hz() + remainder;
        remainder = wanted.fract();
        samples.extend(sys.get_audio_samples(wanted as usize));
    }
    let bytes = samples.len() as u32 * 2;
    let mut wav = Vec::with_capacity(44 + bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&44_100u32.to_le_bytes());
    wav.extend_from_slice(&88_200u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&bytes.to_le_bytes());
    for s in samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(&out, wav).unwrap();
    println!("wrote {out}");
}

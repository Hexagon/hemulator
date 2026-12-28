//! Headless runner for external NES accuracy test ROMs (blargg et al).
//! Run with: NES_TESTROMS="a.nes b.nes" cargo test -p emu_nes --release testrom_harness -- --ignored --nocapture
use crate::NesSystem;
use emu_core::instruction_tracer::InstructionTracer;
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
        // The programs for European consoles do not say it in their headers.
        let result = if path.contains("pal_") || path.contains("_pal") {
            sys.mount_european_cartridge(&data)
        } else {
            sys.load_rom(&data)
        };
        if let Err(e) = result {
            println!("=== {path}: LOAD ERROR {e}");
            continue;
        }
        let mut result = None;
        let mut reset_at: Option<u32> = None;
        // Those without a status are done when their text stays the same for long.
        let (mut text, mut same) = (String::new(), 0);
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
                    reset_at = Some(f + 30);
                } else if st < 0x80 {
                    result = Some((st, txt));
                    break;
                }
            } else if f % 50 == 0 {
                let now = screen_text(&sys);
                same = if now == text { same + 1 } else { 0 };
                text = now;
                if same == 9 && f >= 700 {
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
/// NES_MAT=mask,mask...: the spots of the Power Pad to step on in turn, five frames each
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
    sys.set_game_name(&path);
    for f in 0..frames {
        let mask = inputs
            .iter()
            .filter(|(a, b, _)| f >= *a && f < *b)
            .fold(0u8, |m, (_, _, k)| m | k);
        sys.set_controller(0, mask);
        let steps = std::env::var("NES_MAT").unwrap_or_default();
        let steps: Vec<_> = steps.split(',').collect();
        let spots = u16::from_str_radix(steps[f as usize / 5 % steps.len()], 16);
        sys.set_mat(spots.unwrap_or(0));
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

/// Run many games for a while and print what they show, to compare two versions
/// of the emulator.
///
/// NES_LIST=file with a path on each line, NES_FRAMES=n, NES_OUT=dir for a picture
/// of the last frame of each (PPM, half size). Start is pressed now and then.
#[test]
#[ignore]
fn game_batch() {
    let Ok(list) = std::env::var("NES_LIST") else {
        return;
    };
    let number = |name: &str| std::env::var(name).ok().and_then(|s| s.parse::<u32>().ok());
    let frames = number("NES_FRAMES").unwrap_or(400);
    let out = std::env::var("NES_OUT").ok();
    for path in std::fs::read_to_string(list).unwrap().lines() {
        let result = std::panic::catch_unwind(|| {
            let mut sys = NesSystem::default();
            if let Err(e) = mount(&mut sys, path) {
                return format!("error {e}");
            }
            // FNV-1a of all pictures, and of the last one
            let hash = |mut sum: u64, pixels: &[u32]| {
                for &pixel in pixels {
                    sum = (sum ^ pixel as u64).wrapping_mul(0x0100_0000_01B3);
                }
                sum
            };
            let (mut all, mut last, mut changes) = (0, 0, 0);
            let mut pixels = Vec::new();
            for f in 0..frames {
                let is_pressed = f > 60 && f % 100 < 6;
                let coin = if sys.is_arcade() && f % 100 == 50 {
                    0x04
                } else {
                    0
                };
                for pad in [0, 2] {
                    sys.set_controller(pad, if is_pressed { 0x08 } else { coin });
                }
                pixels = sys.step_frame().unwrap().pixels;
                let sum = hash(0xCBF2_9CE4_8422_2325, &pixels);
                all = hash(all, &[sum as u32, (sum >> 32) as u32]);
                changes += (sum != last) as u32;
                last = sum;
            }
            let colors: std::collections::HashSet<_> = pixels.iter().collect();
            if let Some(out) = &out {
                let width = pixels.len() / 240;
                let mut ppm = format!("P6 {} 120 255\n", width / 2).into_bytes();
                for line in pixels.chunks_exact(width).step_by(2) {
                    let line = line.iter().step_by(2);
                    ppm.extend(line.flat_map(|pixel| pixel.to_be_bytes()[1..].to_vec()));
                }
                let name = hash(0, &path.bytes().map(u32::from).collect::<Vec<_>>());
                std::fs::write(format!("{out}/{name:016x}.ppm"), ppm).unwrap();
                return format!(
                    "{all:016x} {last:016x} {changes} {} {name:016x}",
                    colors.len()
                );
            }
            format!("{all:016x} {last:016x} {changes} {}", colors.len())
        });
        println!("{path}\t{}", result.unwrap_or_else(|_| "panic".into()));
    }
}

/// Mount a game, or the two files of one for two computers with a `|` between them
fn mount(sys: &mut NesSystem, path: &str) -> Result<(), crate::NesError> {
    let places = ["Cartridge", crate::SECOND_COMPUTER].into_iter();
    let mut files = places.zip(path.split('|'));
    files.try_for_each(|(place, file)| sys.mount(place, &std::fs::read(file).unwrap()))
}

/// Shows the instructions before a program goes wrong: before it runs a BRK or code
/// outside its memory, or else the last ones. `NES_GAME`, `NES_FRAMES`
#[test]
#[ignore]
fn game_trace() {
    let Ok(path) = std::env::var("NES_GAME") else {
        return;
    };
    let number = |name: &str| {
        std::env::var(name)
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
    };
    let mut sys = NesSystem::default();
    mount(&mut sys, &path).unwrap();
    // The second computer of an arcade machine, if it has one and `NES_COMPUTER` is 2
    let is_second = number("NES_COMPUTER") == Some(2);
    fn tracer(sys: &mut NesSystem, is_second: bool) -> &mut InstructionTracer {
        match &mut sys.second {
            Some(second) if is_second => &mut second.instruction_tracer,
            _ => &mut sys.instruction_tracer,
        }
    }
    tracer(&mut sys, is_second).set_max_history(20_000);
    tracer(&mut sys, is_second).set_enabled(true);
    let count = number("NES_LINES").unwrap_or(60);
    for frame in 0..number("NES_FRAMES").unwrap_or(60) {
        sys.step_frame().unwrap();
        let mut history = tracer(&mut sys, is_second).get_history();
        history.reverse();
        let is_wrong = |pc: u32| (0x0800..0x5000).contains(&pc);
        let wrong = history.iter().position(|line| {
            is_wrong(line.instruction.address) || line.instruction.bytes.first() == Some(&0)
        });
        let end = match wrong {
            Some(index) => index + 1,
            None if frame + 1 == number("NES_FRAMES").unwrap_or(60) => history.len(),
            None => {
                tracer(&mut sys, is_second).clear();
                continue;
            }
        };
        println!("frame {frame}");
        for line in &history[end.saturating_sub(count)..end] {
            let code = &line.instruction;
            let state: Vec<_> = line
                .cpu_state
                .registers
                .iter()
                .map(|r| format!("{} {:02X}", r.name, r.value64))
                .collect();
            println!(
                "{:04X} {:02X?} {} {}",
                code.address,
                code.bytes,
                code.mnemonic,
                state.join(" ")
            );
        }
        return;
    }
}

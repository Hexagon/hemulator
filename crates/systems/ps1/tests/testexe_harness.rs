//! Harness for PS1 test executables that are not part of the repository.
//!
//! Runs every `*.exe` under `PS1_TESTEXE` (a file or a directory) for a number
//! of frames and reports the result:
//!
//! - Programs that print to the debug TTY (BIOS putchar or the expansion-2
//!   DUART) have their output printed. A line containing `FAIL` counts as a
//!   failure, `PASS`/`ok` as a pass.
//! - Programs that draw their result (krom/PeterLemon's `CPUTest` suite prints
//!   `PASS` in green and `FAIL` in red) are judged by the colours on screen.
//!
//! `PS1_BIOS` optionally points to a BIOS image; without it the executable is
//! started directly with no kernel. `PS1_FRAMES` sets the frame count
//! (default 120). `PS1_PAD="100-110:4000;200-210:8"` holds pad 1 buttons
//! (hex mask, `emu_ps1::pad::buttons`) during frame ranges. `PS1_WAV=out.wav`
//! saves the SPU output of `disc_boot` and `bios_shell`. `PS1_VRAM_DIR` saves
//! the whole VRAM of each program as PPM (compare with ps1-tests' vram.png). `PS1_SHOT_DIR` saves the last frame of each program as PPM. `PS1_TTY_LINES`
//! sets how many TTY lines are printed per program (default 60).
//!
//! ```text
//! PS1_TESTEXE=/path/to/PSX/CPUTest cargo test -p emu_ps1 --release \
//!     --test testexe_harness -- --ignored --nocapture
//! ```

use emu_core::System;
use emu_ps1::Ps1System;
use std::path::{Path, PathBuf};

/// Pad 1 buttons to hold at `frame`, from `PS1_PAD="from-to:mask;..."`
/// (mask in hex, bits as in `emu_ps1::pad::buttons`).
fn pad_script() -> Vec<(u32, u32, u16)> {
    std::env::var("PS1_PAD")
        .unwrap_or_default()
        .split(';')
        .filter_map(|e| {
            let (range, mask) = e.split_once(':')?;
            let (a, b) = range.split_once('-')?;
            Some((
                a.trim().parse().ok()?,
                b.trim().parse().ok()?,
                u16::from_str_radix(mask.trim().trim_start_matches("0x"), 16).ok()?,
            ))
        })
        .collect()
}

fn apply_pad(sys: &mut Ps1System, script: &[(u32, u32, u16)], frame: u32) {
    let buttons = script
        .iter()
        .filter(|(a, b, _)| (*a..=*b).contains(&frame))
        .fold(0, |m, (_, _, x)| m | x);
    sys.set_pad_input(
        0,
        emu_ps1::pad::PadInput {
            buttons,
            ..Default::default()
        },
    );
}

fn collect(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_dir() {
        let mut entries: Vec<_> = std::fs::read_dir(path)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        entries.sort();
        for e in entries {
            collect(&e, out);
        }
    } else if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        out.push(path.to_path_buf());
    }
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Pass,
    Fail,
    Unknown,
}

/// Count clearly red and clearly green pixels in the result column of a
/// krom test screen (PASS is drawn on green, FAIL on red, in the rightmost
/// 48 pixels below the header row).
fn colour_verdict(frame: &emu_core::types::Frame) -> (Verdict, usize, usize) {
    let mut red = 0;
    let mut green = 0;
    let (w, h) = (frame.width as usize, frame.height as usize);
    let x0 = w.saturating_sub(48);
    let y0 = h / 10;
    for y in y0..h {
        let p = frame.pixels[y * w + x0..(y + 1) * w].to_vec();
        for p in p {
            let r = (p >> 16) & 0xFF;
            let g = (p >> 8) & 0xFF;
            let b = p & 0xFF;
            if r > 0x80 && g < 0x40 && b < 0x40 {
                red += 1;
            } else if g > 0x80 && r < 0x40 && b < 0x40 {
                green += 1;
            }
        }
    }
    let v = if red > 0 {
        Verdict::Fail
    } else if green > 0 {
        Verdict::Pass
    } else {
        Verdict::Unknown
    };
    (v, red, green)
}

fn save_ppm(path: &Path, frame: &emu_core::types::Frame) {
    let mut out = format!("P6\n{} {}\n255\n", frame.width, frame.height).into_bytes();
    for &p in &frame.pixels {
        out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
    }
    let _ = std::fs::write(path, out);
}

/// Compare our TTY output against a reference log, line by line, ignoring
/// lines printed by the BIOS before the test starts. Returns (matching, total)
/// over the reference lines.
/// Collects SPU output when `PS1_WAV` names a .wav file to write.
struct WavDump {
    path: Option<PathBuf>,
    samples: Vec<i16>,
}

impl WavDump {
    fn from_env() -> Self {
        Self {
            path: std::env::var("PS1_WAV").ok().map(PathBuf::from),
            samples: Vec::new(),
        }
    }

    fn collect(&mut self, sys: &mut Ps1System) {
        let buffered = sys.audio_buffered_frames();
        let samples = sys.get_audio_samples(buffered);
        if self.path.is_some() {
            self.samples.extend(samples);
        }
    }

    fn finish(&self) {
        let Some(path) = &self.path else { return };
        let data_len = (self.samples.len() * 2) as u32;
        let mut out = Vec::with_capacity(44 + data_len as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&2u16.to_le_bytes()); // stereo
        out.extend_from_slice(&44100u32.to_le_bytes());
        out.extend_from_slice(&(44100u32 * 4).to_le_bytes());
        out.extend_from_slice(&4u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for s in &self.samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(path, out).expect("write PS1_WAV");
        let peak = self
            .samples
            .iter()
            .map(|s| s.unsigned_abs())
            .max()
            .unwrap_or(0);
        println!(
            "wav: {} ({} frames, peak {peak})",
            path.display(),
            self.samples.len() / 2
        );
    }
}

/// Save the full VRAM as a 1024x512 PPM (5-bit channels expanded by `<< 3`,
/// like JaCzekanski's vram.png dumps).
fn save_vram_ppm(path: &Path, vram: &[u16]) {
    let mut out = b"P6\n1024 512\n255\n".to_vec();
    for &p in vram {
        out.extend_from_slice(&[
            ((p & 31) << 3) as u8,
            (((p >> 5) & 31) << 3) as u8,
            (((p >> 10) & 31) << 3) as u8,
        ]);
    }
    let _ = std::fs::write(path, out);
}

fn compare_log(reference: &str, ours: &str) -> (usize, usize) {
    let norm = |l: &str| l.trim().to_string();
    let ours: Vec<String> = ours.lines().map(norm).collect();
    let refs: Vec<String> = reference
        .lines()
        .map(norm)
        .filter(|l| !l.is_empty())
        .collect();
    // Align on the first reference line
    let start = refs
        .first()
        .and_then(|first| ours.iter().position(|l| l == first))
        .unwrap_or(0);
    let ours: Vec<&String> = ours[start..].iter().filter(|l| !l.is_empty()).collect();
    let same = refs
        .iter()
        .zip(ours.iter())
        .filter(|(a, b)| *a == **b)
        .count();
    (same, refs.len())
}

#[test]
#[ignore]
fn testexe_harness() {
    let Ok(root) = std::env::var("PS1_TESTEXE") else {
        eprintln!("PS1_TESTEXE not set; skipping");
        return;
    };
    let frames: u32 = std::env::var("PS1_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(120);
    let bios = std::env::var("PS1_BIOS")
        .ok()
        .map(|p| std::fs::read(p).expect("read PS1_BIOS"));
    let shot_dir = std::env::var("PS1_SHOT_DIR").ok().map(PathBuf::from);

    let mut files = Vec::new();
    collect(Path::new(&root), &mut files);
    let (mut pass, mut fail, mut unknown) = (0, 0, 0);

    for file in &files {
        let data = std::fs::read(file).unwrap();
        let mut sys = Ps1System::new();
        if let Some(b) = &bios {
            sys.mount("bios", b).expect("mount bios");
        }
        if let Err(e) = sys.sideload_exe(&data) {
            println!("SKIP {} ({e})", file.display());
            continue;
        }
        let mut tty = String::new();
        let mut last = None;
        let script = pad_script();
        for frame in 0..frames {
            apply_pad(&mut sys, &script, frame);
            match sys.step_frame() {
                Ok(f) => last = Some(f),
                Err(e) => {
                    tty.push_str(&format!("\n[error: {e}]"));
                    break;
                }
            }
            tty.push_str(&sys.take_tty_output());
        }
        let frame = last.unwrap_or_else(|| emu_core::types::Frame::new(1, 1));
        if let Some(dir) = &shot_dir {
            let _ = std::fs::create_dir_all(dir);
            let name = file.file_stem().unwrap().to_string_lossy().to_string();
            save_ppm(&dir.join(format!("{name}.ppm")), &frame);
        }

        let tty_verdict = if tty.contains("FAIL") || tty.contains("fail") {
            Verdict::Fail
        } else if tty.contains("PASS") || tty.contains("pass") || tty.contains(" ok") {
            Verdict::Pass
        } else {
            Verdict::Unknown
        };
        // Reference TTY log from real hardware next to the executable
        // (JaCzekanski/ps1-tests ship one as psx.log).
        let log_match = file
            .parent()
            .map(|d| d.join("psx.log"))
            .filter(|p| p.exists())
            .map(|p| compare_log(&std::fs::read_to_string(p).unwrap_or_default(), &tty));
        let (colour, red, green) = colour_verdict(&frame);
        let verdict = if let Some((same, total)) = log_match {
            if same == total {
                Verdict::Pass
            } else {
                Verdict::Fail
            }
        } else if tty_verdict != Verdict::Unknown {
            tty_verdict
        } else {
            colour
        };
        match verdict {
            Verdict::Pass => pass += 1,
            Verdict::Fail => fail += 1,
            Verdict::Unknown => unknown += 1,
        }
        let detail = match log_match {
            Some((same, total)) => format!("psx.log lines matching: {same}/{total}"),
            None => format!("red={red} green={green}"),
        };
        let detail = format!("{detail}, pc={:08X}", sys.debug_pc());
        if let Some(dir) = std::env::var("PS1_VRAM_DIR").ok().map(PathBuf::from) {
            let _ = std::fs::create_dir_all(&dir);
            let name = file.file_stem().unwrap().to_string_lossy().to_string();
            save_vram_ppm(&dir.join(format!("{name}.ppm")), sys.vram());
        }
        println!(
            "{:?} {} ({detail})",
            verdict,
            file.strip_prefix(&root).unwrap_or(file).display()
        );
        if !tty.trim().is_empty() {
            let max = std::env::var("PS1_TTY_LINES")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(60);
            for line in tty.lines().take(max) {
                println!("    | {line}");
            }
        }
    }
    println!(
        "\nPS1 test executables: {pass} pass, {fail} fail, {unknown} unknown (of {})",
        files.len()
    );
}

/// Boot a disc image through the BIOS and print the debug TTY.
///
/// `PS1_DISC` is a .cue, .bin or .iso, `PS1_BIOS` is required. `PS1_FRAMES`
/// (default 600) and `PS1_SHOT_DIR` work as above; `PS1_SHOT_EVERY=n` also
/// saves a frame every n frames. A `psx.log` next to the disc image is
/// compared like for executables.
///
/// ```text
/// PS1_BIOS=scph1001.bin PS1_DISC=game.cue cargo test -p emu_ps1 --release \
///     --test testexe_harness disc_boot -- --ignored --nocapture
/// ```
#[test]
#[ignore]
fn disc_boot() {
    let (Ok(disc), Ok(bios)) = (std::env::var("PS1_DISC"), std::env::var("PS1_BIOS")) else {
        eprintln!("PS1_DISC and PS1_BIOS not set; skipping");
        return;
    };
    let frames: u32 = std::env::var("PS1_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(600);
    let mut sys = Ps1System::new();
    sys.mount("bios", &std::fs::read(bios).expect("read PS1_BIOS"))
        .expect("mount bios");
    let disc = Path::new(&disc);
    sys.insert_disc_path(disc).expect("open disc");
    sys.reset();
    let mut tty = String::new();
    let mut last = None;
    let script = pad_script();
    let mut wav = WavDump::from_env();
    let shot_dir = std::env::var("PS1_SHOT_DIR").ok().map(PathBuf::from);
    let every: u32 = std::env::var("PS1_SHOT_EVERY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let name = disc.file_stem().unwrap().to_string_lossy().to_string();
    for frame in 0..frames {
        apply_pad(&mut sys, &script, frame);
        let f = sys.step_frame().expect("step");
        wav.collect(&mut sys);
        tty.push_str(&sys.take_tty_output());
        if let Some(dir) = &shot_dir {
            if every > 0 && frame % every == 0 {
                let _ = std::fs::create_dir_all(dir);
                save_ppm(&dir.join(format!("{name}_{frame:05}.ppm")), &f);
                println!("frame {frame}: pc={:08X}", sys.debug_pc());
            }
        }
        last = Some(f);
    }
    wav.finish();
    for line in tty.lines() {
        println!("    | {line}");
    }
    if let Some(dir) = &shot_dir {
        let _ = std::fs::create_dir_all(dir);
        save_ppm(&dir.join(format!("{name}.ppm")), &last.unwrap());
    }
    if let Some(log) = disc
        .parent()
        .map(|d| d.join("psx.log"))
        .filter(|p| p.exists())
    {
        let (same, total) = compare_log(&std::fs::read_to_string(log).unwrap(), &tty);
        println!("psx.log lines matching: {same}/{total}");
    }
    println!("{}", sys.debug_summary());
}

/// Boot the BIOS with no disc (to its shell) and save screenshots.
/// `PS1_BIOS` required; `PS1_PAD`, `PS1_FRAMES` (default 900) and
/// `PS1_SHOT_DIR` work as above; `PS1_SHOT_EVERY=n` saves a frame every n
/// frames; `PS1_CARD1`/`PS1_CARD2` insert memory card images.
#[test]
#[ignore]
fn bios_shell() {
    let Ok(bios) = std::env::var("PS1_BIOS") else {
        eprintln!("PS1_BIOS not set; skipping");
        return;
    };
    let frames: u32 = std::env::var("PS1_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(900);
    let every: u32 = std::env::var("PS1_SHOT_EVERY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let dir = std::env::var("PS1_SHOT_DIR").ok().map(PathBuf::from);
    let mut sys = Ps1System::new();
    sys.mount("bios", &std::fs::read(bios).expect("read PS1_BIOS"))
        .expect("mount bios");
    for (slot, var) in ["PS1_CARD1", "PS1_CARD2"].iter().enumerate() {
        if let Ok(path) = std::env::var(var) {
            let image = std::fs::read(path).expect("read memory card");
            sys.mount(if slot == 0 { "memcard1" } else { "memcard2" }, &image)
                .expect("mount memory card");
        }
    }
    let script = pad_script();
    let mut wav = WavDump::from_env();
    for frame in 0..frames {
        apply_pad(&mut sys, &script, frame);
        let f = sys.step_frame().expect("step");
        wav.collect(&mut sys);
        if let Some(dir) = &dir {
            if (every > 0 && frame % every == 0) || frame + 1 == frames {
                let _ = std::fs::create_dir_all(dir);
                save_ppm(&dir.join(format!("shell_{frame:05}.ppm")), &f);
            }
        }
    }
    wav.finish();
    for slot in 0..2 {
        if let Some(card) = sys.memory_card(slot) {
            println!("card {slot}: dirty={}", card.dirty);
            if let Some(dir) = &dir {
                let _ = std::fs::write(dir.join(format!("card{}.mcr", slot + 1)), card.image());
            }
        }
    }
}

/// Save-state replay check: boot the BIOS (and `PS1_DISC` if set) for
/// `PS1_FRAMES` frames, save a state, run `PS1_REPLAY` frames (default 300,
/// with `PS1_PAD` input), load the state and run them again. Video, audio and
/// cycle counts must be identical.
#[test]
#[ignore]
fn save_state_replay() {
    let Ok(bios) = std::env::var("PS1_BIOS") else {
        eprintln!("PS1_BIOS not set; skipping");
        return;
    };
    let env_u32 = |k: &str, d: u32| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(d)
    };
    let frames = env_u32("PS1_FRAMES", 600);
    let replay = env_u32("PS1_REPLAY", 300);
    let mut sys = Ps1System::new();
    sys.mount("bios", &std::fs::read(bios).expect("read PS1_BIOS"))
        .expect("mount bios");
    if let Ok(disc) = std::env::var("PS1_DISC") {
        sys.insert_disc_path(Path::new(&disc)).expect("insert disc");
    }
    let script = pad_script();
    for frame in 0..frames {
        apply_pad(&mut sys, &script, frame);
        sys.step_frame().expect("step");
        let n = sys.audio_buffered_frames();
        sys.get_audio_samples(n);
    }
    let t = std::time::Instant::now();
    let text = serde_json::to_string(&sys.save_state()).expect("serialize");
    println!(
        "state: {} KiB, saved in {:?}",
        text.len() / 1024,
        t.elapsed()
    );
    let run = |sys: &mut Ps1System| {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |v: u64| hash = (hash ^ v).wrapping_mul(0x100_0000_01b3);
        for frame in frames..frames + replay {
            apply_pad(sys, &script, frame);
            let f = sys.step_frame().expect("step");
            f.pixels.iter().for_each(|&p| mix(p as u64));
            let n = sys.audio_buffered_frames();
            sys.get_audio_samples(n)
                .iter()
                .for_each(|&s| mix(s as u16 as u64));
        }
        (hash, sys.get_total_cycles(), sys.debug_pc())
    };
    let first = run(&mut sys);
    let t = std::time::Instant::now();
    let state: serde_json::Value = serde_json::from_str(&text).expect("parse");
    sys.load_state(&state).expect("load_state");
    println!("loaded in {:?}", t.elapsed());
    let second = run(&mut sys);
    println!("first {first:x?}\nsecond {second:x?}");
    assert_eq!(first, second, "replay after load_state differs");
}

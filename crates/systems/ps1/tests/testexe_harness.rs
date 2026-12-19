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
//! (default 120). `PS1_SHOT_DIR` saves the last frame of each program as PPM.
//!
//! ```text
//! PS1_TESTEXE=/path/to/PSX/CPUTest cargo test -p emu_ps1 --release \
//!     --test testexe_harness -- --ignored --nocapture
//! ```

use emu_core::System;
use emu_ps1::Ps1System;
use std::path::{Path, PathBuf};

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
        for _ in 0..frames {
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
        println!(
            "{:?} {} ({detail})",
            verdict,
            file.strip_prefix(&root).unwrap_or(file).display()
        );
        if !tty.trim().is_empty() {
            for line in tty.lines().take(60) {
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
/// (default 600) and `PS1_SHOT_DIR` work as above. A `psx.log` next to the
/// disc image is compared like for executables.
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
    for _ in 0..frames {
        last = Some(sys.step_frame().expect("step"));
        tty.push_str(&sys.take_tty_output());
    }
    for line in tty.lines() {
        println!("    | {line}");
    }
    if let Some(dir) = std::env::var("PS1_SHOT_DIR").ok().map(PathBuf::from) {
        let _ = std::fs::create_dir_all(&dir);
        let name = disc.file_stem().unwrap().to_string_lossy().to_string();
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
    println!("pc = {:08X}", sys.debug_pc());
}

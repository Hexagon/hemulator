//! Runs the test programs of the VICE project against the emulator.
//!
//! The programs and the ROMs are not part of this repository:
//!
//! ```text
//! svn export https://svn.code.sf.net/p/vice-emu/code/testprogs
//! cargo run --release -p emu_c64 --example testbench -- \
//!     --roms <dir> testprogs/testbench/x64sc-testlist.txt [filter...]
//! ```
//!
//! `--roms` names a directory with `kernal`, `basic` and `characters` images
//! (any file name that starts with these, or VICE's names). A test passes when
//! it reports success at $D7FF, or when its picture equals the reference.
//! With `--images <dir>` the pictures of failed tests are written there, and
//! `--all` prints the passed tests as well.

use emu_c64::{C64System, ExpansionKind, Model, Parts};
use emu_core::apu::mos_6581::Model as Sid;
use emu_core::mos_6526::Revision;
use emu_core::System;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

struct Test {
    dir: PathBuf,
    program: String,
    kind: String,
    cycles: u64,
    options: Vec<String>,
}

#[derive(PartialEq, Clone, Debug)]
enum Outcome {
    Pass,
    Fail(String),
    Skipped(String),
}

type Roms = Vec<(&'static str, Vec<u8>)>;

fn load_roms(dir: &Path) -> Roms {
    let find = |names: &[&str]| {
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .expect("ROM directory")
            .flatten()
            .map(|f| f.path())
            .collect();
        files.sort();
        names.iter().find_map(|name| {
            files
                .iter()
                .find(|f| f.file_name().unwrap().to_string_lossy().starts_with(name))
                .map(|f| std::fs::read(f).unwrap())
        })
    };
    [
        ("KERNAL", ["kernal-901227-03", "kernal"]),
        ("BASIC", ["basic-901226-01", "basic"]),
        ("Characters", ["chargen-901225-01", "char"]),
        ("Drive", ["dos1541-325302", "1541"]),
    ]
    .into_iter()
    .map(|(id, names)| (id, find(&names).unwrap_or_else(|| panic!("no {id} ROM"))))
    .collect()
}

fn parse(list: &Path) -> Vec<Test> {
    let base = list.parent().unwrap();
    std::fs::read_to_string(list)
        .expect("test list")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .filter_map(|line| {
            let mut fields = line.split(',').map(|f| f.trim().to_string());
            Some(Test {
                dir: base.join(fields.next()?),
                program: fields.next()?,
                kind: fields.next()?,
                cycles: fields.next()?.parse().ok()?,
                options: fields.filter(|f| !f.is_empty()).collect(),
            })
        })
        .collect()
}

fn has(test: &Test, option: &str) -> bool {
    test.options.iter().any(|o| o == option)
}

fn parts(test: &Test) -> Parts {
    let mut parts = Model::C64cPal.parts();
    let old = has(test, "vicii-old");
    let model = if has(test, "vicii-ntscold") {
        Model::C64OldNtsc
    } else {
        match (has(test, "vicii-ntsc"), old) {
            (false, false) => Model::C64cPal,
            (false, true) => Model::C64Pal,
            (true, false) => Model::C64cNtsc,
            (true, true) => Model::C64Ntsc,
        }
    };
    parts.vic = model.parts().vic;
    parts.mains_hz = model.parts().mains_hz;
    if has(test, "cia-old") {
        parts.cia = Revision::Mos6526;
    }
    if has(test, "sid-old") {
        parts.sid = Sid::Mos6581;
    }
    parts
}

fn parse_expansion(option: &str) -> Option<ExpansionKind> {
    let (reu, size) = match option.strip_prefix("reu") {
        Some(size) => (true, size),
        None => (false, option.strip_prefix("geo")?),
    };
    let unit = size.trim_start_matches(|c: char| c.is_ascii_digit());
    let number: usize = size[..size.len() - unit.len()].parse().ok()?;
    let kb = number * if unit == "m" { 1024 } else { 1 };
    Some(if reu {
        ExpansionKind::Reu(kb)
    } else {
        ExpansionKind::GeoRam(kb)
    })
}

fn expansion(test: &Test) -> ExpansionKind {
    let mut kinds = test.options.iter().filter_map(|o| parse_expansion(o));
    kinds.next().unwrap_or_default()
}

/// Put a machine into the state after switching it on, with BASIC ready.
/// Every variant is started only once.
fn boot(system: &mut C64System, parts: Parts, expansion: ExpansionKind, fresh: bool) {
    static STATES: Mutex<Vec<(Parts, serde_json::Value)>> = Mutex::new(Vec::new());
    system.set_parts(parts);
    system.set_expansion(expansion);
    if fresh || expansion != ExpansionKind::None {
        for _ in 0..150 {
            system.run_frame();
        }
        return;
    }
    let mut states = STATES.lock().unwrap();
    if let Some((_, state)) = states.iter().find(|(p, _)| *p == parts) {
        system.load_state(state).unwrap();
        return;
    }
    for _ in 0..150 {
        system.run_frame();
    }
    states.push((parts, system.save_state()));
}

fn reference(test: &Test, name: &str) -> Option<PathBuf> {
    let mut suffixes = Vec::new();
    if has(test, "vicii-ntscold") {
        suffixes.extend(["-ntscold"]);
    } else {
        let ntsc = has(test, "vicii-ntsc");
        suffixes.push(match (ntsc, has(test, "vicii-old")) {
            (false, true) => "-6569",
            (false, false) => "-8565",
            (true, true) => "-6567",
            (true, false) => "-8562",
        });
        if ntsc {
            suffixes.push("-ntsc");
        }
    }
    suffixes.push("");
    suffixes
        .iter()
        .map(|s| test.dir.join("references").join(format!("{name}{s}.png")))
        .find(|p| p.exists())
}

/// Read a picture as color numbers.
fn read_png(path: &Path) -> (usize, usize, Vec<u8>) {
    let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
    let mut decoder = png::Decoder::new(file);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().unwrap();
    let mut buffer = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buffer).unwrap();
    let step = info.color_type.samples();
    let colors = buffer[..info.buffer_size()]
        .chunks(step)
        .map(|p| {
            let distance = |color: u32| -> i32 {
                (0..3)
                    .map(|i| {
                        let channel = (color >> (16 - 8 * i)) as u8 as i32;
                        (channel - p[i.min(step - 1)] as i32).pow(2)
                    })
                    .sum()
            };
            (0..16)
                .min_by_key(|&c| distance(emu_c64::vic::PALETTE[c]))
                .unwrap() as u8
        })
        .collect();
    (info.width as usize, info.height as usize, colors)
}

fn write_png(path: &Path, width: usize, colors: &[u8]) {
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut encoder = png::Encoder::new(file, width as u32, (colors.len() / width) as u32);
    encoder.set_color(png::ColorType::Rgb);
    let data: Vec<u8> = colors
        .iter()
        .flat_map(|&c| emu_c64::vic::PALETTE[c as usize & 15].to_be_bytes()[1..].to_vec())
        .collect();
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&data)
        .unwrap();
}

fn run(test: &Test, roms: &Roms, images: Option<&Path>) -> Outcome {
    let mut system = C64System::new();
    for (id, data) in roms {
        system.mount(id, data).unwrap();
    }
    let uses_drive = test.options.iter().any(|o| o.starts_with("mount"))
        || ["/drive", "/fuxxortest", "/autostart"]
            .iter()
            .any(|name| test.dir.to_string_lossy().contains(name));
    if !uses_drive {
        system.unmount("Drive").unwrap();
    }
    boot(&mut system, parts(test), expansion(test), uses_drive);
    let mut name = test.program.clone();
    for option in &test.options {
        let (kind, value) = option.split_once(':').unwrap_or((option, ""));
        match kind {
            "vicii-pal" | "vicii-ntsc" | "vicii-ntscold" | "vicii-old" | "vicii-new"
            | "cia-old" | "cia-new" | "sid-old" | "sid-new" | "comment" | "warn" | "expect"
            | "vicii-screenshot" => {}
            "mountcrt" => {
                let data = std::fs::read(test.dir.join(value)).unwrap_or_default();
                if let Err(e) = system.mount("Cartridge", &data) {
                    return Outcome::Skipped(format!("{value}: {e}"));
                }
            }
            "mountd64" | "mountg64" | "mounttap" => {
                let point = if kind == "mounttap" { "Tape" } else { "Disk" };
                let data = std::fs::read(test.dir.join(value)).unwrap_or_default();
                if let Err(e) = system.mount(point, &data) {
                    return Outcome::Skipped(format!("{value}: {e}"));
                }
            }
            _ if parse_expansion(kind).is_some() => {}
            other => return Outcome::Skipped(format!("{other} {value}")),
        }
        if kind == "mountcrt" && name.is_empty() {
            name = value.to_string();
        }
    }
    if !test.program.is_empty() {
        let Ok(program) = std::fs::read(test.dir.join(&test.program)) else {
            return Outcome::Skipped("file missing".into());
        };
        system.run_program(&program).unwrap();
    }
    system.enable_debug_register();
    let start = system.get_total_cycles();
    let mut code = None;
    while code.is_none() && system.get_total_cycles() - start < test.cycles {
        for _ in 0..1000 {
            system.step_program();
        }
        code = system.debug_register();
    }

    let result = if test.kind == "screenshot" {
        let Some(path) = reference(test, &name) else {
            return Outcome::Skipped("no reference".into());
        };
        let colors = system.frame_colors();
        let (width, height, expected) = read_png(&path);
        let differences = expected.iter().zip(&colors).filter(|(a, b)| a != b).count();
        if expected.len() != colors.len() {
            Outcome::Fail(format!("reference is {width}x{height}"))
        } else if differences == 0 {
            Outcome::Pass
        } else {
            if let Some(dir) = images {
                let stem = format!("{}-{name}", test.dir.file_name().unwrap().to_string_lossy());
                write_png(&dir.join(format!("{stem}.png")), width, &colors);
                write_png(&dir.join(format!("{stem}.ref.png")), width, &expected);
            }
            Outcome::Fail(format!("{differences} pixels, exit code {code:x?}"))
        }
    } else {
        match code {
            Some(0) => Outcome::Pass,
            Some(code) => {
                if let Some(dir) = images {
                    let stem =
                        format!("{}-{name}", test.dir.file_name().unwrap().to_string_lossy());
                    system.run_frame();
                    system.run_frame();
                    write_png(
                        &dir.join(format!("{stem}.png")),
                        emu_c64::vic::FRAME_WIDTH,
                        &system.frame_colors(),
                    );
                }
                Outcome::Fail(format!("exit code {code:02x}"))
            }
            None => Outcome::Fail(format!("timeout, {}", system.describe_cpu())),
        }
    };
    if has(test, "expect:error") || has(test, "expect:timeout") {
        return match result {
            Outcome::Fail(_) => Outcome::Pass,
            Outcome::Pass => Outcome::Fail("should have failed".into()),
            other => other,
        };
    }
    result
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut roms, mut images, mut list, mut all) = (None, None, None, false);
    let mut filters = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--roms" => roms = args.next(),
            "--images" => images = args.next().map(PathBuf::from),
            "--all" => all = true,
            _ if list.is_none() => list = Some(arg),
            _ => filters.push(arg),
        }
    }
    let roms = load_roms(Path::new(&roms.expect("--roms <dir>")));
    if let Some(dir) = &images {
        std::fs::create_dir_all(dir).unwrap();
    }
    let label = |t: &Test| {
        let dir = t.dir.to_string_lossy().replace("//", "/");
        let dir = dir.rsplit("../").next().unwrap_or("").to_string();
        let dir = dir.rsplit("/./").next().unwrap_or("").to_string();
        format!(
            "{}/{} {}",
            dir.trim_end_matches('/'),
            t.program,
            t.options.join(",")
        )
    };
    let tests: Vec<Test> = parse(Path::new(&list.expect("test list")))
        .into_iter()
        .filter(|t| t.kind == "exitcode" || t.kind == "screenshot")
        .filter(|t| filters.is_empty() || filters.iter().any(|f| label(t).contains(f.as_str())))
        .collect();

    let next = AtomicUsize::new(0);
    let counts = Mutex::new([0; 3]);
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(1, |n| n.get()) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(test) = tests.get(i) else { break };
                let outcome = run(test, &roms, images.as_deref());
                let mut counts = counts.lock().unwrap();
                match outcome {
                    Outcome::Pass => {
                        counts[0] += 1;
                        if all {
                            println!("pass {}", label(test));
                        }
                    }
                    Outcome::Fail(why) => {
                        counts[1] += 1;
                        println!("FAIL {} ({why})", label(test));
                    }
                    Outcome::Skipped(why) => {
                        counts[2] += 1;
                        println!("skip {} ({why})", label(test));
                    }
                }
            });
        }
    });
    let [passed, failed, skipped] = counts.into_inner().unwrap();
    println!("{passed} passed, {failed} failed, {skipped} skipped");
}

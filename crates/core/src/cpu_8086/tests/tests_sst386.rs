//! 80386 conformance against the SingleStepTests 80386 suite
//! (<https://github.com/SingleStepTests/80386>, captured from a real 386EX).
//!
//! The suite is large (about 580 MB for real mode) and is not part of this
//! repository. Run it on demand:
//!
//! ```text
//! git clone --depth 1 --filter=blob:none --sparse https://github.com/SingleStepTests/80386
//! (cd 80386 && git sparse-checkout set v1_ex_real_mode revocation_list.txt)
//! SST386_DIR=80386/v1_ex_real_mode cargo test -p emu_core --release sst386 -- --ignored --nocapture
//! ```
//!
//! Optional: `SST386_FILTER=66` (only files whose name starts with it),
//! `SST386_VERBOSE=n` (print the first n failures of each file),
//! `SST386_MAX=n` (tests per file), `SST386_FAST=1` (use `Cpu8086::run`).
//!
//! Each test is one instruction followed by HLT. The initial registers and
//! RAM are loaded, the instruction is run, and the final registers (with the
//! undefined-flag masks the file provides) and RAM are compared. When the
//! instruction transfers control (jump, exception), the capture hardware
//! injected HLT at the target, so the run stops there and counts the HLT as
//! executed.

use crate::code_watch::CodeWatch;
use crate::cpu_8086::{Cpu8086, CpuModel, Memory8086};
use std::collections::HashMap;
use std::io::Read;

struct SparseMem {
    data: HashMap<u32, u8>,
    /// Instead of `data`, for `Cpu8086::run` (`SST386_FAST`)
    ram: Vec<u8>,
    watch: CodeWatch,
}

impl Memory8086 for SparseMem {
    fn read(&self, addr: u32) -> u8 {
        // the 386EX in the capture rig decodes 24 address lines
        match self.ram.get((addr & 0xFF_FFFF) as usize) {
            Some(v) => *v,
            None => *self.data.get(&(addr & 0xFF_FFFF)).unwrap_or(&0),
        }
    }
    fn write(&mut self, addr: u32, val: u8) {
        match self.ram.get_mut((addr & 0xFF_FFFF) as usize) {
            Some(v) => {
                *v = val;
                self.watch.written((addr & 0xFF_FFFF) as usize);
            }
            None => {
                self.data.insert(addr & 0xFF_FFFF, val);
            }
        }
    }
    fn ram(&self) -> &[u8] {
        &self.ram
    }
    fn ram_mut(&mut self) -> &mut [u8] {
        &mut self.ram
    }
    fn ram_page(&self, addr: u32) -> Option<u32> {
        Some(addr & 0xFF_F000)
    }
    fn code_watch(&mut self) -> Option<&mut CodeWatch> {
        Some(&mut self.watch)
    }
}

/// Register order of the RG32/RM32 chunks
const R_EAX: usize = 2;
const R_EIP: usize = 16;
const R_EFLAGS: usize = 17;
const REG_NAMES: [&str; 20] = [
    "cr0", "cr3", "eax", "ebx", "ecx", "edx", "esi", "edi", "ebp", "esp", "cs", "ds", "es", "fs",
    "gs", "ss", "eip", "eflags", "dr6", "dr7",
];

#[derive(Default, Clone)]
struct State {
    regs: [Option<u32>; 20],
    masks: [Option<u32>; 20],
    ram: Vec<(u32, u8)>,
}

#[derive(Default)]
struct Test {
    name: String,
    bytes: Vec<u8>,
    init: State,
    fina: State,
    hash: String,
}

fn chunks(mut d: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut out = Vec::new();
    while d.len() >= 8 {
        let id = &d[0..4];
        let len = u32::from_le_bytes(d[4..8].try_into().unwrap()) as usize;
        let end = (8 + len).min(d.len());
        out.push((id, &d[8..end]));
        d = &d[end..];
    }
    out
}

fn u32_at(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}

fn parse_regs(p: &[u8]) -> [Option<u32>; 20] {
    let mut r = [None; 20];
    let mask = u32_at(p, 0);
    let mut o = 4;
    for (i, slot) in r.iter_mut().enumerate() {
        if mask & (1 << i) != 0 {
            *slot = Some(u32_at(p, o));
            o += 4;
        }
    }
    r
}

fn parse_state(p: &[u8]) -> State {
    let mut s = State::default();
    for (id, c) in chunks(p) {
        match id {
            b"RG32" => s.regs = parse_regs(c),
            b"RM32" => s.masks = parse_regs(c),
            b"RAM " => {
                let n = u32_at(c, 0) as usize;
                s.ram = (0..n)
                    .map(|i| (u32_at(c, 4 + i * 5), c[8 + i * 5]))
                    .collect();
            }
            _ => {}
        }
    }
    s
}

fn parse_file(data: &[u8]) -> (Vec<Test>, [Option<u32>; 20]) {
    let mut tests = Vec::new();
    let mut file_masks = [None; 20];
    for (id, p) in chunks(data) {
        match id {
            b"RM32" => file_masks = parse_regs(p),
            b"TEST" => {
                let mut t = Test::default();
                for (sid, c) in chunks(&p[4..]) {
                    match sid {
                        b"NAME" => {
                            let n = u32_at(c, 0) as usize;
                            t.name = String::from_utf8_lossy(&c[4..4 + n]).into_owned();
                        }
                        b"BYTS" => {
                            let n = u32_at(c, 0) as usize;
                            t.bytes = c[4..4 + n].to_vec();
                        }
                        b"INIT" => t.init = parse_state(c),
                        b"FINA" => t.fina = parse_state(c),
                        b"HASH" => t.hash = c.iter().map(|b| format!("{:02x}", b)).collect(),
                        _ => {}
                    }
                }
                tests.push(t);
            }
            _ => {}
        }
    }
    (tests, file_masks)
}

fn get_reg(cpu: &Cpu8086<SparseMem>, i: usize) -> u32 {
    match i {
        2 => cpu.ax,
        3 => cpu.bx,
        4 => cpu.cx,
        5 => cpu.dx,
        6 => cpu.si,
        7 => cpu.di,
        8 => cpu.bp,
        9 => cpu.sp,
        10 => cpu.cs as u32,
        11 => cpu.ds as u32,
        12 => cpu.es as u32,
        13 => cpu.fs as u32,
        14 => cpu.gs as u32,
        15 => cpu.ss as u32,
        16 => cpu.ip,
        17 => cpu.flags,
        _ => 0,
    }
}

fn set_reg(cpu: &mut Cpu8086<SparseMem>, i: usize, v: u32) {
    match i {
        2 => cpu.ax = v,
        3 => cpu.bx = v,
        4 => cpu.cx = v,
        5 => cpu.dx = v,
        6 => cpu.si = v,
        7 => cpu.di = v,
        8 => cpu.bp = v,
        9 => cpu.sp = v,
        10 => cpu.cs = v as u16,
        11 => cpu.ds = v as u16,
        12 => cpu.es = v as u16,
        13 => cpu.fs = v as u16,
        14 => cpu.gs = v as u16,
        15 => cpu.ss = v as u16,
        16 => cpu.ip = v,
        17 => cpu.flags = v,
        _ => {}
    }
}

/// Flags the comparison looks at (reserved bits excluded)
const FLAG_BITS: u32 = 0x0003_7FD5;

const CF: u32 = 0x001;
const PF: u32 = 0x004;
const AF: u32 = 0x010;
const ZF: u32 = 0x040;
const SF: u32 = 0x080;
const OF: u32 = 0x800;

/// Flags the Intel 80386 Programmer's Reference Manual documents as
/// undefined after the instruction. The real chip leaves deterministic
/// values there, but software cannot rely on them, so they are skipped
/// unless `SST386_STRICT` is set.
fn undefined_flags(name: &str) -> u32 {
    // the mnemonic is the first word after any prefixes
    let m = name
        .split_whitespace()
        .find(|w| !matches!(*w, "lock" | "rep" | "repe" | "repne" | "repz" | "repnz"))
        .unwrap_or("");
    match m {
        "rol" | "ror" | "rcl" | "rcr" | "shl" | "sal" | "shr" | "sar" | "shld" | "shrd" => OF | AF,
        "bt" | "bts" | "btr" | "btc" => OF | SF | ZF | AF | PF,
        "bsf" | "bsr" => CF | OF | SF | AF | PF,
        "mul" | "imul" => SF | ZF | AF | PF,
        "div" | "idiv" => CF | PF | AF | ZF | SF | OF,
        "aaa" | "aas" => OF | SF | ZF | PF,
        "aam" | "aad" => OF | AF | CF,
        "daa" | "das" => OF,
        "and" | "or" | "xor" | "test" => AF,
        _ => 0,
    }
}

/// Run one test; returns a description of the first difference
fn run_test(t: &Test, file_masks: &[Option<u32>; 20], ram: &mut Vec<u8>) -> Result<(), String> {
    let mut mem = SparseMem {
        data: HashMap::new(),
        watch: CodeWatch::new(ram.len()),
        ram: std::mem::take(ram),
    };
    for &(a, v) in &t.init.ram {
        mem.write(a, v);
    }
    let mut cpu = Cpu8086::with_model(mem, CpuModel::Intel80386);
    for i in R_EAX..=R_EFLAGS {
        if let Some(v) = t.init.regs[i] {
            set_reg(&mut cpu, i, v);
        }
    }
    cpu.flags = (cpu.flags & FLAG_BITS) | 0x2;
    cpu.reset_segment_caches();

    let lin = |cpu: &Cpu8086<SparseMem>| ((cpu.cs as u32) << 4).wrapping_add(cpu.ip & 0xFFFF);
    let start = lin(&cpu);
    let hlt_at = start.wrapping_add(t.bytes.len() as u32 - 1);
    let mut steps = 0;
    loop {
        if cpu.run(1) == 0 {
            cpu.step();
        }
        steps += 1;
        if cpu.is_halted() || cpu.is_shutdown() {
            break;
        }
        let at = lin(&cpu);
        if at == hlt_at {
            continue; // the HLT that ends the test runs next
        }
        if at == start && steps < 1000 {
            continue; // REP string instruction still iterating
        }
        // control left the instruction: the rig executed HLT at the target
        cpu.ip = cpu.ip.wrapping_add(1);
        break;
    }

    let mut diffs = Vec::new();
    for i in R_EAX..=R_EFLAGS {
        let expected = match t.fina.regs[i].or(t.init.regs[i]) {
            Some(v) => v,
            None => continue,
        };
        let mut mask = t.fina.masks[i].or(file_masks[i]).unwrap_or(0xFFFF_FFFF);
        if (10..=15).contains(&i) {
            mask &= 0xFFFF;
        }
        if i == R_EFLAGS {
            mask &= FLAG_BITS;
            if std::env::var("SST386_STRICT").is_err() {
                mask &= !undefined_flags(&t.name);
            }
        }
        if i == R_EIP {
            mask &= 0xFFFF;
        }
        let got = get_reg(&cpu, i);
        if (got ^ expected) & mask != 0 {
            diffs.push(format!(
                "{}: got {:08X} want {:08X} (mask {:08X})",
                REG_NAMES[i], got, expected, mask
            ));
        }
    }
    for &(a, v) in &t.fina.ram {
        let got = cpu.memory.read(a);
        if got != v {
            diffs.push(format!("ram[{:06X}]: got {:02X} want {:02X}", a, got, v));
        }
    }
    // Clear what the test used, for the next one
    for &(a, _) in t.init.ram.iter().chain(&t.fina.ram) {
        cpu.memory.write(a, 0);
    }
    *ram = std::mem::take(&mut cpu.memory.ram);
    if diffs.is_empty() {
        Ok(())
    } else {
        Err(diffs.join(", "))
    }
}

fn read_moo(path: &std::path::Path) -> Vec<u8> {
    let raw = std::fs::read(path).unwrap();
    if raw.starts_with(&[0x1F, 0x8B]) {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&raw[..])
            .read_to_end(&mut out)
            .unwrap();
        out
    } else {
        raw
    }
}

#[test]
#[ignore = "needs the external SingleStepTests 80386 suite (SST386_DIR)"]
fn sst386_real_mode() {
    // deep prefix chains recurse in the decoder; give the runner room
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(run_suite)
        .unwrap()
        .join()
        .unwrap();
}

fn run_suite() {
    let Ok(dir) = std::env::var("SST386_DIR") else {
        eprintln!("SST386_DIR not set; skipping");
        return;
    };
    let filter = std::env::var("SST386_FILTER").unwrap_or_default();
    let verbose: usize = std::env::var("SST386_VERBOSE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let max: usize = std::env::var("SST386_MAX")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(usize::MAX);
    let dir = std::path::Path::new(&dir);
    let revoked: std::collections::HashSet<String> =
        std::fs::read_to_string(dir.join("../revocation_list.txt"))
            .unwrap_or_default()
            .lines()
            .map(|l| l.trim().to_lowercase())
            .collect();
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            n.contains(".MOO") && n.starts_with(&filter)
        })
        .collect();
    files.sort();
    let mut ram = match std::env::var("SST386_FAST") {
        Ok(_) => vec![0; 1 << 24],
        Err(_) => Vec::new(),
    };
    let (mut total, mut failed) = (0usize, 0usize);
    let mut bad_files = Vec::new();
    for path in files {
        let (tests, masks) = parse_file(&read_moo(&path));
        let mut fails = 0;
        let mut shown = 0;
        let mut count = 0;
        for t in tests
            .iter()
            .filter(|t| !revoked.contains(&t.hash))
            .take(max)
        {
            count += 1;
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_test(t, &masks, &mut ram)
            }))
            .unwrap_or_else(|_| Err("panic".into()));
            if let Err(e) = r {
                fails += 1;
                if shown < verbose {
                    shown += 1;
                    let bytes: Vec<String> = t.bytes.iter().map(|b| format!("{:02X}", b)).collect();
                    eprintln!("  {} [{}]: {}", t.name, bytes.join(" "), e);
                }
            }
        }
        total += count;
        failed += fails;
        let name = path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .replace(".MOO.gz", "");
        if fails > 0 {
            eprintln!("{:<12} {:>5}/{:<5} failed", name, fails, count);
            bad_files.push(name);
        }
    }
    eprintln!(
        "SST386 real mode: {} tests, {} failed, {} files with failures",
        total,
        failed,
        bad_files.len()
    );
}

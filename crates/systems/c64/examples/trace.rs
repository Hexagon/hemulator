use emu_c64::*;
use emu_core::System;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let d = "/home/user/ref/vice-3.10/data/C64/";
    let mut s = C64System::with_model(Model::C64cPal);
    for (i, f) in [
        ("KERNAL", "kernal-901227-03.bin"),
        ("BASIC", "basic-901226-01.bin"),
        ("Characters", "chargen-901225-01.bin"),
    ] {
        s.mount(i, &std::fs::read(format!("{d}{f}")).unwrap())
            .unwrap();
    }
    s.mount("Cartridge", &std::fs::read(&a[1]).unwrap())
        .unwrap();
    let from: u64 = a[2].parse().unwrap();
    let n: usize = a[3].parse().unwrap();
    let mut last = vec![];
    while s.get_total_cycles() < from {
        s.step_program();
    }
    for _ in 0..n {
        last.push(format!("{} {}", s.get_total_cycles(), s.describe_cpu()));
        s.step_program();
    }
    if a.len() > 4 {
        let c = s.frame_colors();
        let mut o = format!("P6 384 {} 255\n", c.len() / 384).into_bytes();
        for p in c {
            o.extend(&vic::PALETTE[p as usize].to_be_bytes()[1..]);
        }
        std::fs::write(&a[4], o).unwrap();
    }
    println!("{}", last.join("\n"));
}

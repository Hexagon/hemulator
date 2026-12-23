use emu_c64::C64System;
use emu_core::System;
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let mut s = C64System::new();
    for (id, f) in [
        ("KERNAL", "kernal-901227-03.bin"),
        ("BASIC", "basic-901226-01.bin"),
        ("Characters", "chargen-901225-01.bin"),
    ] {
        s.mount(id, &std::fs::read(format!("{dir}/{f}")).unwrap())
            .unwrap();
    }
    let t = std::time::Instant::now();
    for _ in 0..1000 {
        s.run_frame();
    }
    println!("{:.1} fps", 1000.0 / t.elapsed().as_secs_f64());
}

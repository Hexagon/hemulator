use emu_core::apu::mos_6581::*;
use emu_core::mos_6526::*;
fn main() {
    let mut s = Sid::new(Model::Mos6581, 985248);
    s.write(24, 15);
    s.write(5, 0x22);
    s.write(6, 0xf2);
    s.write(1, 0x20);
    s.write(4, 0x21);
    let t = std::time::Instant::now();
    for _ in 0..10_000_000 {
        s.tick();
    }
    println!("sid {} ns", t.elapsed().as_nanos() as f64 / 1e7);
    println!("{}", s.take_samples(9).len());
    let mut c = Mos6526::new(Revision::Mos6526);
    c.write(14, 1);
    let t = std::time::Instant::now();
    for _ in 0..10_000_000 {
        c.tick();
    }
    println!(
        "cia {} ns {}",
        t.elapsed().as_nanos() as f64 / 1e7,
        c.peek(4)
    );
}

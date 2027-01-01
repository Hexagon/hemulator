//! How fast a Voodoo2 draws with the processor and with the graphics card of the computer.
//!
//! `cargo run --release -p emu_core --features gpu --example voodoo_speed`
//!
//! Each picture has 640 x 480 pixels with depth, two bilinear textures, fog and blending,
//! and is shown at the end, as in a game.

use emu_core::voodoo::{Model, Voodoo};
use emu_gpu::{Gpu, Kind};
use std::sync::Arc;
use std::time::{Duration, Instant};

const REGISTERS: [(u32, u32); 15] = [
    (0x210, 0x411),           // fbiInit0: takes the monitor
    (0x214, 0xA << 4),        // fbiInit1: lines of 640 pixels
    (0x218, 150 << 11),       // fbiInit2: size of a buffer
    (0x21C, 479 << 22),       // fbiInit3: height
    (0x20C, 480 << 16 | 639), // videoDimensions
    (0x220, 703 << 16 | 95),
    (0x224, 523 << 16 | 2),
    (0x118, 640), // clip rectangle
    (0x11C, 480),
    (0x104, 1 | 1 << 2 | 1 << 5 | 1 << 27), // fbzColorPath: the texture
    (0x108, 1),                             // fogMode
    (0x10C, 1 << 4 | 1 << 8 | 5 << 12),     // alphaMode: blend by alpha
    (0x110, 1 | 1 << 4 | 7 << 5 | 1 << 8 | 3 << 9), // fbzMode
    // Textures: perspective, bilinear, 8 bits
    (0xB00, 7 | 1 << 12 | 1 << 18 | 1 << 21 | 1 << 27),
    (0x1300, 7 | 1 << 12 | 1 << 18 | 1 << 21 | 1 << 27),
];

fn set(card: &mut Voodoo, offset: u32, value: u32) {
    for (i, byte) in (0..).zip(value.to_le_bytes()) {
        card.write(offset + i, byte);
    }
}

/// Draw layers of `size` x `size` squares over the whole picture
fn picture(card: &mut Voodoo, size: u32, layers: u32) {
    for layer in 0..layers {
        for y in (0..480).step_by(size as usize) {
            for x in (0..640).step_by(size as usize) {
                let (left, top) = (x * 16, y * 16);
                let (right, bottom) = (left + size * 16, top + size * 16);
                for corners in [
                    [left, top, right, top, left, bottom],
                    [right, top, right, bottom, left, bottom],
                ] {
                    for (i, value) in (0..).zip(corners) {
                        set(card, 8 + i * 4, value);
                    }
                    set(card, 0x2C, layer << 20);
                    set(card, 0x30, 0x80 << 12);
                    // S and T change by one texel, and W is nearly 1
                    for (register, value) in [
                        (0x34, x << 18),
                        (0x38, y << 18),
                        (0x3C, 1 << 30),
                        (0x54, 1 << 18),
                        (0x78, 1 << 18),
                    ] {
                        set(card, register, value);
                    }
                    set(card, 0x80, 0);
                }
            }
        }
    }
}

fn measure(name: &str, card: &mut Voodoo, size: u32, layers: u32, offered: Option<&Arc<Gpu>>) {
    let mut out = Vec::new();
    let mut pictures = 0;
    picture(card, size, layers);
    card.render(&mut out);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        if let Some(gpu) = offered {
            card.offer_gpu(Some(gpu.clone()));
        }
        picture(card, size, layers);
        card.render(&mut out);
        pictures += 1;
    }
    let time = start.elapsed().as_secs_f64();
    let pixels = f64::from(640 * 480 * layers * pictures) / time / 1e6;
    let rate = f64::from(pictures) / time;
    println!(
        "{name}: {layers} layers of {size} pixels: {rate:.0} pictures/s, {pixels:.0} Mpixel/s"
    );
    assert!(
        out.iter().any(|pixel| pixel << 8 != 0),
        "The picture is black"
    );
}

fn main() {
    let gpu = Gpu::open(Kind::Any);
    match &gpu {
        Ok(gpu) => println!("Graphics card: {}", gpu.name()),
        Err(error) => println!("Graphics card: {error}"),
    }
    for (size, layers) in [(160, 1), (160, 4), (32, 4), (8, 2)] {
        for who in ["Processor", "Graphics card", "The faster one"] {
            let mut card = Voodoo::new(Model::Voodoo2);
            card.configured(3);
            for (offset, value) in REGISTERS {
                set(&mut card, offset, value);
            }
            for at in (0..0x2_0000).step_by(4) {
                set(&mut card, 0x80_0000 | at, at.wrapping_mul(0x9E37_79B9));
                set(&mut card, 0xA0_0000 | at, at.wrapping_mul(0x85EB_CA6B));
            }
            let mut offered = None;
            match (who, &gpu) {
                ("Processor", _) => {}
                ("Graphics card", Ok(gpu)) => card.set_gpu(Some(gpu.clone())),
                (_, Ok(gpu)) => offered = Some(gpu),
                _ => continue,
            }
            measure(&format!("{who:14}"), &mut card, size, layers, offered);
        }
    }
}

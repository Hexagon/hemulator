use super::*;
use crate::vga::Model;

fn sr(v: &mut Vga, index: u8, value: u8) {
    v.io_write(0x3C4, index);
    v.io_write(0x3C5, value);
}

fn gr(v: &mut Vga, index: u8, value: u8) {
    v.io_write(0x3CE, index);
    v.io_write(0x3CF, value);
}

fn cr(v: &mut Vga, index: u8, value: u8) {
    v.io_write(0x3D4, index);
    v.io_write(0x3D5, value);
}

/// 640x480 with 256 colors
fn packed() -> Vga {
    let mut v = Vga::with_model(Model::Gd5446);
    v.load_registers(
        0xE3,
        &[0x03, 0x01, 0xFF, 0x00, 0x0E],
        &[
            0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0x0B, 0x3E, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0xEA, 0x8C, 0xDF, 0x50, 0x00, 0xE7, 0x04, 0xE3, 0xFF,
        ],
        &[
            0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0x41, 0, 0x0F, 0, 0,
        ],
        &[0x00, 0x00, 0x00, 0x00, 0x00, 0x40, 0x05, 0x0F, 0xFF],
    );
    sr(&mut v, 0x07, 0x01);
    cr(&mut v, 0x1B, 0x22);
    for i in 0..64 {
        v.set_dac_entry(i, i, 0, 0);
    }
    v
}

fn picture(v: &Vga) -> (Vec<u32>, usize) {
    let mut pixels = Vec::new();
    let (width, _) = v.render(&mut pixels);
    (pixels, width)
}

fn hidden_dac(v: &mut Vga, value: u8) {
    v.io_read(0x3C8);
    for _ in 0..4 {
        v.io_read(0x3C6);
    }
    v.io_write(0x3C6, value);
}

/// Set the registers of the blitter that have three or two bytes
fn blit(v: &mut Vga, size: (u16, u16), to: u32, from: u32, pitches: (u16, u16)) {
    let words = [
        (0x20, size.0 - 1),
        (0x22, size.1 - 1),
        (0x24, pitches.0),
        (0x26, pitches.1),
        (0x28, to as u16),
        (0x2C, from as u16),
    ];
    for (index, value) in words {
        let [low, high] = value.to_le_bytes();
        gr(v, index, low);
        gr(v, index + 1, high);
    }
    gr(v, 0x2A, (to >> 16) as u8);
    gr(v, 0x2E, (from >> 16) as u8);
}

fn start(v: &mut Vga, mode: u8, rop: u8, extensions: u8) {
    gr(v, 0x30, mode);
    gr(v, 0x32, rop);
    gr(v, 0x33, extensions);
    gr(v, 0x31, 0x02);
}

#[test]
fn the_chip_identifies_itself() {
    let mut v = packed();
    v.io_write(0x3D4, 0x27);
    assert_eq!(v.io_read(0x3D5), 0xB8);
    sr(&mut v, 6, 0x12);
    assert_eq!(v.io_read(0x3C5), 0x12);
    sr(&mut v, 6, 0x00);
    assert_eq!(v.io_read(0x3C5), 0x0F);
    // A VGA has nothing there
    let mut v = Vga::new();
    v.io_write(0x3D4, 0x1B);
    assert_eq!(v.io_read(0x3D5), 0xFF);
}

#[test]
fn banks_and_linear_addresses_reach_the_same_memory() {
    let mut v = packed();
    gr(&mut v, 0x09, 0x10); // 64 KB with banks of 4 KB
    v.mem_write(0xA0005, 0x11);
    assert_eq!(v.linear_read(0x10005), 0x11);
    gr(&mut v, 0x0B, 0x21); // two windows, banks of 16 KB
    gr(&mut v, 0x0A, 0x80); // 2 MB
    v.linear_write(0x20_0007, 0x22);
    assert_eq!(v.mem_read(0xA8007), Some(0x22));
    // Apertures that swap bytes
    assert_eq!(v.linear_read(0x40_0000 + 0x20_0006), 0x22);
    assert_eq!(v.linear_read(0x80_0000 + 0x20_0004), 0x22);
}

#[test]
fn shows_256_colors_and_pans() {
    let mut v = packed();
    assert_eq!(v.resolution(), (640, 480));
    v.linear_write(3 * 640 + 9, 63);
    let (pixels, width) = picture(&v);
    assert_eq!(pixels[3 * width + 9], 0xFFFF_0000);
    // Start address 1 MB, in dwords: bit 18 is CR1B bit 3
    cr(&mut v, 0x1B, 0x2A);
    v.linear_write(0x10_0000, 63);
    assert_eq!(picture(&v).0[0], 0xFFFF_0000);
}

#[test]
fn shows_true_color() {
    let mut v = packed();
    v.linear_write(2, 0xE0);
    v.linear_write(3, 0x07);
    sr(&mut v, 0x07, 0x07);
    hidden_dac(&mut v, 0xC1);
    assert_eq!(picture(&v).0[1], 0xFF00_FF00, "5:6:5");
    hidden_dac(&mut v, 0xF0);
    assert_eq!(picture(&v).0[1], 0xFF08_FF00, "5:5:5");
    sr(&mut v, 0x07, 0x05);
    hidden_dac(&mut v, 0xC5);
    assert_eq!(picture(&v).0[0], 0xFFE0_0000, "24 bits");
    sr(&mut v, 0x07, 0x09);
    assert_eq!(picture(&v).0[0], 0xFFE0_0000, "32 bits");
    // The pixel mask is still there
    assert_eq!(v.io_read(0x3C6), 0xFF);
}

#[test]
fn write_modes_4_and_5_expand_bits() {
    let mut v = packed();
    gr(&mut v, 0x0B, 0x06);
    gr(&mut v, 0x00, 0x20);
    gr(&mut v, 0x01, 0x30);
    gr(&mut v, 0x05, 0x45);
    v.mem_write(0xA0001, 0xA0);
    gr(&mut v, 0x05, 0x44);
    v.mem_write(0xA0001, 0x01);
    gr(&mut v, 0x0B, 0);
    let bytes: Vec<u8> = (8..16).map(|i| v.linear_read(i)).collect();
    assert_eq!(bytes, [0x30, 0x20, 0x30, 0x20, 0x20, 0x20, 0x20, 0x30]);
}

#[test]
fn blits_on_the_screen() {
    let mut v = packed();
    for i in 0..4 {
        v.linear_write(i, 1 + i as u8);
        v.linear_write(100 + i, 5 + i as u8);
    }
    let read = |v: &Vga, at: u32| -> Vec<u8> { (at..at + 4).map(|i| v.linear_read(i)).collect() };
    blit(&mut v, (4, 2), 0x30_0000, 0, (50, 100));
    start(&mut v, 0, 0x0D, 0);
    assert_eq!(read(&v, 0x30_0000), [1, 2, 3, 4]);
    assert_eq!(read(&v, 0x30_0032), [5, 6, 7, 8]);
    // XOR with itself
    blit(&mut v, (4, 1), 100, 100, (0, 0));
    start(&mut v, 0, 0x59, 0);
    assert_eq!(read(&v, 100), [0; 4]);
    // Move to the right by one, backward from the last byte
    blit(&mut v, (3, 1), 3, 2, (0, 0));
    start(&mut v, 0x01, 0x0D, 0);
    assert_eq!(read(&v, 0), [1, 1, 2, 3]);
    assert_eq!(v.io_read(0x3CF) & 3, 0, "done");
}

#[test]
fn blits_from_the_cpu() {
    let mut v = packed();
    // Lines are padded to dwords
    blit(&mut v, (3, 2), 0, 0, (10, 0));
    start(&mut v, 0x04, 0x0D, 0);
    assert_eq!(v.io_read(0x3CF) & 3, 3);
    for i in 1..=8 {
        v.mem_write(0xA0000, i);
    }
    assert_eq!(v.io_read(0x3CF) & 3, 0);
    assert_eq!([v.linear_read(2), v.linear_read(3)], [3, 0]);
    assert_eq!([v.linear_read(10), v.linear_read(12)], [5, 7]);

    // Text: ten pixels from two bytes per line, the first one clipped
    gr(&mut v, 0x00, 0x20);
    gr(&mut v, 0x01, 0x30);
    gr(&mut v, 0x2F, 0x01);
    blit(&mut v, (10, 1), 100, 0, (0, 0));
    start(&mut v, 0x84, 0x0D, 0);
    v.linear_write(0, 0b1100_0000);
    v.linear_write(0, 0b0100_0000);
    let bytes: Vec<u8> = (100..110).map(|i| v.linear_read(i)).collect();
    assert_eq!(
        bytes,
        [0, 0x30, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x30]
    );
}

#[test]
fn fills_with_patterns_and_colors() {
    let mut v = packed();
    v.linear_write(0x1002, 0x80); // line 2 of the pattern
    gr(&mut v, 0x01, 0x34);
    gr(&mut v, 0x11, 0x12);
    blit(&mut v, (20, 1), 0, 0x1002, (0, 0));
    // Transparent, 16 bits per pixel
    start(&mut v, 0xD8, 0x0D, 0);
    let bytes: Vec<u8> = (0..20).map(|i| v.linear_read(i)).collect();
    assert_eq!(bytes[..3], [0x34, 0x12, 0]);
    assert_eq!(bytes[16..19], [0x34, 0x12, 0]);
    // The next line of the pattern is empty
    gr(&mut v, 0x28, 100);
    gr(&mut v, 0x31, 0x02);
    assert_eq!(v.linear_read(100), 0);
    // Solid
    blit(&mut v, (4, 2), 200, 0, (8, 0));
    start(&mut v, 0xD0, 0x0D, 0x04);
    let bytes: Vec<u8> = (200..212).map(|i| v.linear_read(i)).collect();
    assert_eq!(
        bytes,
        [0x34, 0x12, 0x34, 0x12, 0, 0, 0, 0, 0x34, 0x12, 0x34, 0x12]
    );
}

#[test]
fn memory_mapped_registers_start_by_themselves() {
    let mut v = packed();
    sr(&mut v, 0x17, 0x04);
    gr(&mut v, 0x31, 0x80);
    v.linear_write(50, 7);
    for (offset, value) in [
        (0x08, 0),
        (0x09, 0),
        (0x0A, 0),
        (0x0B, 0),
        (0x14, 50),
        (0x15, 0),
        (0x16, 0),
        (0x18, 0),
        (0x1A, 0x0D),
        (0x10, 60),
        (0x11, 0),
    ] {
        assert!(v.mem_write(0xB8000 + offset, value));
    }
    assert_eq!(v.linear_read(60), 0);
    v.mem_write(0xB8012, 0);
    assert_eq!(v.linear_read(60), 7);
    assert_eq!(v.mem_read(0xB8040), Some(0x80));
}

#[test]
fn cursor_covers_the_picture() {
    let mut v = packed();
    let pattern = MEMORY_SIZE as u32 - 0x4000 + 0x100;
    v.linear_write(pattern + 4, 0b0101_0000); // second line
    v.linear_write(pattern + 0x80 + 4, 0b0011_0000);
    sr(&mut v, 0x13, 1);
    sr(&mut v, 0x12, 0x03);
    v.io_write(0x3C8, 0x0F);
    for c in [0, 63, 0] {
        v.io_write(0x3C9, c);
    }
    sr(&mut v, 0x12, 0x01);
    // X = 10 (8 + 2), Y = 20 (16 + 4)
    sr(&mut v, 0x50, 1);
    sr(&mut v, 0x91, 2);
    let (pixels, width) = picture(&v);
    let row = &pixels[21 * width + 10..][..5];
    let black = 0xFF00_0000;
    assert_eq!(row, [black, 0xFFFF_FFFF, black, 0xFF00_FF00, black]);
    assert_eq!(v.dac_entry(15), (15, 0, 0));
}

#[test]
fn the_clock_sets_the_line_time() {
    let mut v = packed();
    v.io_write(0x3C2, 0xEF);
    // 14.318 MHz * 126 / 25 / 2 = 36.08 MHz for 800 dots
    let ns = v.line_ns().0;
    assert!((22_100..22_250).contains(&ns), "{ns}");
}

/// The mask has eight bits for the extended writes. The upper ones stay when
/// a program turns those off and writes a mask for four planes, so that
/// ordinary writes reach all pixels.
#[test]
fn plane_mask_keeps_its_upper_bits() {
    let mut v = packed();
    let fill = |v: &mut Vga| {
        for i in 0..8 {
            v.mem_write(0xA0000 + i, 9);
        }
        let row = (0..8)
            .map(|i| v.mem_read(0xA0000 + i).unwrap())
            .collect::<Vec<_>>();
        (0..8).for_each(|i| v.linear_write(i, 0));
        row
    };
    gr(&mut v, 0x0B, 0x04);
    sr(&mut v, 2, 0xFF);
    gr(&mut v, 0x0B, 0);
    sr(&mut v, 2, 0x0F);
    assert_eq!(v.io_read(0x3C5), 0x0F);
    gr(&mut v, 0x0B, 0x04);
    assert_eq!(v.io_read(0x3C5), 0xFF);
    assert_eq!(fill(&mut v), [9; 8]);
    // Now it protects bytes
    sr(&mut v, 2, 0x0F);
    assert_eq!(fill(&mut v), [0, 0, 0, 0, 9, 9, 9, 9]);
}

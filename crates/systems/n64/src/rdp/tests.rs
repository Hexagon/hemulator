//! RDP unit tests: commands are executed directly against a small RDRAM.

use super::*;

const RDRAM: usize = 1 << 20;

fn rdp() -> (Rdp, Vec<u8>) {
    (Rdp::new(), vec![0u8; RDRAM])
}

fn run(rdp: &mut Rdp, rdram: &mut [u8], cmds: &[u64]) {
    for &c in cmds {
        let w = [(c >> 32) as u32, c as u32];
        rdp.execute((w[0] >> 24) & 0x3F, &w, rdram);
    }
}

fn run_words(rdp: &mut Rdp, rdram: &mut [u8], w: &[u32]) {
    rdp.execute((w[0] >> 24) & 0x3F, w, rdram);
}

fn rd16(rdram: &[u8], addr: usize) -> u16 {
    u16::from_be_bytes([rdram[addr], rdram[addr + 1]])
}

fn rd32(rdram: &[u8], addr: usize) -> u32 {
    u32::from_be_bytes([
        rdram[addr],
        rdram[addr + 1],
        rdram[addr + 2],
        rdram[addr + 3],
    ])
}

const FB: u64 = 0x1000;

fn set_color_image(size: u64, width: u64) -> u64 {
    (0x3F << 56) | (size << 51) | ((width - 1) << 32) | FB
}

fn scissor(w: u64, h: u64) -> u64 {
    (0x2D << 56) | ((w << 2) << 12) | (h << 2)
}

fn other_modes(hi: u64, lo: u64) -> u64 {
    (0x2F << 56) | (hi << 32) | lo
}

/// FILL mode rectangle writes the fill colour (two 16-bit pixels per word).
#[test]
fn fill_rectangle_16bpp() {
    let (mut r, mut ram) = rdp();
    run(
        &mut r,
        &mut ram,
        &[
            set_color_image(2, 32),
            scissor(32, 32),
            other_modes(3 << 20, 0),    // cycle type = FILL
            (0x37 << 56) | 0xF801_07C1, // fill colour: red / green
            // FILL_RECTANGLE xl=7 yl=3 xh=2 yh=1 (10.2, inclusive)
            (0x36 << 56) | ((7 << 2) << 44) | ((3 << 2) << 32) | ((2 << 2) << 12) | (1 << 2),
        ],
    );
    let px = |x: usize, y: usize| rd16(&ram, FB as usize + (y * 32 + x) * 2);
    assert_eq!(px(2, 1), 0xF801, "even pixel takes upper half");
    assert_eq!(px(3, 1), 0x07C1, "odd pixel takes lower half");
    assert_eq!(px(7, 3), 0x07C1, "fill rect is inclusive");
    assert_eq!(px(1, 1), 0);
    assert_eq!(px(8, 1), 0);
    assert_eq!(px(2, 0), 0);
    assert_eq!(px(2, 4), 0);
}

#[test]
fn fill_rectangle_32bpp_respects_scissor() {
    let (mut r, mut ram) = rdp();
    run(
        &mut r,
        &mut ram,
        &[
            set_color_image(3, 16),
            scissor(4, 4),
            other_modes(3 << 20, 0),
            (0x37 << 56) | 0x1122_3344,
            (0x36 << 56) | ((15 << 2) << 44) | ((15 << 2) << 32),
        ],
    );
    let px = |x: usize, y: usize| rd32(&ram, FB as usize + (y * 16 + x) * 4);
    assert_eq!(px(0, 0), 0x1122_3344);
    assert_eq!(px(3, 3), 0x1122_3344);
    // Fill/copy spans are inclusive of the scissor's right edge (the
    // span end is clamped to XH, not XH-1), rows stop at YH.
    assert_eq!(px(5, 0), 0, "outside scissor");
    assert_eq!(px(0, 4), 0, "outside scissor");
}

/// A flat (1-cycle, combiner = primitive colour) triangle with real edge
/// coefficients covers exactly the expected pixels.
#[test]
fn flat_triangle_1cycle() {
    let (mut r, mut ram) = rdp();
    // Combiner: cycle 1 = (0 - 0) * 0 + PRIM for RGB and alpha.
    // rgb: a=Zero(15? use 8+), b=8 (zero), c=16 (zero), d=3 (prim)
    let combine: u64 = (0x3C << 56)
        | (15 << 52) | (31 << 47) | (7 << 44) | (7 << 41) // cycle 0
        | (15 << 37) | (31 << 32) // cycle 1 rgb a, c
        | (15 << 28) | (15 << 24) | (7 << 21) | (7 << 18) // b0, b1, alpha a1, alpha c1
        | (7 << 15) | (7 << 12) | (7 << 9) | (3 << 6) | (7 << 3) | 3;
    run(
        &mut r,
        &mut ram,
        &[
            set_color_image(3, 16),
            scissor(16, 16),
            other_modes(0, 0), // 1-cycle, blender pass-through
            combine,
            (0x3A << 56) | 0xFF00_00FF, // prim colour red
        ],
    );
    // Right-major (flip) rectangle-ish triangle: yh=0, ym=yl=8 (pixels),
    // xh=0, slope 0; xl=xm=8 slope 0 -> 8x8 square.
    let y = |v: i32| ((v * 4) as u32) & 0x3FFF;
    let x = |v: i32| (v << 16) as u32;
    let w = [
        (0x08 << 24) | (1 << 23) | y(8),
        (y(8) << 16) | y(0),
        x(8),
        0,
        x(0),
        0,
        x(8),
        0,
    ];
    run_words(&mut r, &mut ram, &w);
    let px = |x: usize, y: usize| rd32(&ram, FB as usize + (y * 16 + x) * 4);
    assert_eq!(px(0, 0) >> 8, 0xFF0000);
    assert_eq!(px(7, 7) >> 8, 0xFF0000);
    assert_eq!(px(8, 0), 0, "right edge is exclusive");
    assert_eq!(px(0, 8), 0, "bottom edge is exclusive");
}

/// LOAD_TILE + COPY-mode TEXTURE_RECTANGLE copies 16-bit texels.
#[test]
fn copy_mode_texture_rectangle() {
    let (mut r, mut ram) = rdp();
    let tex = 0x8_0000usize;
    for i in 0..16 {
        ram[tex + i * 2..tex + i * 2 + 2]
            .copy_from_slice(&((0x1001u16 + i as u16 * 2).to_be_bytes()));
    }
    run(
        &mut r,
        &mut ram,
        &[
            set_color_image(2, 32),
            scissor(32, 32),
            other_modes(2 << 20, 0), // COPY
            // SET_TEXTURE_IMAGE RGBA16, width 4
            (0x3D << 56) | (2 << 51) | (3 << 32) | tex as u64,
            // SET_TILE 0: RGBA16, line = 1 (8 bytes), tmem 0
            (0x35 << 56) | (2 << 51) | (1 << 41),
            // LOAD_TILE 0: s 0..3, t 0..3
            (0x34 << 56) | ((3 << 2) << 12) | (3 << 2),
            // SET_TILE_SIZE handled by LOAD_TILE
        ],
    );
    // TEXTURE_RECTANGLE xl=3,yl=3 (copy: inclusive), xh=0,yh=0, s=t=0,
    // dsdx = 4.0 (copy mode steps 4 texels), dtdy = 1.0
    let w = [
        (0x24 << 24) | ((3 << 2) << 12) | (3 << 2),
        0,
        0,
        (4 << 10 << 16) | (1 << 10),
    ];
    run_words(&mut r, &mut ram, &w);
    let px = |x: usize, y: usize| rd16(&ram, FB as usize + (y * 32 + x) * 2);
    for yy in 0..4 {
        for xx in 0..4 {
            assert_eq!(
                px(xx, yy),
                0x1001 + ((yy * 4 + xx) as u16) * 2,
                "texel {},{}",
                xx,
                yy
            );
        }
    }
    assert_eq!(px(4, 0), 0);
}

#[test]
fn z_compress_roundtrip_monotonic() {
    let mut last = -1;
    for z in (0..0x40000).step_by(97) {
        let c = super::raster::test_hooks::z_compress(z);
        let d = super::raster::test_hooks::z_decompress(c);
        assert!(d <= z, "decompressed {} > {}", d, z);
        assert!(c >= last);
        last = c;
    }
}

#[test]
fn set_other_modes_decodes_depth_flags() {
    let (mut r, mut ram) = rdp();
    run(&mut r, &mut ram, &[other_modes(0, (1 << 4) | (1 << 5))]);
    assert!(r.is_zbuffer_enabled());
    run(&mut r, &mut ram, &[other_modes(0, 0)]);
    assert!(!r.is_zbuffer_enabled());
}

#[test]
fn dpc_registers_masked() {
    let mut r = Rdp::new();
    r.write_register(0x00, 0x0012_3456);
    assert_eq!(r.read_register(0x00), 0x0012_3450);
}

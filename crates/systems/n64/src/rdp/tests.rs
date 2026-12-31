//! RDP unit tests: commands are executed directly against a small RDRAM.

use super::*;

const RDRAM: usize = 1 << 20;

fn rdp() -> (Renderer, Vec<u8>) {
    (Renderer::new(), vec![0u8; RDRAM])
}

fn run(rdp: &mut Renderer, rdram: &mut [u8], cmds: &[u64]) {
    for &c in cmds {
        let w = [(c >> 32) as u32, c as u32];
        rdp.execute((w[0] >> 24) & 0x3F, &w, rdram);
    }
}

fn run_words(rdp: &mut Renderer, rdram: &mut [u8], w: &[u32]) {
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

/// Loads of all kinds and sizes. `texture::apply_upload` compares the way
/// it goes with the general one when it is compiled for tests.
#[test]
fn quick_loads_do_the_same() {
    let (mut r, mut ram) = rdp();
    let mut seed = 1u64;
    let mut below = |n: u64| {
        seed = seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
        (seed >> 33) % n
    };
    for b in &mut ram {
        *b = below(256) as u8;
    }
    for n in 0..4000 {
        // Mostly the same size in RDRAM and TMEM, as games have it.
        let size = 1 + below(3);
        let tile_size = if n % 4 == 0 { below(4) } else { size };
        let format = if n % 16 == 0 { below(5) } else { 0 };
        let address = match below(8) {
            0 => below(1 << 20),
            1 => (1 << 20) - 8 * below(64),
            _ => below(1 << 16) * 8,
        };
        let (width, line, offset) = (1 + below(128), below(65), below(512));
        let image = 0x3D << 56 | size << 51 | (width - 1) << 32 | address;
        let tile = 0x35 << 56 | format << 53 | tile_size << 51 | line << 41 | offset << 32;
        let (s, t) = (below(64), below(64));
        let load = match below(3) {
            0 => {
                let texels = 1 + below(if n % 3 == 0 { 2048 } else { 256 });
                let step = [0, below(4096), 2048 / (1 + below(32))][below(3) as usize];
                0x33 << 56 | s << 44 | t << 32 | (s + texels - 1) << 12 | step
            }
            1 => {
                let (wide, high) = (1 + below(64), 1 + below(64));
                let (s1, t1) = ((s + wide - 1) << 2, (t + high - 1) << 2);
                0x34 << 56 | (s << 2) << 44 | (t << 2) << 32 | s1 << 12 | t1
            }
            _ => {
                let palette = 0x35 << 56 | offset << 32 | 7 << 24;
                run(&mut r, &mut ram, &[palette]);
                let colors = 1 + below(if n % 5 == 0 { 900 } else { 256 });
                0x30 << 56 | (s << 2) << 44 | 7 << 24 | (s + colors - 1) << 14
            }
        };
        run(&mut r, &mut ram, &[image, tile, load]);
    }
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

/// Commands that exercise the threaded RDP: two framebuffers, fill, copy
/// and 1-cycle draws, a texture loaded from a framebuffer the same batch
/// draws (render to texture), an 8bpp image with an odd width (drawn by
/// one worker alone) and a depth buffer.
fn threaded_workload() -> Vec<u64> {
    let fb2 = 0x4_0000u64;
    let combine: u64 = (0x3C << 56)
        | (15 << 52)
        | (31 << 47)
        | (7 << 44)
        | (7 << 41)
        | (15 << 37)
        | (31 << 32)
        | (15 << 28)
        | (15 << 24)
        | (7 << 21)
        | (7 << 18)
        | (7 << 15)
        | (7 << 12)
        | (7 << 9)
        | (3 << 6)
        | (7 << 3)
        | 3;
    let rect = |xl: u64, yl: u64, xh: u64, yh: u64| {
        (0x36 << 56) | ((xl << 2) << 44) | ((yl << 2) << 32) | ((xh << 2) << 12) | (yh << 2)
    };
    vec![
        (0x3F << 56) | (2 << 51) | (63 << 32) | FB,
        scissor(64, 64),
        other_modes(3 << 20, 0),
        (0x37 << 56) | 0x1234_5678,
        rect(63, 63, 0, 0),
        (0x37 << 56) | 0xF801_07C1,
        rect(40, 50, 3, 7),
        // Render to texture: load 16x16 texels from the framebuffer just
        // drawn, then copy them into a second framebuffer.
        (0x3D << 56) | (2 << 51) | (63 << 32) | FB,
        (0x35 << 56) | (2 << 51) | (4 << 41),
        (0x34 << 56) | ((15 << 2) << 12) | (15 << 2),
        (0x3F << 56) | (2 << 51) | (63 << 32) | fb2,
        other_modes(2 << 20, 0),
        (0x24 << 56) | ((15 << 2) << 44) | ((15 << 2) << 32),
        (4 << 10 << 16) | (1 << 10),
        // Clear a depth buffer, then 1-cycle primitive-colour draws with
        // depth test and update.
        (0x3F << 56) | (2 << 51) | (63 << 32) | 0x6_0000,
        (0x37 << 56) | 0xFFFC_FFFC,
        rect(63, 63, 0, 0),
        (0x3F << 56) | (2 << 51) | (63 << 32) | fb2,
        (0x3E << 56) | 0x6_0000,
        (0x2E << 56) | (0x1000 << 16),
        other_modes(0, (1 << 4) | (1 << 5) | (1 << 2)),
        combine,
        (0x3A << 56) | 0x00FF_00FF,
        rect(60, 60, 2, 2),
        // 8bpp image with an odd width: lines share hidden bits.
        (0x3F << 56) | (1 << 51) | (36 << 32) | 0x5_0000,
        other_modes(3 << 20, 0),
        (0x37 << 56) | 0x5A5A_5A5A,
        rect(30, 30, 1, 1),
        (0x29 << 56),
    ]
}

fn run_threaded(threads: usize, chunk: usize) -> (Vec<u8>, Vec<u8>) {
    use crate::memory::Rdram;
    let mut rdp = Rdp::new();
    rdp.set_threads(threads);
    let mut ram = Rdram::new(RDRAM, rdp.queue());
    let cmds = threaded_workload();
    let list = 0x8_0000usize;
    let mut words = Vec::new();
    for c in &cmds {
        words.push((c >> 32) as u32);
        words.push(*c as u32);
    }
    for (i, w) in words.iter().enumerate() {
        ram.write_u32(list + 4 * i, *w);
    }
    let dmem = [0u8; 4096];
    rdp.write_register(0x00, list as u32);
    let mut end = list;
    let total = list + 4 * words.len();
    while end < total {
        end = (end + chunk * 8).min(total);
        if rdp.write_register(0x04, end as u32) {
            rdp.process_commands(&mut ram, &dmem);
        }
        assert!(!rdp.tick(1, &mut ram, &dmem), "drawing takes time");
        // The emulation reads back RDP output between batches.
        let _ = ram.read_u32(FB as usize + 64 * 2 * 10);
    }
    let done = (0..100_000).any(|_| rdp.tick(300, &mut ram, &dmem));
    assert!(done, "SYNC_FULL raises the DP interrupt");
    let out = ram.all().to_vec();
    let hidden = (0..RDRAM / 2).map(|i| rdp.front.hidden_rdram[i]).collect();
    (out, hidden)
}

/// The threaded RDP produces exactly the single-threaded result.
#[test]
fn threaded_rdp_matches_single_thread() {
    let reference = run_threaded(0, usize::MAX / 16);
    let ram = &reference.0;
    assert_eq!(rd16(ram, FB as usize + (10 * 64 + 5) * 2), 0x07C1);
    let fb2_px = rd16(ram, 0x4_0000 + (64 + 1) * 2);
    assert_eq!(
        fb2_px,
        rd16(ram, FB as usize + (64 + 1) * 2),
        "copied texels"
    );
    assert_ne!(fb2_px, 0);
    assert_ne!(
        rd16(ram, 0x6_0000 + (10 * 64 + 5) * 2),
        0xFFFC,
        "depth written"
    );
    assert_eq!(ram[0x5_0000 + 37 * 2 + 2], 0x5A, "8bpp fill");
    for threads in [1, 2, 3, 4] {
        for chunk in [1, 3, 1000] {
            let got = run_threaded(threads, chunk);
            assert!(
                got.0 == reference.0,
                "RDRAM differs with {threads} threads, chunk {chunk}"
            );
            assert!(
                got.1 == reference.1,
                "hidden bits differ with {threads} threads, chunk {chunk}"
            );
        }
    }
}

/// Switching the thread count keeps the RDP state.
#[test]
fn thread_count_can_change_between_batches() {
    use crate::memory::Rdram;
    let mut rdp = Rdp::new();
    let mut ram = Rdram::new(RDRAM, rdp.queue());
    let dmem = [0u8; 4096];
    let list = 0x8_0000usize;
    let cmds = [
        set_color_image(2, 32),
        scissor(32, 32),
        other_modes(3 << 20, 0),
        (0x37 << 56) | 0xF801_F801,
    ];
    for (i, c) in cmds.iter().enumerate() {
        ram.write_u32(list + 8 * i, (c >> 32) as u32);
        ram.write_u32(list + 8 * i + 4, *c as u32);
    }
    rdp.write_register(0x00, list as u32);
    rdp.write_register(0x04, (list + 8 * cmds.len()) as u32);
    rdp.process_commands(&mut ram, &dmem);
    rdp.set_threads(3);
    let fill = (0x36u64 << 56) | ((31 << 2) << 44) | ((31 << 2) << 32);
    let at = list + 8 * cmds.len();
    ram.write_u32(at, (fill >> 32) as u32);
    ram.write_u32(at + 4, fill as u32);
    rdp.write_register(0x04, (at + 8) as u32);
    rdp.process_commands(&mut ram, &dmem);
    assert_eq!(ram.read_u16(FB as usize + (31 * 32 + 31) * 2), 0xF801);
}

/// In 1-cycle mode COMBINED is the output of the pixel before. krom's Devo
/// video multiplies its texture with COMBINED_ALPHA that way.
#[test]
fn combined_is_previous_pixel_in_1cycle_mode() {
    let (mut r, mut ram) = rdp();
    // RGB = (PRIMITIVE - 0) * COMBINED_ALPHA + 0, alpha = PRIMITIVE.
    let combine = (0x3C << 56)
        | (3 << 37)
        | (7 << 32)
        | (15 << 24)
        | (7 << 6)
        | (7 << 21)
        | (7 << 18)
        | (7 << 3)
        | 3;
    run(
        &mut r,
        &mut ram,
        &[
            set_color_image(3, 32),
            scissor(32, 32),
            other_modes(0, 0),
            combine,
            (0x3A << 56) | 0x80FF_40FF,
            (0x36 << 56) | ((8 << 2) << 44) | ((2 << 2) << 32) | ((2 << 2) << 12) | (1 << 2),
        ],
    );
    let px = |x: usize| rd32(&ram, FB as usize + (32 + x) * 4) >> 8;
    assert_eq!(px(2), 0, "nothing before the first pixel");
    for x in 3..8 {
        let got = px(x);
        assert!(got >> 8 & 0xFF >= 0xFC, "{x}: {got:06X}");
        assert_eq!(got >> 16, 0x80, "{x}: {got:06X}");
    }
}

/// Microcode may hand over a command in parts: more of the same buffer, or the
/// next one when its ring of commands starts over. A texture rectangle that is
/// cut like that was lost, and a letter of the text with it.
#[test]
fn a_command_goes_on_in_the_next_buffer() {
    let white = 0xFFFF_FFFF;
    let list: [u32; 14] = [
        0xFF10_003F, // SET_COLOR_IMAGE: 16 bits, 64 pixels wide
        0x0000_8000,
        0xED00_0000, // SET_SCISSOR: 64x64
        0x0010_0100,
        0xEF00_0000, // SET_OTHER_MODES: 1-cycle, memory is overwritten
        0x0000_0000,
        0xFCFF_FFFF, // SET_COMBINE: the primitive color alone
        0xFFFD_F6FB,
        0xFA00_0000, // SET_PRIM_COLOR
        white,
        0xE400_0000 | 24 << 14 | 24 << 2, // TEXTURE_RECTANGLE: 8..24
        8 << 14 | 8 << 2,
        0, // Its texture coordinates
        0x0400_0400,
    ];
    let bytes: Vec<u8> = list.iter().flat_map(|w| w.to_be_bytes()).collect();
    let draw = |xbus: bool, buffers: &[(u32, std::ops::Range<usize>)]| {
        let mut rdp = Rdp::new();
        rdp.set_threads(0);
        let mut ram = Rdram::new(RDRAM, rdp.queue());
        let mut dmem = [0; 4096];
        rdp.write_register(0x0C, 1 + u32::from(xbus));
        for (start, part) in buffers {
            let (at, part) = (*start as usize, &bytes[part.clone()]);
            if xbus {
                dmem[at..at + part.len()].copy_from_slice(part);
            } else {
                ram.get_mut(at, part.len()).unwrap().copy_from_slice(part);
            }
            rdp.write_register(0x00, *start);
            if rdp.write_register(0x04, start + part.len() as u32) {
                rdp.process_commands(&mut ram, &dmem);
            }
            assert_eq!(rdp.read_register(0x08), start + part.len() as u32);
            // A saved state has the part that was read
            let state = serde_json::to_string(&rdp.save_state()).unwrap();
            rdp.load_state(serde_json::from_str(&state).unwrap());
        }
        ram.get(0x8000, 64 * 64 * 2).unwrap().to_vec()
    };
    let whole = draw(false, &[(0x100, 0..56)]);
    assert_eq!(rd16(&whole, (10 * 64 + 10) * 2), 0xFFFF);
    assert_eq!(rd16(&whole, (30 * 64 + 10) * 2), 0);
    for xbus in [false, true] {
        assert!(whole == draw(xbus, &[(0x900, 0..48), (0x100, 48..56)]));
        assert!(whole == draw(xbus, &[(0x900, 0..48), (0x930, 48..56)]));
    }
}

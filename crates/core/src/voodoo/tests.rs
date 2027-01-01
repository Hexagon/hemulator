//! Tests of the Voodoo through its address range

use super::registers::*;
use super::*;

const ONE: u32 = 1 << 12;
/// fbzMode: write color, to the front buffer
const COLOR_ON: u32 = 1 << 9;
const DEPTH_ON: u32 = 1 << 10;

struct Card(Voodoo);

impl Card {
    /// A card set up for 640 x 480 with depth and two color buffers
    fn new(model: Model) -> Self {
        let mut card = Self(Voodoo::new(model));
        card.0.configured(3);
        card.set(FBI_INIT0, 0x411);
        // Tiles of 64 or 32 pixels
        card.set(FBI_INIT1, 0xA << 4);
        card.set(FBI_INIT2, 150 << 11 | 0x40);
        card.set(FBI_INIT3, 479 << 22);
        card.set(VIDEO_DIMENSIONS, 480 << 16 | 639);
        // 800 x 525 at 25 MHz
        card.set(H_SYNC, 703 << 16 | 95);
        card.set(V_SYNC, 523 << 16 | 2);
        card.set(CLIP_LEFT_RIGHT, 640);
        card.set(CLIP_LOW_HIGH, 480);
        card.set(FBZ_MODE, COLOR_ON);
        card
    }

    fn write(&mut self, offset: u32, value: u32) {
        for (index, byte) in value.to_le_bytes().into_iter().enumerate() {
            self.0.write(offset + index as u32, byte);
        }
    }

    fn write16(&mut self, offset: u32, value: u16) {
        for (index, byte) in value.to_le_bytes().into_iter().enumerate() {
            self.0.write(offset + index as u32, byte);
        }
    }

    fn read(&self, offset: u32) -> u32 {
        u32::from_le_bytes(std::array::from_fn(|index| {
            self.0.read(offset + index as u32)
        }))
    }

    fn set(&mut self, register: usize, value: u32) {
        self.write(register as u32 * 4, value);
    }

    fn get(&self, register: usize) -> u32 {
        self.read(register as u32 * 4)
    }

    /// Pixel of the buffer that lfbMode selects for reading
    fn pixel(&self, x: u32, y: u32) -> u16 {
        let word = self.read(FRAME_WINDOW + y * 2048 + (x & !1) * 2);
        (word >> ((x & 1) * 16)) as u16
    }

    fn vertices(&mut self, corners: [(i32, i32); 3]) {
        for (index, (x, y)) in corners.into_iter().enumerate() {
            self.set(VERTEX_AX + index * 2, x as u32);
            self.set(VERTEX_AX + index * 2 + 1, y as u32);
        }
    }

    /// Triangle in whole pixels, in one color
    fn flat(&mut self, corners: [(i32, i32); 3], [r, g, b]: [u32; 3]) {
        self.vertices(corners.map(|(x, y)| (x * 16, y * 16)));
        self.color([r, g, b]);
        self.set(TRIANGLE_CMD, 0);
    }

    fn color(&mut self, channels: [u32; 3]) {
        for (index, value) in channels.into_iter().enumerate() {
            self.set(START_R + index, value * ONE);
            self.set(START_R + index + 8, 0);
            self.set(START_R + index + 16, 0);
        }
    }

    /// Texture coordinates that give texel (x, y) at pixel (x, y)
    fn straight_texture(&mut self) {
        self.set(START_R + 5, 1 << 17);
        self.set(START_R + 6, 1 << 17);
        self.set(START_R + 8 + 5, 1 << 18);
        self.set(START_R + 16 + 6, 1 << 18);
        // Texture color and alpha, texture mapping on
        self.set(FBZ_COLOR_PATH, 1 | 1 << 2 | 1 << 27);
    }

    fn square(&mut self) {
        self.flat([(0, 0), (64, 0), (0, 64)], [0; 3]);
        self.flat([(64, 0), (64, 64), (0, 64)], [0; 3]);
    }

    fn memory(&self) -> Vec<u16> {
        let mut chip = self.0.chip.borrow_mut();
        chip.pool.sync();
        let shared = chip.pool.shared.clone();
        (0..shared.frame.len())
            .map(|index| shared.load(index))
            .collect()
    }
}

/// Texture combine unit that passes on the texel: add the local color to zero
const LOCAL: u32 = 1 << 12 | 1 << 18 | 1 << 21 | 1 << 27;

#[test]
fn configuration_space_and_locked_registers() {
    let mut card = Voodoo::new(Model::Voodoo2);
    let function = card.pci_function();
    assert_eq!(function.read_dword(0), 0x0002_121A);
    assert_eq!(function.read_dword(INIT_ENABLE as u8), 0x5000);

    let write = |card: &mut Voodoo, value: u32| {
        for (index, byte) in value.to_le_bytes().into_iter().enumerate() {
            card.write(FBI_INIT4 as u32 * 4 + index as u32, byte);
        }
        card.read(FBI_INIT4 as u32 * 4)
    };
    assert_eq!(write(&mut card, 0x55), 1);
    card.configured(1);
    assert_eq!(write(&mut card, 0x55), 0x55);
}

#[test]
fn triangles_that_share_an_edge_cover_each_pixel_once() {
    let mut card = Card::new(Model::Graphics);
    // A quadrangle with corners between the pixels
    let corners = [(37, 21), (1633, 170), (1487, 1411), (100, 1289)];
    card.set(FBZ_MODE, COLOR_ON | 1);
    let mut fan = |x: usize, y: usize, z: usize| {
        let mut triangle = [corners[x], corners[y], corners[z]];
        triangle.sort_by_key(|corner| corner.1);
        card.vertices(triangle);
        card.set(START_R, 255 * ONE);
        card.set(TRIANGLE_CMD, 0);
    };
    fan(0, 1, 2);
    fan(0, 2, 3);
    let drawn = card.memory()[..640 * 480]
        .iter()
        .filter(|pixel| **pixel == 0xF800)
        .count();
    assert_eq!(card.get(PIXELS_OUT) as usize, drawn);
    // Area by the shoelace formula, in pixels
    let area: i32 = (0..4)
        .map(|i| {
            let ((x0, y0), (x1, y1)) = (corners[i], corners[(i + 1) % 4]);
            x0 * y1 - x1 * y0
        })
        .sum::<i32>()
        / 512;
    assert!((drawn as i32 - area).abs() < 60, "{drawn} of {area}");
}

#[test]
fn colors_change_along_a_triangle() {
    let mut card = Card::new(Model::Graphics);
    card.vertices([(0, 0), (256 * 16, 0), (0, 256 * 16)]);
    card.color([0; 3]);
    card.set(START_R + 8, ONE); // red with X
    card.set(START_R + 16 + 2, ONE); // blue with Y
    card.set(TRIANGLE_CMD, 0);
    assert_eq!(card.pixel(200, 40), 25 << 11 | 5);
    assert_eq!(card.pixel(8, 240), 1 << 11 | 30);

    // The same triangle in floating point
    card.set(FASTFILL_CMD, 0);
    for (index, value) in [0.0, 0.0, 256.0, 0.0, 0.0, 256.0f32]
        .into_iter()
        .enumerate()
    {
        card.set(FVERTEX_AX + index, value.to_bits());
    }
    card.set(FSTART_R + 8, 0.5f32.to_bits());
    card.set(FTRIANGLE_CMD, 0);
    assert_eq!(card.pixel(200, 40), 12 << 11 | 5);
}

#[test]
fn depth_test_hides_what_is_behind() {
    let mut card = Card::new(Model::Graphics);
    card.set(FBZ_MODE, COLOR_ON | DEPTH_ON);
    card.set(ZA_COLOR, 0xFFFF);
    card.set(FASTFILL_CMD, 0);
    // Draw if less
    card.set(FBZ_MODE, COLOR_ON | DEPTH_ON | 1 << 4 | 1 << 5);
    card.set(START_R + 3, 1000 * ONE);
    card.flat([(0, 0), (32, 0), (0, 32)], [255, 0, 0]);
    card.set(START_R + 3, 2000 * ONE);
    card.flat([(0, 0), (64, 0), (0, 64)], [0, 255, 0]);
    assert_eq!(card.pixel(4, 4), 0xF800);
    assert_eq!(card.pixel(40, 4), 0x07E0);
    assert_eq!(card.get(DEPTH_FAIL), 32 * 31 / 2);
    // The depth buffer holds the values
    card.set(LFB_MODE, 2 << 6);
    assert_eq!(card.pixel(4, 4), 1000);
    assert_eq!(card.pixel(40, 4), 2000);
    card.set(NOP_CMD, 1);
    assert_eq!(card.get(DEPTH_FAIL), 0);
}

#[test]
fn floating_point_depth_falls_with_w() {
    let depth = |w: i64| {
        let mut card = Card::new(Model::Graphics);
        card.set(FBZ_MODE, DEPTH_ON | 1 << 3);
        card.set(START_R + 7, (w >> 2) as u32);
        card.flat([(0, 0), (8, 0), (0, 8)], [0; 3]);
        card.set(LFB_MODE, 2 << 6);
        card.pixel(1, 1)
    };
    assert_eq!(depth(1 << 32), 0);
    // Just less than 1: exponent 0, all mantissa bits set
    assert_eq!(depth(0xFFFF_FFF0), 1);
    assert_eq!(depth(1 << 31), 0x1000);
    assert_eq!(depth(1 << 30), 0x2000);
    assert_eq!(depth(100), 0xFFFF);
}

#[test]
fn texture_formats() {
    // Format, texel, and the pixel in 5-6-5
    let cases: [(u32, u32, u16); 9] = [
        (0, 0xE3, 0xF81F),
        (3, 0xFF, 0xFFFF),
        (4, 0xF0, 0x0000),
        (5, 7, 0x07E0),
        (8, 0xFF1C, 0x07E0),
        (10, 0x1234, 0x1234),
        (11, 0xFC00, 0xF800),
        (12, 0xF00F, 0x001F),
        (13, 0x00FF, 0xFFFF),
    ];
    for (format, texel, expected) in cases {
        let mut card = Card::new(Model::Graphics);
        // Palette entry 7
        card.set(NCC_TABLE + 5, 1 << 31 | 3 << 24 | 0x00_FF00);
        card.set(TEXTURE_MODE, LOCAL | format << 8);
        card.set(TEXTURE_LOD, 0);
        let (texel, step) = if format < 8 {
            (texel * 0x0101_0101, 4)
        } else {
            (texel * 0x0001_0001, 2)
        };
        for t in 0..64 {
            for s in (0..64).step_by(step) {
                // Bit 1 of S is not part of the address of small texels
                let place = if step == 4 { s & !3 } else { s & !1 };
                card.write(TEXTURE_WINDOW | t << 9 | place << 1, texel);
            }
        }
        card.straight_texture();
        card.square();
        assert_eq!(card.pixel(20, 30), expected, "format {format}");
    }
}

#[test]
fn compressed_colors_add_three_tables() {
    let mut registers = super::texture::Registers {
        texture_mode: 1 << 8,
        ..Default::default()
    };
    registers.ncc[0][0] = 0x40; // Y0
    registers.ncc[0][4 + 1] = 0x10 << 18; // I1: red + 16
    registers.ncc[0][8 + 2] = 0x1F0; // Q2: blue - 16
    let colors = registers.colors(&[0; 256]);
    assert_eq!(colors[6], [255, 0x50, 0x40, 0x30]);
}

/// Fill a level of a 16-bit texture with one color
fn fill_level(card: &mut Card, level: u32, color: u16) {
    let size = 256 >> level;
    for t in 0..size {
        for s in (0..size).step_by(2) {
            let offset = TEXTURE_WINDOW | level << 17 | t << 9 | s << 1;
            card.write(offset, u32::from(color) * 0x0001_0001);
        }
    }
}

#[test]
fn level_of_detail_follows_the_size_on_the_screen() {
    let mut card = Card::new(Model::Graphics);
    card.set(TEXTURE_MODE, LOCAL | 10 << 8);
    card.set(TEXTURE_LOD, 0x20 << 6);
    fill_level(&mut card, 0, 0x001F);
    fill_level(&mut card, 1, 0x07E0);
    fill_level(&mut card, 2, 0xF800);
    card.straight_texture();
    card.square();
    assert_eq!(card.pixel(9, 9), 0x001F);
    for (step, color) in [(2, 0x07E0), (4, 0xF800)] {
        card.set(START_R + 8 + 5, step << 18);
        card.set(START_R + 16 + 6, step << 18);
        card.square();
        assert_eq!(card.pixel(9, 9), color);
    }
    // Perspective: the same step with W = 1/4 covers four times as much
    card.set(TEXTURE_MODE, LOCAL | 10 << 8 | 1);
    card.set(START_R + 7, 1 << 28);
    card.set(START_R + 8 + 5, 1 << 18);
    card.set(START_R + 16 + 6, 1 << 18);
    card.square();
    assert_eq!(card.pixel(9, 9), 0xF800);
}

#[test]
fn bilinear_filter_mixes_neighbors() {
    let mut card = Card::new(Model::Graphics);
    // Intensity 0 in even columns and 255 in odd ones
    card.set(TEXTURE_MODE, LOCAL | 3 << 8 | 1 << 2);
    card.set(TEXTURE_LOD, 1);
    for t in 0..64 {
        for s in (0..64).step_by(4) {
            card.write(TEXTURE_WINDOW | t << 9 | s << 1, 0xFF00_FF00);
        }
    }
    card.straight_texture();
    // Sample between the middles of two texels
    card.set(START_R + 5, 0);
    card.set(START_R + 6, 0);
    card.square();
    assert_eq!(card.pixel(10, 10) & 31, 15);
}

#[test]
fn fog_and_alpha_blending() {
    let mut card = Card::new(Model::Graphics);
    card.flat([(0, 0), (64, 0), (0, 64)], [0, 0, 255]);
    // Half of the new color and half of the old one
    card.set(ALPHA_MODE, 1 << 4 | 1 << 8 | 5 << 12);
    card.set(START_R + 4, 128 * ONE);
    card.flat([(0, 0), (64, 0), (0, 64)], [255, 0, 0]);
    let pixel = card.pixel(5, 5);
    assert_eq!((pixel >> 11, pixel & 31), (16, 15));

    // Fog from the alpha value
    card.set(ALPHA_MODE, 0);
    card.set(FOG_MODE, 1 | 1 << 3);
    card.set(FOG_COLOR, 0x00FF00);
    card.set(START_R + 4, 255 * ONE);
    card.flat([(0, 0), (64, 0), (0, 64)], [255, 0, 0]);
    assert_eq!(card.pixel(5, 5), 0x07E0);

    // From the table: W of 1/2 gives entry 4
    card.set(FOG_MODE, 1);
    card.set(FOG_TABLE + 2, 0x80 << 8);
    card.set(START_R + 7, 1 << 29);
    card.flat([(0, 0), (64, 0), (0, 64)], [255, 0, 0]);
    let pixel = card.pixel(5, 5);
    assert_eq!((pixel >> 11, pixel >> 5 & 63), (15, 32));
}

#[test]
fn chroma_key_alpha_test_and_stipple() {
    let mut card = Card::new(Model::Graphics);
    card.set(CHROMA_KEY, 0xFF00FF);
    card.set(FBZ_MODE, COLOR_ON | 2);
    card.flat([(0, 0), (64, 0), (0, 64)], [255, 0, 255]);
    assert_eq!(card.pixel(5, 5), 0);
    assert_eq!(card.get(CHROMA_FAIL), 64 * 63 / 2);

    // Greater than 100
    card.set(FBZ_MODE, COLOR_ON);
    card.set(ALPHA_MODE, 1 | 4 << 1 | 100 << 24);
    card.set(START_R + 4, 100 * ONE);
    card.flat([(0, 0), (64, 0), (0, 64)], [255, 0, 0]);
    assert_eq!(card.pixel(5, 5), 0);
    card.set(START_R + 4, 101 * ONE);
    card.flat([(0, 0), (64, 0), (0, 64)], [255, 0, 0]);
    assert_eq!(card.pixel(5, 5), 0xF800);

    // The pattern shows the left half of each eight pixels
    card.set(ALPHA_MODE, 0);
    card.set(STIPPLE, 0xF0F0_F0F0);
    card.set(FBZ_MODE, COLOR_ON | 1 << 2 | 1 << 12);
    card.flat([(0, 0), (64, 0), (0, 64)], [0, 255, 0]);
    assert_eq!((card.pixel(3, 5), card.pixel(4, 5)), (0x07E0, 0xF800));
    // The turning one counts the pixels
    card.set(FBZ_MODE, COLOR_ON | 1 << 2);
    card.set(STIPPLE, 0x8000_0000);
    card.flat([(0, 0), (64, 0), (0, 64)], [0, 0, 255]);
    assert_eq!((card.pixel(0, 0), card.pixel(32, 0)), (0x001F, 0x001F));
    assert_ne!(card.pixel(1, 0), 0x001F);
}

#[test]
fn linear_frame_buffer_formats() {
    let mut card = Card::new(Model::Graphics);
    card.write16(FRAME_WINDOW + 2048 * 3 + 10, 0x1234);
    assert_eq!(card.pixel(5, 3), 0x1234);
    card.write(FRAME_WINDOW, 0xBBBB_AAAA);
    assert_eq!((card.pixel(0, 0), card.pixel(1, 0)), (0xAAAA, 0xBBBB));
    // Exchanged halves
    card.set(LFB_MODE, 1 << 11);
    card.write(FRAME_WINDOW, 0xBBBB_AAAA);
    assert_eq!((card.pixel(0, 0), card.pixel(1, 0)), (0xBBBB, 0xAAAA));
    // 24 bits, blue first
    card.set(LFB_MODE, 4 | 1 << 9);
    card.write(FRAME_WINDOW + 4096 * 2 + 4 * 7, 0x00_FF00FF & 0xFF);
    assert_eq!(card.pixel(7, 2), 0xF800);
    // Depth with color
    card.set(LFB_MODE, 12);
    card.write(FRAME_WINDOW + 4096 * 9, 0x7777_1111);
    assert_eq!(card.pixel(0, 9), 0x1111);
    card.set(LFB_MODE, 2 << 6);
    assert_eq!(card.pixel(0, 9), 0x7777);
    // From the bottom
    card.set(LFB_MODE, 1 << 13);
    card.write16(FRAME_WINDOW, 0x5555);
    card.set(LFB_MODE, 0);
    assert_eq!(card.pixel(0, 479), 0x5555);
    // Through the pipeline: the alpha test hides it
    card.set(ALPHA_MODE, 1);
    card.set(LFB_MODE, 1 << 8);
    card.write16(FRAME_WINDOW, 0x7777);
    assert_eq!(card.pixel(0, 0), 0xBBBB);
    card.set(ALPHA_MODE, 0);
    card.write16(FRAME_WINDOW, 0x7777);
    assert_eq!(card.pixel(0, 0), 0x7777);
}

#[test]
fn swaps_wait_for_the_retrace() {
    let mut card = Card::new(Model::Graphics);
    let swaps = |card: &Card| card.get(STATUS) >> 28 & 7;
    // Draw to the back buffer
    card.set(FBZ_MODE, COLOR_ON | 1 << 14);
    card.flat([(0, 0), (64, 0), (0, 64)], [255, 0, 0]);
    card.set(SWAP_BUFFER_CMD, 1);
    assert_eq!(swaps(&card), 1);
    assert_ne!(card.get(STATUS) & 1 << 9, 0);
    // The next picture waits too, so that the first is not drawn over
    card.flat([(0, 0), (64, 0), (0, 64)], [0, 255, 0]);
    card.set(SWAP_BUFFER_CMD, 1);
    assert_eq!(swaps(&card), 2);
    let shown = |card: &Card| {
        let mut pixels = Vec::new();
        assert_eq!(card.0.render(&mut pixels), (640, 480));
        pixels[640 * 5 + 5]
    };
    assert_eq!(shown(&card), 0xFF00_0000);
    card.0.advance(17_000_000);
    assert_eq!((swaps(&card), shown(&card)), (1, 0xFFFF_0000));
    card.0.advance(17_000_000);
    assert_eq!((swaps(&card), shown(&card)), (0, 0xFF00_FF00));
    assert_eq!(card.get(STATUS) & 1 << 9, 0);

    // An interval of 2 shows a picture for three retraces
    card.set(SWAP_BUFFER_CMD, 1 | 2 << 1);
    card.0.advance(34_000_000);
    assert_eq!(swaps(&card), 1);
    card.0.advance(17_000_000);
    assert_eq!(swaps(&card), 0);
    // And without the bit it does not wait
    card.set(SWAP_BUFFER_CMD, 0);
    assert_eq!(swaps(&card), 0);
}

/// More writes than the FIFO holds, while a swap waits, stay in order
#[test]
fn full_fifo_brings_the_swap_forward() {
    let mut card = Card::new(Model::Graphics);
    card.set(SWAP_BUFFER_CMD, 1);
    for index in 0..FIFO_ENTRIES as u32 + 1 {
        card.write16(FRAME_WINDOW + (index & 0xFF) * 2, (index >> 8) as u16);
    }
    assert_eq!(card.get(STATUS) >> 28, 0);
    assert_eq!((card.pixel(0, 0), card.pixel(1, 0)), (0x100, 0xFF));
}

#[test]
fn triple_buffering_draws_on() {
    let mut card = Card::new(Model::Graphics);
    card.set(FBI_INIT2, 150 << 11 | 1 << 4);
    card.set(FBZ_MODE, COLOR_ON | 1 << 14);
    card.set(SWAP_BUFFER_CMD, 1);
    assert_eq!(card.get(STATUS) & 1 << 9, 0, "does not wait");
    card.set(SWAP_BUFFER_CMD, 1);
    assert_ne!(card.get(STATUS) & 1 << 9, 0, "both are full");
    card.0.advance(17_000_000);
    assert_eq!(card.get(STATUS) >> 9 & 1, 0);
    assert_eq!(card.get(STATUS) >> 28, 1);
    card.0.advance(17_000_000);
    assert_eq!(card.get(STATUS) >> 28, 0);
}

#[test]
fn clock_generator_and_timing() {
    let mut card = Card::new(Model::Graphics);
    let read = |card: &mut Card, register: u32| {
        card.set(DAC_DATA, 1 << 11 | register << 8);
        card.0.configured(7);
        let value = card.get(FBI_INIT2);
        card.0.configured(3);
        value
    };
    // How programs recognize the chip
    for (index, value) in [(1, 0x55), (7, 0x71), (0x0B, 0x79)] {
        card.set(DAC_DATA, 7 << 8 | index);
        assert_eq!(read(&mut card, 5), value);
    }
    // 25.2 MHz over 800 x 525 clocks: 60 Hz
    let retraces = |card: &mut Card| {
        let before = card.0.chip.borrow().video.retraces;
        for _ in 0..1000 {
            card.0.advance(1_000_000);
        }
        card.0.chip.borrow().video.retraces - before
    };
    assert!((59..=61).contains(&retraces(&mut card)));
    // Twice the clock and lines of 600 clocks: 80 Hz
    card.set(DAC_DATA, 4 << 8);
    card.set(DAC_DATA, 5 << 8 | 0x7D);
    card.set(DAC_DATA, 5 << 8 | 0x30);
    card.set(H_SYNC, 503 << 16 | 95);
    assert!((79..=81).contains(&retraces(&mut card)));
}

#[test]
fn gamma_table_shapes_the_picture() {
    let mut card = Card::new(Model::Graphics);
    card.write16(FRAME_WINDOW, 0xFFFF);
    for index in 0..33 {
        card.set(CLUT_DATA, index << 24 | (index * 4) << 16);
    }
    let mut pixels = Vec::new();
    card.0.render(&mut pixels);
    // Between entries 31 and 32
    assert_eq!(pixels[0], 0xFF7F_0000);
    assert!(card.0.drives_display());
    card.set(FBI_INIT0, 0x410);
    assert!(!card.0.drives_display());
}

#[test]
fn setup_unit_draws_strips_and_culls() {
    let mut card = Card::new(Model::Voodoo2);
    card.set(FBZ_COLOR_PATH, 0);
    let mut strip = |mode: u32| {
        card.set(NOP_CMD, 3);
        card.set(SETUP_MODE, mode);
        for (index, (x, y)) in [(0, 0), (32, 0), (0, 32), (32, 32)].into_iter().enumerate() {
            // Glide programs add this to round to a sixteenth of a pixel
            let bias = (3 << 18) as f32;
            card.set(SETUP_X, (x as f32 + bias).to_bits());
            card.set(SETUP_X + 1, (y as f32 + bias).to_bits());
            card.set(SETUP_ARGB, 0xFF00_FF00);
            let command = if index == 0 {
                BEGIN_TRI_CMD
            } else {
                DRAW_TRI_CMD
            };
            card.set(command, 0);
        }
        (card.get(TRIANGLES_OUT), card.get(PIXELS_OUT))
    };
    assert_eq!(strip(3), (2, 32 * 32));
    // Both triangles face the same way when the turn is taken into account
    assert_eq!(strip(3 | 1 << 17), (0, 0));
    assert_eq!(strip(3 | 1 << 17 | 1 << 18), (2, 32 * 32));
    assert_eq!(card.pixel(31, 31), 0x07E0);
}

#[test]
fn command_fifo_runs_packets() {
    let mut card = Card::new(Model::Voodoo2);
    // 16 pages of 4 KB after the buffers
    let base = 900;
    card.set(CMD_FIFO_BASE, (base + 15) << 16 | base);
    card.set(CMD_FIFO_READ, base << 12);
    card.set(CMD_FIFO_MIN, (base << 12) - 4);
    card.set(CMD_FIFO_MAX, (base << 12) - 4);
    card.set(CMD_FIFO_DEPTH, 0);
    card.set(FBI_INIT7, 3 << 8);
    let window = 0x20_0000;
    let float = f32::to_bits;
    let mut words = vec![
        // Type 1: color 1 and the clip rectangle by address
        1 << 16 | (COLOR1 as u32) << 3 | 1,
        0x0000_FFFF,
        // Type 4: only the clip registers and the fill
        (1 << 3 | 1) << 15 | (CLIP_LEFT_RIGHT as u32) << 3 | 4,
        4 << 16 | 20,
        0,
        // Type 3: a triangle in packed color
        1 << 28 | 3 << 10 | 3 << 6 | 1 << 3 | 3,
    ];
    for (x, y) in [(100.0, 0.0), (140.0, 0.0), (100.0, 40.0)] {
        words.extend([float(x), float(y), 0xFFFF_0000]);
    }
    // Type 5: two pixels in the frame buffer
    words.extend([2 << 30 | 1 << 3 | 5, 2048 * 100, 0x2222_1111]);
    // Type 0: jump back to the start
    words.push((base << 12 >> 2) << 6 | 3 << 3);
    // The halves of the list arrive in the wrong order
    for (index, word) in words.iter().enumerate().skip(1) {
        card.write(window + index as u32 * 4, *word);
    }
    assert_eq!(card.get(CMD_FIFO_HOLES), 1);
    card.write(window, words[0]);
    assert_eq!(card.get(CMD_FIFO_HOLES), 0);
    assert_eq!(card.get(CMD_FIFO_DEPTH), 0);
    assert_eq!(card.get(CMD_FIFO_READ), base << 12);
    assert_eq!((card.pixel(3, 3), card.pixel(4, 3)), (0, 0x07FF));
    assert_eq!((card.pixel(19, 3), card.pixel(20, 3)), (0x07FF, 0));
    assert_eq!(card.pixel(105, 5), 0xF800);
    assert_eq!((card.pixel(0, 100), card.pixel(1, 100)), (0x1111, 0x2222));
    // A second round starts at the bottom again
    card.write(window, 1 << 16 | (COLOR1 as u32) << 3 | 1);
    card.write(window + 4, 0xFF0000);
    assert_eq!(card.get(CMD_FIFO_DEPTH), 0);
    assert_eq!(card.get(COLOR1), 0xFF0000);
}

#[test]
fn blitter_fills_copies_and_expands() {
    let mut card = Card::new(Model::Voodoo2);
    card.set(FBI_INIT1, 0xA << 4 | 8);
    let stride = 1280;
    card.set(BLT_STRIDES, stride << 16 | stride);
    card.set(BLT_ROP, 0xCCCC);
    card.set(BLT_COLOR, 0x1111_F00F);
    // Fill 10 x 4
    card.set(BLT_DST_XY, 2 << 16 | 3);
    card.set(BLT_SIZE, 3 << 16 | 9);
    card.set(BLT_COMMAND, 1 << 31 | 2);
    assert_eq!((card.pixel(2, 2), card.pixel(3, 2)), (0, 0xF00F));
    assert_eq!((card.pixel(12, 5), card.pixel(13, 5)), (0xF00F, 0));
    assert_eq!(card.pixel(3, 6), 0);
    // Copy it one to the right from the right end, with overlap
    card.set(BLT_SRC_XY, 5 << 16 | 12);
    card.set(BLT_DST_XY, 5 << 16 | 13);
    card.set(
        BLT_SIZE,
        (-3i32 as u32 & 0xFFF) << 16 | -10i32 as u32 & 0xFFF,
    );
    card.set(BLT_COMMAND, 1 << 31);
    assert_eq!((card.pixel(3, 3), card.pixel(4, 3)), (0, 0xF00F));
    assert_eq!(card.pixel(13, 3), 0xF00F);
    // Bits from the CPU
    card.set(BLT_DST_XY, 50 << 16);
    card.set(BLT_SIZE, 1 << 16 | 15);
    card.set(BLT_COMMAND, 1 << 31 | 1);
    card.set(BLT_DATA, 0x0180);
    card.set(BLT_DATA, 0);
    let row: Vec<_> = (0..16).map(|x| card.pixel(x, 50)).collect();
    assert_eq!(row[0], 0xF00F);
    assert_eq!(row[1], 0x1111);
    assert_eq!(row[15], 0xF00F);
    assert_eq!(card.pixel(0, 51), 0x1111);
    // Fill two pages of 4 KB with two columns of 8 bytes in each
    card.set(BLT_COLOR, 0x2222);
    card.set(BLT_DST_XY, 100 << 16);
    card.set(BLT_SIZE, 1 << 16 | 1);
    card.set(BLT_COMMAND, 1 << 31 | 3);
    let memory = card.memory();
    let filled: Vec<_> = (0..memory.len())
        .filter(|&at| memory[at] == 0x2222)
        .collect();
    let pages = [100 * 2048, 101 * 2048];
    let expected: Vec<_> = pages.iter().flat_map(|&page| page..page + 8).collect();
    assert_eq!(filled, expected);
}

/// Threads and a graphics card must give the same picture as drawing in one go
#[test]
fn others_draw_the_same_picture() {
    let picture = |set_up: &dyn Fn(&mut Card)| {
        let mut card = Card::new(Model::Voodoo2);
        set_up(&mut card);
        card.set(TEXTURE_MODE, LOCAL | 3 << 8 | 6 | 1);
        card.set(TEXTURE_LOD, 0x20 << 6);
        for t in 0..64 {
            for s in (0..64).step_by(4) {
                let value: u32 = (s * 3) ^ (t * 5);
                let value = value.wrapping_mul(0x0713_1D2B);
                card.write(TEXTURE_WINDOW | t << 9 | s << 1, value);
            }
        }
        card.set(FBZ_COLOR_PATH, 1 | 1 << 10 | 1 << 13 | 1 << 27 | 1 << 26);
        // Depth test, dithering and blending
        card.set(FBZ_MODE, COLOR_ON | DEPTH_ON | 1 | 1 << 4 | 6 << 5 | 1 << 8);
        card.set(ALPHA_MODE, 1 << 4 | 4 << 8 | 5 << 12);
        let mut seed = 1u32;
        let mut random = |limit: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 8) % limit
        };
        for index in 0..300 {
            let mut corners = [(); 3].map(|_| (random(10240) as i32, random(7680) as i32));
            corners.sort_by_key(|corner| corner.1);
            card.vertices(corners);
            for register in START_R..START_R + 5 {
                card.set(register, random(255 * ONE));
                card.set(register + 8, random(2000));
                card.set(register + 16, random(2000));
            }
            for (register, value) in [(5, 1 << 18), (6, 1 << 18), (7, 1 << 28)] {
                card.set(START_R + register, random(value * 2));
                card.set(START_R + 8 + register, random(value) / 64);
                card.set(START_R + 16 + register, random(value) / 64);
            }
            card.set(TRIANGLE_CMD, 0);
            if index % 7 == 0 {
                // Pixels from the CPU, over and under the triangles, with
                // and without the pixel pipeline
                card.set(LFB_MODE, (index / 7 % 2) << 8);
                for _ in 0..20 {
                    let (x, y) = (random(320), random(480));
                    card.write(FRAME_WINDOW | y << 11 | x << 2, random(1 << 24));
                }
            }
            if index == 150 {
                // Another texture in between
                card.write(TEXTURE_WINDOW, 0x1234_5678);
            }
        }
        (card.memory(), card.get(PIXELS_OUT), card.get(DEPTH_FAIL))
    };
    let threads = |count| move |card: &mut Card| card.0.chip.get_mut().pool.set_threads(count);
    let one = picture(&threads(0));
    assert!(one.1 > 10_000);
    assert!(picture(&threads(3)) == one);
    #[cfg(feature = "gpu")]
    if let Some(gpu) = emu_gpu::for_tests() {
        assert!(picture(&|card| card.0.set_gpu(Some(gpu.clone()))) == one);
    }
}

/// The processor draws until the graphics card is ready
#[cfg(feature = "gpu")]
#[test]
fn a_graphics_card_takes_over_when_it_is_ready() {
    let Some(gpu) = emu_gpu::for_tests() else {
        return;
    };
    let mut card = Card::new(Model::Voodoo2);
    card.0.offer_gpu(Some(gpu.clone()));
    card.flat([(0, 0), (64, 0), (0, 64)], [255, 0, 0]);
    while card.0.gpu().is_none() {
        std::thread::sleep(std::time::Duration::from_millis(1));
        card.0.offer_gpu(Some(gpu.clone()));
    }
    card.flat([(64, 0), (64, 64), (0, 64)], [0, 0, 255]);
    assert_eq!((card.pixel(1, 1), card.pixel(62, 62)), (0xF800, 0x1F));
    card.0.offer_gpu(None);
    assert!(card.0.gpu().is_none());
    assert_eq!((card.pixel(1, 1), card.pixel(62, 62)), (0xF800, 0x1F));
}

#[cfg(feature = "gpu")]
#[test]
fn the_processor_goes_on_when_the_graphics_card_stops() {
    emu_gpu::test_alone("voodoo::tests::alone_the_graphics_card_stops");
}

/// Only the picture that the graphics card works on is missing.
#[cfg(feature = "gpu")]
#[test]
#[ignore = "takes the graphics card away: run by the test above"]
fn alone_the_graphics_card_stops() {
    const WHOLE: [[(i32, i32); 3]; 2] = [[(0, 0), (64, 0), (0, 64)], [(64, 0), (64, 64), (0, 64)]];
    let gpu = emu_gpu::for_tests().unwrap();
    let draw = |card: &mut Card, color| {
        for corners in WHOLE {
            card.flat(corners, color);
        }
    };
    let show = |card: &Card| {
        let mut pixels = Vec::new();
        card.0.render(&mut pixels);
    };
    let mut cards: Vec<_> = (0..5)
        .map(|_| {
            let mut card = Card::new(Model::Voodoo2);
            card.0.chip.get_mut().pool.set_threads(3);
            draw(&mut card, [0, 255, 0]);
            assert_eq!(card.pixel(1, 1), 0x7E0);
            card.0.set_gpu(Some(gpu.clone()));
            card
        })
        .collect();
    draw(&mut cards[0], [255, 0, 0]);
    assert_eq!(cards[0].pixel(1, 1), 0xF800);
    // It has the work, but nobody has read the result.
    draw(&mut cards[1], [255, 0, 0]);
    cards[1].0.chip.get_mut().pool.submit();
    // The result is on its way.
    draw(&mut cards[2], [255, 0, 0]);
    cards[2].set(SWAP_BUFFER_CMD, 0);
    // The work is not handed over yet.
    draw(&mut cards[3], [255, 0, 0]);
    gpu.device().destroy();
    for card in &mut cards {
        // Twice, as nothing may wait for what will not come.
        show(card);
        show(card);
        // That it has stopped may be found when this is read.
        draw(card, [255, 255, 255]);
        show(card);
        draw(card, [0, 0, 255]);
        show(card);
        assert_eq!((card.pixel(1, 1), card.pixel(62, 62)), (0x1F, 0x1F));
        assert!(card.0.gpu().is_none());
    }
    assert!(gpu.lost().is_some());
}

/// Work with random settings, for cards that must do the same with it
#[cfg(feature = "gpu")]
pub(super) struct RandomWork(u64);

#[cfg(feature = "gpu")]
impl RandomWork {
    pub fn new() -> Self {
        Self(1)
    }

    pub fn next(&mut self) -> u32 {
        self.0 = (self.0.wrapping_mul(6_364_136_223_846_793_005))
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 32) as u32
    }

    /// Registers of the pixel pipeline and the TMUs, apart from where buffers and textures
    /// are
    pub fn settings(&mut self, write: &mut dyn FnMut(u32, u32)) {
        let mut set = |register: usize, value: u32| write(register as u32 * 4, value);
        set(FBZ_COLOR_PATH, self.next() | (self.next() & 1) << 27);
        set(FOG_MODE, self.next() & 0xFF);
        // The alpha test every other time
        set(ALPHA_MODE, self.next() & !(self.next() & 1));
        // Without the clip rectangle the buffers run into each other, in any order. The
        // processor draws the stipple that turns, so it comes with the pattern.
        let mode = (self.next() & 0x1F_FFFF & !(1 << 1)) | COLOR_ON | 1;
        set(FBZ_MODE, mode | (mode >> 2 & 1) << 12);
        for register in [
            ZA_COLOR,
            FOG_COLOR,
            CHROMA_KEY,
            CHROMA_RANGE,
            STIPPLE,
            COLOR0,
            COLOR1,
        ] {
            set(register, self.next());
        }
        for register in FOG_TABLE..FOG_TABLE_END {
            set(register, self.next());
        }
        for tmu in [0x800 / 4, 0x1000 / 4] {
            set(tmu + TEXTURE_MODE, self.next());
            set(tmu + TEXTURE_LOD, self.next() & 0x7DF_FFFF & !(1 << 24));
            set(tmu + TEXTURE_DETAIL, self.next());
            set(tmu + NCC_TABLE + self.next() as usize % 12, self.next());
        }
    }

    /// A triangle, and sometimes pixels from the processor or a cleared buffer
    pub fn drawing(&mut self, write: &mut dyn FnMut(u32, u32)) {
        let mut set = |register: usize, value: u32| write(register as u32 * 4, value);
        let mut corners = [(); 3].map(|_| {
            let place = [3200, 2400].map(|size| (self.next() % size).wrapping_sub(200));
            (place[1] as i32, place[0])
        });
        corners.sort_by_key(|corner| corner.0);
        for (index, (y, x)) in corners.into_iter().enumerate() {
            set(VERTEX_AX + index * 2, x);
            set(VERTEX_AX + index * 2 + 1, y as u32);
        }
        for register in START_R..START_R + 24 {
            // Gradients are smaller than start values.
            let least = if register < START_R + 8 { 2 } else { 6 };
            let value = (self.next() as i32) >> (self.next() % 16 + least);
            set(register, value as u32);
        }
        set(TRIANGLE_CMD, 0);
        let mut pixel = || (self.next() % 200) << 11 | (self.next() % 200) << 2;
        match pixel() >> 2 & 7 {
            0 => {
                set(LFB_MODE, 1 << 8);
                for _ in 0..4 {
                    write(FRAME_WINDOW | pixel(), pixel().wrapping_mul(0x0013_5791));
                }
            }
            1 => set(LFB_MODE, 0),
            2 => write(FRAME_WINDOW | pixel(), pixel().wrapping_mul(0x0013_5791)),
            3 => set(FASTFILL_CMD, 0),
            4 => write(TEXTURE_WINDOW | pixel(), pixel().wrapping_mul(0x0013_5791)),
            _ => {}
        }
    }
}

/// A graphics card must do the same as the processor with any settings
#[cfg(feature = "gpu")]
#[test]
fn a_graphics_card_draws_the_same_with_any_settings() {
    let Some(gpu) = emu_gpu::for_tests() else {
        return;
    };
    let mut cards = [(); 2].map(|_| Card::new(Model::Voodoo2));
    cards[1].0.set_gpu(Some(gpu));
    let mut work = RandomWork::new();
    for index in 0..0x4000 {
        let value = work.next();
        for card in &mut cards {
            card.write(TEXTURE_WINDOW | (index * 0x80) & 0x7F_FFFC, value);
        }
    }
    for round in emu_gpu::test_rounds(60) {
        // The processor draws some of it, as when it is faster.
        cards[1].0.chip.get_mut().pool.rest_card(round % 3 == 1);
        let mut write = |offset: u32, value: u32| {
            for card in &mut cards {
                card.write(offset, value);
            }
        };
        work.settings(&mut write);
        for tmu in [0x800, 0x1000] {
            write(tmu + TEXTURE_BASE as u32 * 4, work.next() & 0xFFFF);
        }
        for _ in 0..6 {
            work.drawing(&mut write);
        }
        let [one, other] = [&cards[0], &cards[1]].map(|card| {
            let counters = [PIXELS_IN, CHROMA_FAIL, DEPTH_FAIL, ALPHA_FAIL, PIXELS_OUT];
            (card.memory(), counters.map(|counter| card.get(counter)))
        });
        assert!(one == other, "round {round}, {:?} {:?}", one.1, other.1);
    }
    assert!(cards[1].0.gpu().is_some());
}

/// Pictures are on their way from the graphics card from the swap of the buffers on. What is
/// drawn after that must be in them too.
#[cfg(feature = "gpu")]
#[test]
fn a_graphics_card_shows_the_same_pictures() {
    let Some(gpu) = emu_gpu::for_tests() else {
        return;
    };
    let mut cards = [(); 2].map(|_| Card::new(Model::Voodoo2));
    cards[1].0.set_gpu(Some(gpu));
    let mut work = RandomWork::new();
    let (mut shown, mut rounds) = (0, 0);
    for round in emu_gpu::test_rounds(60) {
        let mut write = |offset: u32, value: u32| {
            for card in &mut cards {
                card.write(offset, value);
            }
        };
        work.settings(&mut write);
        write(ALPHA_MODE as u32 * 4, 0);
        work.drawing(&mut write);
        write(SWAP_BUFFER_CMD as u32 * 4, 0);
        if round % 2 == 0 {
            // In the buffer that is shown, or in the other one
            let mode = COLOR_ON | 1 | work.next() & 1 << 14;
            write(FBZ_MODE as u32 * 4, mode);
            work.drawing(&mut write);
        }
        let [one, other] = [&cards[0], &cards[1]].map(|card| {
            let mut pixels = Vec::new();
            card.0.render(&mut pixels);
            pixels
        });
        assert!(one == other, "round {round}");
        rounds += 1;
        shown += usize::from(one.iter().any(|pixel| pixel << 8 != 0));
    }
    assert!(shown >= rounds / 6, "{shown} of {rounds}");
}

/// A card that is saved in the middle of its work, with a swap that waits,
/// goes on as the one that was not
#[test]
fn a_saved_card_goes_on_the_same() {
    for model in [Model::Graphics, Model::Voodoo2] {
        let mut card = Card::new(model);
        // A palette texture, and a picture in the back buffer that waits
        card.set(NCC_TABLE + 5, 1 << 31 | 3 << 24 | 0x00_FF00);
        card.set(TEXTURE_MODE, LOCAL | 5 << 8);
        card.set(TEXTURE_LOD, 0);
        for t in 0..64 {
            for s in (0..64).step_by(4) {
                card.write(TEXTURE_WINDOW | t << 9 | s << 1, 0x0707_0707);
            }
        }
        card.set(FBZ_MODE, COLOR_ON | 1 << 14);
        card.flat([(0, 0), (64, 0), (0, 64)], [255, 0, 0]);
        card.set(SWAP_BUFFER_CMD, 1);
        card.set(CLUT_DATA, 5 << 24 | 0x40_3020);

        let text = serde_json::to_string(&card.0).unwrap();
        let mut loaded = Card(serde_json::from_str(&text).unwrap());
        assert_eq!(loaded.0.model(), model);
        assert_eq!(serde_json::to_string(&loaded.0).unwrap(), text);
        for card in [&mut card, &mut loaded] {
            card.straight_texture();
            card.square();
            card.set(SWAP_BUFFER_CMD, 1);
            card.0.advance(17_000_000);
        }
        let picture = |card: &Card| {
            let mut pixels = Vec::new();
            card.0.render(&mut pixels);
            pixels
        };
        assert!(picture(&card).contains(&0xFFFF_0000));
        assert!(picture(&card) == picture(&loaded));
        for card in [&mut card, &mut loaded] {
            card.0.advance(17_000_000);
        }
        assert!(card.memory() == loaded.memory());
        assert_eq!(card.get(STATUS), loaded.get(STATUS));
        let texts = [&card, &loaded].map(|card| serde_json::to_string(&card.0).unwrap());
        assert!(texts[0] == texts[1]);
    }
}

#[test]
fn a_state_of_another_card_is_refused() {
    let card = Voodoo::new(Model::Graphics);
    let mut state = serde_json::to_value(&card).unwrap();
    state["model"] = "Voodoo2".into();
    assert!(serde_json::from_value::<Voodoo>(state).is_err());
}

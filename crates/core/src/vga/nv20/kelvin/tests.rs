//! Pictures of 64 x 64 pixels with 32 bits from the start of the card's memory, with
//! their depth after them. The matrices let vertices through as they are, so places are
//! in pixels, unless a test sets others.

use super::super::tests::Card;
use super::*;
use crate::vga::Vga;

/// Where the depth is, and what the textures and vertices of the tests are in
const DEPTH: u32 = 0x1_0000;
const TEXTURES: u32 = 0x2_0000;
const ARRAYS: u32 = 0x4_0000;

const TRIANGLES: u32 = 5;
const QUADS: u32 = 8;

const BLACK: u32 = 0xFF00_0000;
const RED: u32 = 0xFFFF_0000;
const GREEN: u32 = 0xFF00_FF00;
const BLUE: u32 = 0xFF00_00FF;
const WHITE: u32 = 0xFFFF_FFFF;

const IDENTITY: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

struct Test {
    card: Card,
    /// The card gets the commands with [`Self::kick`].
    waits: bool,
}

impl Test {
    fn new() -> Self {
        let mut card = Card::new();
        card.object(0, 3, 0x97);
        let mut test = Self { card, waits: false };
        test.set(0x184, &[0xBEEF_0001, 0xBEEF_0002]);
        test.set(0x194, &[0xBEEF_0001, 0xBEEF_0001, 0xBEEF_0001, 0xBEEF_0002]);
        test.target(0x128, 256);
        test.set(0x2B4, &[0]);
        test.set(0x2C0, &[63 << 16]);
        test.set(0x2E0, &[63 << 16]);
        for i in 1..8 {
            test.set(0x2C0 + i * 4, &[0]);
            test.set(0x2E0 + i * 4, &[0]);
        }
        for matrix in [0x480, 0x580, 0x680] {
            test.floats(matrix, &IDENTITY);
        }
        test.set(0x344, &[1, 0, 0, 0x8006]);
        test.set(0x358, &[0x0101_0101, 1]);
        test.set(0x37C, &[0x1D01, 8]);
        test.set(0x38C, &[0x1B02, 0x1B02]);
        test.floats(0x394, &[0.0, 16_777_215.0]);
        test.set(0x39C, &[0x405, 0x901]);
        test.set(0x43C, &[8]);
        test.set(0x1D78, &[1]);
        test.set(0x1E94, &[4]);
        // The color of the vertices as it is
        test.combine(4);
        test.set(0x1D90, &[BLACK]);
        test.set(0x1D8C, &[0xFFFF_FF00]);
        test.set(0x1D94, &[0xF3]);
        test
    }

    fn set(&mut self, method: u32, values: &[u32]) {
        self.card.queue(0, 3, method, values);
        if !self.waits {
            self.card.kick(0);
        }
    }

    /// Give the card all that has waited.
    fn kick(&mut self) {
        self.card.kick(0);
    }

    fn floats(&mut self, method: u32, values: &[f32]) {
        let values: Vec<u32> = values.iter().map(|v| v.to_bits()).collect();
        self.set(method, &values);
    }

    fn target(&mut self, format: u32, pitch: u32) {
        self.set(
            0x200,
            &[64 << 16, 64 << 16, format, 256 << 16 | pitch, 0, DEPTH],
        );
    }

    /// Combiners that give a register, with its alpha
    fn combine(&mut self, register: u32) {
        self.set(0x1E60, &[1]);
        self.set(0xAC0, &[0]);
        self.set(0x260, &[0]);
        self.set(0xAA0, &[0]);
        self.set(0x1E40, &[0]);
        self.set(0x288, &[register, (register | 0x10) << 8]);
    }

    fn color(&mut self, argb: u32) {
        let [b, g, r, a] = argb.to_le_bytes();
        self.set(0x156C, &[u32::from_le_bytes([r, g, b, a])]);
    }

    fn draw(&mut self, primitive: u32, vertices: &[[f32; 3]]) {
        self.set(0x17FC, &[primitive]);
        for v in vertices {
            self.floats(0x1500, v);
        }
        self.set(0x17FC, &[0]);
    }

    /// A rectangle with one color and depth
    fn rectangle(&mut self, [x, y]: [f32; 2], [w, h]: [f32; 2], z: f32, color: u32) {
        self.color(color);
        let corners = [[x, y, z], [x, y + h, z], [x + w, y + h, z], [x + w, y, z]];
        self.draw(QUADS, &corners);
    }

    /// The same with coordinates of the first texture, from 0 to these
    fn textured(&mut self, [w, h]: [f32; 2], [s, t]: [f32; 2]) {
        self.set(0x17FC, &[QUADS]);
        for (x, y) in [(0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0)] {
            self.floats(0x1590, &[x * s, y * t]);
            self.floats(0x1500, &[x * w, y * h, 0.0]);
        }
        self.set(0x17FC, &[0]);
    }

    /// The first texture: format, logarithms of the size, and filters
    fn texture(&mut self, format: u32, logs: [u32; 2], filter: u32) {
        let format = logs[1] << 24 | logs[0] << 20 | format << 8 | 0x29;
        self.set(0x1B00, &[TEXTURES, format, 0x1_0101, 1 << 30, 0, filter]);
        self.set(0x1E70, &[1]);
        self.combine(8);
    }

    fn memory(&mut self, at: u32, bytes: &[u8]) {
        for (at, byte) in (at..).zip(bytes) {
            self.card.vga.nv_memory_write(at, *byte);
        }
    }

    fn words(&mut self, at: u32, words: &[u32]) {
        let bytes: Vec<u8> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.memory(at, &bytes);
    }

    fn pixel(&self, x: u32, y: u32) -> u32 {
        self.card.pixel(x, y)
    }

    fn picture(&self) -> Vec<u32> {
        (0..64).flat_map(|y| self.card.pixels(y, 0..64)).collect()
    }

    /// Pixels that are not black
    fn count(&self) -> usize {
        self.picture().iter().filter(|v| **v != BLACK).count()
    }

    fn kelvin(&mut self) -> &mut Kelvin {
        let graph = &mut self.card.vga.nv.as_mut().unwrap().graph;
        graph.context.kelvin.as_mut().unwrap()
    }
}

#[test]
fn buffers_are_cleared_in_part() {
    let mut t = Test::new();
    assert_eq!((t.pixel(0, 0), t.pixel(63, 63)), (BLACK, BLACK));
    assert_eq!(t.card.pixel(0, 256), 0xFFFF_FF00);
    // Only green, in two rectangles that cover each other in part
    t.set(0x2C0, &[19 << 16 | 10, 24 << 16 | 15]);
    t.set(0x2E0, &[5 << 16 | 4, 5 << 16 | 5]);
    t.set(0x1D90, &[WHITE]);
    t.set(0x1D94, &[1 << 5]);
    assert_eq!(t.card.pixels(4, 9..11), [BLACK, GREEN]);
    assert_eq!(t.card.pixels(4, 19..21), [GREEN, BLACK]);
    assert_eq!(t.card.pixels(5, 24..26), [GREEN, BLACK]);
    assert_eq!(t.count(), 1 + 10 + 15);
    // Only the stencil, outside the rectangles
    t.set(0x2B4, &[1]);
    t.set(0x1D8C, &[0x1234_5678]);
    t.set(0x1D94, &[2]);
    assert_eq!(t.card.pixel(9, 256 + 4), 0xFFFF_FF78);
    assert_eq!(t.card.pixel(10, 256 + 4), 0xFFFF_FF00);
    t.card.assert_fine();
}

#[test]
fn each_pixel_belongs_to_one_triangle() {
    let mut t = Test::new();
    t.set(0x304, &[1]);
    t.set(0x344, &[1, 1]);
    // A fan around a point that is not on a pixel
    t.color(0x1010_1010);
    let around = [
        [5.0, 5.0, 0.0],
        [2.0, 30.5, 0.0],
        [20.3, 60.0, 0.0],
        [61.0, 50.5, 0.0],
        [50.5, 3.5, 0.0],
        [5.0, 5.0, 0.0],
    ];
    let center = [[31.3, 28.7, 0.0]];
    t.draw(7, &[&center[..], &around[..]].concat());
    let inside: Vec<u32> = (10..40).flat_map(|y| t.card.pixels(y, 10..45)).collect();
    assert!(inside.iter().all(|v| *v == 0xFF10_1010), "{inside:X?}");
    // Nothing is there twice.
    let picture = t.picture();
    assert!(picture.iter().all(|v| matches!(v, &BLACK | 0xFF10_1010)));

    // A square covers the pixels whose centers are in it.
    let mut t = Test::new();
    t.rectangle([3.5, 4.0], [4.0, 2.0], 0.0, RED);
    assert_eq!(
        t.card.pixels(4, 2..9),
        [BLACK, RED, RED, RED, RED, BLACK, BLACK]
    );
    assert_eq!(t.count(), 8);
    t.card.assert_fine();
}

#[test]
fn colors_go_over_into_each_other() {
    let mut t = Test::new();
    t.set(0x17FC, &[TRIANGLES]);
    for (color, place) in [
        (RED, [0.0, 0.0, 0.0]),
        (GREEN, [0.0, 64.0, 0.0]),
        (BLUE, [64.0, 0.0, 0.0]),
    ] {
        t.color(color);
        t.floats(0x1500, &place);
    }
    t.set(0x17FC, &[0]);
    // At the center of the first pixel 1/128 of the way
    assert_eq!(t.pixel(0, 0), 0xFFFB_0202);
    assert_eq!(t.pixel(31, 31), 0xFF04_7E7E);
    assert_eq!(t.pixel(0, 62), 0xFF04_F902);
    // With flat shading the last vertex counts.
    t.set(0x37C, &[0x1D00]);
    t.set(0x17FC, &[TRIANGLES]);
    for (color, place) in [
        (RED, [0.0; 3]),
        (GREEN, [0.0, 9.0, 0.0]),
        (BLUE, [9.0, 0.0, 0.0]),
    ] {
        t.color(color);
        t.floats(0x1500, &place);
    }
    t.set(0x17FC, &[0]);
    assert_eq!(t.pixel(0, 0), BLUE);
    t.card.assert_fine();
}

#[test]
fn depth_and_stencil_decide() {
    let mut t = Test::new();
    t.set(0x30C, &[1]);
    t.set(0x354, &[0x201]);
    t.rectangle([0.0, 0.0], [8.0, 8.0], 1000.0, RED);
    t.rectangle([4.0, 0.0], [8.0, 8.0], 1000.0, GREEN);
    assert_eq!(
        t.card.pixels(0, 3..13),
        [vec![RED; 5], vec![GREEN; 4], vec![BLACK]].concat()
    );
    assert_eq!(t.card.pixel(0, 256), 1000 << 8);
    // Nearer, but the depth is not written, and an offset
    t.set(0x35C, &[0]);
    t.set(0x338, &[1]);
    t.floats(0x384, &[0.0, -500.0]);
    t.rectangle([0.0, 0.0], [8.0, 1.0], 1100.0, BLUE);
    assert_eq!(t.pixel(0, 0), BLUE);
    assert_eq!(t.card.pixel(0, 256), 1000 << 8);
    t.set(0x338, &[0]);

    // Count in the stencil: where the depth fails and where it passes
    t.set(0x32C, &[1]);
    t.set(0x360, &[0xFF, 0x207, 5, 0xFF, 0x1E00, 0x1E02, 0x1E01]);
    t.rectangle([0.0, 1.0], [2.0, 1.0], 2000.0, WHITE);
    t.rectangle([0.0, 1.0], [2.0, 1.0], 2000.0, WHITE);
    t.rectangle([2.0, 1.0], [2.0, 1.0], 10.0, WHITE);
    assert_eq!(t.card.pixel(0, 257) & 0xFF, 2);
    assert_eq!(t.card.pixel(2, 257) & 0xFF, 5);
    // Draw only where it is five.
    t.set(0x364, &[0x202]);
    t.set(0x30C, &[0]);
    t.rectangle([0.0, 1.0], [8.0, 1.0], 0.0, BLUE);
    assert_eq!(t.card.pixels(1, 0..5), [RED, RED, BLUE, BLUE, RED]);
    t.card.assert_fine();
}

#[test]
fn alpha_blending_and_logic() {
    let mut t = Test::new();
    t.rectangle([0.0, 0.0], [8.0, 8.0], 0.0, 0xFF80_4000);
    t.set(0x300, &[1]);
    t.set(0x33C, &[0x204, 0x7F]);
    t.rectangle([0.0, 0.0], [1.0, 1.0], 0.0, 0x7FFF_FFFF);
    assert_eq!(t.pixel(0, 0), 0xFF80_4000);
    t.rectangle([0.0, 0.0], [1.0, 1.0], 0.0, 0x80FF_FFFF);
    assert_eq!(t.pixel(0, 0), 0x80FF_FFFF);
    t.set(0x300, &[0]);
    t.set(0x304, &[1]);
    t.set(0x344, &[0x302, 0x303]);
    t.rectangle([1.0, 0.0], [1.0, 1.0], 0.0, 0x4000_00FF);
    // A quarter of blue, and alpha by the same factors
    assert_eq!(t.pixel(1, 0), 0xCF60_3040);
    // The old color less the new one
    t.set(0x344, &[1, 1, 0, 0x800B]);
    t.rectangle([2.0, 0.0], [1.0, 1.0], 0.0, 0x0010_5000);
    assert_eq!(t.pixel(2, 0), 0xFF70_0000);
    t.set(0x17BC, &[1, 0x1506]);
    t.set(0x358, &[0x0001_0101]);
    t.rectangle([3.0, 0.0], [1.0, 1.0], 0.0, WHITE);
    assert_eq!(t.pixel(3, 0), 0xFF7F_BFFF);
    t.card.assert_fine();
}

#[test]
fn sixteen_bits_and_swizzled_targets() {
    let mut t = Test::new();
    t.target(0x123, 128);
    t.rectangle([0.0, 0.0], [64.0, 64.0], 0.0, 0xFFFF_8000);
    assert_eq!(t.pixel(0, 0), 0xFC00_FC00);
    // Half a step more on half of the pixels
    t.set(0x310, &[1]);
    t.rectangle([0.0, 0.0], [64.0, 64.0], 0.0, 0xFF04_0000);
    let red = (0..2)
        .flat_map(|x| t.pixel(x, 0).to_le_bytes())
        .skip(1)
        .step_by(2)
        .filter(|v| *v == 8)
        .count();
    assert_eq!(red, 2);

    // The bits of X and Y alternate.
    t.target(0x228, 0);
    t.rectangle([3.0, 1.0], [1.0, 1.0], 0.0, BLUE);
    assert_eq!(t.pixel(0b111, 0), BLUE);
    t.card.assert_fine();
}

/// The driver of Windows XP uses format 4 for some programs, and starts the card again
/// if it is refused.
#[test]
fn bits_without_a_use_are_zeros_or_ones() {
    let mut t = Test::new();
    for (format, expected) in [
        (0x121, 0x7E10_7E10),
        (0x122, 0xFE10_FE10),
        (0x124, 0x00FF_8080),
        (0x125, 0xFFFF_8080),
    ] {
        t.target(format, 256);
        t.set(0x1D94, &[0xF3]);
        t.set(0x304, &[0]);
        t.rectangle([0.0, 0.0], [64.0, 64.0], 0.0, 0x40FF_8080);
        assert_eq!(t.pixel(1, 1), expected, "{format:X}");
        // The alpha of what is there counts as 1.
        t.set(0x304, &[1]);
        t.set(0x344, &[0x304, 0]);
        t.rectangle([0.0, 0.0], [64.0, 64.0], 0.0, 0x40FF_8080);
        assert_eq!(t.pixel(1, 1), expected, "{format:X}");
        t.card.assert_fine();
    }
}

#[test]
fn what_is_behind_the_viewer_is_clipped() {
    let mut t = Test::new();
    // X and Y are divided by the depth in front of the viewer.
    let mut matrix = IDENTITY;
    (matrix[2], matrix[6]) = (32.0, 32.0);
    (matrix[14], matrix[15]) = (1.0, 0.0);
    t.floats(0x680, &matrix);
    // A floor that begins behind the viewer and ends far away
    t.color(GREEN);
    let floor = [
        [-1000.0, 32.0, -5.0],
        [-1000.0, 32.0, 100.0],
        [1000.0, 32.0, 100.0],
        [1000.0, 32.0, -5.0],
    ];
    t.draw(QUADS, &floor);
    let rows: Vec<bool> = (0..64).map(|y| t.pixel(32, y) == GREEN).collect();
    // 32 + 32 / 100 is above the center of the first row.
    assert!(rows[..32].iter().all(|v| !v) && rows[32..].iter().all(|v| *v));
    // Only the first row is so far away that the sides can be seen.
    assert_eq!(t.card.pixels(32, 15..49)[..2], [BLACK, GREEN]);
    assert_eq!(t.count(), 32 + 31 * 64);

    // Behind the far plane
    let mut t = Test::new();
    t.floats(0x398, &[1000.0]);
    t.color(RED);
    t.draw(
        TRIANGLES,
        &[[0.0, 0.0, 0.0], [0.0, 64.0, 0.0], [64.0, 0.0, 2000.0]],
    );
    assert_eq!((t.pixel(30, 0), t.pixel(33, 0)), (RED, BLACK));
    // Both limits only limit the depth.
    t.set(0x1D78, &[0x11]);
    t.set(0x30C, &[1]);
    t.set(0x354, &[0x207]);
    t.draw(
        TRIANGLES,
        &[[0.0, 0.0, 0.0], [0.0, 64.0, 0.0], [64.0, 0.0, 2000.0]],
    );
    assert_eq!(t.pixel(50, 0), RED);
    assert_eq!(t.card.pixel(50, 256) >> 8, 1000);
    t.card.assert_fine();
}

#[test]
fn sides_lines_and_points() {
    let mut t = Test::new();
    let left = [[0.0, 0.0, 0.0], [0.0, 8.0, 0.0], [8.0, 0.0, 0.0]];
    let right = [left[0], left[2], left[1]];
    t.color(RED);
    t.set(0x308, &[1]);
    // The back turns clockwise.
    t.draw(TRIANGLES, &right);
    assert_eq!(t.count(), 0);
    t.set(0x3A0, &[0x900]);
    t.draw(TRIANGLES, &left);
    assert_eq!(t.count(), 0);
    t.draw(TRIANGLES, &right);
    assert_eq!(t.pixel(0, 0), RED);

    let mut t = Test::new();
    t.color(GREEN);
    t.draw(
        2,
        &[
            [2.5, 3.5, 0.0],
            [10.5, 3.5, 0.0],
            [4.5, 10.5, 0.0],
            [4.5, 20.5, 0.0],
        ],
    );
    assert_eq!(t.count(), 8 + 10);
    assert_eq!(
        (t.pixel(9, 3), t.pixel(10, 3), t.pixel(4, 19)),
        (GREEN, BLACK, GREEN)
    );
    // Wide, and slanted: as many pixels in each column
    t.set(0x380, &[24]);
    t.draw(2, &[[20.5, 30.5, 0.0], [40.5, 40.5, 0.0]]);
    assert_eq!(t.count(), 18 + 60);
    t.set(0x43C, &[32]);
    t.draw(1, &[[50.0, 50.0, 0.0]]);
    assert_eq!(t.count(), 78 + 16);
    // A square with only its edges
    let mut t = Test::new();
    t.color(BLUE);
    t.set(0x38C, &[0x1B01, 0x1B01]);
    let (a, b) = (10.5, 20.5);
    t.draw(QUADS, &[[a, a, 0.0], [a, b, 0.0], [b, b, 0.0], [b, a, 0.0]]);
    assert_eq!(t.count(), 40);
    // A loop has one line more than a strip.
    let mut t = Test::new();
    t.color(WHITE);
    let corners = [[a, a, 0.0], [b, a, 0.0], [b, b, 0.0], [a, b, 0.0]];
    t.draw(4, &corners);
    assert_eq!(t.count(), 30);
    t.draw(3, &corners);
    assert_eq!(t.count(), 40);
    // Every second row of a stipple
    let mut t = Test::new();
    t.set(0x147C, &[1]);
    let rows: Vec<u32> = (0..32)
        .map(|i| if i % 2 == 0 { 1 << 31 } else { 0 })
        .collect();
    t.set(0x1480, &rows);
    t.rectangle([0.0, 0.0], [64.0, 4.0], 0.0, RED);
    assert_eq!(t.count(), 4);
    assert_eq!((t.pixel(32, 2), t.pixel(1, 0)), (RED, BLACK));
    t.card.assert_fine();
}

#[test]
fn textures_are_read_in_all_layouts() {
    let mut t = Test::new();
    // 4 x 2: X0, Y0, X1. Nearest pixels
    t.words(TEXTURES, &[1, 2, 3, 4, 5, 6, 7, 8]);
    t.texture(6, [2, 1], 0x0101_0000);
    t.textured([4.0, 2.0], [1.0, 1.0]);
    assert_eq!(t.card.pixels(0, 0..4), [1, 2, 5, 6]);
    assert_eq!(t.card.pixels(1, 0..4), [3, 4, 7, 8]);
    // Three times, and then the edge
    t.textured([12.0, 2.0], [3.0, 1.0]);
    assert_eq!(t.card.pixels(0, 6..10), [5, 6, 1, 2]);
    t.set(0x1B08, &[0x1_0103]);
    t.textured([12.0, 2.0], [3.0, 1.0]);
    assert_eq!(t.card.pixels(0, 2..6), [5, 6, 6, 6]);
    t.set(0x1B08, &[0x1_0102]);
    t.textured([12.0, 2.0], [3.0, 1.0]);
    assert_eq!(t.card.pixels(0, 2..7), [5, 6, 6, 5, 2]);
    t.set(0x1B08, &[0x1_0104]);
    t.set(0x1B24, &[0x99]);
    t.textured([12.0, 2.0], [3.0, 1.0]);
    assert_eq!(t.card.pixels(0, 3..5), [6, 0x99]);

    // A rectangle with a pitch, coordinates in pixels, and 16 bits
    t.memory(
        TEXTURES,
        &[0x00, 0xF8, 0xE0, 0x07, 0x1F, 0x00, 0, 0, 0xFF, 0xFF],
    );
    t.texture(0x11, [0, 0], 0x0101_0000);
    t.set(0x1B10, &[8 << 16]);
    t.set(0x1B1C, &[3 << 16 | 2]);
    t.textured([3.0, 2.0], [3.0, 2.0]);
    assert_eq!(t.card.pixels(0, 0..3), [RED, GREEN, BLUE]);
    assert_eq!(t.pixel(0, 1), WHITE);

    // The highest of 16 bits is the alpha of one format, and means nothing in the other.
    t.memory(TEXTURES, &[0x00, 0x7C, 0x00, 0xFC]);
    for (format, first) in [(2, RED & 0xFF_FFFF), (3, RED)] {
        t.texture(format, [1, 0], 0x0101_0000);
        t.textured([2.0, 1.0], [1.0, 1.0]);
        assert_eq!(t.card.pixels(0, 0..2), [first, RED]);
    }

    // Colors of a table
    t.words(TEXTURES + 0x400, &[RED, GREEN, BLUE]);
    t.memory(TEXTURES, &[2, 1, 0, 1]);
    t.texture(0x0B, [1, 1], 0x0101_0000);
    t.set(0x1B20, &[TEXTURES + 0x400]);
    t.textured([2.0, 2.0], [1.0, 1.0]);
    assert_eq!(t.card.pixels(0, 0..2), [BLUE, GREEN]);
    assert_eq!(t.card.pixels(1, 0..2), [RED, GREEN]);
    t.card.assert_fine();
}

#[test]
fn compressed_textures() {
    let mut t = Test::new();
    // Red and blue: both, and the two between them
    t.memory(TEXTURES, &[0x00, 0xF8, 0x1F, 0x00, 0b11_10_01_00, 0, 0, 0]);
    t.texture(0x0C, [2, 2], 0x0101_0000);
    t.textured([4.0, 4.0], [1.0, 1.0]);
    assert_eq!(
        t.card.pixels(0, 0..4),
        [RED, BLUE, 0xFFAA_0055, 0xFF55_00AA]
    );
    // The other way round there is a clear pixel.
    t.memory(TEXTURES, &[0x1F, 0x00, 0x00, 0xF8]);
    t.textured([4.0, 4.0], [1.0, 1.0]);
    assert_eq!(t.card.pixels(0, 0..4), [BLUE, RED, 0xFF80_0080, 0]);
    // With alpha: 4 bits, and two values with those between them
    t.memory(
        TEXTURES,
        &[
            0x40, 0, 0, 0, 0, 0, 0, 0, 0x1F, 0x00, 0x00, 0xF8, 0, 0, 0, 0,
        ],
    );
    t.texture(0x0E, [2, 2], 0x0101_0000);
    t.textured([4.0, 4.0], [1.0, 1.0]);
    assert_eq!(t.card.pixels(0, 0..2), [0x0000_00FF, 0x4400_00FF]);
    t.memory(TEXTURES, &[200, 60, 0b1000_1000, 0b0011]);
    t.texture(0x0F, [2, 2], 0x0101_0000);
    t.textured([4.0, 4.0], [1.0, 1.0]);
    let alphas: Vec<u32> = t.card.pixels(0, 0..4).iter().map(|v| v >> 24).collect();
    // Codes 0, 1, 6 and 1
    assert_eq!(alphas, [200, 60, 100, 60]);
    t.card.assert_fine();
}

#[test]
fn filters_and_mipmaps() {
    let mut t = Test::new();
    t.words(TEXTURES, &[BLACK, WHITE, BLACK, WHITE]);
    t.texture(6, [1, 1], 0x0202_0000);
    t.set(0x1B08, &[0x3_0303]);
    t.textured([8.0, 8.0], [1.0, 1.0]);
    let row: Vec<u32> = t.card.pixels(3, 0..8).iter().map(|v| v & 0xFF).collect();
    assert_eq!(row, [0, 0, 32, 96, 159, 223, 255, 255]);

    // 8 x 8, 4 x 4, 2 x 2 and 1 x 1 with a color each
    let levels = [vec![RED; 64], vec![GREEN; 16], vec![BLUE; 4], vec![WHITE]].concat();
    t.words(TEXTURES, &levels);
    t.texture(6, [3, 3], 0x0103_0000);
    let format = 3 << 24 | 3 << 20 | 1 << 19 | 6 << 8 | 0x29;
    t.set(0x1B04, &[format]);
    t.set(0x1B0C, &[1 << 30 | 3 << 14]);
    for (size, color) in [
        (16.0, RED),
        (8.0, RED),
        (4.0, GREEN),
        (2.0, BLUE),
        (1.0, WHITE),
    ] {
        t.textured([size, size], [1.0, 1.0]);
        assert_eq!(t.pixel(0, 0), color, "{size}");
    }
    // At most and at least so small, and one level more
    t.set(0x1B0C, &[1 << 30 | 1 << 14]);
    t.textured([1.0, 1.0], [1.0, 1.0]);
    assert_eq!(t.pixel(0, 0), GREEN);
    t.set(0x1B0C, &[1 << 30 | 3 << 14 | 2 << 26]);
    t.textured([8.0, 8.0], [1.0, 1.0]);
    assert_eq!(t.pixel(0, 0), BLUE);
    t.set(0x1B0C, &[1 << 30 | 3 << 14]);
    t.set(0x1B14, &[0x0103_0100]);
    t.textured([8.0, 8.0], [1.0, 1.0]);
    assert_eq!(t.pixel(0, 0), GREEN);
    // Halfway between two levels
    t.set(0x1B14, &[0x0105_0080]);
    t.textured([8.0, 8.0], [1.0, 1.0]);
    assert_eq!(t.pixel(0, 0), 0xFF80_8000);
    t.card.assert_fine();
}

#[test]
fn texture_coordinates_keep_their_perspective() {
    let mut t = Test::new();
    t.words(TEXTURES, &[RED, GREEN]);
    t.texture(6, [1, 0], 0x0101_0000);
    t.set(0x17FC, &[QUADS]);
    // The right side is three times as far away: half of the texture is at three
    // quarters of the picture.
    for (s, x, y, w) in [
        (0.0, 0.0, 0.0, 1.0),
        (0.0, 0.0, 64.0, 1.0),
        (1.0, 64.0, 64.0, 3.0),
        (1.0, 64.0, 0.0, 3.0),
    ] {
        t.floats(0x1590, &[s, 0.0]);
        t.floats(0x1518, &[x * w, y * w, 0.0, w]);
    }
    t.set(0x17FC, &[0]);
    assert_eq!(t.card.pixels(20, 46..50), [RED, RED, GREEN, GREEN]);
    t.card.assert_fine();
}

#[test]
fn cube_maps_and_volumes() {
    let mut t = Test::new();
    // Six sides with one pixel
    t.words(TEXTURES, &[1, 2, 3, 4, 5, 6]);
    t.texture(6, [0, 0], 0x0101_0000);
    t.set(0x1B04, &[6 << 8 | 0x2D]);
    let ways = [
        [1.0, 0.2, 0.3],
        [-1.0, 0.2, 0.3],
        [0.1, 1.0, 0.3],
        [0.1, -1.0, 0.3],
        [0.1, 0.2, 1.0],
        [0.1, 0.2, -1.0],
    ];
    for (i, way) in ways.into_iter().enumerate() {
        t.floats(0x15A0, &way);
        t.rectangle([i as f32, 0.0], [1.0, 1.0], 0.0, 0);
    }
    assert_eq!(t.card.pixels(0, 0..6), [1, 2, 3, 4, 5, 6]);

    // 2 x 2 x 2
    t.words(TEXTURES, &[1, 2, 3, 4, 5, 6, 7, 8]);
    t.set(0x1B04, &[1 << 28 | 1 << 24 | 1 << 20 | 6 << 8 | 0x39]);
    for (i, place) in [[0.2, 0.7, 0.2], [0.7, 0.2, 0.7]].into_iter().enumerate() {
        t.floats(0x15A0, &place);
        t.rectangle([i as f32, 0.0], [1.0, 1.0], 0.0, 0);
    }
    assert_eq!(t.card.pixels(0, 0..2), [3, 6]);
    t.card.assert_fine();
}

#[test]
fn combiners_multiply_add_and_choose() {
    let mut t = Test::new();
    let once = |t: &mut Test| {
        t.rectangle([0.0, 0.0], [1.0, 1.0], 0.0, 0x40FF_8020);
        t.pixel(0, 0)
    };
    // Spare 0 as the result, with the primary color times a constant
    t.set(0xAC0, &[0x0401_0000]);
    t.set(0x1E40, &[0xC0]);
    t.set(0x260, &[0x1411_0000]);
    t.set(0xAA0, &[0xC0]);
    t.set(0xA60, &[0x8080_FF00]);
    t.set(0x288, &[0x0C, 0x1C00]);
    assert_eq!(once(&mut t), 0x2080_8000);
    // Color * constant + (1 - alpha) * second constant, twice
    t.set(0xAC0, &[0x0401_3402]);
    t.set(0xA80, &[0x0020_2020]);
    t.set(0x1E40, &[1 << 16 | 0xC00]);
    assert_eq!(once(&mut t), 0x20FF_FF30);
    // The same as a dot product: of (1, 0, -0.75) and (0, 1, -1), expanded
    t.set(0xAC0, &[0x4441_0000]);
    t.set(0xA60, &[0x0080_FF00]);
    t.set(0x1E40, &[1 << 13 | 0xC0]);
    let dot = once(&mut t) & 0xFF;
    assert!((0xBD..=0xC1).contains(&dot), "{dot:X}");
    // Two stages: the second chooses by the alpha that the first one leaves.
    t.set(0x1E60, &[2]);
    t.set(0xAC0, &[0, 0x0120_0220]);
    t.set(0x1E40, &[0, 1 << 14 | 0xC00]);
    t.set(0xA64, &[RED]);
    t.set(0xA84, &[GREEN]);
    t.set(0x260, &[0x1120_0000]);
    for (alpha, color) in [(0x7F, RED), (0x81, GREEN)] {
        t.set(0xA60, &[alpha << 24]);
        assert_eq!(once(&mut t) & 0xFF_FFFF, color & 0xFF_FFFF);
    }
    // The final stage: a mix by a factor, and the product of two inputs
    t.set(0x1E60, &[1]);
    t.set(0x1E20, &[0x8000_0000]);
    t.set(0x1E24, &[0x0000_00FF]);
    t.set(0x288, &[0x1104_020F, 0x0404_3000]);
    // Half, half of the other half, and the square; alpha is all of it
    let v = once(&mut t);
    assert_eq!(v >> 8, 0xFF_FF81);
    assert_eq!(v & 0xFF, 0x93);
    t.card.assert_fine();
}

#[test]
fn texture_stages_use_each_other() {
    let mut t = Test::new();
    t.texture(6, [0, 0], 0x0101_0000);
    let second = |t: &mut Test, operation: u32, format: u32| {
        t.set(
            0x1B40,
            &[TEXTURES + 0x100, 0x29 | 1 << 20 | 1 << 24 | format << 8],
        );
        t.set(0x1B48, &[0x1_0101, 1 << 30, 0, 0x0101_0000]);
        t.set(0x1E70, &[operation << 5 | 1]);
        t.combine(9);
    };
    let draw = |t: &mut Test| {
        t.rectangle([0.0, 0.0], [1.0, 1.0], 0.0, 0);
        t.pixel(0, 0)
    };
    t.words(TEXTURES + 0x100, &[1, 2, 3, 4]);
    // Alpha and red, or green and blue, are the coordinates.
    t.words(TEXTURES, &[0xC040_40C0]);
    second(&mut t, 0xF, 6);
    assert_eq!(draw(&mut t), 2);
    second(&mut t, 0x10, 6);
    assert_eq!(draw(&mut t), 3);
    // Steps are added to them: half to the right by a quarter of -2.
    t.memory(TEXTURES, &[0x7F, 0x81]);
    t.texture(0x28, [0, 0], 0x0101_0000);
    second(&mut t, 6, 6);
    t.floats(0x1B68, &[0.5, 0.0, 0.0, -0.5]);
    t.floats(0x15B8, &[0.2, 0.2]);
    assert_eq!(draw(&mut t), 4);
    // The third stage reads at two dot products.
    t.words(TEXTURES, &[0xFFFF_8080]);
    t.texture(6, [0, 0], 0x0101_0000);
    second(&mut t, 0x11, 6);
    t.set(
        0x1B80,
        &[TEXTURES + 0x100, 0x29 | 1 << 20 | 1 << 24 | 6 << 8],
    );
    t.set(0x1B88, &[0x1_0101, 1 << 30, 0, 0x0101_0000]);
    t.set(0x1E70, &[9 << 10 | 0x11 << 5 | 1]);
    t.set(0x1E74, &[0x110]);
    t.combine(0xA);
    t.floats(0x15C8, &[0.7, 0.0, 0.0, 1.0]);
    t.floats(0x15F0, &[0.2, 0.0, 0.0, 1.0]);
    assert_eq!(draw(&mut t), 2);
    t.floats(0x15F0, &[0.7, 0.0, 0.0, 1.0]);
    assert_eq!(draw(&mut t), 4);

    // A stage without a texture leaves pixels out.
    t.set(0x1E70, &[5]);
    t.set(0x17F8, &[1]);
    t.combine(4);
    for (s, color) in [(-1.0, BLUE), (1.0, BLACK)] {
        t.rectangle([0.0, 0.0], [1.0, 1.0], 0.0, BLACK);
        t.floats(0x15A0, &[-1.0, 0.0, 0.0, 0.0]);
        t.rectangle([0.0, 0.0], [1.0, 1.0], 0.0, BLACK);
        t.floats(0x15A0, &[s, 0.0, 0.0, 0.0]);
        t.rectangle([0.0, 0.0], [1.0, 1.0], 0.0, BLUE);
        assert_eq!(t.pixel(0, 0), color);
    }
    t.card.assert_fine();
}

/// Words of an instruction from its fields: first bit and value
fn instruction(fields: &[(u32, u128)]) -> [u32; 4] {
    let bits = fields.iter().fold(0, |all, (at, v)| all | v << at);
    [96, 64, 32, 0].map(|at| (bits >> at) as u32)
}

/// A source with its parts in order: 2 is an input, 3 a constant, and others are
/// temporary registers
const INPUT: u128 = 0b00_01_10_11 << 6 | 2;
const CONSTANT: u128 = 0b00_01_10_11 << 6 | 3;
const TEMPORARY: u128 = 0b00_01_10_11 << 6 | 1;

/// Position * a constant + another, and the color from a constant with a number
fn program() -> Vec<[u32; 4]> {
    vec![
        // R2 = v0 * c[100]
        instruction(&[
            (85, 2),
            (77, 100),
            (58, INPUT),
            (43, CONSTANT),
            (20, 2),
            (24, 0xF),
        ]),
        // The address from the first number of the fog attribute
        instruction(&[(85, 0xD), (73, 5), (58, INPUT)]),
        // Position = R2 + c[101]
        instruction(&[
            (85, 3),
            (77, 101),
            (58, TEMPORARY | 2 << 2),
            (28, CONSTANT),
            (12, 0xF),
            (11, 1),
        ]),
        // Color = c[A0 + 102]
        instruction(&[
            (85, 1),
            (77, 102),
            (1, 1),
            (58, CONSTANT),
            (12, 0xF),
            (11, 1),
            (3, 3),
            (0, 1),
        ]),
    ]
}

fn load_program(t: &mut Test) {
    t.set(0x1E94, &[2]);
    t.set(0x1E9C, &[10, 10]);
    let words = program().concat();
    t.set(0xB00, &words);
    t.set(0x1EA4, &[100]);
    t.floats(0xB80, &[2.0, 2.0, 1.0, 1.0, 10.0, 0.0, 0.0, 0.0]);
    t.floats(0xB80, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0]);
}

#[test]
fn a_program_transforms_vertices() {
    let mut t = Test::new();
    load_program(&mut t);
    for (fog, x, color) in [(0.0, 10, RED), (1.9, 26, BLUE)] {
        t.floats(0x1698, &[fog]);
        let x = (x - 10) as f32 / 2.0;
        t.rectangle([x, 1.0], [2.0, 2.0], 0.0, 0);
        assert_eq!(
            t.card.pixels(2, x as u32 * 2 + 9..x as u32 * 2 + 15)[1..5],
            [color; 4]
        );
    }
    assert_eq!(t.count(), 32);
    t.card.assert_fine();
}

#[test]
fn the_scalar_unit_works_beside_the_other() {
    // R1 = 1 / v.x beside R3 = v, and then functions
    let words = [
        instruction(&[
            (85, 1),
            (89, 2),
            (58, INPUT),
            (28, INPUT),
            (20, 3),
            (24, 0xF),
            (16, 0xF),
        ]),
        instruction(&[
            (85, 1),
            (58, TEMPORARY | 1 << 2),
            (12, 0xF),
            (11, 1),
            (3, 9),
        ]),
        instruction(&[
            (89, 7),
            (28, TEMPORARY | 3 << 2),
            (12, 0xF),
            (11, 1),
            (3, 10),
            (2, 1),
        ]),
        instruction(&[(89, 5), (28, INPUT), (12, 0xF), (11, 1), (3, 11), (2, 1)]),
        instruction(&[
            (89, 6),
            (28, INPUT),
            (12, 0xF),
            (11, 1),
            (3, 12),
            (2, 1),
            (0, 1),
        ]),
    ];
    let program: Vec<_> = words
        .iter()
        .map(|words| Instruction::decode(words))
        .collect();
    let mut inputs = [[0.0; 4]; 16];
    inputs[0] = [2.5, 0.5, 0.0, 2.0];
    let outputs = program::run(&program, 0, &inputs, &mut [0.0; CONSTANTS * 4]);
    assert_eq!(outputs[9], [0.4; 4]);
    assert_eq!(outputs[10], [1.0, 2.5, 0.25, 1.0]);
    assert_eq!(outputs[11][..2], [4.0, 0.5]);
    assert!((outputs[11][2] - 5.656_854).abs() < 1e-3);
    assert_eq!(outputs[12][..2], [1.0, 1.25]);
}

#[test]
fn vertices_come_from_arrays() {
    let mut t = Test::new();
    // Positions as shorts, and colors as bytes with blue first, in another memory
    let mut positions = Vec::new();
    for (x, y) in [(0, 0), (0, 8), (8, 8), (8, 0), (20, 0), (20, 8)] {
        positions.push(y << 16 | x);
    }
    t.words(ARRAYS, &positions);
    for (i, color) in [RED, RED, RED, RED, BLUE, BLUE].into_iter().enumerate() {
        t.card.ram.0[0x8_1000 + i * 8..][..4].copy_from_slice(&color.to_le_bytes());
    }
    t.set(0x1720, &[ARRAYS]);
    t.set(0x1760, &[4 << 8 | 2 << 4 | 5]);
    t.set(0x172C, &[1 << 31 | 0x1000]);
    t.set(0x176C, &[8 << 8 | 4 << 4]);
    // Four in a row, by a batch
    t.set(0x17FC, &[QUADS]);
    t.set(0x1810, &[3 << 24]);
    t.set(0x17FC, &[0]);
    assert_eq!(t.count(), 64);
    assert_eq!(t.pixel(7, 7), RED);
    // By their numbers, two and one at a time
    t.set(0x17FC, &[QUADS]);
    t.set(0x1800, &[2 << 16 | 3]);
    t.set(0x1808 | 1 << 30, &[5, 4]);
    t.set(0x17FC, &[0]);
    assert_eq!(t.count(), 160);
    assert_eq!(t.pixel(18, 1) & 0xFF, 0xDF);

    // In the push buffer, with the same formats
    t.set(0x17FC, &[TRIANGLES]);
    let vertex = [30, GREEN, 8 << 16 | 30, GREEN, 38, GREEN];
    t.set(0x1818 | 1 << 30, &vertex);
    t.set(0x17FC, &[0]);
    assert_eq!(t.pixel(30, 0), GREEN);

    // The second triangle begins with the last vertex of the first one.
    t.set(0x1D94, &[0xF3]);
    t.set(0x17FC, &[TRIANGLES]);
    let vertex = [0, GREEN, 8, GREEN, 8 << 16, GREEN];
    t.set(0x1818 | 1 << 30, &vertex);
    t.set(0x1828, &[0]);
    t.set(0x1818 | 1 << 30, &[8, GREEN, 8 << 16 | 8, GREEN]);
    t.set(0x17FC, &[0]);
    assert_eq!(t.count(), 64);
    t.card.assert_fine();

    // Outside the memory
    t.set(0x1720, &[0x0FFF_0000]);
    t.set(0x17FC, &[TRIANGLES]);
    t.set(0x1808, &[0]);
    assert_eq!(t.card.read(0x40_0100), 1 << 20);
    assert_eq!(t.card.read(0x40_0108), 1 << 2);
}

#[test]
fn a_program_sees_how_far_the_card_has_come() {
    let mut t = Test::new();
    t.set(0x1A4, &[0xBEEF_0001]);
    for (method, v) in [(0x1D70, 0x1234_5678), (0x1D74, 0x1234_5679)] {
        t.set(0x1D6C, &[0x8010]);
        t.set(method, &[v]);
        let bytes: Vec<u8> = (0x8010..0x8014)
            .map(|at| t.card.vga.nv_memory_read(at))
            .collect();
        assert_eq!(bytes, v.to_le_bytes());
    }
    t.card.assert_fine();
}

#[test]
fn light_falls_on_surfaces() {
    let mut t = Test::new();
    t.set(0x314, &[1]);
    t.set(0x3A4, &[1]);
    t.floats(0xA10, &[0.1, 0.0, 0.0]);
    t.floats(0x3B4, &[0.5]);
    // Far away at an angle of 60 degrees, white
    t.set(0x3BC, &[1]);
    t.floats(0x1000, &[0.0, 0.1, 0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0]);
    t.floats(0x1034, &[0.0, 0.75f32.sqrt(), 0.5]);
    t.floats(0x1530, &[0.0, 0.0, 9.0]);
    t.rectangle([0.0, 0.0], [1.0, 1.0], 0.0, 0);
    assert_eq!(t.pixel(0, 0), 0x8099_9980);
    // The color of the vertex for the diffuse light
    t.set(0x298, &[1 << 4]);
    t.rectangle([0.0, 0.0], [1.0, 1.0], 0.0, 0x20FF_0000);
    assert_eq!(t.pixel(0, 0), 0x2099_1A00);
    // From a place six pixels in front, 16 / (d d) as strong
    t.set(0x298, &[0]);
    t.floats(0xA10, &[0.0; 3]);
    t.set(0x3BC, &[2]);
    t.floats(0x1000, &[0.0; 3]);
    t.floats(0x105C, &[4.5, 4.5, 2.0, 0.0, 0.0, 0.0625]);
    t.floats(0x1068, &[0.0, 0.0, 0.0625]);
    t.floats(0x394, &[-100.0]);
    t.draw(1, &[[4.5, 4.5, -4.0]]);
    let v = t.pixel(4, 4) & 0xFF;
    assert!((0x70..=0x72).contains(&v), "{v:X}");
    // Highlights: the coefficients for an exponent of 8
    t.floats(0x1000, &[0.0; 6]);
    t.floats(0x1018, &[0.0, 1.0, 0.0]);
    t.set(0x3BC, &[1]);
    t.floats(0x9E0, &[-0.6443, -2.35639, 2.75481]);
    t.floats(0x1034, &[0.0, 0.0, 1.0]);
    t.floats(0x1028, &[0.0, 0.19f32.sqrt(), 0.9]);
    t.rectangle([0.0, 0.0], [1.0, 1.0], 0.0, 0);
    let v = (t.pixel(0, 0) >> 8 & 0xFF) as f32 / 255.0;
    assert!((v - 0.9f32.powi(8)).abs() < 0.05, "{v}");
    // The other side is dark, with two materials.
    t.set(0x17C4, &[1]);
    t.floats(0x17A0, &[0.0, 0.0, 1.0]);
    t.draw(
        TRIANGLES,
        &[[0.0, 0.0, 0.0], [9.0, 0.0, 0.0], [0.0, 9.0, 0.0]],
    );
    assert_eq!(t.pixel(0, 0) & 0xFF_FFFF, 0xFF);
    t.card.assert_fine();
}

#[test]
fn generated_coordinates_and_fog() {
    let mut t = Test::new();
    t.words(TEXTURES, &[RED, GREEN]);
    t.texture(6, [1, 0], 0x0101_0000);
    // S is a part of X, and then moved by the matrix.
    t.set(0x3C0, &[0x2401, 0, 0, 0]);
    t.floats(0x840, &[1.0 / 16.0, 0.0, 0.0, 0.0]);
    let mut matrix = IDENTITY;
    matrix[3] = 0.25;
    t.floats(0x6C0, &matrix);
    t.set(0x420, &[1]);
    t.rectangle([0.0, 0.0], [16.0, 1.0], 0.0, 0);
    assert_eq!(t.card.pixels(0, 3..5), [RED, GREEN]);
    assert_eq!(t.card.pixels(0, 11..13), [GREEN, RED]);

    // Fog by the distance, mixed in the final stage: factor * color + rest * fog
    t.combine(4);
    t.set(0x288, &[0x1304_0300, 0x1400]);
    t.set(0x29C, &[0x2601, 3, 1, 0x0000_00FF]);
    let (start, end) = (100.0, 300.0);
    t.floats(0x9C0, &[2.0 + start / (end - start), -1.0 / (end - start)]);
    t.floats(0x394, &[-1000.0]);
    for (z, color) in [(50.0, BLUE), (-150.0, 0xFF40_00BF), (400.0, RED)] {
        t.rectangle([0.0, 0.0], [1.0, 1.0], z, BLUE);
        assert_eq!(t.pixel(0, 0), color, "{z}");
    }
    // An exponential one, with a density of 0.01: 1 / e is left.
    t.set(0x29C, &[0x802]);
    t.floats(0x9C0, &[1.5, -0.0009]);
    t.rectangle([0.0, 0.0], [1.0, 1.0], 100.0, BLUE);
    assert_eq!(t.pixel(0, 0) & 0xFF, 0x5E);
    t.card.assert_fine();
}

/// Many triangles with all that a pixel can go through
fn busy_picture(threads: usize) -> Vec<u32> {
    let mut t = Test::new();
    t.kelvin().threads = Some(threads);
    let pixels: Vec<u32> = (0..64u32).map(|i| i.wrapping_mul(0x4321_4567)).collect();
    t.words(TEXTURES, &pixels);
    t.texture(6, [3, 3], 0x0202_0000);
    t.set(0x304, &[1]);
    t.set(0x344, &[0x302, 0x303]);
    t.set(0x30C, &[1]);
    t.set(0x354, &[0x203]);
    t.set(0x17FC, &[TRIANGLES]);
    let mut seed = 1u32;
    for _ in 0..90 {
        let mut next = |most: f32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16 & 0x7FFF) as f32 / 32768.0 * most
        };
        let v = [next(80.0) - 8.0, next(80.0) - 8.0, next(1e6)];
        let at = [next(3.0), next(3.0)];
        t.floats(0x1590, &at);
        t.floats(0x1500, &v);
    }
    t.set(0x17FC, &[0]);
    t.card.assert_fine();
    [
        t.picture(),
        (0..64)
            .flat_map(|y| t.card.pixels(256 + y, 0..64))
            .collect(),
    ]
    .concat()
}

#[test]
fn threads_draw_the_same_picture() {
    let one = busy_picture(1);
    assert!(one.iter().filter(|v| **v == BLACK).count() < 2000);
    for threads in [2, 5] {
        assert!(busy_picture(threads) == one, "{threads}");
    }
}

/// Draw so many vertices from the arrays that a part of them is drawn before the end,
/// or in the given parts with some of the first and last ones again
fn long_picture(primitive: u32, parts: &[&[(u32, u32)]]) -> Vec<u32> {
    let mut t = Test::new();
    t.set(0x304, &[1]);
    t.set(0x344, &[1, 1]);
    t.color(1);
    let count = MOST_VERTICES as u32 + 1000;
    let place = |i: u32| ((i / 960 % 56 + (i * 3 % 8)) << 16) | (i / 16 % 60 + (i & 3));
    t.words(ARRAYS, &(0..count).map(place).collect::<Vec<_>>());
    t.set(0x1720, &[ARRAYS]);
    t.set(0x1760, &[4 << 8 | 2 << 4 | 5]);
    for part in parts {
        t.set(0x17FC, &[primitive]);
        for &(start, end) in *part {
            for first in (start..end).step_by(256) {
                let more = (end - first).min(256) - 1;
                t.set(0x1810, &[more << 24 | first]);
            }
        }
        t.set(0x17FC, &[0]);
    }
    t.card.assert_fine();
    t.picture()
}

#[test]
fn a_long_primitive_has_no_break() {
    let (most, count) = (MOST_VERTICES as u32, MOST_VERTICES as u32 + 1000);
    let half = most / 2;
    // A strip, triangles, and a loop with its last line by itself
    let strip = long_picture(6, &[&[(0, count)]]);
    assert!(strip.iter().filter(|v| **v != BLACK).count() > 3000);
    assert!(strip == long_picture(6, &[&[(0, half)], &[(half - 2, count)]]));
    let lines = long_picture(3, &[&[(0, count)]]);
    let parts: [&[(u32, u32)]; 3] = [
        &[(0, half)],
        &[(half - 1, count)],
        &[(count - 1, count), (0, 1)],
    ];
    assert!(lines == long_picture(4, &parts));
}

#[test]
fn a_save_state_keeps_a_primitive() {
    let mut t = Test::new();
    t.color(RED);
    t.set(0x17FC, &[TRIANGLES]);
    t.floats(0x1500, &[0.0, 0.0, 0.0]);
    t.floats(0x1500, &[0.0, 8.0, f32::NEG_INFINITY.max(0.0)]);
    // Numbers that JSON does not have
    t.floats(0x1590, &[f32::INFINITY, f32::NAN]);
    let state = serde_json::to_string(&t.card.vga).unwrap();
    t.card.vga = serde_json::from_str(&state).unwrap();
    t.floats(0x1500, &[8.0, 0.0, 0.0]);
    t.set(0x17FC, &[0]);
    assert_eq!(t.pixel(0, 0), RED);
    t.card.assert_fine();
}

/// Draw with registers that are set to anything, from a start for the numbers
fn draw_nonsense(mut seed: u32, count: usize) {
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut t = Test::new();
    for i in 0..count {
        if i % 400 == 0 {
            // Few of the settings that are left let anything through.
            t = Test::new();
        }
        let method = next() % 0x800 * 4;
        // The flips wait for the retrace.
        if (0x120..0x134).contains(&method) || method < 0x200 {
            continue;
        }
        let value = match next() % 6 {
            0 => next(),
            1 => next() & 0xFF,
            2 => 1 << (next() % 32),
            3 => (next() as i32 >> 12) as f32 as u32,
            4 => (next() as i32 as f32 / 1e6).to_bits(),
            _ => [0, !0, 0x7FC0_0000, 0x7F80_0000, 0x8000_0000, 1][next() as usize % 6],
        };
        t.set(method, &[value]);
        if i % 8 == 0 {
            let primitive = next() % 11;
            t.set(0x17FC, &[primitive]);
            for _ in 0..next() % 9 {
                let place = [0, 1, 2].map(|_| (next() % 100) as f32 - 18.0);
                t.floats(0x1500, &place);
            }
            t.set(0x17FC, &[0]);
        }
    }
}

#[test]
fn nonsense_does_no_harm() {
    draw_nonsense(1, 6000);
}

/// Numbers that look random, always the same
fn random(mut seed: u64) -> impl FnMut(u32) -> u32 {
    move |most| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as u32 % most
    }
}

/// Eight triangles with random settings, and textures after an address
fn random_scene(t: &mut Test, textures: u32, next: &mut impl FnMut(u32) -> u32) {
    t.set(0x30C, &[next(2)]);
    t.set(0x354, &[[0x203, 0x204, 0x206, 0x207][next(4) as usize]]);
    t.set(0x304, &[next(2)]);
    t.set(0x344, &[0x300 + next(8), 0x300 + next(8)]);
    t.set(0x300, &[next(4) / 3]);
    t.set(0x33C, &[0x204, next(200)]);
    t.set(0x2A4, &[next(2)]);
    t.set(0x29C, &[[0x2601, 0x800, 0x801, 0x802][next(4) as usize]]);
    t.floats(0x9C0, &[1.5, -0.001]);
    t.set(0x2A8, &[next(1 << 24)]);
    t.set(0x43C, &[8]);
    let formats = [
        0, 1, 2, 3, 4, 5, 6, 7, 0xC, 0xE, 0xF, 0x1A, 0x28, 0x2A, 0x2C, 0x33, 0x44, 0x45, 0xC, 0xE,
        0xF, 0x12, 0x11,
    ];
    for unit in 0..4 {
        let format = formats[next(formats.len() as u32) as usize];
        let log = next(7);
        let other = if next(3) == 0 { next(7) } else { log };
        let cube = if log == other && next(4) == 0 { 4 } else { 0 };
        let volume = if cube == 0 && next(5) == 0 { 1 } else { 0 };
        let kind = 0x29 + cube + volume * 0x10;
        let format =
            volume << 29 | other << 24 | log << 20 | next(2) << 19 | 7 << 16 | format << 8 | kind;
        let wraps = (next(5) + 1) | (next(5) + 1) << 8 | (next(5) + 1) << 16;
        let filter = (next(2) + 1) << 24 | (next(6) + 1) << 16 | next(0x2000);
        let at = 0x1B00 + unit * 0x40;
        let enable = 1 << 30 | next(3) << 26 | next(9) << 14;
        t.set(
            at,
            &[
                textures + next(64) * 64,
                format,
                wraps,
                enable,
                64 << 16,
                filter,
            ],
        );
        t.set(at + 0x1C, &[20 << 16 | 20]);
        t.set(at + 0x24, &[next(1 << 31)]);
    }
    let operations = [0, 1, 1, 1, 1, 4, 1, 6, 9, 0xF, 0x10, 0x11];
    let operations = (0..4)
        .map(|i| operations[next(12) as usize] << (i * 5))
        .sum();
    t.set(0x1E70, &[operations]);
    t.set(0x1E78, &[next(2) << 16 | next(3) << 20]);
    t.set(0x1E60, &[1 + next(4)]);
    for i in 0..4 {
        let mut inputs = || {
            let registers = [0, 1, 2, 3, 4, 5, 8, 9, 10, 11, 12, 13];
            (0..4).fold(0, |v, _| {
                v << 8 | next(16) << 4 | registers[next(12) as usize]
            })
        };
        t.set(0xAC0 + i * 4, &[inputs()]);
        t.set(0x260 + i * 4, &[inputs()]);
        for results in [0x1E40, 0xAA0] {
            let places = [next(2) * 12, 13, 12].iter().fold(0, |v, r| v << 4 | r);
            t.set(results + i * 4, &[next(4) << 16 | next(16) << 12 | places]);
        }
        t.set(0xA60 + i * 4, &[next(1 << 31)]);
        t.set(0xA80 + i * 4, &[next(1 << 31)]);
    }
    t.set(0x288, &[0x0C04_0E0D, 0x0C0D_1C00 | next(2) << 7]);
    if next(4) == 0 {
        t.target(0x121 + next(4), 256);
    }
    t.set(0x17FC, &[TRIANGLES]);
    for _ in 0..24 {
        t.color(next(1 << 31) << 1);
        for unit in 0..4 {
            let v = [(); 4].map(|_| next(3000) as f32 / 1000.0 - 0.7);
            let most = if next(2) == 0 { 1.0 } else { 20.0 };
            let v = v.map(|v| v * most);
            t.floats(0x1A90 + unit * 0x10, &[v[0], v[1], v[2], v[3].abs() + 0.5]);
        }
        t.floats(
            0x1500,
            &[
                next(80) as f32 - 8.0,
                next(80) as f32 - 8.0,
                next(1 << 24) as f32,
            ],
        );
    }
    t.set(0x17FC, &[0]);
}

/// What is drawn together is the same as one after the other, also when the textures are
/// where something has been drawn, and when the depth is used as a color.
#[test]
fn scenes_that_wait_make_no_difference() {
    for seed in 0..60 {
        let [one_by_one, together] = [false, true].map(|waits| {
            let mut t = Test::new();
            t.waits = waits;
            scenes_in_all_places(t, seed)
        });
        assert!(one_by_one == together, "{seed}");
    }
}

/// What a graphics card draws stays there, and the processor changes the memory between.
#[cfg(feature = "gpu")]
#[test]
fn a_graphics_card_draws_in_all_places() {
    let Some(gpu) = emu_gpu::for_tests() else {
        return;
    };
    let (mut bytes, mut others) = (0, 0);
    for seed in emu_gpu::test_rounds(60) {
        let [processor, card] = [None, Some(gpu.clone())].map(|gpu| {
            let mut t = Test::new();
            t.card.vga.set_nv_gpu(gpu);
            t.waits = true;
            scenes_in_all_places(t, seed)
        });
        bytes += processor.iter().filter(|v| **v != 0).count();
        let both = processor.iter().zip(&card);
        let wrong = both.filter(|(a, b)| a.abs_diff(**b) > 2).count();
        others += wrong;
        if wrong > 0 {
            println!("{seed}: {wrong}");
        }
    }
    assert_eq!(gpu.lost(), None);
    println!("{others} of {bytes} are others");
    assert!(others * 1000 < bytes, "{others} of {bytes}");
}

#[cfg(feature = "gpu")]
#[test]
fn what_a_graphics_card_has_drawn_is_shown_and_saved() {
    let Some(gpu) = emu_gpu::for_tests() else {
        return;
    };
    let mut t = Test::new();
    t.card.vga.set_nv_gpu(Some(gpu));
    t.set(0x1D90, &[BLUE]);
    t.set(0x1D94, &[0xF0]);
    // Lines of 64 pixels with 32 bits
    for (i, v) in [(1, 79), (0x12, 9), (0x17, 0x43), (0x13, 32)] {
        t.card.vga.set_crtc(i, v);
    }
    t.card.vga.nv_register_write(0x60_13D4, 0x28);
    t.card.vga.nv_register_write(0x60_13D5, 3);
    assert!(t.card.vga.nv_is_ahead());
    let mut picture = Vec::new();
    t.card.vga.render(&mut picture);
    assert_eq!(picture[..3], [BLUE; 3]);

    t.set(0x1D90, &[RED]);
    t.set(0x1D94, &[0xF0]);
    // The picture is on its way when the next one is drawn.
    t.card.write(0x60_0800, 0);
    let saved = serde_json::to_string(&t.card.vga).unwrap();
    let copy: Vga = serde_json::from_str(&saved).unwrap();
    assert!(!copy.nv_is_ahead());
    assert_eq!(copy.memory[..4], RED.to_le_bytes());
    assert_eq!(t.card.pixel(1, 1), RED);
}

#[cfg(feature = "gpu")]
#[test]
fn the_processor_goes_on_when_the_graphics_card_stops() {
    emu_gpu::test_alone("vga::nv20::kelvin::tests::alone_the_graphics_card_stops");
}

/// Only the picture that the graphics card works on is missing.
#[cfg(feature = "gpu")]
#[test]
#[ignore = "takes the graphics card away: run by the test above"]
fn alone_the_graphics_card_stops() {
    let gpu = emu_gpu::for_tests().unwrap();
    let clear = |t: &mut Test, color| {
        t.set(0x1D90, &[color]);
        t.set(0x1D94, &[0xF0]);
    };
    let mut tests = [(); 3].map(|_| {
        let mut t = Test::new();
        t.card.vga.set_nv_gpu(Some(gpu.clone()));
        clear(&mut t, RED);
        assert!(t.card.vga.nv_is_ahead());
        t
    });
    // One has been read, one is on its way, and one is only on the graphics card.
    assert_eq!(tests[0].card.pixel(1, 1), RED);
    tests[1].card.write(0x60_0800, 0);
    gpu.device().destroy();
    for t in &mut tests {
        t.card.vga.render(&mut Vec::new());
        // That it has stopped may be found when this is read.
        clear(t, RED);
        t.card.pixel(1, 1);
        clear(t, BLUE);
        t.rectangle([0.0, 0.0], [8.0, 8.0], 0.0, RED);
        t.kick();
        assert_eq!((t.card.pixel(1, 1), t.card.pixel(62, 62)), (RED, BLUE));
        t.card.assert_fine();
        // The next picture asks which card there is.
        t.card.vga.offer_gpu(None);
        assert!(t.card.vga.gpu().is_none());
        assert_eq!((t.card.pixel(1, 1), t.card.pixel(62, 62)), (RED, BLUE));
    }
    assert!(gpu.lost().is_some());
}

/// Random scenes in different buffers, which are textures for others, and the memory after
fn scenes_in_all_places(mut t: Test, seed: u64) -> Vec<u8> {
    let mut next = random(seed);
    let words: Vec<u32> = (0..0x2000).map(|_| next(1 << 31) << 1 ^ next(2)).collect();
    t.words(TEXTURES, &words);
    for _ in 0..6 {
        // In one half of the picture, with textures from the other half
        let half = next(2);
        t.set(0x2E0, &[((half * 32 + 31) << 16) | (half * 32); 8]);
        let textures = [TEXTURES, (1 - half) * 0x2000][next(2) as usize];
        random_scene(&mut t, textures, &mut next);
        match next(8) {
            0 => t.set(0x210, &[TEXTURES + next(4) * 0x1000, DEPTH]),
            1 => t.set(0x210, &[DEPTH, DEPTH]),
            2 => t.set(0x210, &[0, DEPTH]),
            4 => t.set(0x1D94, &[0xF3]),
            5 => t.kick(),
            6 => {
                t.kick();
                let at = next(0x10_0000);
                t.card.vga.nv_memory_write(at, next(256) as u8);
            }
            _ => {}
        }
    }
    t.kick();
    t.card.assert_fine();
    // A copy has what a graphics card has drawn.
    let mut copy = t.card.vga.clone();
    copy.nv_memory().unwrap()[..0x20_0000].to_vec()
}

/// Something is drawn over a texture that a scene still waits for.
#[test]
fn textures_are_read_before_something_covers_them() {
    let mut t = Test::new();
    let row = 32;
    t.words(row * 256, &[1, 2, 3, 4, 5, 6, 7, 8]);
    t.texture(6, [2, 1], 0x0101_0000);
    t.set(0x1B00, &[row * 256]);
    t.waits = true;
    t.textured([4.0, 2.0], [1.0, 1.0]);
    t.set(0x1E70, &[0]);
    t.combine(4);
    t.rectangle([0.0, row as f32], [8.0, 8.0], 0.0, RED);
    t.kick();
    assert_eq!(t.card.pixels(0, 0..5), [1, 2, 5, 6, BLACK]);
    assert_eq!(t.card.pixels(row, 0..4), [RED; 4]);
    t.card.assert_fine();
}

/// The graphics card of the computer draws the same, but for the last step of a color and
/// some pixels where a small difference decides between two.
#[cfg(feature = "gpu")]
#[test]
fn a_graphics_card_draws_the_same() {
    let Some(gpu) = emu_gpu::for_tests() else {
        return;
    };
    let run = |seed, gpu: Option<_>| {
        let mut next = random(seed);
        let mut t = Test::new();
        t.card.vga.set_nv_gpu(gpu);
        let words: Vec<u32> = (0..0x2000).map(|_| next(1 << 31) << 1 ^ next(2)).collect();
        t.words(TEXTURES, &words);
        t.waits = true;
        for _ in 0..3 {
            random_scene(&mut t, TEXTURES, &mut next);
            match next(4) {
                // It stays with the graphics card until something reads it.
                0 => t.kick(),
                1 => t.set(0x1D94, &[1 << next(8) | 1 << next(8)]),
                2 => {
                    t.kick();
                    t.card.vga.nv_memory_write(next(64) * 4, next(256) as u8);
                }
                _ => {}
            }
        }
        t.kick();
        t.card.assert_fine();
        let depth: Vec<u32> = (0..64)
            .flat_map(|y| t.card.pixels(256 + y, 0..64))
            .collect();
        (t.picture(), depth)
    };
    let (mut pixels, mut others) = (0, 0);
    for seed in emu_gpu::test_rounds(100) {
        let (processor, card) = (run(seed, None), run(seed, Some(gpu.clone())));
        let is_near = |a: u32, b: u32| {
            let parts = a.to_le_bytes().into_iter().zip(b.to_le_bytes());
            parts.into_iter().all(|(a, b)| a.abs_diff(b) <= 2)
        };
        let colors = processor.0.iter().zip(&card.0);
        let wrong = colors.filter(|(a, b)| !is_near(**a, **b)).count();
        let deep = processor.1.iter().zip(&card.1);
        let wrong_depth = deep.filter(|(a, b)| a != b).count();
        (pixels, others) = (pixels + 4096, others + wrong + wrong_depth);
    }
    assert_eq!(gpu.lost(), None);
    assert!(others * 1000 < pixels, "{others} of {pixels}");
    println!("{others} of {pixels} are others");
}

/// Sum of the pictures with random settings, to compare two versions of the code
#[test]
#[ignore = "prints a number"]
fn random_pictures() {
    let mut next = random(1);
    let mut sum = 0xCBF2_9CE4_8422_2325u64;
    let mut colors = 0;
    for round in 0..400 {
        let mut t = Test::new();
        let words: Vec<u32> = (0..0x8000).map(|_| next(1 << 31) << 1 ^ next(2)).collect();
        t.words(TEXTURES, &words);
        random_scene(&mut t, TEXTURES, &mut next);
        let picture = t.picture();
        colors += usize::from(picture.iter().any(|v| v << 8 != 0));
        let depth = (0..64).flat_map(|y| t.card.pixels(256 + y, 0..64));
        let before = sum;
        for v in picture.iter().copied().chain(depth) {
            sum = (sum ^ u64::from(v)).wrapping_mul(0x100_0000_01B3);
        }
        if round < 3 {
            println!("{round}: {:x}", before ^ sum);
        }
    }
    println!("{colors} pictures with something in them: {sum:016x}");
}

/// How fast scenes as in games are drawn:
/// `cargo test --release -p emu_core --lib nv20::kelvin::tests::speed -- --ignored --nocapture`
#[test]
#[ignore = "measures and checks nothing"]
fn speed() {
    measure(|_| {});
}

/// The same with the graphics card of the computer
#[cfg(feature = "gpu")]
#[test]
#[ignore = "measures and checks nothing"]
fn speed_of_a_graphics_card() {
    let gpu = emu_gpu::for_tests().expect("a graphics card");
    println!("{}", gpu.name());
    measure(|vga| vga.set_nv_gpu(Some(gpu.clone())));
}

/// Each picture is cleared, drawn in some parts and shown at the end.
fn measure(prepare: impl Fn(&mut Vga)) {
    const SIZE: [u32; 2] = [800, 600];
    // Pixels of a square, and how many are drawn at a time
    for (name, textures, square, together) in [
        ("one color", 0, 200.0, 4),
        ("one texture", 1, 200.0, 4),
        ("one texture, small triangles", 1, 20.0, 40),
        ("one texture, small things", 1, 20.0, 2),
        ("two textures", 2, 200.0, 4),
    ] {
        let mut t = Test::new();
        prepare(&mut t.card.vga);
        let [w, h] = SIZE;
        let pitch = ((w * 4) << 16) | (w * 4);
        t.set(0x200, &[w << 16, h << 16, 0x128, pitch, 0, 0x40_0000]);
        t.set(0x2C0, &[(w - 1) << 16]);
        t.set(0x2E0, &[(h - 1) << 16]);
        t.set(0x30C, &[1]);
        t.set(0x354, &[0x207]);
        // Compressed, with levels, and smooth between them
        let (at, logs) = (0x80_0000, 8);
        for i in 0..0x4000 {
            t.words(at + i * 4, &[i.wrapping_mul(0x4321_4567)]);
        }
        for unit in 0..textures {
            let format = logs << 24 | logs << 20 | 9 << 16 | 0xC << 8 | 0x29;
            let enable = 1 << 30 | 8 << 14;
            t.set(
                0x1B00 + unit * 0x40,
                &[at, format, 0x1_0101, enable, 0, 0x0206_0000],
            );
        }
        t.set(0x1E70, &[[0, 1, 0x21][textures as usize]]);
        if textures > 0 {
            // The textures and the color of the vertices multiplied
            let second = if textures > 1 { 9 } else { 0x20 };
            t.set(0xAC0, &[0x0800_0000 | second << 16]);
            t.set(0x260, &[0x1800_0000 | (second | 0x10) << 16]);
            t.set(0xAA0, &[0xC0]);
            t.set(0x1E40, &[0xC0]);
            t.set(0x288, &[0x0C04_0000, 0x1C00]);
        }
        let start = std::time::Instant::now();
        let mut pictures = 0;
        t.waits = true;
        while start.elapsed().as_secs_f32() < 1.5 {
            t.set(0x1D94, &[0xF3]);
            for y in 0..(h as f32 / square) as u32 {
                for x in 0..(w as f32 / square) as u32 {
                    if x % together == 0 {
                        t.set(0x17FC, &[0]);
                        t.set(0x17FC, &[QUADS]);
                    }
                    for (dx, dy) in [(0, 0), (0, 1), (1, 1), (1, 0)] {
                        let at = [(x + dx) as f32 * square, (y + dy) as f32 * square];
                        for unit in 0..textures {
                            t.floats(0x1590 + unit * 0x28, &at.map(|v| v / 200.0));
                        }
                        t.floats(0x1500, &[at[0], at[1], 0.0]);
                    }
                }
                t.set(0x17FC, &[0]);
                if y % 4 == 0 {
                    t.kick();
                }
            }
            t.kick();
            t.card.vga.nv_memory_read(0);
            pictures += 1;
        }
        let time = start.elapsed().as_secs_f32() / pictures as f32;
        let pixels = (w * h) as f32 / time / 1e6;
        println!(
            "{name}: {:.1} ms, {pixels:.0} million pixels a second",
            time * 1e3
        );
        t.card.assert_fine();
    }
}

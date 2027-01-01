use super::*;

const BEAM: Beam = Beam {
    line: 100,
    column: 0,
    in_retrace: false,
};

/// A card and ways to reach it in double words
struct Card(Avenger);

impl Card {
    fn new() -> Self {
        Self(Avenger::new())
    }

    fn write(&mut self, offset: u32, value: u32) {
        for (i, byte) in (0..).zip(value.to_le_bytes()) {
            self.0.write_register(offset + i, byte);
        }
    }

    fn read(&self, offset: u32) -> u32 {
        u32::from_le_bytes([0, 1, 2, 3].map(|i| self.0.read_register(offset + i, BEAM)))
    }

    fn poke(&mut self, address: u32, value: u32) {
        for (i, byte) in (0..).zip(value.to_le_bytes()) {
            self.0.write_memory(address + i, byte);
        }
    }

    fn peek(&self, address: u32) -> u32 {
        u32::from_le_bytes([0, 1, 2, 3].map(|i| self.0.read_memory(address + i)))
    }

    fn short(&self, address: u32) -> u16 {
        u16::from_le_bytes([0, 1].map(|i| self.0.read_memory(address + i)))
    }

    fn io(&mut self, register: usize, value: u32) {
        self.write(register as u32 * 4, value);
    }

    fn blit(&mut self, register: u32, value: u32) {
        self.write(BLIT_REGISTERS + register * 4, value);
    }

    fn set(&mut self, register: usize, value: u32) {
        self.write(REGISTERS_3D + register as u32 * 4, value);
    }

    /// The 2D engine draws on 32 bits per pixel at 1 MB, 256 pixels in a line.
    fn desktop() -> Self {
        let mut card = Self::new();
        card.blit(0x02, 0);
        card.blit(0x03, 200 << 16 | 256);
        card.blit(0x04, 1 << 20);
        card.blit(0x05, 5 << 16 | 1024);
        card.blit(0x0D, 1 << 20);
        card.blit(0x15, 5 << 16 | 1024);
        card
    }

    fn pixel(&self, x: u32, y: u32) -> u32 {
        self.peek((1 << 20) + y * 1024 + x * 4)
    }

    fn fill(&mut self, x: u32, y: u32, width: u32, height: u32, color: u32) {
        self.blit(0x19, color);
        self.blit(0x1A, height << 16 | width);
        self.blit(0x1B, y << 16 | x);
        self.blit(0x1C, 0xCC << 24 | 1 << 8 | 5);
    }

    /// 3D with 16 bits per pixel at 2 MB and a depth buffer at 3 MB, in tiles
    fn scene() -> Self {
        let mut card = Self::new();
        card.set(COLOR_ADDRESS, 2 << 20);
        card.set(COLOR_ADDRESS + 1, 1 << 15 | 10);
        card.set(AUX_ADDRESS, 3 << 20);
        card.set(AUX_ADDRESS + 1, 1 << 15 | 10);
        card.set(CLIP_LEFT_RIGHT, 640);
        card.set(CLIP_LOW_HIGH, 480);
        // Clip, and write color and depth
        card.set(FBZ_MODE, 1 | 1 << 9 | 1 << 10);
        card
    }
}

/// Address of a pixel of 16 bits in a buffer of ten tiles
fn in_tiles(base: u32, x: u32, y: u32) -> u32 {
    base + tiled(x as usize * 2, y as usize, 10) as u32
}

#[test]
fn configuration_space_has_registers_memory_and_ports() {
    let mut function = pci_function();
    assert_eq!(function.read_dword(0), 0x0005_121A);
    for (register, mask) in [
        (0x10, 0xFE00_0000),
        (0x14, 0xFE00_0008),
        (0x18, 0xFFFF_FF01),
    ] {
        for i in 0..4 {
            function.write(register + i, 0xFF);
        }
        assert_eq!(function.read_dword(register), mask);
    }
    assert_eq!(function.read_dword(0x34), 0x60);
}

#[test]
fn memory_window_shows_lines_of_tiles() {
    let mut card = Card::new();
    // Tiles from 4 MB on, ten in a row, and lines of 2 KB in the window
    card.io(MEMORY_CONFIG, 10 << 16 | 1 << 13 | 0x400);
    let base = 4 << 20;
    card.poke(base - 4, 0x1111_1111);
    card.poke(base + 2048 * 33 + 260, 0x2222_2222);
    // Everything is seen as it is in the memory with the tiles further up.
    card.io(MEMORY_CONFIG, 0x1FFF);
    assert_eq!(card.peek(base - 4), 0x1111_1111);
    assert_eq!(card.peek(base + (10 + 2) * 4096 + 128 + 4), 0x2222_2222);
}

#[test]
fn rectangles_stay_in_the_clip() {
    let mut card = Card::desktop();
    card.fill(250, 10, 20, 2, 0x12_3456);
    assert_eq!(card.pixel(249, 10), 0);
    assert_eq!(card.pixel(250, 10), 0x12_3456);
    assert_eq!(card.pixel(255, 11), 0x12_3456);
    // The next line begins there.
    assert_eq!(card.pixel(0, 11), 0);
    assert_eq!(card.pixel(250, 12), 0);
}

#[test]
fn copies_can_overlap() {
    let mut card = Card::desktop();
    for x in 0..8 {
        card.fill(x, 0, 1, 1, x + 1);
        card.fill(x, 1, 1, 1, x + 11);
    }
    // One to the right and one down, from the lower right corner
    card.blit(0x1A, 2 << 16 | 8);
    card.blit(0x17, 1 << 16 | 7);
    card.blit(0x1B, 2 << 16 | 8);
    card.blit(0x1C, 0xCC << 24 | 1 << 15 | 1 << 14 | 1 << 8 | 1);
    let line = |y| (0..9).map(|x| card.pixel(x, y)).collect::<Vec<_>>();
    assert_eq!(line(1), [11, 1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(line(2), [0, 11, 12, 13, 14, 15, 16, 17, 18]);
}

#[test]
fn stretching_repeats_pixels() {
    let mut card = Card::desktop();
    card.fill(0, 0, 1, 1, 1);
    card.fill(1, 0, 1, 1, 2);
    card.blit(0x16, 1 << 16 | 2);
    card.blit(0x1A, 2 << 16 | 6);
    card.blit(0x17, 0);
    card.blit(0x1B, 5 << 16);
    card.blit(0x1C, 0xCC << 24 | 1 << 8 | 2);
    for y in 5..7 {
        let line: Vec<u32> = (0..7).map(|x| card.pixel(x, y)).collect();
        assert_eq!(line, [1, 1, 1, 2, 2, 2, 0]);
    }
}

/// 3dfx's driver for Windows 95 does so when the program draws a bitmap larger.
#[test]
fn stretching_goes_upwards_too() {
    let mut card = Card::desktop();
    card.fill(0, 0, 1, 1, 1);
    card.fill(0, 1, 1, 1, 2);
    card.blit(0x16, 2 << 16 | 1);
    card.blit(0x1A, 4 << 16 | 1);
    // The lowest lines of both
    card.blit(0x17, 1 << 16);
    card.blit(0x1B, 8 << 16 | 3);
    card.blit(0x1C, 0xCC << 24 | 1 << 15 | 1 << 8 | 2);
    let line: Vec<u32> = (4..10).map(|y| card.pixel(3, y)).collect();
    assert_eq!(line, [0, 1, 1, 2, 2, 0]);
}

#[test]
fn raster_operations_and_patterns() {
    let mut card = Card::desktop();
    card.fill(0, 0, 8, 1, 0xFF00FF);
    // The pattern inverts where it is set: PATINVERT
    card.blit(0x11, 0b1010_0000);
    card.blit(0x12, 0);
    card.blit(0x18, 0);
    card.blit(0x19, 0x00FFFF);
    card.blit(0x1A, 1 << 16 | 8);
    card.blit(0x1B, 0);
    card.blit(0x1C, 0x5A << 24 | 1 << 13 | 1 << 8 | 5);
    let line: Vec<u32> = (0..4).map(|x| card.pixel(x, 0)).collect();
    assert_eq!(line, [0xFFFF00, 0xFF00FF, 0xFFFF00, 0xFF00FF]);
}

#[test]
fn text_comes_from_the_cpu_as_bits() {
    let mut card = Card::desktop();
    card.fill(0, 0, 16, 4, 7);
    card.blit(0x18, 1);
    card.blit(0x19, 2);
    // Lines of single bytes, transparent
    card.blit(0x15, 1 << 22);
    card.blit(0x17, 0);
    card.blit(0x1A, 3 << 16 | 8);
    card.blit(0x1B, 4);
    card.blit(0x1C, 0xCC << 24 | 1 << 16 | 3);
    card.blit(0x20, 0x00_3C_0F_81);
    let line = |y| (3..13).map(|x| card.pixel(x, y)).collect::<Vec<_>>();
    assert_eq!(line(0), [7, 2, 7, 7, 7, 7, 7, 7, 2, 7]);
    assert_eq!(line(1), [7, 7, 7, 7, 7, 2, 2, 2, 2, 7]);
    assert_eq!(line(2), [7, 7, 7, 2, 2, 2, 2, 7, 7, 7]);
    assert_eq!(line(3), [7; 10]);
}

/// As 3dfx's driver for Windows 9x sends the mask of an icon with 16 x 16 pixels
#[test]
fn lines_with_a_stride_have_double_words_of_their_own() {
    let mut card = Card::desktop();
    card.blit(0x18, 1);
    card.blit(0x19, 2);
    card.blit(0x15, 2);
    card.blit(0x17, 0);
    card.blit(0x1A, 4 << 16 | 16);
    card.blit(0x1B, 0);
    card.blit(0x1C, 0xCC << 24 | 3);
    // Two lines in each, the first one below
    for data in [0x0002_0001, 0x0002_0001, 0x0008_0004, 0x0008_0004] {
        card.blit(0x20, data);
    }
    let set = |y| (0..16).find(|&x| card.pixel(x, y) == 2);
    assert_eq!([0, 1, 2, 3].map(set), [7, 6, 5, 4].map(Some));
}

#[test]
fn copies_convert_the_format() {
    let mut card = Card::desktop();
    // Two pixels of 16 bits for each double word, from the CPU
    card.blit(0x15, 3 << 16 | 2 << 22);
    card.blit(0x17, 0);
    card.blit(0x1A, 1 << 16 | 2);
    card.blit(0x1B, 0);
    card.blit(0x1C, 0xCC << 24 | 3);
    card.blit(0x20, 0x001F_F800);
    assert_eq!([card.pixel(0, 0), card.pixel(1, 0)], [0xFF_0000, 0x00_00FF]);
}

#[test]
fn lines_and_polygons() {
    let mut card = Card::desktop();
    card.blit(0x19, 5);
    card.blit(0x17, 0);
    card.blit(0x1B, 3 << 16 | 6);
    card.blit(0x1C, 0xCC << 24 | 1 << 8 | 6);
    let on: Vec<(u32, u32)> = (0..4)
        .flat_map(|y| (0..8).map(move |x| (x, y)))
        .filter(|&(x, y)| card.pixel(x, y) == 5)
        .collect();
    assert_eq!(on.len(), 7);
    assert!(on.contains(&(0, 0)) && on.contains(&(6, 3)));

    // A triangle: the upper corner, the two lower ones
    card.blit(0x19, 9);
    card.blit(0x17, 20 << 16 | 20);
    card.blit(0x1C, 0xCC << 24 | 1 << 8 | 8);
    card.blit(0x20, 30 << 16 | 10);
    card.blit(0x20, 30 << 16 | 30);
    assert_eq!(card.pixel(20, 25), 9);
    assert_eq!(card.pixel(12, 21), 0);
    assert_eq!((0..256).filter(|&x| card.pixel(x, 25) == 9).count(), 10);
    assert_eq!(card.pixel(20, 30), 0);
}

#[test]
fn screen_clears_in_tiles_with_depth() {
    let mut card = Card::scene();
    card.set(COLOR1, 0x00FF_0000);
    card.set(ZA_COLOR, 0x1234);
    card.set(FASTFILL_CMD, 0);
    for (x, y) in [(0, 0), (639, 0), (64, 33), (639, 479)] {
        assert_eq!(card.short(in_tiles(2 << 20, x, y)), 0xF800);
        assert_eq!(card.short(in_tiles(3 << 20, x, y)), 0x1234);
    }
    assert_eq!(card.short(in_tiles(2 << 20, 0, 480)), 0);
}

#[test]
fn second_clip_can_keep_an_area() {
    let mut card = Card::scene();
    card.set(WINDOW_LEFT_RIGHT, 1 << 31 | 10 << 16 | 20);
    card.set(WINDOW_LOW_HIGH, 1 << 31 | 10 << 16 | 20);
    card.set(COLOR1, 0x00FF_FFFF);
    card.set(FASTFILL_CMD, 0);
    let at = |x, y| card.short(in_tiles(2 << 20, x, y));
    assert_eq!(
        [at(9, 10), at(10, 10), at(19, 19), at(20, 19)],
        [0xFFFF, 0, 0, 0xFFFF]
    );
}

/// The threads share the lines, also those of pixels beyond the right edge.
#[test]
fn pixels_beyond_the_edge_keep_their_turn() {
    let mut card = Card::scene();
    card.0.chip.get_mut().pool.set_threads(3);
    // Pixel 1024 of line 0 is pixel 384 of line 32.
    for _ in 0..100 {
        for color in [0xFF, 0] {
            card.set(COLOR1, color);
            card.set(FASTFILL_CMD, 0);
        }
        card.write(PIXELS + 2048, 0xF800_F800);
        card.set(COLOR1, 0x00FF_FFFF);
        card.set(FASTFILL_CMD, 0);
        card.write(PIXELS + 2052, 0xF800_F800);
        let at = |x| card.short(in_tiles(2 << 20, x, 32));
        assert_eq!([at(384), at(386)], [0xFFFF, 0xF800]);
    }
}

#[test]
fn range_of_a_texture_has_every_level_that_is_used() {
    let range = |base: u32, lod: u32| {
        let mut card = Card::new();
        card.set(TEXTURE_MODE, 10 << 8);
        card.set(TEXTURE_BASE, base);
        card.set(TEXTURE_LOD, lod);
        let chip = card.0.chip.borrow();
        chip.tmus[0].registers.range()
    };
    let level = |level: u32| 2 * (256 >> level) * (256 >> level);
    let after = 0x10_0000 + level(0) as usize;
    // Levels 1 to 2, and the other way around, which means level 1
    let end = after + (level(1) + level(2)) as usize;
    assert_eq!(range(0x10_0000, 2 << 8 | 1 << 2), after..end);
    assert_eq!(
        range(0x10_0000, 1 << 8 | 2 << 2),
        after..after + level(1) as usize
    );
    // Two tiles in a row: level 0 takes two rows for 32 lines, and level 1 starts after it.
    let tiles = range(0x10_0000 | 1 | 2 << 25, 8 << 8);
    assert!(tiles.end >= 0x10_0000 + tiled(512 + 255, 255, 2));
}

/// Color 1 for a triangle over the corner of the picture
fn draw_corner(card: &mut Card) {
    for (register, value) in [
        (0x02, 0),
        (0x03, 0),
        (0x04, 1600),
        (0x05, 0),
        (0x06, 0),
        (0x07, 1600),
    ] {
        card.set(register, value);
    }
    card.set(TRIANGLE_CMD, 0);
}

#[test]
fn textures_come_from_the_memory_that_was_drawn_in() {
    let mut card = Card::scene();
    // Draw a small picture with a line of 256 pixels, then use it.
    card.set(COLOR_ADDRESS, 6 << 20);
    card.set(COLOR_ADDRESS + 1, 512);
    card.set(CLIP_LEFT_RIGHT, 256);
    card.set(CLIP_LOW_HIGH, 256);
    card.set(FBZ_MODE, 1 | 1 << 9);
    card.set(COLOR1, 0x0000_FF00);
    card.set(FASTFILL_CMD, 0);

    card.set(COLOR_ADDRESS, 2 << 20);
    card.set(COLOR_ADDRESS + 1, 1 << 15 | 10);
    card.set(
        TEXTURE_MODE,
        10 << 8 | 1 << 18 | 1 << 12 | 1 << 27 | 1 << 21,
    );
    card.set(TEXTURE_LOD, 0);
    card.set(TEXTURE_BASE, 6 << 20);
    // The color of the texture, as it is
    card.set(FBZ_COLOR_PATH, 1 | 1 << 27);
    draw_corner(&mut card);
    assert_eq!(card.short(in_tiles(2 << 20, 3, 3)), 0x07E0);
    assert_eq!(card.short(in_tiles(2 << 20, 99, 99)), 0);
}

#[test]
fn texture_port_writes_in_lines_and_tiles() {
    let mut card = Card::new();
    card.set(TEXTURE_MODE, 10 << 8);
    card.set(TEXTURE_BASE, 0x20_0000);
    // The example of section 19: texel 30, 45 of level 2
    card.write(TEXTURES + 0x2_96BC, 0xABCD_1234);
    assert_eq!(card.peek(0x22_96BC), 0xABCD_1234);
    // In tiles, level 1 is on the right of level 0.
    card.set(TEXTURE_BASE, 0x20_0000 | 1 | 8 << 25);
    card.write(TEXTURES + (1 << 17 | 40 << 9 | 4), 0x5566_7788);
    let at = 0x20_0000 + tiled(512 + 4, 40, 8) as u32;
    assert_eq!(card.peek(at), 0x5566_7788);
}

/// Start a command FIFO at 8 MB
fn start_fifo(card: &mut Card, index: u32) -> u32 {
    let registers = FIFO_REGISTERS + 0x20 + index * 0x30;
    let base = 8 << 20;
    card.write(registers + 4, 0);
    card.write(registers, base >> 12);
    card.write(registers + 0x0C, base);
    card.write(registers + 0x14, base - 4);
    card.write(registers + 0x1C, base - 4);
    card.write(registers + 0x24, 0);
    card.write(registers + 0x28, 0);
    card.write(registers + 4, 1 << 8 | 15);
    registers
}

#[test]
fn command_fifos_carry_out_packets_in_any_order_of_writes() {
    for index in 0..2 {
        let mut card = Card::desktop();
        let registers = start_fifo(&mut card, index);
        let base = 8 << 20;
        // Packet type 4 with 2D registers 19h to 1Ch, then a jump back
        let header = 0b1111 << 15 | (1 << 11 | 0x19) << 3 | 4;
        let words = [header, 0xABCDEF, 4 << 16 | 4, 0, 0xCC << 24 | 1 << 8 | 5];
        for at in [0, 2, 1, 4] {
            card.poke(base + at * 4, words[at as usize]);
        }
        assert_eq!(card.pixel(0, 0), 0);
        assert_eq!(card.read(registers + 0x28), 1);
        card.poke(base + 12, words[3]);
        assert_eq!(card.pixel(3, 3), 0xABCDEF);
        assert_eq!(card.read(registers + 0x24), 0);
        assert_eq!(card.read(registers + 0x0C), base + 20);
        card.poke(base + 20, (base >> 2) << 6 | 3 << 3);
        assert_eq!(card.read(registers + 0x0C), base);
        // Data for the memory, with a packet of type 5
        for (at, word) in (0..).zip([2 << 3 | 5, 0x1000, 0x1122_3344, 0x5566_7788]) {
            card.poke(base + at * 4, word);
        }
        assert_eq!(card.peek(0x1004), 0x5566_7788);
    }
}

#[test]
fn swaps_wait_for_the_retrace() {
    let mut card = Card::scene();
    card.set(LEFT_OVERLAY, 2 << 20);
    card.set(SWAP_PENDING, 0);
    card.set(SWAP_BUFFER_CMD, 1);
    // Comes after the swap
    card.set(COLOR1, 0x00FF_FFFF);
    card.set(FASTFILL_CMD, 0);
    assert_eq!(card.read(0) >> 28 & 7, 1);
    assert_eq!(card.read(OVERLAY_SHOWN as u32 * 4), 0);
    assert_eq!(card.short(2 << 20), 0);
    card.0.retrace();
    assert_eq!(card.read(0) >> 28 & 7, 0);
    assert_eq!(card.read(OVERLAY_SHOWN as u32 * 4), 2 << 20);
    assert_eq!(card.short(2 << 20), 0xFFFF);
    assert_eq!(card.0.swaps(), 1);
}

#[test]
fn triple_buffering_goes_on_with_one_swap_waiting() {
    let mut card = Card::scene();
    card.io(DRAM_INIT1, 1 << 11);
    for address in [2 << 20, 4 << 20] {
        card.set(LEFT_OVERLAY, address);
        card.set(SWAP_PENDING, 0);
        card.set(SWAP_BUFFER_CMD, 1);
        // Only the second one holds up the commands.
        let busy = card.read(0) >> 7 & 1;
        assert_eq!(busy, u32::from(address == 4 << 20));
    }
    for address in [2 << 20, 4 << 20] {
        card.0.retrace();
        assert_eq!(card.read(OVERLAY_SHOWN as u32 * 4), address);
    }
}

/// A desktop of 16x8 pixels with 32 bits at 1 MB
fn show(card: &mut Card, config: u32) {
    card.io(SCREEN_SIZE, 8 << 12 | 16);
    card.io(DESKTOP_START, 1 << 20);
    card.io(STRIDES, 64 << 16 | 1024);
    card.io(VIDEO_CONFIG, 1 | 1 << 7 | 1 << 10 | 3 << 18 | config);
    assert_eq!(card.0.resolution(), Some((16, 8)));
}

fn line(card: &Card, y: usize) -> Vec<u32> {
    let mut out = vec![0; 16];
    card.0.draw_line(y, &mut out);
    out.iter().map(|pixel| pixel & 0xFF_FFFF).collect()
}

#[test]
fn overlay_shows_where_the_desktop_has_the_key() {
    let mut card = Card::desktop();
    card.fill(0, 0, 16, 8, 0x10_2030);
    card.fill(4, 2, 4, 2, 0xFF_00FF);
    for x in 0..8 {
        card.poke((2 << 20) + 64 + x * 4, 0x07E0_07E0);
    }
    card.set(LEFT_OVERLAY, 2 << 20);
    card.set(SWAP_BUFFER_CMD, 0);
    card.io(KEY_LOW, 0xFF_00FF);
    card.io(KEY_HIGH, 0xFF_00FF);
    // The overlay is twice as high as its source.
    card.io(OVERLAY_START, 1 << 12 | 2);
    card.io(OVERLAY_END, 6 << 12 | 12);
    card.io(OVERLAY_DY, 1 << 19);
    card.io(OVERLAY_Y, 0);
    show(&mut card, 1 << 5 | 1 << 8 | 1 << 11 | 1 << 15 | 1 << 21);
    let (back, black, green) = (0x10_2030, 0, 0x00_FF00);
    let expected = |color| {
        let mut line = [back; 16];
        line[4..8].fill(color);
        line
    };
    // Lines 1 and 2 of the screen have line 0 of the source.
    assert_eq!(line(&card, 1), [back; 16]);
    assert_eq!(line(&card, 2), expected(black));
    assert_eq!(line(&card, 3), expected(green));
    assert_eq!(line(&card, 4), [back; 16]);
}

#[test]
fn cursor_of_windows_has_four_colors() {
    let mut card = Card::desktop();
    card.fill(0, 0, 16, 8, 0x0F_0F0F);
    let pattern = 5 << 20;
    // Bits of the two patterns for the first pixels: 00, 01, 10 and 11
    card.poke(pattern + 16, 0xFFFF_FF3F);
    card.poke(pattern + 20, u32::MAX);
    card.poke(pattern + 24, 0x0000_0050);
    card.poke(pattern + 28, 0);
    card.io(CURSOR_ADDRESS, pattern);
    card.io(CURSOR_COLOR, 0x11_1111);
    card.io(CURSOR_COLOR + 1, 0x22_2222);
    card.io(CURSOR_PLACE, (2 + 63) << 16 | (4 + 63));
    show(&mut card, 1 << 27);
    let expected = [0x11_1111, 0x22_2222, 0x0F_0F0F, 0xF0_F0F0, 0x0F_0F0F];
    assert_eq!(line(&card, 3)[4..9], expected);
}

#[test]
fn planes_of_video_are_joined() {
    let mut card = Card::new();
    card.write(FIFO_REGISTERS + 0x100, 2 << 20);
    card.write(FIFO_REGISTERS + 0x104, 64);
    card.write(PLANES + 1024, 0x0403_0201);
    card.write(PLANES + (1 << 20), 0x5555_5555);
    card.write(PLANES + (2 << 20), 0x6666_6666);
    assert_eq!(card.peek((2 << 20) + 64), 0x6602_5501);
    assert_eq!(card.peek((2 << 20) + 68), 0x6604_5503);
}

#[test]
fn driver_reads_the_monitor_over_ddc() {
    let mut card = Card::new();
    let mut lines = |clock: u32, data: u32| {
        card.io(SERIAL_PORT, 1 << 18 | clock << 19 | data << 20);
        card.read(SERIAL_PORT as u32 * 4) >> 22 & 1
    };
    // Start, then the address of the monitor and its answer
    lines(1, 1);
    lines(1, 0);
    lines(0, 0);
    for bit in (0..8).rev() {
        let bit = 0xA0 >> bit & 1;
        lines(0, bit);
        lines(1, bit);
        lines(0, bit);
    }
    lines(0, 1);
    assert_eq!(lines(1, 1), 0);
}

#[test]
fn clock_generator_reaches_the_rates_of_monitors() {
    for hertz in [25_175_000, 65_000_000, 108_000_000, 162_000_000] {
        let clock = frequency(pll_for(hertz));
        assert!(clock.abs_diff(hertz) < hertz / 200, "{clock}");
    }
}

#[test]
fn interrupt_comes_with_the_retrace() {
    let mut card = Card::new();
    card.set(INTR_CTRL, 1 << 2);
    card.0.retrace();
    assert!(!card.0.interrupt());
    card.io(PCI_INIT, 1 << 18);
    assert!(card.0.interrupt());
    // Writing to the status register ends it.
    card.write(0, 0);
    assert!(!card.0.interrupt());
}

#[test]
fn save_state_keeps_memory_and_registers() {
    let mut card = Card::desktop();
    card.fill(0, 0, 4, 4, 0x77);
    let saved = serde_json::to_string(&card.0).unwrap();
    let card = Card(serde_json::from_str(&saved).unwrap());
    assert_eq!(card.pixel(3, 3), 0x77);
    assert_eq!(card.read(BLIT_REGISTERS + 0x19 * 4), 0x77);
}

/// Any settings, with textures in buffers that were drawn in
#[cfg(feature = "gpu")]
#[test]
fn a_graphics_card_draws_the_same_in_any_buffers() {
    let Some(gpu) = emu_gpu::for_tests() else {
        return;
    };
    let mut cards = [(); 2].map(|_| Card::scene());
    cards[1].0.set_gpu(Some(gpu));
    let mut work = crate::voodoo::tests::RandomWork::new();
    for index in 0..0x8000 {
        let value = work.next();
        for card in &mut cards {
            card.poke((8 << 20) + index * 0x100, value);
        }
    }
    let mut pictures = Vec::new();
    for round in emu_gpu::test_rounds(60) {
        // The processor draws some of it, as when it is faster.
        cards[1].0.chip.get_mut().pool.rest_card(round % 3 == 1);
        let mut write = |offset: u32, value: u32| {
            for card in &mut cards {
                match offset {
                    TEXTURE_WINDOW.. => card.write(TEXTURES + offset - TEXTURE_WINDOW, value),
                    FRAME_WINDOW.. => card.write(PIXELS + offset - FRAME_WINDOW, value),
                    _ => card.write(REGISTERS_3D + offset, value),
                }
            }
        };
        work.settings(&mut write);
        // Draw in one of two buffers, in lines or tiles, with textures from the other one or
        // from far away
        let mut set = |register: usize, value: u32| write(register as u32 * 4, value);
        let kind = work.next();
        let pitch = [1 << 15 | 10, 1280][(kind & 1) as usize];
        let buffers = [2 << 20, 4 << 20];
        set(COLOR_ADDRESS, buffers[(kind >> 1 & 1) as usize]);
        set(COLOR_ADDRESS + 1, pitch);
        set(AUX_ADDRESS, 6 << 20);
        set(AUX_ADDRESS + 1, pitch);
        set(WINDOW_LEFT_RIGHT, (kind >> 3 & 1) << 31 | 50 << 16 | 500);
        set(WINDOW_LOW_HIGH, (kind >> 4 & 1) << 31 | 60 << 16 | 400);
        for tmu in [0x800 / 4, 0x1000 / 4] {
            let far = 8 << 20 | work.next() & 0x3F_FFF0;
            let base = if work.next() & 1 == 0 {
                far
            } else {
                buffers[(!kind >> 1 & 1) as usize]
            };
            // In lines, or with tiles of this stride
            let tiles = (work.next() & 1) * (1 | (work.next() % 12 + 4) << 25);
            set(tmu + TEXTURE_BASE, base | tiles);
        }
        for _ in 0..4 {
            work.drawing(&mut write);
        }
        // Writes and reads beside what is drawn
        let at = (2 << 20) + ((work.next() % (6 << 20)) & !3);
        let value = work.next();
        for card in &mut cards {
            card.poke(at, value);
        }
        assert_eq!(
            cards[0].peek(at ^ 64),
            cards[1].peek(at ^ 64),
            "round {round}"
        );
        if round % 4 == 3 {
            pictures.clear();
            pictures.extend(cards.iter().map(|card| {
                let mut chip = card.0.chip.borrow_mut();
                chip.pool.sync();
                let shared = &chip.pool.shared;
                (0..shared.frame.len())
                    .map(|at| shared.load(at))
                    .collect::<Vec<u16>>()
            }));
            assert!(pictures[0] == pictures[1], "round {round}");
        }
    }
    assert!(cards[1].0.gpu().is_some());
}

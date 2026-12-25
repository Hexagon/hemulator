use super::*;

/// Ticks of a whole frame at 60 Hz
const FRAME: u32 = LINES_NTSC as u32 * LINE_TICKS as u32;

struct Bench {
    chip: V9938,
}

impl Bench {
    fn new() -> Self {
        Self { chip: V9938::new() }
    }

    fn register(&mut self, register: u8, value: u8) {
        self.chip.write_port(1, value);
        self.chip.write_port(1, 0x80 | register);
    }

    fn registers(&mut self, values: &[(u8, u8)]) {
        for &(register, value) in values {
            self.register(register, value);
        }
    }

    fn status(&mut self, register: u8) -> u8 {
        self.register(15, register);
        self.chip.read_port(1)
    }

    fn write_vram(&mut self, address: usize, data: &[u8]) {
        self.register(14, (address >> 14) as u8);
        self.chip.write_port(1, address as u8);
        self.chip.write_port(1, 0x40 | (address >> 8 & 0x3F) as u8);
        for &value in data {
            self.chip.write_port(0, value);
        }
    }

    fn frame(&mut self) {
        let frames = self.chip.frames();
        while self.chip.frames() == frames {
            self.chip.advance(2);
        }
    }

    /// Dot of the display, in units of half a dot of the 256-dot modes
    fn dot(&self, x: usize, y: usize) -> u32 {
        let top = 24 + y;
        let picture = self.chip.picture();
        picture.pixels[top * PICTURE_WIDTH + BORDER + x]
    }

    fn color(&self, index: usize) -> u32 {
        self.chip.palette()[index]
    }

    /// Set the arguments of a command and start it
    fn command(&mut self, bytes: [u8; 15]) {
        self.register(17, 32);
        for value in bytes {
            self.chip.write_port(3, value);
        }
    }

    fn finish_command(&mut self) -> u32 {
        let mut ticks = 0;
        while self.status(2) & 1 != 0 {
            self.chip.advance(6);
            ticks += 6;
            assert!(ticks < 100 * FRAME, "the command does not end");
        }
        ticks
    }
}

/// SCREEN 5 with the display on, 192 lines and no sprites
fn graphic4() -> Bench {
    let mut bench = Bench::new();
    bench.registers(&[(0, 0x06), (1, 0x40), (2, 0x1F), (7, 0x04), (8, 0x0A)]);
    // The chip looks at the mode once per line
    bench.chip.advance(LINE_TICKS as u32);
    bench
}

#[test]
fn vertical_interrupt_comes_once_per_frame() {
    let mut bench = Bench::new();
    bench.register(1, 0x60);
    let mut times = Vec::new();
    for time in (0..4 * FRAME).step_by(6) {
        bench.chip.advance(6);
        if bench.chip.interrupt_line() {
            assert_eq!(bench.status(0) & 0x80, 0x80);
            assert!(!bench.chip.interrupt_line());
            times.push(time);
        }
    }
    assert_eq!(times.len(), 4);
    for pair in times.windows(2) {
        assert!((pair[1] - pair[0]).abs_diff(FRAME) <= 6);
    }
}

#[test]
fn line_interrupt_follows_the_line_and_the_scroll() {
    for (line, scroll, expected) in [
        (0u8, 0u8, 0u32),
        (100, 0, 100),
        (100, 30, 70),
        (10, 240, 26),
    ] {
        let mut bench = graphic4();
        bench.registers(&[(0, 0x16), (19, line), (23, scroll), (15, 1)]);
        bench.frame();
        bench.chip.read_port(1);
        let mut ticks = 0;
        while !bench.chip.interrupt_line() {
            bench.chip.advance(6);
            ticks += 6;
        }
        // 18 lines before the picture and 24 of border
        assert_eq!(ticks / LINE_TICKS as u32, 18 + 24 + expected, "line {line}");
        assert_eq!(bench.chip.read_port(1), 1);
        assert!(!bench.chip.interrupt_line());
    }
}

#[test]
fn bitmap_modes_show_their_dots() {
    // SCREEN 5
    let mut bench = graphic4();
    bench.write_vram(0, &[0x12]);
    bench.write_vram(128 * 191 + 127, &[0x3F]);
    bench.frame();
    bench.frame();
    assert_eq!(bench.dot(0, 0), bench.color(1));
    assert_eq!(bench.dot(3, 0), bench.color(2));
    assert_eq!(bench.dot(509, 191), bench.color(3));
    assert_eq!(bench.dot(511, 191), bench.color(15));
    assert_eq!(bench.chip.picture().pixels[0], bench.color(4));

    // SCREEN 6 has dots of half the width and 2 bits
    let mut bench = Bench::new();
    bench.registers(&[(0, 0x08), (1, 0x40), (2, 0x1F), (8, 0x0A)]);
    bench.write_vram(0, &[0b01_10_11_00]);
    bench.frame();
    bench.frame();
    for (x, color) in [(0, 1), (1, 2), (2, 3)] {
        assert_eq!(bench.dot(x, 0), bench.color(color));
    }

    // SCREEN 7
    let mut bench = Bench::new();
    bench.registers(&[(0, 0x0A), (1, 0x40), (2, 0x1F), (8, 0x0A)]);
    bench.chip.advance(LINE_TICKS as u32);
    bench.write_vram(0, &[0x12, 0x34]);
    bench.frame();
    bench.frame();
    for x in 0..4 {
        assert_eq!(bench.dot(x, 0), bench.color(x + 1));
    }

    // SCREEN 8: GGGRRRBB
    let mut bench = Bench::new();
    bench.registers(&[(0, 0x0E), (1, 0x40), (2, 0x1F), (8, 0x0A)]);
    bench.chip.advance(LINE_TICKS as u32);
    bench.write_vram(0, &[0xE0, 0x1C, 0x03]);
    bench.frame();
    bench.frame();
    assert_eq!(bench.dot(0, 0) & 0xFF_FFFF, 0x00_FF00);
    assert_eq!(bench.dot(2, 0) & 0xFF_FFFF, 0xFF_0000);
    assert_eq!(bench.dot(4, 0) & 0xFF_FFFF, 0x00_00FF);
}

#[test]
fn registers_change_the_picture_within_a_line() {
    let mut bench = graphic4();
    bench.register(1, 0);
    bench.frame();
    // To the middle of line 100 of the picture
    bench.chip.advance((118 * LINE_TICKS + 226 + 544) as u32);
    bench.register(7, 6);
    bench.frame();
    let picture = bench.chip.picture();
    let line = &picture.pixels[100 * PICTURE_WIDTH..101 * PICTURE_WIDTH];
    assert_eq!(line[270], bench.color(4));
    assert_eq!(line[273], bench.color(6));
    assert_eq!(picture.pixels[99 * PICTURE_WIDTH + 543], bench.color(4));
    assert_eq!(picture.pixels[101 * PICTURE_WIDTH], bench.color(6));
}

#[test]
fn text_with_80_columns_blinks() {
    let mut bench = Bench::new();
    bench.registers(&[
        (0, 0x04),
        (1, 0x50),
        (2, 0x03),
        (3, 0x27),
        (4, 0x02),
        (7, 0xF1),
        (10, 0),
        (12, 0x23),
    ]);
    bench.write_vram(0x1000, &[0xFF; 8]);
    bench.write_vram(0x0800, &[0x80]);
    bench.frame();
    bench.frame();
    // The text begins 18 half dots in
    assert_eq!(bench.dot(18, 0), bench.color(15));
    bench.register(13, 0x10);
    bench.frame();
    assert_eq!(bench.dot(18, 0), bench.color(2));
    assert_eq!(bench.dot(18 + 6, 0), bench.color(15));
}

#[test]
fn palette_is_written_in_two_bytes() {
    let mut bench = Bench::new();
    bench.register(16, 15);
    bench.chip.write_port(2, 0x70);
    bench.chip.write_port(2, 0x02);
    // The index goes on at 0
    bench.chip.write_port(2, 0x07);
    bench.chip.write_port(2, 0x00);
    assert_eq!(bench.chip.palette[15], 0x270);
    assert_eq!(bench.chip.palette[0], 0x007);
    assert_eq!(bench.chip.registers[16], 1);
}

#[test]
fn address_goes_on_in_the_next_16_kb_in_the_new_modes_only() {
    for (r0, expected) in [(0x06, 0x4000), (0x00, 0x0000)] {
        let mut bench = Bench::new();
        bench.register(0, r0);
        bench.chip.advance(LINE_TICKS as u32);
        bench.write_vram(0x3FFF, &[1, 2]);
        assert_eq!(bench.chip.vram[0x3FFF], 1);
        assert_eq!(bench.chip.vram[expected], 2);
    }
}

#[test]
fn eight_sprites_with_a_color_per_line() {
    let mut bench = graphic4();
    bench.registers(&[(8, 0x08), (5, 0xEF), (11, 0), (6, 0x0F)]);
    // Attributes at 7600h, colors at 7400h, patterns at 7800h
    bench.write_vram(0x7800, &[0xFF; 8]);
    let mut attributes = Vec::new();
    for sprite in 0..9u8 {
        attributes.extend([9, sprite * 16, 0, 0]);
    }
    attributes.push(216);
    bench.write_vram(0x7600, &attributes);
    for sprite in 0..9 {
        bench.write_vram(0x7400 + sprite * 16, &[1, 2, 3, 4, 5, 6, 7, 8]);
    }
    bench.frame();
    bench.frame();
    for sprite in 0..8 {
        assert_eq!(bench.dot(sprite * 32, 10), bench.color(1), "{sprite}");
        assert_eq!(bench.dot(sprite * 32 + 15, 17), bench.color(8));
    }
    // Color 0 shows the border
    assert_eq!(bench.dot(8 * 32, 10), bench.color(4));
    assert_eq!(bench.status(0) & 0x7F, 0x40 | 8);
}

#[test]
fn sprites_collide() {
    let mut bench = graphic4();
    bench.registers(&[(8, 0x08), (5, 0xEF), (11, 0), (6, 0x0F)]);
    bench.write_vram(0x7800, &[0xFF; 8]);
    bench.write_vram(0x7600, &[49, 60, 0, 0, 52, 64, 0, 0, 216]);
    bench.write_vram(0x7400, &[1; 32]);
    bench.frame();
    bench.status(0);
    bench.frame();
    assert_eq!(bench.status(0) & 0x20, 0x20);
    // The coordinates have an offset of 12 and 8, and the chip looks for the
    // sprites one line ahead
    assert_eq!(bench.status(3), 64 + 12);
    assert_eq!(bench.status(6), 0xFC);
    assert_eq!(bench.status(5), 52 + 8);
    assert_eq!(bench.status(3), 0);
}

#[test]
fn fill_and_copy() {
    let mut bench = graphic4();
    // HMMV: 16 x 2 dots at (4, 3)
    bench.command([0, 0, 0, 0, 4, 0, 3, 0, 16, 0, 2, 0, 0x5A, 0, 0xC0]);
    bench.finish_command();
    let line = |bench: &Bench, y: usize| bench.chip.vram[y * 128..y * 128 + 12].to_vec();
    let filled = [0, 0, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0, 0];
    assert_eq!(line(&bench, 2), [0; 12]);
    assert_eq!(line(&bench, 3), filled);
    assert_eq!(line(&bench, 4), filled);
    assert_eq!(line(&bench, 5), [0; 12]);

    // LMMM with TOR: color 0 does not get copied
    bench.write_vram(128 * 10, &[0x10, 0x23]);
    bench.write_vram(128 * 20, &[0xFF, 0xFF, 0xFF]);
    bench.command([0, 0, 10, 0, 1, 0, 20, 0, 4, 0, 1, 0, 0, 0, 0x98]);
    bench.finish_command();
    assert_eq!(line(&bench, 20)[..3], [0xF1, 0xF2, 0x3F]);
    // The Y registers follow the command
    assert_eq!(bench.status(2) & 0x81, 0);
}

#[test]
fn line_and_point() {
    let mut bench = graphic4();
    // LINE from (10, 10), 5 to the right and 5 down
    bench.command([0, 0, 0, 0, 10, 0, 10, 0, 5, 0, 5, 0, 7, 0, 0x70]);
    bench.finish_command();
    for i in 0..=5 {
        // POINT
        bench.command([10 + i, 0, 10 + i, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x40]);
        bench.finish_command();
        assert_eq!(bench.status(7), 7, "{i}");
    }
    assert_eq!(bench.chip.vram[16 * 128 + 8], 0);
}

#[test]
fn search_finds_a_border() {
    let mut bench = graphic4();
    bench.write_vram(128 * 5 + 100, &[0x09]);
    bench.command([20, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0x60]);
    bench.finish_command();
    assert_eq!(bench.status(2) & 0x10, 0x10);
    assert_eq!(bench.status(8), 201);
    assert_eq!(bench.status(9), 0xFE);
    assert_eq!(bench.status(2) & 0x10, 0);
}

#[test]
fn cpu_sends_and_receives_blocks() {
    let mut bench = graphic4();
    // HMMC: 8 x 1 dots, the first byte is in the color register
    bench.command([0, 0, 0, 0, 0, 0, 30, 0, 8, 0, 1, 0, 0x11, 0, 0xF0]);
    for value in [0x22, 0x33, 0x44] {
        bench.chip.advance(600);
        assert_eq!(bench.status(2) & 0x81, 0x81);
        bench.register(44, value);
    }
    bench.finish_command();
    assert_eq!(
        bench.chip.vram[128 * 30..][..5],
        [0x11, 0x22, 0x33, 0x44, 0]
    );

    // LMCM: the same dots back
    bench.command([0, 0, 30, 0, 0, 0, 0, 0, 8, 0, 1, 0, 0, 0, 0xA0]);
    let mut dots = Vec::new();
    for _ in 0..8 {
        bench.chip.advance(600);
        assert_eq!(bench.status(2) & 0x80, 0x80);
        dots.push(bench.status(7));
    }
    assert_eq!(dots, [1, 1, 2, 2, 3, 3, 4, 4]);
    bench.finish_command();
}

#[test]
fn commands_are_faster_without_sprites_and_display() {
    let mut times = Vec::new();
    for (r1, r8) in [(0x40, 0x08), (0x40, 0x0A), (0x00, 0x08)] {
        let mut bench = graphic4();
        bench.registers(&[(1, r1), (8, r8)]);
        bench.frame();
        // From the first line of the display on
        bench.chip.advance(46 * LINE_TICKS as u32);
        // HMMM: 128 x 32 dots
        bench.command([0, 0, 0, 0, 0, 0, 100, 0, 128, 0, 32, 0, 0, 0, 0xD0]);
        times.push(bench.finish_command());
    }
    assert!(times[0] > times[1] && times[1] > times[2], "{times:?}");
    // 2048 bytes that take 64 + 24 ticks each, and 64 more per line
    assert!((180_000..190_000).contains(&times[2]), "{times:?}");
}

#[test]
fn interlace_shows_both_fields() {
    let mut bench = graphic4();
    bench.register(9, 0x08);
    bench.frame();
    bench.frame();
    bench.frame();
    assert_eq!(bench.chip.picture().height, 2 * PICTURE_LINES as u32);
    let field = bench.status(2) & 2;
    bench.frame();
    assert_ne!(bench.status(2) & 2, field);
}

#[test]
fn state_continues_where_it_was() {
    let mut bench = graphic4();
    bench.write_vram(0, &[0x12, 0x34]);
    bench.command([0, 0, 0, 0, 0, 0, 100, 0, 0, 1, 32, 0, 0, 0, 0xD0]);
    bench.chip.advance(100_000);
    let json = serde_json::to_string(&bench.chip).unwrap();
    let mut other = Bench::new();
    other
        .chip
        .restore(serde_json::from_str(&json).unwrap())
        .unwrap();
    bench.frame();
    other.frame();
    assert_eq!(bench.chip.picture().pixels, other.chip.picture().pixels);
    assert_eq!(bench.chip.vram, other.chip.vram);

    let mut broken = other.chip.clone();
    broken.vram.pop();
    assert!(other.chip.restore(broken).is_err());
}

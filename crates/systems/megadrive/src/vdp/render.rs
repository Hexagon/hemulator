//! What the VDP draws: planes, window, sprites and the mix of them

use super::{reg, Layout, LineSprite, Slot, Vdp, BORDER_LEFT, FIRST_SHOWN, RASTER_WIDTH};

const PLANE_A: usize = 0;
const PLANE_B: usize = 1;

/// Bits of a pixel in the buffers: colour, palette and priority
const COLOR: u8 = 0x0F;
const PRIORITY: u8 = 0x40;

/// Brightness of a mixed pixel, in its upper bits
const SHADOW: u8 = 0x40;
const HIGHLIGHT: u8 = 0x80;
/// Show the colour itself, not the backdrop, if it is colour 0 of a palette.
const OPAQUE: u16 = 0x100;

/// The output has 15 levels: each brightness uses some of them. These were
/// measured on real consoles.
const LEVELS: [u32; 15] = [
    0, 29, 52, 70, 87, 101, 116, 130, 144, 158, 172, 187, 206, 228, 255,
];

/// RGB for each brightness and value of three times three bits
static COLORS: [[u32; 512]; 3] = colors();

const fn colors() -> [[u32; 512]; 3] {
    let mut table = [[0; 512]; 3];
    let mut n = 0;
    while n < 512 {
        let (r, g, b) = (n & 7, n >> 3 & 7, n >> 6);
        let mut shade = 0;
        while shade < 3 {
            // Normal, shadow and highlight
            let (step, base) = [(2, 0), (1, 0), (1, 7)][shade];
            table[shade][n] = 0xFF00_0000
                | LEVELS[r * step + base] << 16
                | LEVELS[g * step + base] << 8
                | LEVELS[b * step + base];
            shade += 1;
        }
        n += 1;
    }
    table
}

/// RGB of a word in CRAM. `shade` is 0 for normal, 1 for shadow, 2 for highlight.
fn rgb(word: u16, shade: u8) -> u32 {
    let index = word >> 1 & 7 | word >> 2 & 0x38 | word >> 3 & 0x1C0;
    COLORS[shade as usize][index as usize]
}

/// Colour of a word in CRAM at normal brightness, for viewers
pub fn color(word: u16) -> u32 {
    rgb(word, 0)
}

impl Vdp {
    pub(super) fn vram_word(&self, addr: usize) -> u16 {
        let addr = addr & 0xFFFE;
        u16::from_be_bytes([self.vram[addr], self.vram[addr + 1]])
    }

    pub(super) fn access(&mut self, slot: Slot) {
        match slot {
            Slot::Map { plane, column } => self.read_map(plane as usize, column as usize),
            Slot::Pattern { plane, cell } => self.read_pattern(plane as usize, cell as usize),
            Slot::LastPattern { column } => {
                self.read_pattern(PLANE_B, 1);
                self.mix_column(column as usize);
            }
            Slot::SpriteInfo => self.read_sprite_info(),
            Slot::SpritePattern => self.draw_sprite_cell(),
            Slot::HScroll => self.read_hscroll(),
            Slot::External => return self.external_access(),
            Slot::Refresh => return,
        }
        // The chip searches its copy of the sprite list in between.
        let layout = self.layout();
        if self.slot >= layout.sprite_scan || self.slot == 0 {
            self.find_sprite(layout);
            self.find_sprite(layout);
        }
        if self.slot == layout.count - 1 && self.draw_sprite < self.line_sprites.len() {
            self.is_sprite_overflow = true;
        }
    }

    // --- Planes ---

    fn read_hscroll(&mut self) {
        // Scroll for the whole screen, 8 lines (prohibited), cells or lines
        let mask = [0x00, 0x07, 0xF8, 0xFF][self.regs[reg::MODE_3] as usize & 3];
        let line = self.v_counter as usize & mask;
        let addr = (self.regs[reg::H_SCROLL] as usize & 0x3F) << 10 | line << 2;
        self.hscroll = [self.vram_word(addr), self.vram_word(addr + 2)];
    }

    /// The line within the picture. With double height each field has half.
    fn picture_line(&self, line: u16) -> u16 {
        if self.is_double_height() {
            line * 2 + self.is_odd_field as u16
        } else {
            line
        }
    }

    /// Whether plane A is replaced by the window for a pair of cells
    fn window_covers(&self, column: usize) -> bool {
        let (x, y) = (self.regs[reg::WINDOW_X], self.regs[reg::WINDOW_Y]);
        let edge = (x as usize & 0x1F) * 2 + 2;
        let covers_column = if x & 0x80 != 0 {
            column >= edge
        } else {
            column < edge && edge > 2
        };
        let row = (self.v_counter >> 3) as u8;
        covers_column || (row >= y & 0x1F) == (y & 0x80 != 0)
    }

    fn read_map(&mut self, plane: usize, column: usize) {
        if self.regs[reg::MODE_3] & 0x04 != 0 {
            if column > 0 {
                self.vscroll[plane] = self.vsram[(column - 2 + plane).min(39)];
            } else if self.layout().width < 320 {
                self.vscroll[plane] = 0;
            } else if plane == PLANE_A {
                // VSRAM gives nothing new for the partly visible column.
                self.vscroll[PLANE_A] = self.vscroll[PLANE_B];
            }
        }
        // Cells are 8 or 16 lines high.
        let shift = 3 + self.is_double_height() as u16;
        let line = self.picture_line(self.v_counter & 0xFF);
        if plane == PLANE_A {
            self.is_window = self.window_covers(column);
            if self.is_window {
                let (base, width) = if self.layout().width == 320 {
                    (self.regs[reg::WINDOW] as usize & 0x3C, 64)
                } else {
                    (self.regs[reg::WINDOW] as usize & 0x3E, 32)
                };
                let row = (line >> shift) as usize;
                let addr = (base << 10) + ((row * width * 2) & 0xFFF);
                let at = |cell: usize| addr + (cell & (width - 1)) * 2;
                self.cells = [
                    self.vram_word(at(column.wrapping_sub(2))),
                    self.vram_word(at(column.wrapping_sub(1))),
                ];
                self.cell_line = line & ((1 << shift) - 1);
                return;
            }
        }
        let base = if plane == PLANE_A {
            (self.regs[reg::PLANE_A] as usize & 0x38) << 10
        } else {
            (self.regs[reg::PLANE_B] as usize & 0x07) << 13
        };
        let size = self.regs[reg::PLANE_SIZE];
        let rows = 32 * (1 + (size as u16 >> 4 & 3));
        let line = line.wrapping_add(self.vscroll[plane]) & ((rows << shift) - 1);
        self.cell_line = line & ((1 << shift) - 1);
        let row = (line >> shift) as usize;
        // The width of the prohibited setting 2 is odd: the row is ignored.
        let (cell_mask, row_offset) = match size & 3 {
            0 => (0x1F, row << 6),
            1 => (0x3F, row << 7),
            2 => (0x1F, 0),
            _ => (0x7F, row << 8),
        };
        let scroll = (self.hscroll[plane] >> 3) as usize & !1;
        let first = column.wrapping_sub(2).wrapping_sub(scroll);
        let at = |cell: usize| base + ((row_offset + (cell & cell_mask) * 2) & 0x1FFF);
        self.cells = [
            self.vram_word(at(first)),
            self.vram_word(at(first.wrapping_add(1))),
        ];
    }

    fn read_pattern(&mut self, plane: usize, cell: usize) {
        let entry = self.cells[cell];
        let height = 8 << self.is_double_height() as u16;
        let line = if entry & 0x1000 != 0 {
            height - 1 - self.cell_line
        } else {
            self.cell_line
        };
        let tile = entry as usize & 0x7FF;
        let addr = ((tile * height as usize * 4) & 0xFFFF) | (line as usize) << 2;
        let attributes = (entry >> 9 & 0x70) as u8;
        let pixels = &mut self.plane_pixels[plane];
        if cell == 0 {
            pixels.copy_within(16.., 0);
        }
        let target = &mut pixels[16 + cell * 8..][..8];
        for (n, pair) in target.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let byte = self.vram[addr + n];
            pair[0] = byte >> 4 | attributes;
            pair[1] = byte & 0x0F | attributes;
        }
        if entry & 0x800 != 0 {
            target.reverse();
        }
    }

    // --- Sprites ---

    /// Look at the next sprite in the list, for the line after this one.
    fn find_sprite(&mut self, layout: &Layout) {
        let Some(number) = self.scan_next else {
            return;
        };
        if number as usize >= layout.sprites_per_frame {
            self.scan_next = None;
            return;
        }
        let [y_high, y_low, size, link] = self.sprite_cache[number as usize];
        if self.sprite_line(y_high, y_low, size).is_some() {
            if self.found.len() == layout.sprites_per_line {
                self.is_sprite_overflow = true;
                self.scan_next = None;
                return;
            }
            self.found.push(number);
        }
        self.scan_next = Some(link & 0x7F).filter(|&link| link != 0);
    }

    /// Line of a sprite that the next line of the picture shows
    fn sprite_line(&self, y_high: u8, y_low: u8, size: u8) -> Option<u16> {
        let y = u16::from_be_bytes([y_high, y_low]);
        let is_double = self.is_double_height();
        let (mask, top) = if is_double {
            (0x3FF, 256)
        } else {
            (0x1FF, 128)
        };
        let next = self.picture_line(self.v_counter.wrapping_add(1) & 0x1FF);
        let line = ((next + top) & mask).wrapping_sub(y & mask);
        let height = ((size as u16 & 3) + 1) << (3 + is_double as u16);
        (line < height).then_some(line)
    }

    pub(super) fn sprite_table_address(&self) -> usize {
        let mask = if self.layout().width == 320 {
            0x7E
        } else {
            0x7F
        };
        (self.regs[reg::SPRITES] as usize & mask) << 9
    }

    fn read_sprite_info(&mut self) {
        // The chip passes the unused places for sprites first.
        let unused = self.layout().sprites_per_line - self.found.len().min(20);
        self.info_slot += 1;
        if self.info_slot <= unused {
            return;
        }
        let Some(&number) = self.found.get(self.info_slot - unused - 1) else {
            return;
        };
        let [y_high, y_low, size, _] = self.sprite_cache[number as usize];
        let addr = self.sprite_table_address() + number as usize * 8;
        let entry = self.vram_word(addr + 4);
        let height = (size & 3) + 1;
        let shift = 3 + self.is_double_height() as u16;
        // The program may have moved the sprite since it was found.
        let line = self.sprite_line(y_high, y_low, size).unwrap_or(0);
        let line = if entry & 0x1000 != 0 {
            ((height as u16) << shift) - 1 - line
        } else {
            line
        };
        let tile = (entry & 0x7FF) << (shift + 2);
        self.line_sprites.push(LineSprite {
            pattern: tile.wrapping_add(line << 2),
            x: self.vram_word(addr + 6) & 0x1FF,
            attributes: (entry >> 9 & 0x70) as u8,
            is_flipped: entry & 0x800 != 0,
            width: (size >> 2 & 3) + 1,
            height,
        });
    }

    /// Fetch 8 pixels of a sprite, and draw them into the buffer for the next line.
    fn draw_sprite_cell(&mut self) {
        let Some(&sprite) = self.line_sprites.get(self.draw_sprite) else {
            if self.draw_sprite >= self.line_sprites.len() {
                // The unused places act like sprites at X 0.
                self.can_mask = false;
            }
            return;
        };
        let column = self.draw_column;
        self.draw_column += 1;
        if self.draw_column == sprite.width {
            self.draw_column = 0;
            self.draw_sprite += 1;
        }
        if sprite.x == 0 {
            self.is_masked |= self.can_mask;
            self.can_mask = false;
            return;
        }
        self.can_mask = true;
        if self.is_masked {
            return;
        }
        let height = (sprite.height as u16) << (5 + self.is_double_height() as u16);
        let addr = sprite.pattern.wrapping_add(column as u16 * height);
        let mut pixels = [0; 8];
        for (n, pair) in pixels.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let byte = self.vram[addr.wrapping_add(n as u16) as usize];
            pair[0] = byte >> 4;
            pair[1] = byte & 0x0F;
        }
        let cell = if sprite.is_flipped {
            pixels.reverse();
            sprite.width - 1 - column
        } else {
            column
        };
        let left = sprite.x as i32 - 128 + cell as i32 * 8;
        for (n, &pixel) in pixels.iter().enumerate() {
            let Ok(x) = usize::try_from(left + n as i32) else {
                continue;
            };
            if x >= self.layout().width {
                continue;
            }
            // Transparent pixels leave their palette, which the debug register
            // can show.
            let target = &mut self.sprite_pixels[x];
            if *target & COLOR == 0 {
                *target = pixel | sprite.attributes;
            } else if pixel != 0 {
                self.is_sprite_collision = true;
            }
        }
    }

    // --- Mix ---

    /// Mix 16 pixels of all layers. Column 0 only fills the scrolled planes.
    fn mix_column(&mut self, column: usize) {
        if column == 0 || self.v_counter >= self.height() {
            return;
        }
        let left = (column - 2) * 8;
        let fine_a = if self.is_window {
            0
        } else {
            self.hscroll[PLANE_A] as usize & 15
        };
        let fine_b = self.hscroll[PLANE_B] as usize & 15;
        let has_shade = self.regs[reg::MODE_4] & 0x08 != 0;
        let layer = self.test >> 7 & 3;
        let is_disabled = self.test & 0x40 != 0;
        for n in 0..16 {
            let a = self.plane_pixels[PLANE_A][16 + n - fine_a];
            let b = self.plane_pixels[PLANE_B][16 + n - fine_b];
            let sprite = self.sprite_pixels[left + n];
            let mut pixel = if has_shade {
                mix_with_shade(sprite, a, b)
            } else {
                mix(sprite, a, b)
            } as u16;
            if left + n < 8 && self.regs[reg::MODE_1] & 0x20 != 0 {
                pixel &= !0x3F;
            }
            if layer != 0 || is_disabled {
                // The debug register puts a layer straight on the colour bus,
                // together with the usual picture.
                let forced = [0x3F, sprite, a, b][layer as usize] as u16 & 0x3F;
                let is_backdrop = pixel & COLOR as u16 == 0;
                let usual = if is_disabled || is_backdrop {
                    0x3F
                } else {
                    pixel & 0x3F
                };
                pixel = OPAQUE | pixel & 0xC0 | usual & forced;
            }
            self.line[BORDER_LEFT + left + n] = pixel;
        }
    }

    /// Show the two pixels that leave the chip during an access.
    pub(super) fn show(&mut self, layout: &Layout, slot: usize) {
        let dot = self.cram_dot.take();
        if slot < FIRST_SHOWN {
            return;
        }
        let x = (slot - FIRST_SHOWN) * 2;
        let end = (RASTER_WIDTH - 320 + layout.width).min(x + 2);
        if x >= end {
            return;
        }
        let row = self.raster_line * 2 + (self.is_odd_field && self.is_double_height()) as usize;
        let backdrop = self.regs[reg::BACKDROP] & 0x3F;
        for x in x..end {
            let pixel = std::mem::take(&mut self.line[x]);
            let index = if pixel & (OPAQUE | COLOR as u16) == 0 {
                backdrop
            } else {
                pixel as u8 & 0x3F
            };
            let color = rgb(self.cram[index as usize], (pixel >> 6 & 3) as u8);
            self.raster[row * RASTER_WIDTH + x] = color;
        }
        if let Some(word) = dot {
            // A write to CRAM takes over the colour bus.
            self.raster[row * RASTER_WIDTH + end - 1] = rgb(word, 0);
        }
    }
}

fn mix(sprite: u8, a: u8, b: u8) -> u8 {
    let mut pixel = if b & COLOR != 0 { b } else { 0 };
    for layer in [a, sprite] {
        if layer & COLOR != 0 && layer & PRIORITY >= pixel & PRIORITY {
            pixel = layer;
        }
    }
    pixel & 0x3F
}

/// Mix with shadow and highlight. Planes without priority are in the shadow.
/// Two colours of the last palette make sprites that only change brightness.
fn mix_with_shade(sprite: u8, a: u8, b: u8) -> u8 {
    let mut pixel = if b & COLOR != 0 { b } else { 0 };
    if a & COLOR != 0 && a & PRIORITY >= pixel & PRIORITY {
        pixel = a;
    }
    // 0 is shadow, 1 is normal and 2 is highlight.
    let mut brightness = (a | b) >> 6 & 1;
    if sprite & COLOR != 0 && sprite & PRIORITY >= pixel & PRIORITY {
        match sprite & 0x3F {
            0x3E => brightness += 1,
            0x3F => brightness = 0,
            0x0E | 0x1E | 0x2E => {
                pixel = sprite;
                brightness = 1;
            }
            _ => {
                pixel = sprite;
                brightness |= sprite >> 6 & 1;
            }
        }
    }
    pixel & 0x3F | [SHADOW, 0, HIGHLIGHT][brightness as usize]
}

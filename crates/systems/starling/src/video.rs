//! The Starling-16's picture: 256x224 pixels, each a number into a palette
//! of 256 colors. Sprites are 16x16 pixels of 16 colors (0 is see-through);
//! a sprite can be drawn with any of the 16 rows ("banks") of the palette.
//! A map of 128x64 cells holds sprite numbers for drawing levels.

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 224;
pub const SPRITES: usize = 256;
pub const SPRITE_SIZE: usize = 16;
pub const MAP_WIDTH: usize = 128;
pub const MAP_HEIGHT: usize = 64;
/// How far each letter moves the text, and the height of a line
pub const CHAR_WIDTH: i32 = 6;
pub const LINE_HEIGHT: i32 = 10;

/// The first 16 colors: the Starling-16's own palette
const BASE: [u32; 16] = [
    0x000000, 0x1b1f3b, 0x5a2a82, 0x1e6b3c, 0x8a4b2a, 0x4a4e5a, 0xa7adba, 0xf4f4f8, 0xe8344c,
    0xf5902b, 0xfde74c, 0x5ad15a, 0x3d8bfd, 0x9a7cf0, 0xff7eb6, 0xffc79e,
];

/// The 5x8 letters for characters 32 to 126: a byte a row, top row in the
/// top byte, the left column in bit 4
const FONT: [u64; 95] = [
    0x0000000000000000, // space
    0x0404040404000400, // !
    0x0A0A000000000000, // "
    0x0A1F0A0A1F0A0000, // #
    0x040F140E051E0400, // $
    0x191A0204080B1300, // %
    0x0C12140815120D00, // &
    0x0404000000000000, // '
    0x0204080808040200, // (
    0x0804020202040800, // )
    0x0004150E15040000, // *
    0x0004041F04040000, // +
    0x0000000006040800, // ,
    0x0000001F00000000, // -
    0x00000000000C0C00, // .
    0x0102020408081000, // /
    0x0E11131519110E00, // 0
    0x040C040404040E00, // 1
    0x0E11010608101F00, // 2
    0x1F01020601110E00, // 3
    0x02060A121F020200, // 4
    0x1F101E0101110E00, // 5
    0x0608101E11110E00, // 6
    0x1F01020408080800, // 7
    0x0E11110E11110E00, // 8
    0x0E11110F01020C00, // 9
    0x000C0C000C0C0000, // :
    0x000C0C000C040800, // ;
    0x0204081008040200, // <
    0x00001F001F000000, // =
    0x0804020102040800, // >
    0x0E11010204000400, // ?
    0x0E11171517100E00, // @
    0x0E11111F11111100, // A
    0x1E11111E11111E00, // B
    0x0E11101010110E00, // C
    0x1C12111111121C00, // D
    0x1F10101E10101F00, // E
    0x1F10101E10101000, // F
    0x0E11101711110F00, // G
    0x1111111F11111100, // H
    0x0E04040404040E00, // I
    0x0702020202120C00, // J
    0x1112141814121100, // K
    0x1010101010101F00, // L
    0x111B151511111100, // M
    0x1111191513111100, // N
    0x0E11111111110E00, // O
    0x1E11111E10101000, // P
    0x0E11111115120D00, // Q
    0x1E11111E14121100, // R
    0x0F10100E01011E00, // S
    0x1F04040404040400, // T
    0x1111111111110E00, // U
    0x11111111110A0400, // V
    0x1111111515150A00, // W
    0x11110A040A111100, // X
    0x1111110A04040400, // Y
    0x1F01020408101F00, // Z
    0x0E08080808080E00, // [
    0x1008080402020100, // \
    0x0E02020202020E00, // ]
    0x040A110000000000, // ^
    0x0000000000001F00, // _
    0x0804000000000000, // `
    0x00000E010F110F00, // a
    0x1010161911111E00, // b
    0x00000E1010110E00, // c
    0x01010D1311110F00, // d
    0x00000E111F100E00, // e
    0x0609081C08080800, // f
    0x00000F11110F010E, // g
    0x1010161911111100, // h
    0x04000C0404040E00, // i
    0x020006020202120C, // j
    0x1010121418141200, // k
    0x0C04040404040E00, // l
    0x00001A1515111100, // m
    0x0000161911111100, // n
    0x00000E1111110E00, // o
    0x00001E11111E1010, // p
    0x00000F11110F0101, // q
    0x0000161910101000, // r
    0x00000F100E011E00, // s
    0x08081C0808090600, // t
    0x0000111111130D00, // u
    0x00001111110A0400, // v
    0x0000111115150A00, // w
    0x0000110A040A1100, // x
    0x00001111110F010E, // y
    0x00001F0204081F00, // z
    0x0204040804040200, // {
    0x0404040404040400, // |
    0x0804040204040800, // }
    0x0000081502000000, // ~
];

#[derive(Clone)]
pub struct Video {
    pub pixels: Vec<u8>,
    /// 0xRRGGBB for each of the 256 colors
    pub palette: [u32; 256],
    pub sprites: Vec<[u8; SPRITE_SIZE * SPRITE_SIZE]>,
    pub map: Vec<u8>,
    pub camera: (i32, i32),
}

impl Default for Video {
    fn default() -> Self {
        Self::new()
    }
}

/// The default palette: row 0 is the base colors, row 1 the same in shadow,
/// row 2 in gray, row 3 bright, and the other rows the base colors turned
/// around the color wheel
pub fn default_palette() -> [u32; 256] {
    let mut palette = [0; 256];
    for (row, colors) in palette.chunks_mut(16).enumerate() {
        for (i, c) in colors.iter_mut().enumerate() {
            let (r, g, b) = split(BASE[i]);
            *c = match row {
                0 => BASE[i],
                1 => join(r / 2, g / 2, b / 2),
                2 => {
                    let y = (r * 30 + g * 59 + b * 11) / 100;
                    join(y, y, y)
                }
                3 => join(r + (255 - r) / 2, g + (255 - g) / 2, b + (255 - b) / 2),
                _ => {
                    let (r, g, b) = rotate_hue(r, g, b, (row - 3) as f64 * 30.0);
                    join(r, g, b)
                }
            };
        }
    }
    palette
}

fn split(c: u32) -> (u32, u32, u32) {
    ((c >> 16) & 0xFF, (c >> 8) & 0xFF, c & 0xFF)
}

fn join(r: u32, g: u32, b: u32) -> u32 {
    (r.min(255) << 16) | (g.min(255) << 8) | b.min(255)
}

fn rotate_hue(r: u32, g: u32, b: u32, degrees: f64) -> (u32, u32, u32) {
    let (r, g, b) = (r as f64, g as f64, b as f64);
    let a = degrees.to_radians();
    let (cos, sin) = (a.cos(), a.sin());
    let k: f64 = 1.0 / 3.0;
    let s = k.sqrt();
    // Rotation about the gray axis
    let m = |x: f64, y: f64, z: f64| {
        let v = x * (cos + (1.0 - cos) * k)
            + y * (k * (1.0 - cos) - s * sin)
            + z * (k * (1.0 - cos) + s * sin);
        v.round().clamp(0.0, 255.0) as u32
    };
    (m(r, g, b), m(g, b, r), m(b, r, g))
}

impl Video {
    pub fn new() -> Self {
        Self {
            pixels: vec![0; WIDTH * HEIGHT],
            palette: default_palette(),
            sprites: vec![[0; SPRITE_SIZE * SPRITE_SIZE]; SPRITES],
            map: vec![0; MAP_WIDTH * MAP_HEIGHT],
            camera: (0, 0),
        }
    }

    /// The picture as 0xAARRGGBB pixels
    pub fn picture(&self) -> Vec<u32> {
        self.pixels
            .iter()
            .map(|&c| 0xFF00_0000 | self.palette[c as usize])
            .collect()
    }

    pub fn cls(&mut self, color: u8) {
        self.pixels.fill(color);
    }

    /// A pixel on the screen, not moved by the camera
    fn put(&mut self, x: i32, y: i32, color: u8) {
        if (0..WIDTH as i32).contains(&x) && (0..HEIGHT as i32).contains(&y) {
            self.pixels[y as usize * WIDTH + x as usize] = color;
        }
    }

    pub fn pset(&mut self, x: i32, y: i32, color: u8) {
        self.put(x - self.camera.0, y - self.camera.1, color);
    }

    pub fn pget(&self, x: i32, y: i32) -> u8 {
        let (x, y) = (x - self.camera.0, y - self.camera.1);
        if (0..WIDTH as i32).contains(&x) && (0..HEIGHT as i32).contains(&y) {
            self.pixels[y as usize * WIDTH + x as usize]
        } else {
            0
        }
    }

    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: u8) {
        let (mut x, mut y) = (x0, y0);
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        // Lines far off the screen are not walked pixel by pixel forever
        for _ in 0..4096 {
            self.pset(x, y, color);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    pub fn rectfill(&mut self, x: i32, y: i32, w: i32, h: i32, color: u8) {
        let x0 = (x - self.camera.0).max(0);
        let y0 = (y - self.camera.1).max(0);
        let x1 = (x - self.camera.0 + w).min(WIDTH as i32);
        let y1 = (y - self.camera.1 + h).min(HEIGHT as i32);
        for py in y0..y1 {
            let row = py as usize * WIDTH;
            for px in x0..x1 {
                self.pixels[row + px as usize] = color;
            }
        }
    }

    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u8) {
        if w <= 0 || h <= 0 {
            return;
        }
        self.rectfill(x, y, w, 1, color);
        self.rectfill(x, y + h - 1, w, 1, color);
        self.rectfill(x, y, 1, h, color);
        self.rectfill(x + w - 1, y, 1, h, color);
    }

    pub fn circ(&mut self, cx: i32, cy: i32, r: i32, color: u8, fill: bool) {
        if r < 0 {
            return;
        }
        let r = r.min(1024);
        let (mut x, mut y) = (r, 0);
        let mut err = 1 - r;
        while x >= y {
            if fill {
                self.rectfill(cx - x, cy + y, 2 * x + 1, 1, color);
                self.rectfill(cx - x, cy - y, 2 * x + 1, 1, color);
                self.rectfill(cx - y, cy + x, 2 * y + 1, 1, color);
                self.rectfill(cx - y, cy - x, 2 * y + 1, 1, color);
            } else {
                for (px, py) in [
                    (x, y),
                    (y, x),
                    (-y, x),
                    (-x, y),
                    (-x, -y),
                    (-y, -x),
                    (y, -x),
                    (x, -y),
                ] {
                    self.pset(cx + px, cy + py, color);
                }
            }
            y += 1;
            if err < 0 {
                err += 2 * y + 1;
            } else {
                x -= 1;
                err += 2 * (y - x) + 1;
            }
        }
    }

    /// Draw sprite `n` with its top left corner at `x`, `y`, `scale` times
    /// as large
    #[allow(clippy::too_many_arguments)]
    pub fn spr(
        &mut self,
        n: usize,
        x: i32,
        y: i32,
        flip_x: bool,
        flip_y: bool,
        bank: u8,
        scale: i32,
    ) {
        let Some(sprite) = self.sprites.get(n).copied() else {
            return;
        };
        let scale = scale.clamp(1, 16);
        let (ox, oy) = (x - self.camera.0, y - self.camera.1);
        let size = SPRITE_SIZE as i32;
        if ox + size * scale <= 0
            || oy + size * scale <= 0
            || ox >= WIDTH as i32
            || oy >= HEIGHT as i32
        {
            return;
        }
        let base = (bank & 15) * 16;
        for sy in 0..SPRITE_SIZE {
            for sx in 0..SPRITE_SIZE {
                let px = if flip_x { SPRITE_SIZE - 1 - sx } else { sx };
                let py = if flip_y { SPRITE_SIZE - 1 - sy } else { sy };
                let c = sprite[py * SPRITE_SIZE + px];
                if c == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        self.put(
                            ox + sx as i32 * scale + dx,
                            oy + sy as i32 * scale + dy,
                            base + c,
                        );
                    }
                }
            }
        }
    }

    /// Draw text, `scale` times as large; returns how wide it is. A new
    /// line starts below.
    pub fn print(&mut self, text: &str, x: i32, y: i32, color: u8, scale: i32) -> i32 {
        let scale = scale.clamp(1, 8);
        let (mut cx, mut cy) = (x, y);
        let mut widest = 0;
        for ch in text.chars() {
            if ch == '\n' {
                cx = x;
                cy += LINE_HEIGHT * scale;
                continue;
            }
            let code = ch as u32;
            let glyph = if (32..127).contains(&code) {
                FONT[(code - 32) as usize]
            } else {
                // Unknown letters show as a box
                0x1F11111111111F00
            };
            for row in 0..8 {
                let bits = (glyph >> (56 - 8 * row)) & 0x1F;
                for col in 0..5 {
                    if bits & (0x10 >> col) != 0 {
                        self.rectfill(cx + col * scale, cy + row * scale, scale, scale, color);
                    }
                }
            }
            cx += CHAR_WIDTH * scale;
            widest = widest.max(cx - x);
        }
        widest
    }

    pub fn mget(&self, x: i32, y: i32) -> u8 {
        if (0..MAP_WIDTH as i32).contains(&x) && (0..MAP_HEIGHT as i32).contains(&y) {
            self.map[y as usize * MAP_WIDTH + x as usize]
        } else {
            0
        }
    }

    pub fn mset(&mut self, x: i32, y: i32, n: u8) {
        if (0..MAP_WIDTH as i32).contains(&x) && (0..MAP_HEIGHT as i32).contains(&y) {
            self.map[y as usize * MAP_WIDTH + x as usize] = n;
        }
    }

    /// Draw `w` x `h` cells of the map from cell `cx`, `cy` at `sx`, `sy`;
    /// cells with sprite 0 stay empty
    pub fn draw_map(&mut self, cx: i32, cy: i32, sx: i32, sy: i32, w: i32, h: i32) {
        let size = SPRITE_SIZE as i32;
        for row in 0..h.clamp(0, MAP_HEIGHT as i32) {
            for col in 0..w.clamp(0, MAP_WIDTH as i32) {
                let n = self.mget(cx + col, cy + row);
                if n != 0 {
                    self.spr(
                        n as usize,
                        sx + col * size,
                        sy + row * size,
                        false,
                        false,
                        0,
                        1,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_sprites_and_the_camera() {
        let mut v = Video::new();
        assert_eq!(v.print("HI", 0, 0, 7, 1), 12);
        assert_eq!(v.print("HI", 0, 0, 7, 2), 24);
        // H has its left column set on the first row
        assert_eq!(v.pixels[0], 7);
        v.cls(1);
        v.sprites[3][0] = 5;
        v.spr(3, 10, 20, false, false, 1, 1);
        assert_eq!(v.pixels[20 * WIDTH + 10], 16 + 5);
        v.camera = (10, 20);
        v.pset(10, 20, 9);
        assert_eq!(v.pixels[0], 9);
    }
}

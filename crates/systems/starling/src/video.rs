//! The letters and the colors that a Starling-16 game begins with

/// The first 16 colors: the Starling-16's own palette
const BASE: [u32; 16] = [
    0x000000, 0x1b1f3b, 0x5a2a82, 0x1e6b3c, 0x8a4b2a, 0x4a4e5a, 0xa7adba, 0xf4f4f8, 0xe8344c,
    0xf5902b, 0xfde74c, 0x5ad15a, 0x3d8bfd, 0x9a7cf0, 0xff7eb6, 0xffc79e,
];

/// The 5x8 letters for characters 32 to 126: a byte a row, top row in the
/// top byte, the left column in bit 4
pub const FONT: [u64; 95] = [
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

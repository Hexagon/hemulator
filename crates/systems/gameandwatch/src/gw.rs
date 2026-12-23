//! Loader for `.gw` files made by LCD-Game-Shrinker.
//!
//! The container holds the mask ROMs together with artwork scaled to 320x240
//! and a description of the key matrix. It is optionally compressed.
//!
//! | Offset | Size | Field                                        |
//! |--------|------|----------------------------------------------|
//! | 0x00   | 8    | Chip name                                    |
//! | 0x08   | 8    | Name of the game                             |
//! | 0x10   | 8    | RAM addresses of the clock (not used here)   |
//! | 0x18   | 4    | Flags                                        |
//! | 0x1C   | 80   | Ten sections, each an offset and a size      |
//!
//! All numbers are little endian. The sections are: background, segment
//! pixels, first pixel, x, y, height and width of the segments, melody ROM,
//! program ROM and key matrix.

use std::io::Read;

use crate::artwork::{blend, Artwork, Segment};
use crate::cpu::{BuzzerSource, Model, MAX_SEGMENTS};
use crate::handheld::{Handheld, LoadError, Piezo};
use crate::input::{buttons as btn, key, low, Key, Matrix, HIGH, NC};
use crate::lcd::Response;

const WIDTH: usize = 320;
const HEIGHT: usize = 240;
const HEADER_SIZE: usize = 0x1C + 80;
/// No real file comes close; protects against decompression bombs.
const MAX_SIZE: usize = 16 << 20;

const LZ4_MAGIC: &[u8] = &[0x04, 0x22, 0x4D, 0x18];

const FLAG_INVERTED: u32 = 1 << 0;
const FLAG_4_BIT: u32 = 1 << 4;
const FLAG_JPEG: u32 = 1 << 5;
const FLAG_2_BIT: u32 = 1 << 8;

/// Whether the data starts like a `.gw` file.
pub fn is_gw(data: &[u8]) -> bool {
    data.starts_with(b"SM5")
        || data.starts_with(b"ZLIB")
        || data.starts_with(b"LZMA")
        || data.starts_with(LZ4_MAGIC)
}

fn damaged(what: impl std::fmt::Display) -> LoadError {
    LoadError::Damaged(what.to_string())
}

/// Undo the compression. Also returns what follows the compressed data.
fn unpack(data: &[u8]) -> Result<(Vec<u8>, &[u8]), LoadError> {
    if data.starts_with(LZ4_MAGIC) {
        let mut rest = data;
        let mut out = Vec::new();
        lz4_flex::frame::FrameDecoder::new(&mut rest)
            .take(MAX_SIZE as u64)
            .read_to_end(&mut out)
            .map_err(damaged)?;
        return Ok((out, rest));
    }
    if data.starts_with(b"SM5") {
        return Ok((data.to_vec(), &[]));
    }

    let size = read_u32(data, 4)? as usize;
    let body = data
        .get(8..)
        .and_then(|body| body.split_at_checked(size))
        .ok_or_else(|| damaged("the file is truncated"))?;
    let (packed, rest) = body;
    let out = if data.starts_with(b"ZLIB") {
        miniz_oxide::inflate::decompress_to_vec_with_limit(packed, MAX_SIZE).map_err(damaged)?
    } else {
        unpack_lzma(packed)?
    };
    Ok((out, rest))
}

/// The LZMA stream is stored without its header, whose contents are fixed.
fn unpack_lzma(packed: &[u8]) -> Result<Vec<u8>, LoadError> {
    let mut stream = vec![0x5D]; // lc = 3, lp = 0, pb = 2
    stream.extend(0x4000u32.to_le_bytes()); // dictionary size
    stream.extend([0xFF; 8]); // unknown length, ends with a marker
    stream.extend(packed);
    let mut out = Limited(Vec::new());
    lzma_rs::lzma_decompress(&mut stream.as_slice(), &mut out)
        .map_err(|e| damaged(format!("{e:?}")))?;
    Ok(out.0)
}

/// A buffer that refuses to grow past [`MAX_SIZE`].
struct Limited(Vec<u8>);

impl std::io::Write for Limited {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.0.len() + data.len() > MAX_SIZE {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn read_u32(data: &[u8], offset: usize) -> Result<u32, LoadError> {
    data.get(offset..offset + 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| damaged("the file is truncated"))
}

fn read_u16s(data: &[u8]) -> Vec<usize> {
    data.as_chunks()
        .0
        .iter()
        .map(|b| usize::from(u16::from_le_bytes(*b)))
        .collect()
}

fn text(data: &[u8]) -> String {
    String::from_utf8_lossy(data)
        .trim_end_matches(['\0', ' '])
        .to_string()
}

/// Load a `.gw` file.
pub fn load(file: &[u8]) -> Result<Handheld, LoadError> {
    let (data, appended) = unpack(file)?;
    if data.len() < HEADER_SIZE {
        return Err(damaged("the header is incomplete"));
    }
    let chip = text(&data[..8]);
    let model =
        Model::from_name(&chip).ok_or_else(|| damaged(format!("unknown chip \"{chip}\"")))?;
    let flags = read_u32(&data, 0x18)?;

    let section = |number: usize| -> Result<&[u8], LoadError> {
        let offset = read_u32(&data, 0x1C + 8 * number)? as usize;
        let size = read_u32(&data, 0x20 + 8 * number)? as usize;
        if size == 0 {
            return Ok(&[]);
        }
        offset
            .checked_add(size)
            .and_then(|end| data.get(offset..end))
            .ok_or_else(|| damaged(format!("section {number} is outside the file")))
    };

    let inverted = flags & FLAG_INVERTED != 0;
    let background = if flags & FLAG_JPEG != 0 {
        jpeg_background(appended)?
    } else {
        rgb565_background(section(0)?)
    };
    let pixels = unpack_pixels(section(1)?, flags);
    let first: Vec<usize> = section(2)?
        .as_chunks()
        .0
        .iter()
        .map(|b| u32::from_le_bytes(*b) as usize)
        .collect();
    let [x, y, height, width] = [
        read_u16s(section(3)?),
        read_u16s(section(4)?),
        read_u16s(section(5)?),
        read_u16s(section(6)?),
    ];

    let mut segments = Vec::new();
    for index in 0..first.len().min(MAX_SEGMENTS) {
        let (Some(&x), Some(&y), Some(&height), Some(&width)) = (
            x.get(index),
            y.get(index),
            height.get(index),
            width.get(index),
        ) else {
            break;
        };
        if width == 0 || height == 0 {
            continue;
        }
        let levels = first[index]
            .checked_add(width * height)
            .and_then(|end| pixels.get(first[index]..end))
            .ok_or_else(|| damaged(format!("segment {index} is outside the file")))?;
        let color = |i: usize, level: u8| {
            if inverted {
                // Bright segments that let the background through
                let (px, py) = (x + i % width, y + i / width);
                let below = if px < WIDTH && py < HEIGHT {
                    background[py * WIDTH + px]
                } else {
                    0
                };
                let light = |shift: u32| ((below >> shift & 0xFF) * u32::from(level) / 255) as u8;
                [light(16), light(8), light(0), level]
            } else {
                // Dark segments
                [0, 0, 0, 255 - level]
            }
        };
        segments.push(Segment {
            index,
            x: x as u32,
            y: y as u32,
            width: width as u32,
            pixels: levels
                .iter()
                .enumerate()
                .map(|(i, level)| color(i, *level))
                .collect(),
        });
    }

    let melody = section(7)?.to_vec();
    if model.has_melody_rom() && melody.is_empty() {
        return Err(damaged("the melody ROM is missing"));
    }
    let program = section(8)?.to_vec();
    if program.is_empty() {
        return Err(damaged("the program ROM is missing"));
    }
    let (buzzer, piezo) = sound(model, flags >> 1 & 7);
    Ok(Handheld {
        title: text(&data[8..16]),
        model,
        buzzer,
        piezo,
        program,
        melody,
        matrix: matrix(section(9)?),
        response: Response::default(),
        artwork: Artwork {
            width: WIDTH as u32,
            height: HEIGHT as u32,
            background: if inverted {
                vec![0xFF00_0000; WIDTH * HEIGHT]
            } else {
                background
            },
            segments,
        },
    })
}

/// Expand segment pixels to 8 bits.
fn unpack_pixels(packed: &[u8], flags: u32) -> Vec<u8> {
    if flags & FLAG_4_BIT != 0 {
        packed
            .iter()
            .flat_map(|b| [(b >> 4) * 17, (b & 0xF) * 17])
            .collect()
    } else if flags & FLAG_2_BIT != 0 {
        // The darkest level is not quite opaque
        const LEVELS: [u8; 4] = [39, 85, 170, 255];
        packed
            .iter()
            .flat_map(|b| [0, 2, 4, 6].map(|shift| LEVELS[usize::from(b >> shift & 3)]))
            .collect()
    } else {
        packed.to_vec()
    }
}

fn rgb565_background(data: &[u8]) -> Vec<u32> {
    let mut out: Vec<u32> = read_u16s(data)
        .into_iter()
        .take(WIDTH * HEIGHT)
        .map(|p| {
            let p = p as u32;
            let (r, g, b) = (p >> 11, p >> 5 & 0x3F, p & 0x1F);
            0xFF00_0000 | (r * 255 / 31) << 16 | (g * 255 / 63) << 8 | (b * 255 / 31)
        })
        .collect();
    out.resize(WIDTH * HEIGHT, 0xFFFF_FFFF);
    out
}

/// Decode the JPEG after the container and center it on the screen.
fn jpeg_background(data: &[u8]) -> Result<Vec<u32>, LoadError> {
    use zune_jpeg::zune_core::{
        bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions,
    };

    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGB)
        .set_max_width(4096)
        .set_max_height(4096);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(data), options);
    let rgb = decoder.decode().map_err(damaged)?;
    let (width, height) = decoder
        .dimensions()
        .ok_or_else(|| damaged("the background has no size"))?;

    let mut out = vec![0xFF00_0000; WIDTH * HEIGHT];
    let (left, crop_x) = center(width, WIDTH);
    let (top, crop_y) = center(height, HEIGHT);
    for y in 0..height.min(HEIGHT) {
        for x in 0..width.min(WIDTH) {
            let i = 3 * ((y + crop_y) * width + x + crop_x);
            if let Some(&[r, g, b]) = rgb.get(i..i + 3).and_then(|p| p.first_chunk()) {
                out[(y + top) * WIDTH + x + left] = blend(0, [r, g, b, 255]);
            }
        }
    }
    Ok(out)
}

/// Offset on the screen and in the image that centers the image.
fn center(image: usize, screen: usize) -> (usize, usize) {
    (
        screen.saturating_sub(image) / 2,
        image.saturating_sub(screen) / 2,
    )
}

/// Buzzer wiring from the sound field of the flags.
fn sound(model: Model, wiring: u32) -> (BuzzerSource, Piezo) {
    let (r_mask, s_mask) = match wiring {
        2 => (0b10, 0),
        3 => (0b11, 0),
        4 | 5 => (0b01, 1),
        _ => (0b01, 0),
    };
    // Boards that also use S1 have a chip without the built-in tone
    let buzzer = if model == Model::Sm510 && s_mask == 0 {
        BuzzerSource::Divider(2)
    } else {
        BuzzerSource::Direct
    };
    (buzzer, Piezo { r_mask, s_mask })
}

/// Translate the key matrix: one byte per K pin for each of the eight select
/// lines, then the BA and B pins.
fn matrix(data: &[u8]) -> Matrix {
    let mut rows: Vec<[Key; 4]> = data
        .as_chunks()
        .0
        .iter()
        .take(8)
        .map(|row: &[u8; 4]| row.map(|mask| key(buttons(mask))))
        .collect();
    while rows.last() == Some(&[NC; 4]) {
        rows.pop();
    }
    // Games with a single row have it wired to ground
    let mut used = (0..rows.len()).filter(|i| rows[*i] != [NC; 4]);
    let fixed_row = match (used.next(), used.next()) {
        (Some(row), None) => Some(row),
        _ => None,
    };
    let pin = |number: usize| match data.get(4 * number) {
        Some(&mask) if mask != 0 => low(buttons(mask)),
        _ => HIGH,
    };
    Matrix {
        rows,
        fixed_row,
        ba: pin(8),
        b: pin(9),
        select_shift: 0,
    }
}

/// Translate a button mask.
///
/// The format is made for a device with a d-pad and the buttons A, B, TIME
/// and GAME. Some combinations stand for one button of the original.
fn buttons(mask: u8) -> u32 {
    const LEFT: u8 = 0x01;
    const UP: u8 = 0x02;
    const RIGHT: u8 = 0x04;
    const DOWN: u8 = 0x08;
    const A: u8 = 0x10;
    const B: u8 = 0x20;
    const TIME: u8 = 0x40;
    const GAME: u8 = 0x80;

    const TIME_KEY: u8 = B | TIME;
    const ALARM_KEY: u8 = B | GAME;
    const LEFT_UP: u8 = LEFT | UP;
    const LEFT_DOWN: u8 = LEFT | DOWN;
    const RIGHT_UP: u8 = RIGHT | UP;
    const RIGHT_DOWN: u8 = RIGHT | DOWN;
    match mask {
        TIME_KEY => btn::TIME,
        ALARM_KEY => btn::ALARM,
        LEFT_UP => btn::LEFT_UP,
        LEFT_DOWN => btn::LEFT_DOWN,
        RIGHT_UP => btn::RIGHT_UP,
        RIGHT_DOWN => btn::RIGHT_DOWN,
        _ => [
            (LEFT, btn::LEFT),
            (UP, btn::UP),
            (RIGHT, btn::RIGHT),
            (DOWN, btn::DOWN),
            (A, btn::A),
            (B, btn::B),
            (TIME, btn::GAME_B),
            (GAME, btn::GAME_A),
        ]
        .into_iter()
        .filter(|(bit, _)| mask & bit != 0)
        .fold(0, |all, (_, button)| all | button),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIXELS: [u8; 4] = [0, 255, 128, 255];

    /// A container with one 2x2 segment and an RGB565 background.
    fn container(flags: u32, pixels: &[u8]) -> Vec<u8> {
        let mut background = vec![0xFF; WIDTH * HEIGHT * 2];
        background[..2].copy_from_slice(&0xF800u16.to_le_bytes());
        let mut keys = [0; 40];
        keys[0] = 0x60; // S1, K1: Time
        keys[1] = 0x80; // S1, K2: Game A
        keys[4 * 8] = 0x04; // BA: right
        let sections: [&[u8]; 10] = [
            &background,
            pixels,
            &0u32.to_le_bytes(),
            &[1, 0],
            &[0, 0],
            &[2, 0],
            &[2, 0],
            &[],
            &[0x5D; 64],
            &keys,
        ];
        let mut out = b"SM510__\0testgame".to_vec();
        out.extend([0; 8]);
        out.extend(flags.to_le_bytes());
        let mut offset = HEADER_SIZE;
        for section in sections {
            out.extend((offset as u32).to_le_bytes());
            out.extend((section.len() as u32).to_le_bytes());
            offset += section.len();
        }
        out.extend(sections.concat());
        out
    }

    fn wrap(tag: &[u8], packed: &[u8]) -> Vec<u8> {
        let size = (packed.len() as u32).to_le_bytes();
        [tag, &size, packed].concat()
    }

    #[test]
    fn loads_an_uncompressed_file() {
        let game = load(&container(0, &PIXELS)).unwrap();
        assert_eq!(game.title, "testgame");
        assert_eq!(game.model, Model::Sm510);
        assert_eq!(game.buzzer, BuzzerSource::Divider(2));
        assert_eq!(game.artwork.background[0], 0xFFFF_0000);
        let segment = &game.artwork.segments[0];
        assert_eq!((segment.x, segment.y, segment.width), (1, 0, 2));
        let alpha: Vec<u8> = segment.pixels.iter().map(|p| p[3]).collect();
        assert_eq!(alpha, [255, 0, 127, 0]);
        assert_eq!(
            game.matrix.rows,
            [[key(btn::TIME), key(btn::GAME_A), NC, NC]]
        );
        assert_eq!(game.matrix.fixed_row, Some(0));
        assert_eq!((game.matrix.ba, game.matrix.b), (low(btn::RIGHT), HIGH));
    }

    #[test]
    fn unpacks_every_compression() {
        let plain = container(0, &PIXELS);
        let deflated = miniz_oxide::deflate::compress_to_vec(&plain, 6);
        let mut lzma = Vec::new();
        lzma_rs::lzma_compress(&mut plain.as_slice(), &mut lzma).unwrap();
        let mut lz4 = lz4_flex::frame::FrameEncoder::new(Vec::new());
        std::io::Write::write_all(&mut lz4, &plain).unwrap();
        for file in [
            wrap(b"ZLIB", &deflated),
            wrap(b"LZMA", &lzma[13..]),
            lz4.finish().unwrap(),
        ] {
            assert!(is_gw(&file));
            let with_picture = [&file[..], b"jpeg"].concat();
            let (data, rest) = unpack(&with_picture).unwrap();
            assert!(data == plain);
            assert_eq!(rest, b"jpeg");
        }
    }

    #[test]
    fn unpacks_small_pixels() {
        assert_eq!(unpack_pixels(&[0xF1], FLAG_4_BIT), [255, 17]);
        assert_eq!(
            unpack_pixels(&[0b11_10_01_00], FLAG_2_BIT),
            [39, 85, 170, 255]
        );
    }

    #[test]
    fn inverted_segments_show_the_background() {
        let game = load(&container(FLAG_INVERTED, &[255; 4])).unwrap();
        assert!(game.artwork.background.iter().all(|p| *p == 0xFF00_0000));
        assert_eq!(game.artwork.segments[0].pixels[0], [255; 4]);
    }

    #[test]
    fn rejects_damaged_files() {
        let good = container(0, &PIXELS);
        for length in [0, 3, 50, HEADER_SIZE, good.len() - 1] {
            assert!(load(&good[..length]).is_err(), "{length}");
        }
        assert!(load(&container(0, &PIXELS[..3])).is_err());
        assert!(load(&container(FLAG_JPEG, &PIXELS)).is_err());
        assert!(load(b"ZLIB\xFF\xFF\xFF\xFFx").is_err());
    }
}

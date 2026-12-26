//! DSP-1 math coprocessor
//!
//! A NEC uPD77C25 signal processor with a fixed program, used by Super Mario
//! Kart, Pilotwings and others for 3D math. This does what that program does
//! for each command, with the same 16-bit fixed point steps, instead of running
//! the program (which is Nintendo's and would have to come with the game).
//!
//! ## Registers
//!
//! The SNES sees two registers, where depends on the board (the cartridge
//! routes the accesses):
//!
//! | Board           | Banks                       | Data (DR)   | Status (SR) |
//! |-----------------|-----------------------------|-------------|-------------|
//! | LoROM           | $20-$3F, $A0-$BF            | $8000-$BFFF | $C000-$FFFF |
//! | LoROM           | $00-$1F, $80-$9F            | $6000-$6FFF | $7000-$7FFF |
//! | HiROM           | $00-$1F, $80-$9F            | $6000-$6FFF | $7000-$7FFF |
//!
//! A command is one byte. Its parameters and results are 16-bit words, sent
//! low byte first. Values are fixed point with 15 bits of fraction, or whole
//! numbers; a turn is $10000.
//!
//! ## References
//!
//! - <https://sneslab.net/wiki/DSP1>
//! - <https://problemkaputt.de/fullsnes.htm#snescartdspnst010st011>
//! - SNES Development Manual, Book II, chapters 3 and 5
//! - The study of the chip's program by Andreas Naive, Overload and others,
//!   which bsnes and Snes9x use too

use super::{ChipType, EnhancementChip};
use emu_core::logging::{log, LogCategory, LogLevel};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::f64::consts::PI;
use std::sync::OnceLock;

/// SR: the chip waits for an access to DR. The commands take no time here.
const SR_READY: u8 = 0x80;
/// SR: the low byte of a word is done, the high byte is next
const SR_HIGH_BYTE: u8 = 0x10;
/// SR: DR is 8 bits wide (waiting for a command)
const SR_BYTE_MODE: u8 = 0x04;

/// What DR has when a command is done
const DR_DONE: u16 = 0x0080;

/// The command that gives the matrix for one line after the other
const RASTER: u8 = 0x0A;
/// Written to DR in the place of a line's last word, it ends [`RASTER`].
const RASTER_END: u16 = 0x8000;

/// The steepest camera for which the horizon is still calculated the normal
/// way, for each size of the camera's height
const MAX_ZENITH: [i16; 16] = [
    0x38B4, 0x38B7, 0x38BA, 0x38BE, 0x38C0, 0x38C4, 0x38C7, 0x38CA, 0x38CE, 0x38D0, 0x38D4, 0x38D7,
    0x38DA, 0x38DD, 0x38E0, 0x38E4,
];

/// The tables in the chip's data ROM
struct Tables {
    /// Sine of 1/256 turns
    sin: [i16; 256],
    /// Seeds for [`inverse`]: half of 1/x, for x from 0.5
    inverse: [i16; 128],
    /// Square root of 1/64 steps
    sqrt: [i16; 65],
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| Tables {
        // "as" stops at the largest i16
        sin: std::array::from_fn(|i| ((i as f64 * PI / 128.0).sin() * 32768.0) as i16),
        inverse: std::array::from_fn(|i| (32768.0 * 128.0 / (128 + i) as f64).round() as i16),
        sqrt: std::array::from_fn(|i| ((i as f64 / 64.0).sqrt() * 32767.0) as i16),
    })
}

/// Fixed point product
fn mul(a: i16, b: i16) -> i16 {
    ((a as i32 * b as i32) >> 15) as i16
}

/// The part of an angle below 1/256 turn, as the sine of so small an angle:
/// times pi, which is almost 355 / 113
fn small_angle(angle: i16) -> i32 {
    (angle & 0xFF) as i32 * 355 / 113
}

fn sin(angle: i16) -> i16 {
    if angle < 0 {
        return match angle {
            i16::MIN => 0,
            _ => sin(-angle).wrapping_neg(),
        };
    }
    let (table, i) = (&tables().sin, (angle >> 8) as usize);
    let s = table[i] as i32 + ((small_angle(angle) * table[0x40 + i] as i32) >> 15);
    s.min(32767) as i16
}

fn cos(angle: i16) -> i16 {
    if angle == i16::MIN {
        return i16::MIN;
    }
    let angle = angle.abs();
    let (table, i) = (&tables().sin, (angle >> 8) as usize);
    let s = table[0x40 + i] as i32 - ((small_angle(angle) * table[i] as i32) >> 15);
    s.max(-32767) as i16
}

/// 1 / (`value` * 2^`exponent`), as a fraction and its exponent
fn inverse(value: i16, mut exponent: i32) -> (i16, i32) {
    if value == 0 {
        return (0x7FFF, 0x2F);
    }
    let mut x = (value as i32).abs().min(32767);
    while x < 0x4000 {
        x <<= 1;
        exponent -= 1;
    }
    let result = if x == 0x4000 {
        if value > 0 {
            0x7FFF
        } else {
            exponent -= 1;
            -0x4000
        }
    } else {
        // Two steps of Newton's method from the table's value
        let mut i = tables().inverse[((x - 0x4000) >> 7) as usize] as i32;
        for _ in 0..2 {
            i = (((i + ((-i * ((x * i) >> 15)) >> 15)) << 1) as i16) as i32;
        }
        (i * value.signum() as i32) as i16
    };
    (result, 1 - exponent)
}

/// Number of bits below the sign, of `bits`, that only repeat the sign
fn spare_bits(value: i32, bits: u32) -> u32 {
    let ones = if value < 0 { !value } else { value };
    (0..bits).rev().take_while(|b| ones >> b & 1 == 0).count() as u32
}

/// Shift left as far as it goes, and count that down from the exponent.
fn normalize(value: i16, exponent: i32) -> (i16, i32) {
    let shift = spare_bits(value as i32, 15);
    (((value as i32) << shift) as i16, exponent - shift as i32)
}

/// The 16 bits that say most of a 30-bit value, and how far it was shifted
/// left for that: `value` = result * 2^(15 - shift)
fn normalize_double(value: i32) -> (i16, i32) {
    let shift = spare_bits(value >> 15, 15);
    if shift < 15 {
        return ((((value as i64) << shift) >> 15) as i16, shift as i32);
    }
    // All of it is in the low half
    let low = (value & 0x7FFF) | if value < 0 { !0x7FFF } else { 0 };
    let more = spare_bits(low, 15);
    ((low << more) as i16, 15 + more as i32)
}

/// `value` * 2^`exponent`, or the limit
fn denormalize(value: i16, exponent: i32) -> i16 {
    match exponent {
        1.. => value.signum() * 32767,
        0 => value,
        -15..=-1 => value >> -exponent,
        _ => 0,
    }
}

/// `value` / 2^`shift`, which loses a little for a shift of 0 as on the chip
fn shift_right(value: i16, shift: i32) -> i16 {
    match shift {
        0 => mul(value, 0x7FFF),
        1..=14 => value >> shift,
        _ => 0,
    }
}

/// The camera that the parameter command sets, for the projection commands
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct Camera {
    sin_azimuth: i16,
    cos_azimuth: i16,
    sin_zenith: i16,
    cos_zenith: i16,
    /// Direction from the screen to the eye
    normal: [i16; 3],
    /// The point on the ground that the camera looks at
    center: [i16; 2],
    /// Middle of the screen
    screen: [i32; 3],
    /// Distance from the eye to the screen, also normalized
    distance: i16,
    distance_normalized: (i16, i32),
    /// Height of the eye over the ground, normalized
    height: (i16, i32),
    /// From the eye down to the middle of the screen
    down: i16,
    /// 1 / cos(zenith), with the limit for the zenith, and corrected past it
    sec_zenith: (i16, i32),
    sec_zenith_corrected: (i16, i32),
}

impl Camera {
    /// Parameter ($02): a point, distances from it to the eye and from there
    /// to the screen, and the two angles. Gives the line that is the middle,
    /// the horizon's line, and the point on the ground in the middle.
    fn set(&mut self, p: &[i16]) -> [i16; 4] {
        let &[fx, fy, fz, to_eye, to_screen, azimuth, zenith] = p else {
            return [0; 4];
        };
        (self.sin_azimuth, self.cos_azimuth) = (sin(azimuth), cos(azimuth));
        (self.sin_zenith, self.cos_zenith) = (sin(zenith), cos(zenith));
        self.normal = [
            mul(self.sin_zenith, self.sin_azimuth.wrapping_neg()),
            mul(self.sin_zenith, self.cos_azimuth),
            mul(self.cos_zenith, 0x7FFF),
        ];

        let point = [fx, fy, fz];
        let eye: [i16; 3] =
            std::array::from_fn(|i| point[i].wrapping_add(mul(to_eye, self.normal[i])));
        self.screen =
            std::array::from_fn(|i| eye[i].wrapping_sub(mul(to_screen, self.normal[i])) as i32);
        self.distance = to_screen;
        self.distance_normalized = normalize(to_screen, 0);
        self.height = normalize(eye[2], 0);

        // The ground is out of sight with a camera that looks too far up
        let mut limit = MAX_ZENITH[(-self.height.1).clamp(0, 15) as usize];
        let clipped = if zenith < 0 {
            limit = -limit;
            zenith.max(limit + 1)
        } else {
            zenith.min(limit)
        };
        let sin_clipped = sin(clipped);
        let mut cos_clipped = cos(clipped);

        self.sec_zenith = inverse(cos_clipped, 0);
        let (c, e) = normalize(mul(self.height.0, self.sec_zenith.0), self.height.1);
        let c = mul(denormalize(c, e + self.sec_zenith.1), sin_clipped);
        self.center = [
            eye[0].wrapping_add(mul(c, self.sin_azimuth)),
            eye[1].wrapping_sub(mul(c, self.cos_azimuth)),
        ];

        // How far the middle line is off because of the limit: tan and 1/cos
        // of the angle past it, as series of 4 times the angle
        let mut middle = 0i16;
        if zenith != clipped || zenith == limit {
            let mut past = zenith.max(-32767).wrapping_sub(limit);
            if past >= 0 {
                past -= 1;
            }
            let x = !(past << 2);
            let tan = mul(mul(x, 0x14AC), x).wrapping_add(0x6488);
            middle = middle.wrapping_sub(mul(mul(tan, x), to_screen));
            let square = mul(x, x);
            let sec = mul(square, 0x0A26).wrapping_add(0x277A);
            cos_clipped = cos_clipped.wrapping_add(mul(mul(square, sec), cos_clipped));
        }

        self.down = mul(to_screen, cos_clipped);
        let (csc, csc_exponent) = inverse(sin_clipped, 0);
        let (c, e) = normalize(self.down, csc_exponent);
        let (mut c, mut e) = normalize(mul(c, csc), e);
        if c == i16::MIN {
            c >>= 1;
            e += 1;
        }
        let horizon_line = denormalize(-c, e);
        self.sec_zenith_corrected = inverse(cos_clipped, 0);

        [middle, horizon_line, self.center[0], self.center[1]]
    }

    /// Size of the ground at a line of the screen, not yet a whole number
    fn ground_scale(&self, line: i16, exponent: i32) -> (i16, i32) {
        let down = mul(line, self.sin_zenith).wrapping_add(self.down);
        let (c, e) = inverse(down, exponent);
        (mul(c, self.height.0), e + self.height.1)
    }

    /// Raster ($0A): the Mode 7 matrix for a line of the screen
    fn raster(&self, line: i16) -> [i16; 4] {
        let (scale, exponent) = self.ground_scale(line, 7);
        let (c, e) = normalize(scale, exponent);
        let across = denormalize(c, e);
        let (sec, sec_exponent) = self.sec_zenith_corrected;
        let (c, e) = normalize(mul(scale, sec), exponent + sec_exponent);
        let along = denormalize(c, e);
        [
            mul(across, self.cos_azimuth),
            mul(along, self.sin_azimuth.wrapping_neg()),
            mul(across, self.sin_azimuth),
            mul(along, self.cos_azimuth),
        ]
    }

    /// Target ($0E): the point on the ground at a point of the screen
    fn target(&self, h: i16, v: i16) -> [i16; 2] {
        let (scale, exponent) = self.ground_scale(v, 8);
        let (c, e) = normalize(scale, exponent);
        let across = mul(denormalize(c, e), h << 8);
        let (sec, sec_exponent) = self.sec_zenith;
        let (c, e) = normalize(mul(scale, sec), exponent + sec_exponent);
        let along = mul(denormalize(c, e), v << 8);
        // The chip has the sine of the second line with this sign, unlike
        // in the matrix for the picture
        [
            self.center[0]
                .wrapping_add(mul(across, self.cos_azimuth))
                .wrapping_add(mul(along, self.sin_azimuth.wrapping_neg())),
            self.center[1]
                .wrapping_sub(mul(across, self.sin_azimuth))
                .wrapping_add(mul(along, self.cos_azimuth)),
        ]
    }

    /// Project ($06): where on the screen a point is, and its size (8 bits of
    /// fraction)
    fn project(&self, point: &[i16]) -> [i16; 3] {
        // From the middle of the screen, all three with the exponent of the largest
        let offsets: [(i16, i32); 3] = std::array::from_fn(|i| {
            let (c, e) = normalize_double(point[i] as i32 - self.screen[i]);
            (c >> 1, e - 1)
        });
        let exponent = offsets.iter().map(|p| p.1).min().unwrap_or(0);
        let p = offsets.map(|(c, e)| shift_right(c, e - exponent));
        let shift = 16 - exponent;

        let depth: i32 = (0..3).map(|i| -(mul(p[i], self.normal[i]) as i32)).sum();
        let mut depth = if shift >= 0 {
            depth << shift
        } else {
            depth >> -shift
        };
        if depth == -1 {
            depth = 0;
        }
        let (c, e) = normalize_double((depth >> 1) + self.distance as u16 as i32);
        let depth_exponent = 15 - e;
        let (c, inverse_exponent) = inverse(c, 0);
        let size = mul(c, self.distance_normalized.0);
        let size_exponent = self.distance_normalized.1 - depth_exponent;

        let on_screen = |axis: [i16; 3]| {
            let sum = (0..3).fold(0i16, |sum, i| sum.wrapping_add(mul(p[i], axis[i])));
            let (c, e) = normalize(mul(sum, size), size_exponent + shift);
            denormalize(c, e)
        };
        let h = on_screen([
            mul(self.cos_azimuth, 0x7FFF),
            mul(self.sin_azimuth, 0x7FFF),
            0,
        ]);
        let v = on_screen([
            mul(self.cos_zenith, self.sin_azimuth.wrapping_neg()),
            mul(self.cos_zenith, self.cos_azimuth),
            mul(self.sin_zenith.wrapping_neg(), 0x7FFF),
        ]);
        let (c, e) = normalize(size, inverse_exponent);
        [h, v, denormalize(c, e + size_exponent - 7)]
    }
}

/// Turn a point of the plane clockwise.
fn rotate(angle: i16, x: i16, y: i16) -> [i16; 2] {
    let (s, c) = (sin(angle), cos(angle));
    [
        mul(y, s).wrapping_add(mul(x, c)),
        mul(y, c).wrapping_sub(mul(x, s)),
    ]
}

/// Polar ($1C): turn a point around the Z, Y and X axes.
fn rotate_3d(p: &[i16]) -> [i16; 3] {
    let [x, y] = rotate(p[0], p[3], p[4]);
    let [z, x] = rotate(p[1], p[5], x);
    let [y, z] = rotate(p[2], y, z);
    [x, y, z]
}

/// Attitude ($01, $11, $21): matrix for a size and three angles
fn attitude(p: &[i16]) -> [[i16; 3]; 3] {
    let size = p[0] >> 1;
    let (sz, cz) = (sin(p[1]), cos(p[1]));
    let (sy, cy) = (sin(p[2]), cos(p[2]));
    let (sx, cx) = (sin(p[3]), cos(p[3]));
    let (size_sz, size_cz) = (mul(size, sz), mul(size, cz));
    [
        [
            mul(size_cz, cy),
            mul(size_sz, cy).wrapping_neg(),
            mul(size, sy),
        ],
        [
            mul(size_sz, cx).wrapping_add(mul(mul(size_cz, sx), sy)),
            mul(size_cz, cx).wrapping_sub(mul(mul(size_sz, sx), sy)),
            mul(mul(size, sx), cy).wrapping_neg(),
        ],
        [
            mul(size_sz, sx).wrapping_sub(mul(mul(size_cz, cx), sy)),
            mul(size_cz, sx).wrapping_add(mul(mul(size_sz, cx), sy)),
            mul(mul(size, cx), cy),
        ],
    ]
}

fn dot(a: [i16; 3], b: &[i16]) -> i16 {
    (0..3).fold(0, |sum: i16, i| sum.wrapping_add(mul(a[i], b[i])))
}

/// Gyrate ($14): the angles after turning around the object's own axes
fn gyrate(p: &[i16]) -> [i16; 3] {
    let &[az, ax, ay, u, f, l] = p else {
        return [0; 3];
    };
    let (sy, cy) = (sin(ay), cos(ay));
    let (u_sin, u_cos) = (u as i32 * sy as i32, u as i32 * cy as i32);
    let (f_sin, f_cos) = (f as i32 * sy as i32, f as i32 * cy as i32);
    let (sec, sec_exponent) = inverse(cos(ax), 0);

    let (c, e) = normalize_double(u_cos.wrapping_sub(f_sin));
    let (c, e) = normalize(mul(c, sec), sec_exponent - e);
    let z = az.wrapping_add(denormalize(c, e));

    let x = ax
        .wrapping_add((u_sin >> 15) as i16)
        .wrapping_add((f_cos >> 15) as i16);

    let (c, e) = normalize_double(u_cos.wrapping_add(f_sin));
    let (sx, e) = normalize(sin(ax), sec_exponent - e);
    let (c, e) = normalize(mul(c, mul(sec, sx)).wrapping_neg(), e);
    let y = ay.wrapping_add(denormalize(c, e)).wrapping_add(l);
    [z, x, y]
}

fn sum_of_squares(p: &[i16]) -> i32 {
    p.iter()
        .fold(0, |sum: i32, &v| sum.wrapping_add(v as i32 * v as i32))
}

/// Distance ($28): the length of a vector
fn length(p: &[i16]) -> i16 {
    let squares = sum_of_squares(p);
    if squares == 0 {
        return 0;
    }
    let (mut c, e) = normalize_double(squares);
    if e & 1 != 0 {
        c >>= 1;
    }
    let table = &tables().sqrt;
    // Three large values give more than 31 bits
    let i = (c >> 9).max(0) as usize;
    let (low, high) = (table[i] as i32, table[i + 1] as i32);
    let root = (((high - low) * (c & 0x1FF) as i32) >> 9) + low;
    (root >> (e >> 1)) as i16
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Command,
    Parameters,
    Results,
    /// Some commands never end
    Stopped,
}

/// DSP-1 math coprocessor
#[derive(Clone, Serialize, Deserialize)]
pub struct Dsp1 {
    phase: Phase,
    command: u8,
    status: u8,
    data: u16,
    parameters: Vec<i16>,
    results: Vec<i16>,
    /// Results that the SNES has had
    position: usize,
    camera: Camera,
    /// Attitude A, B and C
    attitudes: [[[i16; 3]; 3]; 3],
}

impl Default for Dsp1 {
    fn default() -> Self {
        Self {
            phase: Phase::Command,
            command: 0,
            status: SR_READY | SR_BYTE_MODE,
            data: DR_DONE,
            parameters: Vec::new(),
            results: Vec::new(),
            position: 0,
            camera: Camera::default(),
            attitudes: Default::default(),
        }
    }
}

impl Dsp1 {
    /// Create a new DSP-1 instance
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of parameter words. The chip does not look at all bits of the
    /// command, so that most have more than one number.
    fn parameter_count(command: u8) -> usize {
        match command & 0x0F {
            0x04 | 0x0C if command & 0x10 != 0 => 6,
            0x00 | 0x04 | 0x0E => 2,
            0x01 | 0x05 => 4,
            0x02 => 7,
            0x08 if command & 0x10 != 0 => 4,
            0x07 | 0x0A | 0x0F => 1,
            _ => 3,
        }
    }

    fn execute(&mut self) {
        let p = &self.parameters;
        let set = match self.command >> 4 {
            set @ (1 | 2) => set as usize,
            _ => 0,
        };
        let matrix = self.attitudes[set];
        let bit = |n: u8| self.command & n != 0;
        self.results = match self.command & 0x0F {
            0x00 if bit(0x10) => {
                let (c, e) = inverse(p[0], p[1] as i32);
                vec![c, e as i16]
            }
            0x00 => vec![mul(p[0], p[1]).wrapping_add(bit(0x20) as i16)],
            0x01 | 0x05 => {
                self.attitudes[set] = attitude(p);
                vec![]
            }
            0x02 => self.camera.set(p).to_vec(),
            // From the object's coordinates to the world's
            0x03 => (0..3)
                .map(|i| dot([matrix[0][i], matrix[1][i], matrix[2][i]], p))
                .collect(),
            0x04 if bit(0x10) => gyrate(p).to_vec(),
            0x04 => vec![mul(sin(p[0]), p[1]), mul(cos(p[0]), p[1])],
            0x06 => self.camera.project(p).to_vec(),
            0x08 if bit(0x10) => {
                let radius = p[3] as i32 * p[3] as i32;
                let difference = sum_of_squares(&p[..3]).wrapping_sub(radius) >> 15;
                vec![(difference as i16).wrapping_add(bit(0x20) as i16)]
            }
            0x08 if bit(0x20) => vec![length(p)],
            0x08 => {
                let double = sum_of_squares(p) << 1;
                vec![double as i16, (double >> 16) as i16]
            }
            // From the world's coordinates to the object's
            0x09 | 0x0D => matrix.iter().map(|&row| dot(row, p)).collect(),
            0x0A => self.camera.raster(p[0]).to_vec(),
            0x0B => {
                let sum = (0..3).fold(0, |sum: i32, i| {
                    sum.wrapping_add(matrix[0][i] as i32 * p[i] as i32)
                });
                vec![(sum >> 15) as i16]
            }
            0x0C if bit(0x10) => rotate_3d(p).to_vec(),
            0x0C => rotate(p[0], p[1], p[2]).to_vec(),
            0x0E => self.camera.target(p[0], p[1]).to_vec(),
            // Tests: the version, the data ROM (not here), and the RAM (good)
            _ if bit(0x20) => vec![0x0100],
            _ if bit(0x10) => vec![0; 1024],
            _ => vec![0],
        };
    }

    /// A command, or one step of it, is done.
    fn start_results(&mut self) {
        self.execute();
        self.position = 0;
        if let Some(&first) = self.results.first() {
            self.data = first as u16;
            self.phase = Phase::Results;
        } else {
            self.finish();
        }
    }

    fn finish(&mut self) {
        self.data = DR_DONE;
        self.phase = Phase::Command;
        self.status |= SR_BYTE_MODE;
    }

    /// The SNES has read or written DR. For the chip both are the same.
    fn accessed(&mut self) {
        if self.phase == Phase::Command {
            let command = self.data as u8;
            if command & 0xC0 != 0 {
                return; // Not a command, e.g. what DR has after one
            }
            self.command = command;
            self.parameters.clear();
            if matches!(command, 0x1A | 0x2A | 0x3A) {
                log(LogCategory::Bus, LogLevel::Warn, || {
                    format!("DSP-1: command ${command:02X} stops the chip")
                });
                self.phase = Phase::Stopped;
                self.status &= !SR_READY;
                return;
            }
            self.phase = Phase::Parameters;
            self.status &= !SR_BYTE_MODE;
            return;
        }

        self.status ^= SR_HIGH_BYTE;
        if self.status & SR_HIGH_BYTE != 0 {
            return;
        }
        if self.phase == Phase::Parameters {
            self.parameters.push(self.data as i16);
            if self.parameters.len() >= Self::parameter_count(self.command) {
                self.start_results();
            }
            return;
        }
        self.position += 1;
        if let Some(&next) = self.results.get(self.position) {
            self.data = next as u16;
        } else if self.command == RASTER && self.data != RASTER_END {
            self.parameters[0] = self.parameters[0].wrapping_add(1);
            self.start_results();
        } else {
            self.finish();
        }
    }

    fn read_data(&mut self) -> u8 {
        if self.phase == Phase::Stopped {
            return 0xFF;
        }
        let value = if self.status & SR_HIGH_BYTE != 0 {
            self.data >> 8
        } else {
            self.data
        };
        self.accessed();
        value as u8
    }

    fn write_data(&mut self, value: u8) {
        if self.phase == Phase::Stopped {
            return;
        }
        let value = value as u16;
        self.data = if self.status & SR_HIGH_BYTE != 0 {
            (self.data & 0x00FF) | value << 8
        } else {
            (self.data & 0xFF00) | value
        };
        self.accessed();
    }

    /// Whether an address is DR, on any of the boards. The rest is SR.
    fn is_data(addr: u32) -> bool {
        if addr & 0x8000 != 0 {
            addr & 0x4000 == 0
        } else {
            addr & 0x1000 == 0
        }
    }
}

impl EnhancementChip for Dsp1 {
    fn read(&mut self, addr: u32) -> u8 {
        if Self::is_data(addr) {
            self.read_data()
        } else {
            self.status
        }
    }

    fn write(&mut self, addr: u32, value: u8) {
        if Self::is_data(addr) {
            self.write_data(value);
        }
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn chip_type(&self) -> ChipType {
        ChipType::Dsp1
    }

    fn save_state(&self) -> Result<Value, serde_json::Error> {
        serde_json::to_value(self)
    }

    fn load_state(&mut self, state: &Value) -> Result<(), String> {
        let loaded = Self::deserialize(state).map_err(|e| format!("Invalid DSP-1 state: {e}"))?;
        let is_valid = match loaded.phase {
            Phase::Parameters => loaded.parameters.len() < Self::parameter_count(loaded.command),
            Phase::Results => {
                loaded.position < loaded.results.len()
                    && loaded.parameters.len() == Self::parameter_count(loaded.command)
            }
            _ => true,
        };
        if !is_valid {
            return Err("Invalid DSP-1 state: wrong number of words".to_string());
        }
        *self = loaded;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DR: u32 = 0x00_6000;
    const SR: u32 = 0x00_7000;

    fn write_word(dsp: &mut Dsp1, value: i16) {
        for byte in value.to_le_bytes() {
            dsp.write(DR, byte);
        }
    }

    fn read_word(dsp: &mut Dsp1) -> i16 {
        i16::from_le_bytes([dsp.read(DR), dsp.read(DR)])
    }

    fn run<const N: usize>(dsp: &mut Dsp1, command: u8, parameters: &[i16]) -> [i16; N] {
        assert_eq!(dsp.read(SR), 0x84, "ready for a command");
        dsp.write(DR, command);
        assert_eq!(dsp.read(SR), 0x80, "ready for words");
        for &p in parameters {
            write_word(dsp, p);
        }
        std::array::from_fn(|_| read_word(dsp))
    }

    #[track_caller]
    fn assert_near<const N: usize>(got: [i16; N], want: [i16; N], tolerance: i32) {
        for (g, w) in got.iter().zip(want) {
            assert!(
                (*g as i32 - w as i32).abs() <= tolerance,
                "{got:?} is not near {want:?}"
            );
        }
    }

    #[test]
    fn multiplies_fractions() {
        let mut dsp = Dsp1::new();
        assert_eq!(run(&mut dsp, 0x00, &[0x4000, 0x4000]), [0x2000]);
        assert_eq!(run(&mut dsp, 0x00, &[-0x4000, 0x2000]), [-0x1000]);
        assert_eq!(run(&mut dsp, 0x20, &[0x4000, 0x4000]), [0x2001]);
        assert_eq!(dsp.read(SR), 0x84);
        assert_eq!(dsp.read(DR), 0x80, "done");
    }

    #[test]
    fn inverts_all_sizes() {
        for value in [1i16, 3, 100, 0x4000, 0x4001, 0x5A82, 0x7FFF] {
            for value in [value, -value] {
                let [c, e] = run(&mut Dsp1::new(), 0x10, &[value, 0]);
                let got = c as f64 / 32768.0 * f64::from(e).exp2();
                let want = 32768.0 / value as f64;
                assert!((got / want - 1.0).abs() < 0.0005, "{value}: {got} {want}");
            }
        }
        assert_eq!(run(&mut Dsp1::new(), 0x10, &[0, 0]), [0x7FFF, 0x2F]);
    }

    #[test]
    fn sine_and_cosine_of_all_angles() {
        for angle in (i16::MIN..=i16::MAX).step_by(37) {
            let radians = angle as f64 * PI / 32768.0;
            let want = [radians.sin(), radians.cos()].map(|v| (v * 32767.0) as i16);
            assert_near([sin(angle), cos(angle)], want, 12);
        }
        let mut dsp = Dsp1::new();
        assert_near(run(&mut dsp, 0x04, &[0x4000, 1000]), [1000, 0], 1);
        assert_near(run(&mut dsp, 0x04, &[0x2000, 1000]), [707, 707], 1);
    }

    #[test]
    fn rotates() {
        let mut dsp = Dsp1::new();
        assert_near(run(&mut dsp, 0x0C, &[0, 100, 0]), [100, 0], 1);
        assert_near(run(&mut dsp, 0x0C, &[0x4000, 100, 0]), [0, -100], 1);
        // A quarter around each axis
        for (angles, want) in [
            ([0x4000, 0, 0], [200, -100, 300]),
            ([0, 0x4000, 0], [-300, 200, 100]),
            ([0, 0, 0x4000], [100, 300, -200]),
        ] {
            let p = [angles[0], angles[1], angles[2], 100, 200, 300];
            assert_near(run(&mut dsp, 0x1C, &p), want, 4);
        }
    }

    #[test]
    fn measures_vectors() {
        let mut dsp = Dsp1::new();
        assert_eq!(run(&mut dsp, 0x08, &[100, 200, 300]), [0x45C0, 4]); // 2 * 140000
        assert_near(run(&mut dsp, 0x28, &[300, 400, 1200]), [1300], 3);
        assert_near(run(&mut dsp, 0x28, &[3, 4, 0]), [5], 1);
        assert_eq!(run(&mut dsp, 0x28, &[0, 0, 0]), [0]);
        assert_eq!(run(&mut dsp, 0x18, &[1000, 0, 0, 900]), [5]);
        assert_eq!(run(&mut dsp, 0x18, &[1000, 0, 0, 1100]), [-7]);
        // Too large for the chip, but no panic
        run::<1>(&mut dsp, 0x28, &[i16::MIN; 3]);
        run::<2>(&mut dsp, 0x08, &[i16::MIN; 3]);
    }

    #[test]
    fn matrices_turn_back_and_forth() {
        for set in [0x00, 0x10, 0x20] {
            let mut dsp = Dsp1::new();
            run::<0>(&mut dsp, 0x01 | set, &[0x7FFF, 0x1234, -0x2345, 0x3456]);
            let point = [8000, -4000, 2000];
            let object: [i16; 3] = run(&mut dsp, 0x0D | set, &point);
            assert_near(run(&mut dsp, 0x0B | set, &point), [object[0]], 2);
            // Each way halves the size
            assert_near(run(&mut dsp, 0x03 | set, &object), point.map(|v| v / 4), 6);
        }
    }

    #[test]
    fn gyrates() {
        let mut dsp = Dsp1::new();
        // Level: the angles only add up
        assert_near(
            run(&mut dsp, 0x14, &[100, 0, 0, 10, 20, 30]),
            [110, 20, 30],
            2,
        );
        // Nose up 1/8 turn: 1 / cos and tan are seen
        assert_near(
            run(&mut dsp, 0x14, &[0, 0x2000, 0, 1000, 0, 0]),
            [1414, 0x2000, -1000],
            3,
        );
    }

    /// Eye 256 from the screen and 100 from a point 32 over the ground,
    /// looking 11/64 turn off straight down, turned by `azimuth`
    fn camera(azimuth: i16) -> (Dsp1, [i16; 4]) {
        let mut dsp = Dsp1::new();
        let p = [1000, 2000, 32, 100, 256, azimuth, 0x2C00];
        let results = run(&mut dsp, 0x02, &p);
        (dsp, results)
    }

    #[test]
    fn camera_has_a_horizon() {
        let (_, [middle, horizon, x, y]) = camera(0);
        assert_eq!((middle, x), (0, 1000));
        // -256 / tan(zenith)
        assert!((-140..-133).contains(&horizon), "{horizon}");
        // The eye is at 2088, and 79 high: 2088 - 79 * tan(zenith)
        assert_near([y], [1940], 3);
    }

    #[test]
    fn raster_goes_on_until_stopped() {
        let (mut dsp, [_, horizon, ..]) = camera(0);
        let first = horizon + 20;
        dsp.write(DR, 0x0A);
        write_word(&mut dsp, first);
        let lines: Vec<[i16; 4]> = (0..100)
            .map(|_| std::array::from_fn(|_| read_word(&mut dsp)))
            .collect();
        for _ in 0..4 {
            write_word(&mut dsp, i16::MIN);
        }
        assert_eq!(dsp.read(SR), 0x84, "waits for the next command");

        // Closer to the eye, the ground is larger: smaller steps in the map
        for pair in lines.windows(2) {
            assert!(pair[0][0] >= pair[1][0], "{pair:?}");
            assert!(pair[1][0] > 0 && pair[1][1] == 0 && pair[1][2] == 0);
            assert!(pair[1][3] > 0);
        }
        assert!(lines[0][0] > 2 * lines[99][0]);
        // Each line is the same when asked for alone
        let alone: [i16; 4] = run(&mut dsp, 0x0A, &[first + 50]);
        assert_eq!(alone, lines[50]);
    }

    #[test]
    fn projects_what_target_finds() {
        for (azimuth, points) in [(0, [(0, 0), (40, 30), (-60, -40)]), (0x1800, [(0, 0); 3])] {
            let (mut dsp, _) = camera(azimuth);
            for (h, v) in points {
                let [x, y]: [i16; 2] = run(&mut dsp, 0x0E, &[h, v]);
                let [h2, v2, size]: [i16; 3] = run(&mut dsp, 0x06, &[x, y, 0]);
                assert_near([h2, v2], [h, v], 4);
                assert!(size > 0);
            }
        }
    }

    #[test]
    fn boards_have_the_registers_in_two_places() {
        for (data, status) in [(0x20_8000, 0x20_C000), (0x00_6FFF, 0x00_7FFF)] {
            let mut dsp = Dsp1::new();
            dsp.write(status, 0x00); // Read only
            assert_eq!(dsp.read(status), 0x84);
            dsp.write(data, 0x00);
            dsp.write(data, 0x12);
            assert_eq!(dsp.read(status), 0x90, "in the middle of a word");
        }
    }

    #[test]
    fn all_commands_take_any_values() {
        for command in 0..0x40 {
            for value in [0, 1, -1, i16::MIN, i16::MAX, 0x4000, 0x1234] {
                let mut dsp = Dsp1::new();
                run::<0>(&mut dsp, 0x02, &[value; 7]);
                dsp.reset();
                for camera in [value, !value, 0x3000] {
                    dsp.write(DR, 0x02);
                    (0..7).for_each(|_| write_word(&mut dsp, camera));
                    (0..4).for_each(|_| _ = read_word(&mut dsp));
                    dsp.write(DR, command);
                    (0..Dsp1::parameter_count(command)).for_each(|_| write_word(&mut dsp, value));
                    (0..4).for_each(|_| _ = read_word(&mut dsp));
                    dsp = Dsp1::new();
                }
            }
        }
    }

    #[test]
    fn saves_in_the_middle_of_a_command() {
        let (mut dsp, _) = camera(0x1000);
        dsp.write(DR, 0x0A);
        write_word(&mut dsp, 10);
        dsp.read(DR);
        let mut loaded = Dsp1::new();
        loaded.load_state(&dsp.save_state().unwrap()).unwrap();
        for _ in 0..20 {
            assert_eq!(loaded.read(DR), dsp.read(DR));
        }

        let mut state = dsp.save_state().unwrap();
        state["position"] = 99.into();
        assert!(loaded.load_state(&state).is_err());
        assert!(loaded.load_state(&Value::Null).is_err());
    }
}

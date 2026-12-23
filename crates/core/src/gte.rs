//! Geometry Transformation Engine, the coprocessor 2 of the PlayStation's CPU
//!
//! Fixed-point matrix and vector unit for perspective, lighting and depth cueing.
//! All commands, the special behaviour of the registers, the flags and the limits
//! are as on the chip, including the inexact division and the faults of `MVMVA`.
//!
//! The CPU core calls [`Gte::execute`] and the register functions, and waits for the
//! number of cycles that `execute` returns.

use serde::{Deserialize, Serialize};

type Vector = [i16; 3];
type Matrix = [Vector; 3];

/// Numbers of the matrices and of the vectors that are added to their products
const ROTATION: usize = 0;
const LIGHT: usize = 1;
const COLOR: usize = 2;
const BACKGROUND: usize = 1;
const FAR_COLOR: usize = 2;

/// Bits of the flag register. Those of three channels count down from the first.
const MAC_POSITIVE: u32 = 30;
const MAC_NEGATIVE: u32 = 27;
const IR_LIMITED: u32 = 24;
const COLOR_LIMITED: u32 = 21;
const Z_LIMITED: u32 = 1 << 18;
const DIVISION_OVERFLOW: u32 = 1 << 17;
const MAC0_POSITIVE: u32 = 1 << 16;
const MAC0_NEGATIVE: u32 = 1 << 15;
const SCREEN_LIMITED: u32 = 14;
const IR0_LIMITED: u32 = 1 << 12;
/// Flags that set the error bit
const ERROR_FLAGS: u32 = 0x7F87_E000;
const ERROR: u32 = 1 << 31;

/// First guesses for the reciprocal
const RECIPROCALS: [u8; 0x101] = {
    let mut table = [0; 0x101];
    let mut n = 0;
    while n < table.len() {
        let value = (0x4_0000 / (n as i32 + 0x100) + 1) / 2 - 0x101;
        table[n] = if value > 0 { value as u8 } else { 0 };
        n += 1;
    }
    table
};

/// Registers and arithmetic of the GTE
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Gte {
    vectors: [Vector; 3],
    /// Color of the vertex, and the drawing command in the last byte
    rgbc: [u8; 4],
    otz: u16,
    /// The factor IR0 and the vector IR1 to IR3
    ir: [i16; 4],
    screen: [[i16; 2]; 3],
    depths: [u16; 4],
    colors: [[u8; 4]; 3],
    reserved: u32,
    mac: [i32; 4],
    leading_source: u32,

    matrices: [Matrix; 3],
    translations: [[i32; 3]; 3],
    screen_offset: [i32; 2],
    projection_distance: u16,
    depth_factor: i16,
    depth_offset: i32,
    /// Factors for the average of three and of four depths
    average_factors: [i16; 2],
    flags: u32,
}

fn pair(low: i16, high: i16) -> u32 {
    u32::from(low as u16) | u32::from(high as u16) << 16
}

fn split(value: u32) -> [i16; 2] {
    [value as i16, (value >> 16) as i16]
}

/// Shift and lower limit that the bits of a command select
#[derive(Clone, Copy)]
struct Mode {
    shift: u32,
    is_positive: bool,
}

impl Mode {
    fn new(command: u32) -> Self {
        Self {
            shift: (command >> 19 & 1) * 12,
            is_positive: command >> 10 & 1 != 0,
        }
    }
}

impl Gte {
    pub fn new() -> Self {
        Self::default()
    }

    // --- Registers ---

    /// Read a data register (`MFC2`, `SWC2`).
    pub fn read_data(&self, register: usize) -> u32 {
        match register {
            0 | 2 | 4 => {
                let vector = self.vectors[register / 2];
                pair(vector[0], vector[1])
            }
            1 | 3 | 5 => self.vectors[register / 2][2] as u32,
            6 => u32::from_le_bytes(self.rgbc),
            7 => self.otz.into(),
            8..=11 => self.ir[register - 8] as u32,
            12..=14 => {
                let [x, y] = self.screen[register - 12];
                pair(x, y)
            }
            15 => self.read_data(14),
            16..=19 => self.depths[register - 16].into(),
            20..=22 => u32::from_le_bytes(self.colors[register - 20]),
            23 => self.reserved,
            24..=27 => self.mac[register - 24] as u32,
            28 | 29 => (0..3).fold(0, |color, n| {
                let channel = (self.ir[n + 1] >> 7).clamp(0, 0x1F) as u32;
                color | channel << (5 * n)
            }),
            30 => self.leading_source,
            _ => {
                let source = self.leading_source;
                if source >> 31 == 0 {
                    source.leading_zeros()
                } else {
                    source.leading_ones()
                }
            }
        }
    }

    /// Write a data register (`MTC2`, `LWC2`).
    pub fn write_data(&mut self, register: usize, value: u32) {
        match register {
            0 | 2 | 4 => self.vectors[register / 2][..2].copy_from_slice(&split(value)),
            1 | 3 | 5 => self.vectors[register / 2][2] = value as i16,
            6 => self.rgbc = value.to_le_bytes(),
            7 => self.otz = value as u16,
            8..=11 => self.ir[register - 8] = value as i16,
            12..=14 => self.screen[register - 12] = split(value),
            15 => self.push_screen(split(value)),
            16..=19 => self.depths[register - 16] = value as u16,
            20..=22 => self.colors[register - 20] = value.to_le_bytes(),
            23 => self.reserved = value,
            24..=27 => self.mac[register - 24] = value as i32,
            28 => {
                for n in 0..3 {
                    self.ir[n + 1] = ((value >> (5 * n) & 0x1F) << 7) as i16;
                }
            }
            30 => self.leading_source = value,
            _ => {}
        }
    }

    /// Read a control register (`CFC2`).
    pub fn read_control(&self, register: usize) -> u32 {
        match register {
            0..=23 => {
                let set = register / 8;
                match register % 8 {
                    // The nine elements in rows, two in each register
                    4 => self.matrices[set][2][2] as u32,
                    place @ 0..=3 => {
                        let element = |n: usize| self.matrices[set][n / 3][n % 3];
                        pair(element(place * 2), element(place * 2 + 1))
                    }
                    place => self.translations[set][place - 5] as u32,
                }
            }
            24 | 25 => self.screen_offset[register - 24] as u32,
            // This one has no sign, but it is read as if it had.
            26 => self.projection_distance as i16 as u32,
            27 => self.depth_factor as u32,
            28 => self.depth_offset as u32,
            29 | 30 => self.average_factors[register - 29] as u32,
            _ => self.flags,
        }
    }

    /// Write a control register (`CTC2`).
    pub fn write_control(&mut self, register: usize, value: u32) {
        match register {
            0..=23 => {
                let set = register / 8;
                match register % 8 {
                    4 => self.matrices[set][2][2] = value as i16,
                    place @ 0..=3 => {
                        for (n, element) in (place * 2..).zip(split(value)) {
                            self.matrices[set][n / 3][n % 3] = element;
                        }
                    }
                    place => self.translations[set][place - 5] = value as i32,
                }
            }
            24 | 25 => self.screen_offset[register - 24] = value as i32,
            26 => self.projection_distance = value as u16,
            27 => self.depth_factor = value as i16,
            28 => self.depth_offset = value as i32,
            29 | 30 => self.average_factors[register - 29] = value as i16,
            _ => {
                self.flags = value & 0x7FFF_F000;
                self.update_error();
            }
        }
    }

    fn update_error(&mut self) {
        if self.flags & ERROR_FLAGS != 0 {
            self.flags |= ERROR;
        }
    }

    // --- Results with their limits and flags ---

    /// One step of a sum with 44 bits
    fn accumulate(&mut self, channel: usize, sum: i64, value: i64) -> i64 {
        let sum = sum + value;
        if sum >= 1 << 43 {
            self.flags |= 1 << (MAC_POSITIVE - channel as u32);
        } else if sum < -(1 << 43) {
            self.flags |= 1 << (MAC_NEGATIVE - channel as u32);
        }
        sum << 20 >> 20
    }

    fn limit_ir(&mut self, channel: usize, value: i32, is_positive: bool) -> i16 {
        let lowest = if is_positive { 0 } else { -0x8000 };
        let limited = value.clamp(lowest, 0x7FFF);
        if limited != value {
            self.flags |= 1 << (IR_LIMITED - channel as u32);
        }
        limited as i16
    }

    fn set_result(&mut self, channel: usize, sum: i64, mode: Mode) {
        let value = (sum >> mode.shift) as i32;
        self.mac[channel + 1] = value;
        self.ir[channel + 1] = self.limit_ir(channel, value, mode.is_positive);
    }

    fn set_mac0(&mut self, value: i64) {
        if value > i64::from(i32::MAX) {
            self.flags |= MAC0_POSITIVE;
        } else if value < i64::from(i32::MIN) {
            self.flags |= MAC0_NEGATIVE;
        }
        self.mac[0] = value as i32;
    }

    fn limit_depth(&mut self, value: i64) -> u16 {
        let limited = value.clamp(0, 0xFFFF);
        if limited != value {
            self.flags |= Z_LIMITED;
        }
        limited as u16
    }

    fn push_screen(&mut self, place: [i16; 2]) {
        self.screen = [self.screen[1], self.screen[2], place];
    }

    fn push_color(&mut self) {
        let mut color = self.rgbc;
        for channel in 0..3 {
            let value = self.mac[channel + 1] >> 4;
            let limited = value.clamp(0, 0xFF);
            if limited != value {
                self.flags |= 1 << (COLOR_LIMITED - channel as u32);
            }
            color[channel] = limited as u8;
        }
        self.colors = [self.colors[1], self.colors[2], color];
    }

    // --- Parts of the commands ---

    fn ir_vector(&self) -> Vector {
        [self.ir[1], self.ir[2], self.ir[3]]
    }

    fn multiply(&mut self, matrix: &Matrix, vector: Vector, translation: [i32; 3], mode: Mode) {
        for (channel, row) in matrix.iter().enumerate() {
            let mut sum = i64::from(translation[channel]) << 12;
            for (&a, &b) in row.iter().zip(&vector) {
                sum = self.accumulate(channel, sum, i64::from(a) * i64::from(b));
            }
            self.set_result(channel, sum, mode);
        }
    }

    /// Projection distance divided by the depth, with 16 bits of fraction
    fn divide(&mut self) -> i64 {
        let distance = u32::from(self.projection_distance);
        let depth = self.depths[3];
        if distance >= u32::from(depth) * 2 {
            self.flags |= DIVISION_OVERFLOW;
            return 0x1_FFFF;
        }
        let shift = depth.leading_zeros();
        let distance = u64::from(distance << shift);
        let depth = i64::from(depth << shift);
        let guess = i64::from(RECIPROCALS[(depth - 0x7FC0) as usize >> 7]) + 0x101;
        let correction = (0x200_0080 - depth * guess) >> 8;
        let reciprocal = (0x80 + correction * guess) >> 8;
        ((distance * reciprocal as u64 + 0x8000) >> 16).min(0x1_FFFF) as i64
    }

    fn project(&mut self, vertex: usize, mode: Mode, is_last: bool) {
        let vector = self.vectors[vertex];
        let mut depth = 0;
        for channel in 0..3 {
            let mut sum = i64::from(self.translations[ROTATION][channel]) << 12;
            for (a, b) in self.matrices[ROTATION][channel].into_iter().zip(vector) {
                sum = self.accumulate(channel, sum, i64::from(a) * i64::from(b));
            }
            if channel < 2 {
                self.set_result(channel, sum, mode);
            } else {
                // The flag looks at another value than the one that is limited.
                depth = sum >> 12;
                self.limit_ir(channel, depth as i32, false);
                let value = (sum >> mode.shift) as i32;
                self.mac[3] = value;
                let lowest = if mode.is_positive { 0 } else { -0x8000 };
                self.ir[3] = value.clamp(lowest, 0x7FFF) as i16;
            }
        }
        let depth = self.limit_depth(depth);
        self.depths = [self.depths[1], self.depths[2], self.depths[3], depth];

        let factor = self.divide();
        let mut place = [0; 2];
        for (axis, coordinate) in place.iter_mut().enumerate() {
            let value = factor * i64::from(self.ir[axis + 1]) + i64::from(self.screen_offset[axis]);
            self.set_mac0(value);
            let value = value >> 16;
            let limited = value.clamp(-0x400, 0x3FF);
            if limited != value {
                self.flags |= 1 << (SCREEN_LIMITED - axis as u32);
            }
            *coordinate = limited as i16;
        }
        self.push_screen(place);

        if is_last {
            let value = factor * i64::from(self.depth_factor) + i64::from(self.depth_offset);
            self.set_mac0(value);
            let value = value >> 12;
            let limited = value.clamp(0, 0x1000);
            if limited != value {
                self.flags |= IR0_LIMITED;
            }
            self.ir[0] = limited as i16;
        }
    }

    /// Light on a normal vector
    fn light(&mut self, vertex: usize, mode: Mode) {
        let matrix = self.matrices[LIGHT];
        self.multiply(&matrix, self.vectors[vertex], [0; 3], mode);
        self.light_color(mode);
    }

    fn light_color(&mut self, mode: Mode) {
        let matrix = self.matrices[COLOR];
        let background = self.translations[BACKGROUND];
        self.multiply(&matrix, self.ir_vector(), background, mode);
    }

    /// The colour of the vertex times the light
    fn lit_color(&self) -> [i64; 3] {
        std::array::from_fn(|n| (i64::from(self.rgbc[n]) * i64::from(self.ir[n + 1])) << 4)
    }

    /// Mix with the far colour, as much as IR0 says.
    fn fade(&mut self, color: [i64; 3], mode: Mode) {
        for (channel, color) in color.into_iter().enumerate() {
            let far = i64::from(self.translations[FAR_COLOR][channel]) << 12;
            let distance = self.accumulate(channel, far, -color);
            let distance = self.limit_ir(channel, (distance >> mode.shift) as i32, false);
            let part = i64::from(self.ir[0]) * i64::from(distance);
            let sum = self.accumulate(channel, part, color);
            self.set_result(channel, sum, mode);
        }
    }

    fn fade_and_push(&mut self, color: [i64; 3], mode: Mode) {
        self.fade(color, mode);
        self.push_color();
    }

    fn fade_plain_color(&mut self, color: [u8; 4], mode: Mode) {
        self.fade_and_push(std::array::from_fn(|n| i64::from(color[n]) << 16), mode);
    }

    fn push_lit_color(&mut self, mode: Mode) {
        let color = self.lit_color();
        for (channel, value) in color.into_iter().enumerate() {
            self.set_result(channel, value, mode);
        }
        self.push_color();
    }

    fn multiply_any(&mut self, command: u32, mode: Mode) {
        let matrix = match command >> 17 & 3 {
            // There is no fourth matrix. These values are on the wires instead.
            3 => {
                let red = i16::from(self.rgbc[0]) << 4;
                let rotation = &self.matrices[ROTATION];
                [
                    [-red, red, self.ir[0]],
                    [rotation[0][2]; 3],
                    [rotation[1][1]; 3],
                ]
            }
            n => self.matrices[n as usize],
        };
        let vector = match command >> 15 & 3 {
            3 => self.ir_vector(),
            n => self.vectors[n as usize],
        };
        match (command >> 13 & 3) as usize {
            // The far colour and the first product only reach the flags.
            FAR_COLOR => {
                for (channel, row) in matrix.iter().enumerate() {
                    let product = |n: usize| i64::from(row[n]) * i64::from(vector[n]);
                    let far = i64::from(self.translations[FAR_COLOR][channel]) << 12;
                    let lost = self.accumulate(channel, far, product(0));
                    self.limit_ir(channel, (lost >> mode.shift) as i32, false);
                    let sum = self.accumulate(channel, 0, product(1));
                    let sum = self.accumulate(channel, sum, product(2));
                    self.set_result(channel, sum, mode);
                }
            }
            3 => self.multiply(&matrix, vector, [0; 3], mode),
            n => self.multiply(&matrix, vector, self.translations[n], mode),
        }
    }

    fn average_depth(&mut self, count: usize) {
        let sum: i64 = self.depths[4 - count..].iter().map(|&z| i64::from(z)).sum();
        let value = i64::from(self.average_factors[count - 3]) * sum;
        self.set_mac0(value);
        self.otz = self.limit_depth(value >> 12);
    }

    // --- Commands ---

    /// Run the command in the low 25 bits of an instruction. Returns the number of
    /// cycles until the result is there.
    pub fn execute(&mut self, command: u32) -> u32 {
        self.flags = 0;
        let mode = Mode::new(command);
        let cycles = match command & 0x3F {
            // RTPS, RTPT: perspective for one or three vertices
            0x01 => {
                self.project(0, mode, true);
                15
            }
            0x30 => {
                for vertex in 0..3 {
                    self.project(vertex, mode, vertex == 2);
                }
                23
            }
            // NCLIP: which side of the triangle is seen
            0x06 => {
                let [[x0, y0], [x1, y1], [x2, y2]] = self.screen.map(|p| p.map(i64::from));
                self.set_mac0(x0 * (y1 - y2) + x1 * (y2 - y0) + x2 * (y0 - y1));
                8
            }
            // OP: outer product
            0x0C => {
                let d: [i64; 3] = std::array::from_fn(|n| self.matrices[ROTATION][n][n].into());
                let ir = self.ir_vector().map(i64::from);
                for channel in 0..3 {
                    let (next, last) = ((channel + 1) % 3, (channel + 2) % 3);
                    self.set_result(channel, d[next] * ir[last] - d[last] * ir[next], mode);
                }
                6
            }
            // DPCS, DPCT: depth cueing for one or three colours
            0x10 => {
                self.fade_plain_color(self.rgbc, mode);
                8
            }
            0x2A => {
                for _ in 0..3 {
                    self.fade_plain_color(self.colors[0], mode);
                }
                17
            }
            // INTPL: the same with a vector
            0x11 => {
                self.fade_and_push(self.ir_vector().map(|v| i64::from(v) << 12), mode);
                8
            }
            // MVMVA: any product of a matrix and a vector
            0x12 => {
                self.multiply_any(command, mode);
                8
            }
            // NCDS, NCDT: light, colour and depth cueing
            0x13 => {
                self.light(0, mode);
                self.fade_and_push(self.lit_color(), mode);
                19
            }
            0x16 => {
                for vertex in 0..3 {
                    self.light(vertex, mode);
                    self.fade_and_push(self.lit_color(), mode);
                }
                44
            }
            // CDP
            0x14 => {
                self.light_color(mode);
                self.fade_and_push(self.lit_color(), mode);
                13
            }
            // NCCS, NCCT: light and colour
            0x1B => {
                self.light(0, mode);
                self.push_lit_color(mode);
                17
            }
            0x3F => {
                for vertex in 0..3 {
                    self.light(vertex, mode);
                    self.push_lit_color(mode);
                }
                39
            }
            // CC
            0x1C => {
                self.light_color(mode);
                self.push_lit_color(mode);
                11
            }
            // NCS, NCT: light
            0x1E => {
                self.light(0, mode);
                self.push_color();
                14
            }
            0x20 => {
                for vertex in 0..3 {
                    self.light(vertex, mode);
                    self.push_color();
                }
                30
            }
            // SQR
            0x28 => {
                for channel in 0..3 {
                    let value = i64::from(self.ir[channel + 1]);
                    self.set_result(channel, value * value, mode);
                }
                5
            }
            // DCPL
            0x29 => {
                self.fade_and_push(self.lit_color(), mode);
                8
            }
            // AVSZ3, AVSZ4
            0x2D => {
                self.average_depth(3);
                5
            }
            0x2E => {
                self.average_depth(4);
                6
            }
            // GPF, GPL: scale a vector, and add it to another
            operation @ (0x3D | 0x3E) => {
                for channel in 0..3 {
                    let base = if operation == 0x3E {
                        i64::from(self.mac[channel + 1]) << mode.shift
                    } else {
                        0
                    };
                    let product = i64::from(self.ir[0]) * i64::from(self.ir[channel + 1]);
                    let sum = self.accumulate(channel, base, product);
                    self.set_result(channel, sum, mode);
                }
                self.push_color();
                5
            }
            _ => 1,
        };
        self.update_error();
        cycles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RTPS: u32 = 0x0018_0001;
    const SF: u32 = 1 << 19;

    /// The identity as rotation, a distance of 0x100 and a screen centre at 160, 120
    fn gte() -> Gte {
        let mut gte = Gte::new();
        for (register, value) in [
            (0, 0x1000),
            (2, 0x1000),
            (4, 0x1000),
            (24, 160 << 16),
            (25, 120 << 16),
            (26, 0x100),
        ] {
            gte.write_control(register, value);
        }
        gte
    }

    #[test]
    fn registers_have_their_width_and_sign() {
        let mut gte = Gte::new();
        for (register, expected) in [
            (0, 0xFFFF_8000),
            (1, 0xFFFF_8000),
            (7, 0x8000),
            (9, 0xFFFF_8000),
            (17, 0x8000),
            (24, 0xFFFF_8000),
        ] {
            gte.write_data(register, 0xFFFF_8000);
            assert_eq!(gte.read_data(register), expected, "data {register}");
        }
        for (register, expected) in [
            (1, 0x1234_8000),
            (4, 0xFFFF_8000),
            (5, 0x1234_8000),
            (26, 0xFFFF_8000),
            (30, 0xFFFF_8000),
            (31, 0x9234_8000),
        ] {
            gte.write_control(register, 0x1234_8000);
            assert_eq!(gte.read_control(register), expected, "control {register}");
        }
        gte.write_control(31, 0xFFFF_FFFF);
        assert_eq!(gte.read_control(31), 0xFFFF_F000);
    }

    #[test]
    fn special_registers() {
        let mut gte = Gte::new();
        for n in 1..=4 {
            gte.write_data(15, n);
        }
        assert_eq!([12, 13, 14, 15].map(|r| gte.read_data(r)), [2, 3, 4, 4]);
        for (value, count) in [(0, 32), (1, 31), (0xFFFF_FFFF, 32), (0xF000_0000, 4)] {
            gte.write_data(30, value);
            assert_eq!(gte.read_data(31), count);
        }
        gte.write_data(28, 0x7C1F);
        assert_eq!([9, 10, 11].map(|r| gte.read_data(r)), [0xF80, 0, 0xF80]);
        gte.write_data(10, 0xFFFF_0000 | 0x7FFF);
        gte.write_data(9, 0x8000);
        assert_eq!(gte.read_data(29), 0x7FE0);
    }

    #[test]
    fn perspective() {
        let mut gte = gte();
        gte.write_data(0, pair(100, -50));
        gte.write_data(1, 0x200);
        assert_eq!(gte.execute(RTPS), 15);
        assert_eq!(split(gte.read_data(14)), [160 + 50, 120 - 25]);
        assert_eq!(gte.read_data(19), 0x200);
        assert_eq!(gte.read_control(31), 0);
        // Too near
        gte.write_data(1, 0x80);
        gte.execute(RTPS);
        assert_eq!(gte.read_control(31), ERROR | DIVISION_OVERFLOW);
    }

    #[test]
    fn division_is_not_exact() {
        let mut gte = Gte::new();
        for (distance, depth, expected) in [
            (0x100, 0x200, 0x8000),
            (1, 1, 0x1_0000),
            (0x7FFF, 0xFFFF, 0x7FFF),
            (0xFFFF, 0x8000, 0x1_FFFE),
        ] {
            gte.projection_distance = distance;
            gte.depths[3] = depth;
            assert_eq!(gte.divide(), expected, "{distance:X} / {depth:X}");
        }
        gte.depths[3] = 0;
        assert_eq!(gte.divide(), 0x1_FFFF);
    }

    #[test]
    fn sides_and_depths() {
        let mut gte = Gte::new();
        for (x, y) in [(0, 0), (10, 0), (0, 10)] {
            gte.write_data(15, pair(x, y));
        }
        gte.execute(0x06);
        assert_eq!(gte.read_data(24), 100);
        gte.write_control(29, 0x1000 / 3);
        for register in 17..=19 {
            gte.write_data(register, 300);
        }
        gte.execute(0x2D);
        assert_eq!(gte.read_data(7), 299);
        gte.write_control(29, 0x7FFF);
        gte.write_data(19, 0xFFFF);
        gte.execute(0x2D);
        assert_eq!(gte.read_data(7), 0xFFFF);
        assert_eq!(gte.read_control(31), ERROR | MAC0_POSITIVE | Z_LIMITED);
    }

    #[test]
    fn colors_are_limited_and_keep_the_command() {
        let mut gte = Gte::new();
        gte.write_data(6, 0x3480_FF10);
        gte.write_data(8, 0x1000);
        for (register, value) in [(9, 0x100), (10, 0x2000), (11, -0x100i32 as u32)] {
            gte.write_data(register, value);
        }
        gte.execute(SF | 0x3D);
        assert_eq!(gte.read_data(22), 0x3400_FF10);
        let expected = 1 << (COLOR_LIMITED - 1) | 1 << (COLOR_LIMITED - 2);
        assert_eq!(gte.read_control(31), expected);
    }

    #[test]
    fn a_product_with_the_far_color_loses_its_first_part() {
        let mut gte = gte();
        gte.write_control(21, 0x1000);
        gte.write_data(0, pair(5, 6));
        gte.write_data(1, 7);
        gte.execute(SF | (FAR_COLOR as u32) << 13 | 0x12);
        assert_eq!([25, 26, 27].map(|r| gte.read_data(r)), [0, 6, 7]);
    }
}

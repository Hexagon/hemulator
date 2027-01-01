//! Triangle setup unit of the Voodoo2, sections 5.69 to 5.85: triangles as
//! strips and fans of corners in floating point

use super::registers::*;
use super::render::Gradient;
use super::Chip;

// sSetupMode
const FAN: u32 = 1 << 16;
const CULL: u32 = 1 << 17;
const CULL_NEGATIVE: u32 = 1 << 18;
const NO_PING_PONG: u32 = 1 << 19;

/// Values of a corner in the order of the registers: X, Y, red, green, blue,
/// alpha, Z, W, then W, S and T of the TMUs
const VALUES: usize = 14;

const RED: usize = 2;
const Z: usize = 6;
const W: usize = 7;
const TMU0: usize = 8;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Setup {
    pub mode: u32,
    #[serde(with = "crate::serde_state::f32_bits")]
    current: [f32; VALUES],
    #[serde(with = "crate::serde_state::f32_bits2")]
    corners: [[f32; VALUES]; 3],
    count: u32,
}

impl Chip {
    pub(super) fn set_setup(&mut self, register: usize, value: u32) {
        let setup = &mut self.setup;
        let float = f32::from_bits(value);
        match register {
            SETUP_MODE => setup.mode = value,
            SETUP_X..SETUP_ARGB => setup.current[register - SETUP_X] = float,
            SETUP_ARGB => {
                let [a, r, g, b] = value.to_be_bytes().map(f32::from);
                setup.current[RED..RED + 4].copy_from_slice(&[r, g, b, a]);
            }
            SETUP_RED..SETUP_Z => setup.current[register - SETUP_RED + RED] = float,
            SETUP_Z..=SETUP_T1 => {
                let index = register - SETUP_Z + Z;
                setup.current[index] = float;
                // W goes to all units, and the values of the first TMU also
                // to the second
                match index {
                    W => {
                        setup.current[TMU0] = float;
                        setup.current[TMU0 + 3] = float;
                    }
                    8..=10 => setup.current[index + 3] = float,
                    _ => {}
                }
            }
            BEGIN_TRI_CMD => {
                setup.corners = [setup.current; 3];
                setup.count = 1;
            }
            _ => {
                if setup.mode & FAN == 0 {
                    setup.corners[0] = setup.corners[1];
                }
                setup.corners[1] = setup.corners[2];
                setup.corners[2] = setup.current;
                setup.count += 1;
                if setup.count >= 3 {
                    self.set_up_triangle();
                }
            }
        }
    }

    fn set_up_triangle(&mut self) {
        let setup = &self.setup;
        let mode = setup.mode;
        let mut corners = setup.corners;
        // Positions have 12 integer bits with sign and four fraction bits.
        // Programs add multiples of 4096 to round them.
        for corner in &mut corners {
            for value in &mut corner[..2] {
                *value = f32::from((*value * 16.0).floor() as i32 as i16) / 16.0;
            }
        }
        let area = |[a, b, c]: &[[f32; VALUES]; 3]| {
            (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])
        };
        let size = area(&corners);
        if size == 0.0 {
            return;
        }
        if mode & CULL != 0 {
            let mut negative = mode & CULL_NEGATIVE != 0;
            // In a strip the direction changes with every triangle
            if mode & (FAN | NO_PING_PONG) == 0 {
                negative ^= setup.count & 1 == 0;
            }
            if (size < 0.0) == negative {
                return;
            }
        }

        corners.sort_by(|a, b| a[1].total_cmp(&b[1]));
        let size = f64::from(area(&corners));
        let [a, b, c] = corners.map(|corner| corner.map(f64::from));
        let gradient = |index: usize, one: f64| {
            let (ab, ac) = (b[index] - a[index], c[index] - a[index]);
            let dx = (ab * (c[1] - a[1]) - ac * (b[1] - a[1])) / size;
            let dy = (ac * (b[0] - a[0]) - ab * (c[0] - a[0])) / size;
            Gradient {
                start: (a[index] * one) as i64,
                dx: (dx * one) as i64,
                dy: (dy * one) as i64,
            }
        };
        const TWELVE: f64 = 4096.0;
        const THIRTY_TWO: f64 = 4_294_967_296.0;

        let triangle = &mut self.triangle;
        for (index, corner) in [a, b, c].iter().enumerate() {
            triangle.x[index] = (corner[0] * 16.0) as i32;
            triangle.y[index] = (corner[1] * 16.0) as i32;
        }
        // Values that are not set up stay as they were
        if mode & 1 != 0 {
            for channel in 0..3 {
                triangle.color[channel + 1] = gradient(RED + channel, TWELVE);
            }
        }
        if mode & 1 << 1 != 0 {
            triangle.color[0] = gradient(RED + 3, TWELVE);
        }
        if mode & 1 << 2 != 0 {
            triangle.z = gradient(Z, TWELVE);
        }
        if mode & 1 << 3 != 0 {
            triangle.w = gradient(W, THIRTY_TWO);
            for texture in &mut triangle.texture {
                texture[2] = triangle.w;
            }
        }
        for (index, texture) in triangle.texture.iter_mut().enumerate() {
            let first = TMU0 + index * 3;
            // The bits of the first TMU also set the second
            let w = 1 << 4 | u32::from(index == 1) << 6;
            let st = 1 << 5 | u32::from(index == 1) << 7;
            if mode & w != 0 {
                texture[2] = gradient(first, THIRTY_TWO);
            }
            if mode & st != 0 {
                texture[0] = gradient(first + 1, THIRTY_TWO);
                texture[1] = gradient(first + 2, THIRTY_TWO);
            }
        }
        self.draw_triangle();
    }
}

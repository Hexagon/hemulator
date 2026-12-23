//! Shape of the pixels of a system: their width divided by their height
//!
//! A television draws lines at a fixed speed, so the width of a pixel follows
//! from how fast the video chip sends them. Few old systems send them at the
//! speed that gives square pixels.
//!
//! Source: <https://www.nesdev.org/wiki/Overscan> (pixel aspect ratios), which
//! derives them from the sampling rates of ITU-R BT.601 square pixels.

use crate::apu::TimingMode;

/// Pixels per second that are square on an NTSC television when a system draws
/// one field of about 240 lines (135/22 MHz)
const SQUARE_NTSC_HZ: f64 = 135.0e6 / 22.0;
/// The same for PAL, with about 288 lines
const SQUARE_PAL_HZ: f64 = 7.375e6;

/// Pixel aspect ratio on a television of a system that sends `pixel_hz` pixels
/// per second and draws the same lines in every field
pub fn television(pixel_hz: f64, timing: TimingMode) -> f64 {
    let square = match timing {
        TimingMode::Pal => SQUARE_PAL_HZ,
        TimingMode::Ntsc | TimingMode::Gba => SQUARE_NTSC_HZ,
    };
    square / pixel_hz
}

/// Pixel aspect ratio of a picture that fills a 4:3 monitor
pub fn monitor(width: u32, height: u32) -> f64 {
    4.0 / 3.0 * height as f64 / width as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_ratios() {
        let close = |a: f64, b: f64| assert!((a - b).abs() < 0.001, "{a} is not {b}");
        close(
            television(236.25e6 / 11.0 / 4.0, TimingMode::Ntsc),
            8.0 / 7.0,
        );
        close(television(26_601_712.5 / 5.0, TimingMode::Pal), 1.3862);
        close(monitor(640, 480), 1.0);
        close(monitor(320, 200), 5.0 / 6.0);
    }
}

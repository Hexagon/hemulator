//! The choice of the picture's resolution. The processor draws the picture of the console in any
//! case, since games read it. In higher resolutions the graphics card of the computer draws
//! another one beside it, which is only shown.

use crate::rdp::Sharp;
use crate::N64System;
use emu_core::options::OptionValue;
use emu_core::System;
use emu_gpu::{Gpu, Obstacle};
use std::borrow::Cow;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sharpness {
    Original,
    Double,
    Quadruple,
}

impl Sharpness {
    /// How many times the resolution of the console
    fn scale(self) -> u32 {
        match self {
            Self::Original => 1,
            Self::Double => 2,
            Self::Quadruple => 4,
        }
    }
}

impl OptionValue for Sharpness {
    fn choices() -> Vec<Self> {
        vec![Self::Original, Self::Double, Self::Quadruple]
    }

    fn label(self) -> String {
        match self {
            Self::Original => "Original".into(),
            _ => format!("{}x", self.scale()),
        }
    }
}

/// The card's programs are usually made in a few seconds.
const LONG_START: Duration = Duration::from_secs(20);

const PROCESSOR: &str = "pixel-accurate software rasterizer";

impl N64System {
    /// Draw higher resolutions with this graphics card, and not with the one that the user has
    /// allowed for all emulated cards.
    pub fn set_graphics_card(&mut self, gpu: Arc<Gpu>) {
        self.gpu = Some(gpu);
    }

    /// Before each field: have the graphics card draw if the user wants it and it can.
    pub(crate) fn choose_gpu(&mut self) {
        let gpu = match (self.sharpness, &self.gpu) {
            (Sharpness::Original, _) => None,
            (_, Some(gpu)) => gpu.lost().is_none().then(|| gpu.clone()),
            (_, None) => Gpu::chosen(),
        };
        let scale = self.sharpness.scale();
        let field = Duration::from_secs_f64(1.0 / self.frame_rate_hz());
        let place = &mut self.cpu.bus_mut().rdp_mut().sharp;
        let Some(gpu) = gpu else {
            *place = None;
            return;
        };
        let sharp = match place {
            Some(sharp) if sharp.scale() == scale => sharp,
            _ => place.insert(Box::new(Sharp::new(gpu, scale))),
        };
        // The rest of the field is for the filters and the window.
        sharp.deadline = Some(Instant::now() + field * 7 / 10);
    }

    fn sharpness_obstacle(&self) -> Option<Obstacle> {
        match &self.gpu {
            Some(gpu) => gpu.lost().map(|reason| Obstacle::Lost(reason.into())),
            None => emu_gpu::obstacle(),
        }
    }

    /// What to show in place of the choice while it has no effect
    pub(crate) fn sharpness_unused(&self) -> &'static str {
        match self.sharpness_obstacle() {
            None => "",
            Some(Obstacle::NotAllowed) => "3D with the graphics card is off",
            Some(Obstacle::Missing(_)) => "No usable graphics card",
            Some(Obstacle::Lost(_)) => "The graphics card has stopped",
        }
    }

    /// Who draws the picture, and why the user does not get the resolution that they chose, if
    /// so
    pub(crate) fn sharpness_info(&self) -> (Cow<'static, str>, Cow<'static, str>) {
        if self.sharpness == Sharpness::Original {
            return (PROCESSOR.into(), "".into());
        }
        let label = self.sharpness.label();
        let problem = |why: String| {
            let problem = format!("The N64 picture is not in {label}: {why}");
            (PROCESSOR.into(), problem.into())
        };
        match self.sharpness_obstacle() {
            Some(Obstacle::NotAllowed) => {
                return problem("\"3D with the graphics card\" is off in the settings".into())
            }
            Some(Obstacle::Missing(reason)) => return problem(reason),
            Some(Obstacle::Lost(reason)) => {
                return problem(format!("the graphics card has stopped ({reason})"))
            }
            None => {}
        }
        let note = match &self.cpu.bus().rdp().sharp {
            Some(sharp) if sharp.is_ready() => match sharp.is_shown() {
                true => format!("picture in {label} drawn by {}", sharp.gpu().name()),
                false => "this picture has the original resolution".into(),
            },
            Some(sharp) if sharp.age() > LONG_START => {
                return problem("the graphics card is still getting its programs".into());
            }
            _ => "the graphics card is getting ready".into(),
        };
        (format!("{PROCESSOR}; {note}").into(), "".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::types::Frame;

    const PICTURE: u32 = 0x10_0000;
    const LIST: u32 = 0x20_0000;

    /// A machine that shows 320x240 pixels at PICTURE
    fn machine() -> N64System {
        let mut sys = N64System::new_for_test();
        let bus = sys.cpu.bus_mut();
        bus.configure_rdram();
        for (register, value) in [
            (0x00, 0x0000_0302), // 16 bits per pixel, no filters
            (0x04, PICTURE),
            (0x08, 320),
            (0x18, 0x0000_020D), // NTSC
            (0x1C, 0x0000_0C15),
            (0x24, 0x006C_02EC),
            (0x28, 0x0025_01FF),
            (0x30, 0x0000_0200),
            (0x34, 0x0000_0400),
        ] {
            bus.write_word(0x0440_0000 | register, value);
        }
        sys
    }

    /// Have the RDP draw a red triangle, whose left edge goes one pixel to the right for every
    /// two lines, on black.
    fn draw(sys: &mut N64System) {
        let bus = sys.cpu.bus_mut();
        let list: [u32; 22] = [
            0x2F30_0000,
            0,
            0x2D00_0000,
            320 << 14 | 240 << 2,
            0x3F10_0000 | 319,
            PICTURE,
            0x3700_0000,
            0x0001_0001,
            0x3600_0000 | 319 << 14 | 239 << 2,
            0,
            0x3700_0000,
            0xF801_F801,
            0x0880_0000 | 200 << 2,
            (200 << 2) << 16 | 40 << 2,
            250 << 16,
            0,
            20 << 16,
            0x8000,
            250 << 16,
            0,
            0x2900_0000,
            0,
        ];
        for (at, word) in (LIST..).step_by(4).zip(list) {
            bus.write_word(at, word);
        }
        bus.write_word(0x0410_000C, 1);
        bus.write_word(0x0410_0000, LIST);
        bus.write_word(0x0410_0004, LIST + 4 * 22);
    }

    fn red_in_line(frame: &Frame, y: u32) -> usize {
        let line = (y * frame.width) as usize..((y + 1) * frame.width) as usize;
        let pixels = frame.pixels[line].iter();
        pixels
            .filter(|&pixel| pixel & 0xFF_0000 > 0x80_0000)
            .count()
    }

    fn option(sys: &N64System) -> emu_core::options::MachineOption {
        let options = sys.machine_options();
        options.into_iter().find(|o| o.id == "resolution").unwrap()
    }

    #[test]
    fn option_says_why_it_has_no_effect() {
        let mut sys = machine();
        assert_eq!(option(&sys).value, "Original");
        assert!(sys.emulation_info().problem.is_empty());
        sys.set_machine_option("resolution", "Quadruple").unwrap();
        draw(&mut sys);
        // Nobody has allowed the graphics card.
        let frame = sys.step_frame().unwrap();
        assert_eq!((frame.width, frame.height), (640, 480));
        assert_ne!(option(&sys).unused, "");
        assert!(sys.emulation_info().problem.contains("4x"));
        sys.reset();
        let state = sys.save_state();
        sys.load_state(&state).unwrap();
        assert_eq!(option(&sys).value, "Quadruple");
        sys.set_machine_option("resolution", "Original").unwrap();
        assert!(sys.emulation_info().problem.is_empty());
        assert!(sys.set_machine_option("resolution", "8x").is_err());
    }

    /// Fields until the card has all programs
    fn start(sys: &mut N64System) {
        sys.step_frame().unwrap();
        sys.cpu.bus_mut().rdp_mut().sharp.as_mut().unwrap().wait();
    }

    #[test]
    fn graphics_card_draws_finer_edges() {
        let Some(gpu) = emu_gpu::for_tests() else {
            return;
        };
        for (value, scale) in [("Double", 2), ("Quadruple", 4)] {
            let mut sys = machine();
            sys.set_graphics_card(gpu.clone());
            sys.set_machine_option("resolution", value).unwrap();
            start(&mut sys);
            // The television shows what the RDP has not drawn.
            let size = (320 * scale, 240 * scale);
            let frame = sys.step_frame().unwrap();
            assert_eq!((frame.width, frame.height), size);
            assert_eq!(sys.pixel_aspect(&frame), 1.0);
            draw(&mut sys);
            let fields = [(); 3].map(|_| sys.step_frame().unwrap());
            let frame = &fields[2];
            assert_eq!((frame.width, frame.height), size);
            // A step of the edge is half as wide in lines half as high.
            let count = |y| red_in_line(frame, y);
            let widths: Vec<_> = (100 * scale..104 * scale).map(count).collect();
            let steps = widths.windows(2).filter(|w| w[0] != w[1]).count();
            assert!(steps >= 2 * scale as usize - 2, "{widths:?}");
            assert!(widths.iter().all(|&n| n > 100), "{widths:?}");
            // What the CPU writes is there too.
            let bus = sys.cpu.bus_mut();
            for x in 0..160 {
                bus.write_word(PICTURE + 220 * 640 + x * 4, 0xF801_F801);
            }
            let fields = [(); 2].map(|_| sys.step_frame().unwrap());
            // The picture begins a line below the top.
            let count = red_in_line(&fields[1], 221 * scale + 1);
            assert!(count > 300 * scale as usize, "{count}");
            assert!(sys.emulation_info().problem.is_empty());
            assert_eq!(option(&sys).unused, "");
        }
    }

    #[test]
    fn lost_card_is_told() {
        emu_gpu::test_alone("sharpness::tests::alone_card_is_lost");
    }

    #[test]
    #[ignore = "takes the card away: run by lost_card_is_told"]
    fn alone_card_is_lost() {
        let gpu = emu_gpu::for_tests().unwrap();
        let mut sys = machine();
        sys.set_graphics_card(gpu.clone());
        sys.set_machine_option("resolution", "Double").unwrap();
        start(&mut sys);
        draw(&mut sys);
        sys.step_frame().unwrap();
        gpu.device().destroy();
        draw(&mut sys);
        let fields = [(); 4].map(|_| sys.step_frame().unwrap());
        // The picture of the processor
        assert!(red_in_line(&fields[3], 200) > 100);
        assert!(sys.emulation_info().problem.contains("stopped"));
        assert_ne!(option(&sys).unused, "");
    }
}

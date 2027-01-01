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

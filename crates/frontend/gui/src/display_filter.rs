//! Display filters: how the picture of an old screen is imitated.
//!
//! A filter is a fragment shader that runs at the resolution of the window,
//! so scan lines and phosphor stripes can be finer than the pixels of the
//! emulated system. [`crate::screen`] runs them.
//!
//! To add a filter, add it to the enum and to [`DisplayFilter::ALL`], and write
//! its `effect` function in `screen/shaders/` (see `common.glsl` there).

use serde::{Deserialize, Serialize};

/// Display filters. The names are written to config.json and project files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum DisplayFilter {
    /// The pixels as they are
    #[default]
    None,
    /// Only the afterglow of a CRT, against flicker
    PhosphorPersistence,
    /// Color CRT with aperture grille
    SonyTrinitron,
    /// Green monochrome PC monitor (1981) with a slow phosphor
    Ibm5151,
    /// Color CRT monitor with shadow mask (C64, Amiga)
    Commodore1702,
    /// Sharp color PC monitor of the 1990s
    VgaMonitor,
    /// Early reflective black and white LCD
    SharpLcd,
    /// Black and white TV of the 1950s
    RcaVictor,
}

/// How much of the previous pictures stays on the screen
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Persistence {
    /// A lit phosphor keeps this part of its light in the next frame. New
    /// light shows at once.
    Glow(f32),
    /// Every change is slow: this part of the difference is left after a frame
    Lag(f32),
}

impl DisplayFilter {
    /// All filters in menu order
    pub const ALL: [DisplayFilter; 8] = [
        DisplayFilter::None,
        DisplayFilter::PhosphorPersistence,
        DisplayFilter::SonyTrinitron,
        DisplayFilter::Ibm5151,
        DisplayFilter::Commodore1702,
        DisplayFilter::VgaMonitor,
        DisplayFilter::SharpLcd,
        DisplayFilter::RcaVictor,
    ];

    /// Name for the user
    pub fn name(self) -> &'static str {
        match self {
            DisplayFilter::None => "None",
            DisplayFilter::PhosphorPersistence => "Phosphor Persistence",
            DisplayFilter::SonyTrinitron => "Sony Trinitron",
            DisplayFilter::Ibm5151 => "IBM 5151",
            DisplayFilter::Commodore1702 => "Commodore 1702",
            DisplayFilter::VgaMonitor => "VGA Monitor",
            DisplayFilter::SharpLcd => "Sharp LCD",
            DisplayFilter::RcaVictor => "RCA Victor",
        }
    }

    /// Short explanation for the menu
    pub fn description(self) -> &'static str {
        match self {
            DisplayFilter::None => "No filter, pure pixels",
            DisplayFilter::PhosphorPersistence => "Afterglow that reduces flicker",
            DisplayFilter::SonyTrinitron => "Sharp color CRT with vertical stripes",
            DisplayFilter::Ibm5151 => "Green monochrome PC monitor",
            DisplayFilter::Commodore1702 => "Soft color CRT monitor",
            DisplayFilter::VgaMonitor => "Sharp PC monitor with a weak glow",
            DisplayFilter::SharpLcd => "Slow black and white LCD",
            DisplayFilter::RcaVictor => "Old black and white television",
        }
    }

    /// The next filter, for the keyboard shortcut
    pub fn next(self) -> Self {
        let index = Self::ALL.iter().position(|&filter| filter == self);
        Self::ALL[index.map_or(0, |i| (i + 1) % Self::ALL.len())]
    }

    /// Afterglow of the screen, if it has any
    pub fn persistence(self) -> Option<Persistence> {
        match self {
            DisplayFilter::PhosphorPersistence => Some(Persistence::Glow(0.6)),
            DisplayFilter::Ibm5151 => Some(Persistence::Glow(0.8)),
            DisplayFilter::SharpLcd => Some(Persistence::Lag(0.5)),
            _ => None,
        }
    }

    /// GLSL source of the `effect` function
    pub fn shader(self) -> &'static str {
        match self {
            DisplayFilter::None | DisplayFilter::PhosphorPersistence => {
                include_str!("screen/shaders/none.glsl")
            }
            DisplayFilter::SonyTrinitron => include_str!("screen/shaders/sony_trinitron.glsl"),
            DisplayFilter::Ibm5151 => include_str!("screen/shaders/ibm5151.glsl"),
            DisplayFilter::Commodore1702 => include_str!("screen/shaders/commodore1702.glsl"),
            DisplayFilter::VgaMonitor => include_str!("screen/shaders/vga_monitor.glsl"),
            DisplayFilter::SharpLcd => include_str!("screen/shaders/sharp_lcd.glsl"),
            DisplayFilter::RcaVictor => include_str!("screen/shaders/rca_victor.glsl"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_visits_every_filter_once() {
        let mut filter = DisplayFilter::default();
        let mut seen = Vec::new();
        loop {
            seen.push(filter);
            filter = filter.next();
            if filter == DisplayFilter::default() {
                break;
            }
        }
        assert_eq!(seen, DisplayFilter::ALL);
    }

    #[test]
    fn names_in_settings_files_are_stable() {
        let names = DisplayFilter::ALL.map(|f| serde_json::to_string(&f).unwrap());
        assert_eq!(
            names.join(" "),
            "\"None\" \"PhosphorPersistence\" \"SonyTrinitron\" \"Ibm5151\" \
             \"Commodore1702\" \"VgaMonitor\" \"SharpLcd\" \"RcaVictor\""
        );
    }
}

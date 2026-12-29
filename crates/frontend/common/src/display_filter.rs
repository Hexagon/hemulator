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
    /// Studio monitor with a very thin beam
    SonyPvm,
    /// Color CRT with a coarse slot mask
    ArcadeMonitor,
    /// Amber monochrome PC monitor of the 1980s
    AmberMonitor,
    /// Paper white monochrome monitor (Atari ST)
    AtariSm124,
    /// Orange gas plasma display of a portable PC (Toshiba T3100)
    PlasmaDisplay,
    /// Color TV with a composite video cable
    CompositeTv,
    /// Color TV with a weak signal from the antenna
    AntennaTv,
    /// Color TV that plays a video tape
    VhsTape,
    /// Game Boy (1989): slow LCD with four shades of green
    GameBoy,
    /// Game Boy Pocket: LCD with four shades of grey
    GameBoyPocket,
    /// Color LCD without backlight (Game Boy Color, first Game Boy Advance)
    GameBoyColor,
    /// Early color LCD with backlight
    GameGear,
    /// Passive color LCD of a laptop
    DstnLaptop,
    /// Red LEDs of the Virtual Boy
    VirtualBoy,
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
    pub const ALL: [DisplayFilter; 22] = [
        DisplayFilter::None,
        DisplayFilter::PhosphorPersistence,
        DisplayFilter::SonyTrinitron,
        DisplayFilter::SonyPvm,
        DisplayFilter::Commodore1702,
        DisplayFilter::VgaMonitor,
        DisplayFilter::ArcadeMonitor,
        DisplayFilter::Ibm5151,
        DisplayFilter::AmberMonitor,
        DisplayFilter::AtariSm124,
        DisplayFilter::PlasmaDisplay,
        DisplayFilter::CompositeTv,
        DisplayFilter::AntennaTv,
        DisplayFilter::VhsTape,
        DisplayFilter::RcaVictor,
        DisplayFilter::SharpLcd,
        DisplayFilter::GameBoy,
        DisplayFilter::GameBoyPocket,
        DisplayFilter::GameBoyColor,
        DisplayFilter::GameGear,
        DisplayFilter::DstnLaptop,
        DisplayFilter::VirtualBoy,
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
            DisplayFilter::SonyPvm => "Sony PVM",
            DisplayFilter::ArcadeMonitor => "Arcade Monitor",
            DisplayFilter::AmberMonitor => "Amber Monitor",
            DisplayFilter::AtariSm124 => "Atari SM124",
            DisplayFilter::PlasmaDisplay => "Plasma Display",
            DisplayFilter::CompositeTv => "Composite TV",
            DisplayFilter::AntennaTv => "Antenna TV",
            DisplayFilter::VhsTape => "VHS Tape",
            DisplayFilter::GameBoy => "Game Boy",
            DisplayFilter::GameBoyPocket => "Game Boy Pocket",
            DisplayFilter::GameBoyColor => "Game Boy Color",
            DisplayFilter::GameGear => "Game Gear",
            DisplayFilter::DstnLaptop => "DSTN Laptop",
            DisplayFilter::VirtualBoy => "Virtual Boy",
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
            DisplayFilter::SonyPvm => "Very sharp studio monitor with clear scan lines",
            DisplayFilter::ArcadeMonitor => "Bright color CRT of an arcade cabinet",
            DisplayFilter::AmberMonitor => "Amber monochrome PC monitor",
            DisplayFilter::AtariSm124 => "Sharp black and white monitor",
            DisplayFilter::PlasmaDisplay => "Glowing orange screen of an early portable PC",
            DisplayFilter::CompositeTv => "Color TV on the yellow cable: colors bleed",
            DisplayFilter::AntennaTv => "Color TV with a weak signal: snow and ghosts",
            DisplayFilter::VhsTape => "Worn video tape",
            DisplayFilter::GameBoy => "Four shades of green",
            DisplayFilter::GameBoyPocket => "Four shades of grey",
            DisplayFilter::GameBoyColor => "Pale color LCD without light",
            DisplayFilter::GameGear => "Slow and blurred color LCD with backlight",
            DisplayFilter::DstnLaptop => "Slow color LCD of a 1990s laptop",
            DisplayFilter::VirtualBoy => "Red on black",
        }
    }

    /// If the menu has a line above it. Similar filters are together.
    pub fn starts_group(self) -> bool {
        matches!(
            self,
            DisplayFilter::SonyTrinitron
                | DisplayFilter::Ibm5151
                | DisplayFilter::CompositeTv
                | DisplayFilter::SharpLcd
        )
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
            DisplayFilter::AmberMonitor => Some(Persistence::Glow(0.6)),
            DisplayFilter::SharpLcd | DisplayFilter::GameBoy => Some(Persistence::Lag(0.5)),
            DisplayFilter::GameGear | DisplayFilter::DstnLaptop => Some(Persistence::Lag(0.45)),
            DisplayFilter::GameBoyPocket => Some(Persistence::Lag(0.35)),
            DisplayFilter::GameBoyColor => Some(Persistence::Lag(0.25)),
            _ => None,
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
            "\"None\" \"PhosphorPersistence\" \"SonyTrinitron\" \"SonyPvm\" \
             \"Commodore1702\" \"VgaMonitor\" \"ArcadeMonitor\" \"Ibm5151\" \
             \"AmberMonitor\" \"AtariSm124\" \"PlasmaDisplay\" \"CompositeTv\" \
             \"AntennaTv\" \"VhsTape\" \"RcaVictor\" \"SharpLcd\" \"GameBoy\" \
             \"GameBoyPocket\" \"GameBoyColor\" \"GameGear\" \"DstnLaptop\" \
             \"VirtualBoy\""
        );
    }
}

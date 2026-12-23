//! A complete handheld as loaded from a file.

use thiserror::Error;

use crate::artwork::Artwork;
use crate::cpu::{BuzzerSource, Model};
use crate::input::Matrix;
use crate::lcd::Response;
use crate::{gw, mame};

#[derive(Error, Debug)]
pub enum LoadError {
    #[error("not a Game & Watch file: expected a MAME ROM set (.zip) or an LCD-Game-Shrinker file (.gw)")]
    UnknownFormat,

    #[error(
        "this .mgw is a gw-libretro simulation script, not a dump of the game's chip. \
         Use the MAME ROM set (.zip) or a .gw file of the game instead"
    )]
    Simulation,

    #[error("no supported Game & Watch ROM set in the archive")]
    UnknownSet,

    #[error("{game}: the archive lacks {file}")]
    MissingFile { game: String, file: String },

    #[error("damaged file: {0}")]
    Damaged(String),
}

/// The output pins that drive the buzzer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piezo {
    pub r_mask: u8,
    pub s_mask: u8,
}

/// Everything that makes up a handheld: chip, ROMs, wiring and artwork.
#[derive(Debug, Clone)]
pub struct Handheld {
    pub title: String,
    pub model: Model,
    pub buzzer: BuzzerSource,
    pub piezo: Piezo,
    pub program: Vec<u8>,
    pub melody: Vec<u8>,
    pub matrix: Matrix,
    pub response: Response,
    pub artwork: Artwork,
}

impl Handheld {
    /// Load a game file, detecting its format.
    pub fn from_bytes(data: &[u8]) -> Result<Self, LoadError> {
        if mame::is_zip(data) {
            mame::load(data)
        } else if data.starts_with(b"BZh") {
            Err(LoadError::Simulation)
        } else if gw::is_gw(data) {
            gw::load(data)
        } else {
            Err(LoadError::UnknownFormat)
        }
    }
}

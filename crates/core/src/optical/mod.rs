//! Optical disc (CD-ROM) images, shared by every system with a CD drive.
//!
//! - [`msf`]: minute/second/frame addresses, BCD helpers
//! - [`sector`]: raw 2352-byte sector layout (Mode 1, Mode 2 Form 1/2, audio)
//! - [`cue`]: CUE sheet parser
//! - [`disc`]: a disc built from one or more track files with a TOC
//! - [`chd`]: discs in CHD files, the compressed images of MAME
//! - `wav`: audio tracks in WAV files
//! - [`iso9660`]: read files from an ISO 9660 file system on a disc
//!
//! A [`disc::Disc`] can be created from a CUE sheet plus its BIN files, a raw
//! 2352-byte BIN, a plain 2048-byte ISO, or a CHD file. Sector data is read lazily through
//! [`disc::SectorSource`], so large images need not be held in memory.
//!
//! References:
//! - ECMA-130 (CD-ROM physical format)
//! - ECMA-119 (ISO 9660 file system)
//! - CDRWIN CUE sheet format: <https://www.gnu.org/software/ccd2cue/manual/html_node/CUE-sheet-format.html>
//! - psx-spx CD-ROM format: <https://psx-spx.consoledev.net/cdromformat/>

pub mod chd;
pub mod cue;
pub mod disc;
pub mod iso9660;
pub mod msf;
pub mod sector;
mod wav;

pub use disc::{Disc, DiscError, SectorSource, Track, TrackKind};
pub use msf::Msf;
pub use sector::AUDIO_FRAMES;

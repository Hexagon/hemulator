//! Core APU (Audio Processing Unit) components.
//!
//! This module provides reusable audio synthesis components used in various retro gaming
//! systems. The components are designed to be generic and reusable across different
//! audio architectures.
//!
//! ## Core Components
//!
//! - **Pulse Channel**: Square wave generator with duty cycle control (NES, Game Boy)
//! - **Triangle Channel**: Triangle wave generator (NES)
//! - **Wave Channel**: Programmable waveform playback (Game Boy, potentially other systems)
//! - **Noise Channel**: Pseudo-random noise generator using LFSR (NES, Game Boy)
//! - **DMC Channel**: Delta modulation channel for sample playback (NES)
//! - **Length Counter**: Automatic note duration control
//! - **Envelope**: Volume envelope generator with decay
//! - **Sweep Unit**: Frequency sweep for pitch modulation (Game Boy)
//! - **Frame Counter**: Timing controller for envelope and length counter units
//!
//! ## Audio Chips
//!
//! - **AY-3-8910 / YM2149**: MSX and many other computers
//! - **SCC / SCC+**: Konami's wavetable chip on MSX cartridges
//! - **HuC6280 PSG**: six wavetable channels of the PC Engine
//! - **YM2413 (OPLL)**: FM synthesizer of MSX-MUSIC
//! - **IMA ADPCM**: Decoder of compressed samples (Nintendo DS)
//! - **MSM5205**: OKI's ADPCM decoder (CD-ROM units of the PC Engine)
//! - **AudioChip trait**: Common interface for pluggable audio chips
//!
//! ## Timing Support
//!
//! All components support both NTSC and PAL timing modes for accurate emulation
//! of regional console variants.
//!
//! ## Reusability
//!
//! These components are designed for use in:
//! - **NES (Famicom)**: Uses pulse, triangle, noise, DMC, envelope, length counter
//! - **Game Boy**: Uses pulse (with sweep), wave, noise, envelope, length counter
//! - **Future systems**: C64 (SID), ColecoVision (SN76489), Atari 8-bit (POKEY)
//! - Custom audio synthesizers using similar waveform generation

pub mod audio_chip;
pub mod ay_3_8910;
pub mod creative_adpcm;
pub mod dmc;
pub mod dsp;
pub mod envelope;
pub mod filters;
pub mod frame_counter;
pub mod huc6280_psg;
pub mod ima_adpcm;
pub mod length_counter;
pub mod mos_6581;
pub mod msm5205;
pub mod noise;
pub mod pokey;
pub mod pulse;
pub mod sampler;
pub mod scc;
pub mod scsp;
pub mod sn76489;
pub mod spc700;
pub mod speaker;
pub mod sweep;
pub mod tia;
pub mod timing;
pub mod triangle;
pub mod wave;
mod yamaha_fm;
pub mod ym2413;
pub mod ym2612;
pub mod ymf262;

pub use audio_chip::AudioChip;
pub use ay_3_8910::{Ay38910, AyPort, AyVariant};
pub use dmc::{DmaRequest, DmcChannel};
pub use dsp::Dsp;
pub use envelope::Envelope;
pub use filters::{DcBlockFilter, LowPassFilter};
pub use frame_counter::FrameCounter;
pub use huc6280_psg::Huc6280Psg;
pub use length_counter::{LengthCounter, LENGTH_TABLE};
pub use msm5205::Msm5205;
pub use noise::NoiseChannel;
pub use pokey::Pokey;
pub use pulse::PulseChannel;
pub use sampler::{Sampler, SAMPLE_HZ};
pub use scc::{Scc, SccMode};
pub use sn76489::{Sn76489Adapter, Sn76489Psg, Sn76489Variant};
pub use spc700::Spc700;
pub use sweep::SweepUnit;
pub use timing::TimingMode;
pub use triangle::TriangleChannel;
pub use wave::WaveChannel;

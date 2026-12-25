//! Chips and bus timing of Atari's 8-bit computers and the Atari 5200
//!
//! These machines have the same video chips, [`antic`] and [`gtia`], and the
//! same sound and input chip, [`Pokey`](crate::apu::Pokey). [`machine`] runs
//! them in step with the CPU. What differs, the memory map and what is
//! connected to the chips, is a [`Board`](machine::Board).

pub mod antic;
pub mod gtia;
pub mod machine;

//! Hemulator GUI library
//!
//! This crate provides the GUI frontend for the Hemulator multi-system emulator.
//! The picture is scaled and filtered on the GPU, see [`screen`].

pub mod commands;
pub mod egui_ui;
pub mod input_mapper;
pub mod screen;
pub mod shortcuts;
pub mod snapshot;
pub mod system_adapter;
pub mod window_backend;

use emu_frontend::{display_filter, input, pc_presets, rom_detect, settings};

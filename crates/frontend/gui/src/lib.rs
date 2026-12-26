//! Hemulator GUI library
//!
//! This crate provides the GUI frontend for the Hemulator multi-system emulator.
//! The picture is scaled and filtered on the GPU, see [`screen`].

pub mod archive;
pub mod c64;
pub mod display_filter;
pub mod egui_ui;
pub mod input;
pub mod input_mapper;
pub mod pc_presets;
pub mod rom_detect;
pub mod screen;
pub mod settings;
pub mod shortcuts;
pub mod storage;
pub mod system_adapter;
pub mod window_backend;

//! Hemulator GUI library
//!
//! This crate provides the GUI frontend for the Hemulator multi-system emulator.
//! It includes modular video processing with software and OpenGL backends.

pub mod c64;
pub mod display_filter;
pub mod egui_ui;
pub mod input;
pub mod input_mapper;
pub mod rom_detect;
pub mod settings;
pub mod shortcuts;
pub mod storage;
pub mod system_adapter;
pub mod video_processor;
pub mod window_backend;

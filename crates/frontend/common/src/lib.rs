//! The part of a frontend that does not need a window: the machine with its
//! media, projects, packages, saves and settings.
//!
//! The GUI is one user of it. It never uses egui, SDL2 or file dialogs, so that
//! a program with only the picture, or one without a window, can use it too.

pub mod archive;
pub mod atari2600_input;
pub mod c64;
pub mod claims;
pub mod controls;
pub mod display_filter;
pub mod frame_pacing;
pub mod hemu_project;
pub mod input;
pub mod keys;
pub mod library;
pub mod loader;
pub mod machine;
pub mod media;
pub mod mouse;
pub mod new_pc;
pub mod package;
pub mod pc_presets;
pub mod project;
pub mod rom_detect;
pub mod runner;
pub mod runtime_state;
pub mod save_state;
pub mod screenshot;
pub mod session;
pub mod settings;
pub mod slots;
pub mod storage;
pub mod system;
pub mod volume;

#[cfg(test)]
mod compatibility;

pub use runner::Runner;
pub use runtime_state::RuntimeState;
pub use session::Session;
pub use system::{create_system, EmulatorSystem};

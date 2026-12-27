//! egui-based user interface for the emulator
//!
//! This module implements a modern, modular UI layout with:
//! - Menu bar at the top
//! - Main content area with tabs (Emulator, NewProject, Help, About)
//! - Inspector dock (bottom, moveable) with system-specific tabs
//! - Property pane dock (right, moveable)
//! - Status bar at the bottom

pub mod archive_dialog;
mod command_palette;
mod dock_layout;
pub mod input_dialog;
mod inspector_tabs;
mod layout;
mod library_tab;
mod machine_view;
pub mod menu_bar;
mod new_machine_dialog;
pub mod new_pc_dialog;
pub mod package_dialog;
mod pcengine_tabs;
mod pixel_canvas;
pub mod property_pane;
mod settings_tab;
mod side_bar;
mod start_page;
mod status_bar;
mod tabs;
pub mod theme;

pub use layout::EguiApp;
pub use machine_view::{InspectorState, MachineId, MachineView};
pub use pcengine_tabs::PcEngineTileData;
pub use property_pane::{InputConfigSource, PropertyAction};
pub use tabs::{
    Atari2600TileData, C64InspectorData, CartridgeData, Chip8TileData, ColecoVisionTileData,
    DebugAction, GbTileData, GbaTileData, MegaDriveTileData, MountInfo, N64RdpData, N64ViData,
    NesTileData, PcBdaData, Ps1GpuData, SmsTileData, SnesTileData, SystemTileData, Tab, TabAction,
    VdpTileData,
};

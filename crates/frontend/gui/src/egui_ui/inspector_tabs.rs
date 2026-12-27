//! System-specific Inspector tabs

use super::pcengine_tabs;
use super::tabs::{SystemTileData, TabManager};
use crate::rom_detect::SystemType;
use egui::Ui;

/// Inspector tab types - can be generic or system-specific
#[derive(Debug, Clone, PartialEq)]
pub enum InspectorTab {
    // Generic tabs (available for all systems)
    Log,
    Memory,
    Debug,  // Generic debugger with CPU state, memory, disassembly
    Mounts, // Mount points and loaded media (for non-cartridge systems like PC)

    // Cartridge tab (for cartridge-based systems - shows cartridge info + mount status)
    Cartridge,

    // System-specific tabs
    NesTiles,
    NesPalettes,
    NesNametables,
    NesSprite0Hit, // Sprite 0 hit debugger / configuration

    GbTiles,
    GbPalettes,
    GbTilemaps, // Background/Window tilemaps

    GbaTiles,
    GbaPalettes,
    GbaOam,      // Object Attribute Memory (sprites)
    GbaBgLayers, // Background layer configuration and state

    SmsTiles,
    SmsPalettes,

    ColecoVisionTiles,
    ColecoVisionPalettes,
    ColecoVisionVdp, // VDP registers and state

    VdpTiles,
    VdpPalettes,

    MegaDriveTiles,
    MegaDrivePalettes,

    // PC Engine
    PcEngineTiles,
    PcEngineSprites,
    PcEnginePalettes,

    SnesTiles,
    SnesPalettes,
    SnesLayers,

    Atari2600Playfield,
    Atari2600Sprites,
    Atari2600Palette,
    Atari2600Collision,

    Chip8Display,
    Chip8Registers,

    PcBda, // BIOS Data Area

    Ps1Gpu, // GPU state and VRAM viewer

    C64Vic, // VIC-II video chip state
    C64Sid, // SID audio chip state

    N64Vi,  // Video Interface registers and display configuration
    N64Rdp, // Reality Display Processor state
}

impl InspectorTab {
    /// Get the display title for this tab
    pub fn title(&self) -> &'static str {
        match self {
            InspectorTab::Log => "📋 Log",
            InspectorTab::Memory => "💾 Memory",
            InspectorTab::Debug => "🔧 Debug",
            InspectorTab::Mounts => "💿 Mounts",
            InspectorTab::Cartridge => "📦 Cartridge",
            InspectorTab::NesTiles => "🎨 Tiles",
            InspectorTab::NesPalettes => "🎨 Palettes",
            InspectorTab::NesNametables => "🗺️ Nametables",
            InspectorTab::NesSprite0Hit => "🎯 Sprite 0",
            InspectorTab::GbTiles => "🎨 Tiles",
            InspectorTab::GbPalettes => "🎨 Palettes",
            InspectorTab::GbTilemaps => "🗺️ Tilemaps",
            InspectorTab::GbaTiles => "🎨 Tiles",
            InspectorTab::GbaPalettes => "🎨 Palettes",
            InspectorTab::GbaOam => "👾 OAM",
            InspectorTab::GbaBgLayers => "📐 BG Layers",
            InspectorTab::SmsTiles => "🎨 Tiles",
            InspectorTab::SmsPalettes => "🎨 Palettes",
            InspectorTab::ColecoVisionTiles => "🎨 Tiles",
            InspectorTab::ColecoVisionPalettes => "🎨 Palettes",
            InspectorTab::ColecoVisionVdp => "📺 VDP",
            InspectorTab::VdpTiles => "🎨 Tiles",
            InspectorTab::VdpPalettes => "🎨 Palettes",
            InspectorTab::MegaDriveTiles => "🎨 Tiles",
            InspectorTab::MegaDrivePalettes => "🎨 Palettes",
            InspectorTab::PcEngineTiles => "🎨 Tiles",
            InspectorTab::PcEngineSprites => "👾 Sprites",
            InspectorTab::PcEnginePalettes => "🎨 Palettes",
            InspectorTab::SnesTiles => "🎨 Tiles",
            InspectorTab::SnesPalettes => "🎨 Palettes",
            InspectorTab::SnesLayers => "📐 Layers",
            InspectorTab::Atari2600Playfield => "🎨 Playfield",
            InspectorTab::Atari2600Sprites => "👾 Sprites",
            InspectorTab::Atari2600Palette => "🎨 Palette",
            InspectorTab::Atari2600Collision => "💥 Collision",
            InspectorTab::Chip8Display => "📺 Display",
            InspectorTab::Chip8Registers => "📝 Registers",
            InspectorTab::PcBda => "🖥️ BDA/EBDA",
            InspectorTab::Ps1Gpu => "🎮 GPU",
            InspectorTab::C64Vic => "📺 VIC-II",
            InspectorTab::C64Sid => "🎵 SID",
            InspectorTab::N64Vi => "📺 VI",
            InspectorTab::N64Rdp => "🖼️ RDP",
        }
    }

    /// Check if this tab is generic (available for all systems)
    pub fn is_generic(&self) -> bool {
        matches!(
            self,
            InspectorTab::Log | InspectorTab::Memory | InspectorTab::Debug | InspectorTab::Mounts
        )
    }
}

/// Get the list of tabs that should be shown for a given system
pub fn get_tabs_for_system(system_type: Option<&SystemType>) -> Vec<InspectorTab> {
    let mut tabs = vec![InspectorTab::Log, InspectorTab::Debug, InspectorTab::Memory];

    if let Some(sys_type) = system_type {
        match sys_type {
            SystemType::NES => {
                tabs.push(InspectorTab::Cartridge); // Unified cartridge tab instead of Mounts
                tabs.extend_from_slice(&[
                    InspectorTab::NesTiles,
                    InspectorTab::NesPalettes,
                    InspectorTab::NesNametables,
                    InspectorTab::NesSprite0Hit,
                ]);
            }
            SystemType::GameBoy => {
                tabs.push(InspectorTab::Cartridge); // Unified cartridge tab instead of Mounts
                tabs.extend_from_slice(&[
                    InspectorTab::GbTiles,
                    InspectorTab::GbPalettes,
                    InspectorTab::GbTilemaps,
                ]);
            }
            SystemType::GBA => {
                tabs.push(InspectorTab::Cartridge); // Unified cartridge tab instead of Mounts
                tabs.extend_from_slice(&[
                    InspectorTab::GbaTiles,
                    InspectorTab::GbaPalettes,
                    InspectorTab::GbaOam,
                    InspectorTab::GbaBgLayers,
                ]);
            }
            SystemType::SMS | SystemType::GameGear => {
                tabs.push(InspectorTab::Cartridge); // Unified cartridge tab instead of Mounts
                tabs.extend_from_slice(&[InspectorTab::SmsTiles, InspectorTab::SmsPalettes]);
            }
            SystemType::ColecoVision => {
                tabs.push(InspectorTab::Cartridge); // Unified cartridge tab instead of Mounts
                tabs.extend_from_slice(&[
                    InspectorTab::ColecoVisionTiles,
                    InspectorTab::ColecoVisionPalettes,
                    InspectorTab::ColecoVisionVdp,
                ]);
            }
            SystemType::SNES => {
                tabs.push(InspectorTab::Cartridge); // Unified cartridge tab instead of Mounts
                tabs.extend_from_slice(&[
                    InspectorTab::SnesTiles,
                    InspectorTab::SnesPalettes,
                    InspectorTab::SnesLayers,
                ]);
            }
            SystemType::Atari2600 => {
                tabs.push(InspectorTab::Cartridge); // Unified cartridge tab instead of Mounts
                tabs.extend_from_slice(&[
                    InspectorTab::Atari2600Playfield,
                    InspectorTab::Atari2600Sprites,
                    InspectorTab::Atari2600Palette,
                    InspectorTab::Atari2600Collision,
                ]);
            }
            SystemType::PC => {
                tabs.push(InspectorTab::Mounts); // PC uses Mounts tab (BIOS, floppies, HDD)
                tabs.push(InspectorTab::PcBda);
            }
            SystemType::Chip8 => {
                tabs.push(InspectorTab::Mounts); // CHIP-8 uses Mounts tab for "Program"
                tabs.extend_from_slice(&[InspectorTab::Chip8Display, InspectorTab::Chip8Registers]);
            }
            SystemType::PS1 => {
                tabs.push(InspectorTab::Mounts); // PS1 uses Mounts tab (BIOS, disc)
                tabs.push(InspectorTab::Ps1Gpu);
            }
            SystemType::Saturn => {
                tabs.push(InspectorTab::Mounts); // BIOS, disc and backup RAM
            }
            SystemType::C64 => {
                tabs.push(InspectorTab::Cartridge); // PRG/CRT
                tabs.extend_from_slice(&[InspectorTab::C64Vic, InspectorTab::C64Sid]);
            }
            SystemType::N64 => {
                tabs.push(InspectorTab::Cartridge); // N64 uses cartridge tab
                tabs.extend_from_slice(&[InspectorTab::N64Vi, InspectorTab::N64Rdp]);
            }
            SystemType::GameAndWatch => {
                tabs.push(InspectorTab::Mounts); // Game & Watch uses Mounts tab for "Program"
            }
            SystemType::SG1000 | SystemType::SC3000 | SystemType::MSX | SystemType::MSX2 => {
                tabs.push(InspectorTab::Cartridge);
                tabs.extend_from_slice(&[InspectorTab::VdpTiles, InspectorTab::VdpPalettes]);
            }
            SystemType::MegaDrive => {
                tabs.push(InspectorTab::Cartridge);
                tabs.extend_from_slice(&[
                    InspectorTab::MegaDriveTiles,
                    InspectorTab::MegaDrivePalettes,
                ]);
            }
            SystemType::PcEngine => {
                tabs.push(InspectorTab::Mounts); // HuCard, disc, system card and saves
                tabs.extend_from_slice(&[
                    InspectorTab::PcEngineTiles,
                    InspectorTab::PcEngineSprites,
                    InspectorTab::PcEnginePalettes,
                ]);
            }
            _ => {
                // Fallback for cartridge-based systems not explicitly listed above
                tabs.push(InspectorTab::Cartridge);
            }
        }
    } else {
        // No system loaded - show generic Mounts tab
        tabs.push(InspectorTab::Mounts);
    }

    tabs
}

/// Render the content for an inspector tab
pub fn render_inspector_tab(tab: &InspectorTab, ui: &mut Ui, tab_manager: &mut TabManager) {
    match tab {
        InspectorTab::Log => render_log_tab(ui),
        InspectorTab::Debug => {
            tab_manager.render_debug_tab(ui);
        }
        InspectorTab::Memory => {
            tab_manager.render_memory_tab(ui);
        }
        InspectorTab::Mounts => {
            tab_manager.render_mounts_tab(ui);
        }
        InspectorTab::Cartridge => {
            render_cartridge_tab(ui, tab_manager);
        }
        InspectorTab::NesTiles
        | InspectorTab::GbTiles
        | InspectorTab::GbaTiles
        | InspectorTab::SmsTiles
        | InspectorTab::ColecoVisionTiles
        | InspectorTab::VdpTiles
        | InspectorTab::MegaDriveTiles
        | InspectorTab::SnesTiles => {
            tab_manager.render_tiles_tab(ui);
        }
        InspectorTab::NesPalettes
        | InspectorTab::GbPalettes
        | InspectorTab::GbaPalettes
        | InspectorTab::SmsPalettes
        | InspectorTab::ColecoVisionPalettes
        | InspectorTab::VdpPalettes
        | InspectorTab::MegaDrivePalettes
        | InspectorTab::SnesPalettes => {
            render_palettes_tab(ui, tab_manager);
        }
        InspectorTab::PcEngineTiles
        | InspectorTab::PcEngineSprites
        | InspectorTab::PcEnginePalettes => {
            let Some(SystemTileData::PcEngine(data)) = &tab_manager.system_tile_data else {
                ui.label("Load a game to see its graphics");
                return;
            };
            match tab {
                InspectorTab::PcEngineTiles => pcengine_tabs::tiles(ui, data),
                InspectorTab::PcEngineSprites => pcengine_tabs::sprites(ui, data),
                _ => pcengine_tabs::palettes(ui, data),
            }
        }
        InspectorTab::ColecoVisionVdp => {
            render_colecovision_vdp_tab(ui, tab_manager);
        }
        InspectorTab::NesNametables | InspectorTab::GbTilemaps => {
            tab_manager.render_tilemaps_tab(ui);
        }
        InspectorTab::NesSprite0Hit => {
            render_nes_sprite0_tab(ui, tab_manager);
        }
        InspectorTab::GbaOam => {
            render_gba_oam_tab(ui, tab_manager);
        }
        InspectorTab::GbaBgLayers => {
            render_gba_bg_layers_tab(ui, tab_manager);
        }
        InspectorTab::SnesLayers => {
            render_snes_layers_tab(ui, tab_manager);
        }
        InspectorTab::Atari2600Playfield => {
            tab_manager.render_atari2600_playfield_tab(ui);
        }
        InspectorTab::Atari2600Sprites => {
            tab_manager.render_atari2600_sprites_tab(ui);
        }
        InspectorTab::Atari2600Palette => {
            tab_manager.render_atari2600_palette_tab(ui);
        }
        InspectorTab::Atari2600Collision => {
            tab_manager.render_atari2600_collision_tab(ui);
        }
        InspectorTab::Chip8Display => {
            tab_manager.render_chip8_display_tab(ui);
        }
        InspectorTab::Chip8Registers => {
            tab_manager.render_chip8_registers_tab(ui);
        }
        InspectorTab::PcBda => {
            render_pc_bda_tab(ui, tab_manager);
        }
        InspectorTab::Ps1Gpu => {
            render_ps1_gpu_tab(ui, tab_manager);
        }
        InspectorTab::C64Vic => {
            render_c64_vic_tab(ui, tab_manager);
        }
        InspectorTab::C64Sid => {
            render_c64_sid_tab(ui, tab_manager);
        }
        InspectorTab::N64Vi => {
            render_n64_vi_tab(ui, tab_manager);
        }
        InspectorTab::N64Rdp => {
            render_n64_rdp_tab(ui, tab_manager);
        }
    }
}

/// Render the Log tab with actual log messages from the logging system
fn render_log_tab(ui: &mut Ui) {
    use egui::ScrollArea;
    use emu_core::logging::{LogCategory, LogConfig, LogLevel};

    let log_config = LogConfig::global();

    // Define levels array once for reuse
    let levels = [
        (LogLevel::Off, "Off"),
        (LogLevel::Error, "Error"),
        (LogLevel::Warn, "Warn"),
        (LogLevel::Info, "Info"),
        (LogLevel::Debug, "Debug"),
        (LogLevel::Trace, "Trace"),
    ];

    let categories = [
        (LogCategory::CPU, "CPU"),
        (LogCategory::Bus, "Bus"),
        (LogCategory::PPU, "PPU"),
        (LogCategory::APU, "APU"),
        (LogCategory::Interrupts, "Interrupts"),
        (LogCategory::Stubs, "Stubs"),
    ];

    // Use horizontal layout: controls on left, log messages on right
    ui.horizontal_top(|ui| {
        // Left panel: Logging configuration (40% width)
        let left_width = ui.available_width() * 0.4;
        ui.allocate_ui_with_layout(
            egui::vec2(left_width, ui.available_height()),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ScrollArea::vertical()
                    .id_salt("inspector_log_config_scroll")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        // Top section: Log level controls
                        ui.heading("Logging Configuration");
                        ui.separator();
                        ui.add_space(5.0);

                        // Global log level
                        ui.label(egui::RichText::new("Global Level:").strong());
                        ui.add_space(5.0);

                        let global_level = log_config.get_global_level();

                        ui.vertical(|ui| {
                            for (level, name) in &levels {
                                if ui.selectable_label(global_level == *level, *name).clicked() {
                                    log_config.set_global_level(*level);
                                }
                            }
                        });

                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(10.0);

                        // Category-specific log levels
                        ui.heading("Component-Specific Levels");
                        ui.add_space(5.0);
                        ui.label("Override global level:");
                        ui.add_space(10.0);

                        egui::Grid::new("inspector_log_category_grid")
                            .num_columns(7)
                            .spacing([10.0, 8.0])
                            .striped(true)
                            .show(ui, |ui| {
                                // Header row
                                ui.label("");
                                for (_, name) in &levels {
                                    ui.label(*name);
                                }
                                ui.end_row();

                                // Category rows
                                for (category, name) in &categories {
                                    ui.label(format!("{}:", name));
                                    let current_level = log_config.get_level(*category);

                                    for (level, _) in &levels {
                                        if ui
                                            .selectable_label(current_level == *level, "•")
                                            .clicked()
                                        {
                                            log_config.set_level(*category, *level);
                                        }
                                    }
                                    ui.end_row();
                                }
                            });

                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(10.0);

                        // Rate limit configuration
                        ui.heading("Rate Limiting");
                        ui.add_space(5.0);
                        ui.label("Max logs/sec per category:");
                        ui.add_space(10.0);

                        let mut rate_limit = log_config.get_rate_limit() as i32;
                        let slider = egui::Slider::new(&mut rate_limit, 1..=1000)
                            .text("logs/sec")
                            .logarithmic(true);

                        if ui.add(slider).changed() {
                            log_config.set_rate_limit(rate_limit as usize);
                        }

                        ui.add_space(5.0);
                        ui.label(format!(
                            "Current: {} logs/sec per category",
                            log_config.get_rate_limit()
                        ));
                        ui.label("When exceeded, logs are dropped.");

                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(10.0);

                        // Info section
                        ui.heading("About Logging");
                        ui.add_space(5.0);
                        ui.label("Messages are written to stderr by default.");
                        ui.label("Use --log-file <path> to log to a file.");
                        ui.label("Category levels override global level.");
                        ui.label("Set to 'Off' to use global level.");
                    });
            },
        );

        ui.separator();

        // Right panel: Log messages (60% width)
        ui.vertical(|ui| {
            ui.heading("Log Messages");
            ui.add_space(5.0);

            let messages = log_config.get_messages();
            if messages.is_empty() {
                ui.label(egui::RichText::new("No log messages yet").weak());
                ui.add_space(5.0);
                ui.label(
                    egui::RichText::new("Enable logging levels on the left to see messages")
                        .weak()
                        .italics(),
                );
            } else {
                // Show messages in a scrollable area
                let available_height = ui.available_height() - 40.0; // Reserve space for buttons
                let scroll_area = egui::ScrollArea::vertical()
                    .id_salt("inspector_log_messages_scroll")
                    .auto_shrink([false; 2])
                    .max_height(available_height)
                    .stick_to_bottom(true); // Auto-scroll to bottom on new messages

                scroll_area.show(ui, |ui| {
                    for msg in messages.iter() {
                        let color = match msg.level {
                            LogLevel::Error => egui::Color32::from_rgb(255, 100, 100),
                            LogLevel::Warn => egui::Color32::from_rgb(255, 200, 100),
                            LogLevel::Info => egui::Color32::from_rgb(150, 200, 255),
                            LogLevel::Debug => egui::Color32::from_rgb(200, 200, 200),
                            LogLevel::Trace => egui::Color32::from_rgb(150, 150, 150),
                            _ => egui::Color32::from_rgb(200, 200, 200),
                        };

                        ui.horizontal(|ui| {
                            ui.colored_label(color, format!("[{:?}]", msg.category));
                            ui.label(&msg.message);
                        });
                    }
                });

                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    if ui.button("Clear Messages").clicked() {
                        log_config.clear_messages();
                    }
                    if ui.button("Copy to Clipboard").clicked() {
                        // Build a formatted string of all log messages
                        let log_text = messages
                            .iter()
                            .map(|msg| format!("[{:?}] {}", msg.category, msg.message))
                            .collect::<Vec<_>>()
                            .join("\n");
                        ui.ctx().copy_text(log_text);
                    }
                });
            }
        });
    });
}

/// Render the Palettes tab (for systems with palette support)
fn render_palettes_tab(ui: &mut Ui, tab_manager: &TabManager) {
    use egui::ScrollArea;

    let available_height = ui.available_height();
    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .max_height(available_height)
        .show(ui, |ui| {
            if let Some(ref sys_data) = tab_manager.system_tile_data {
                match sys_data {
                    crate::egui_ui::SystemTileData::SNES(snes_data) => {
                        ui.heading("🎨 SNES Palette Viewer");
                        ui.separator();
                        ui.add_space(10.0);

                        ui.label(format!(
                            "Total Colors: {} (16 palettes × 16 colors)",
                            snes_data.palette.len()
                        ));
                        ui.label(format!("CGRAM Size: {} bytes", snes_data.cgram.len()));
                        ui.add_space(10.0);

                        // Render palettes using the TabManager method
                        tab_manager.render_snes_palettes(ui, snes_data);
                    }
                    crate::egui_ui::SystemTileData::Vdp(vdp) => {
                        ui.heading(format!("🎨 {} Palette Viewer", vdp.system));
                        ui.separator();
                        ui.add_space(10.0);
                        ui.label("16-Color Palette");
                        ui.add_space(5.0);
                        ui.horizontal_wrapped(|ui| {
                            for (i, &color) in vdp.palette.iter().enumerate() {
                                let r = ((color >> 16) & 0xFF) as u8;
                                let g = ((color >> 8) & 0xFF) as u8;
                                let b = (color & 0xFF) as u8;
                                let rect_size = egui::vec2(24.0, 24.0);
                                let (rect, response) =
                                    ui.allocate_exact_size(rect_size, egui::Sense::hover());
                                ui.painter().rect_filled(
                                    rect,
                                    2.0,
                                    egui::Color32::from_rgb(r, g, b),
                                );
                                response.on_hover_text(format!(
                                    "Color {}: #{:02X}{:02X}{:02X}",
                                    i, r, g, b
                                ));
                            }
                        });
                    }
                    crate::egui_ui::SystemTileData::GameBoy(gb_data) => {
                        ui.heading("🎨 Game Boy Palette Viewer");
                        ui.separator();
                        ui.add_space(10.0);
                        tab_manager.render_gb_palettes(ui, gb_data);
                    }
                    crate::egui_ui::SystemTileData::MegaDrive(md_data) => {
                        ui.heading("🎮 Mega Drive Palette Viewer");
                        ui.separator();
                        ui.add_space(10.0);
                        ui.label("4 Palettes × 16 Colors (64 entries total)");
                        ui.add_space(5.0);
                        for palette_idx in 0..4usize {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("Palette {}:", palette_idx))
                                        .monospace(),
                                );
                                for color_idx in 0..16usize {
                                    let entry_idx = palette_idx * 16 + color_idx;
                                    if entry_idx < md_data.palette.len() {
                                        let color = md_data.palette[entry_idx];
                                        let r = ((color >> 16) & 0xFF) as u8;
                                        let g = ((color >> 8) & 0xFF) as u8;
                                        let b = (color & 0xFF) as u8;
                                        let rect_size = egui::vec2(16.0, 16.0);
                                        let (rect, response) =
                                            ui.allocate_exact_size(rect_size, egui::Sense::hover());
                                        ui.painter().rect_filled(
                                            rect,
                                            0.0,
                                            egui::Color32::from_rgb(r, g, b),
                                        );
                                        response.on_hover_text(format!(
                                            "P{}·{}: #{:02X}{:02X}{:02X}",
                                            palette_idx, color_idx, r, g, b
                                        ));
                                    }
                                }
                            });
                        }
                    }
                    _ => {
                        ui.vertical_centered(|ui| {
                            ui.add_space(40.0);
                            ui.label(egui::RichText::new("🎨").size(48.0));
                            ui.add_space(10.0);
                            ui.heading("Palettes");
                            ui.add_space(10.0);
                            ui.label("System palette viewer");
                            ui.label(
                                egui::RichText::new("Available for NES, Game Boy, SMS, and SNES")
                                    .weak(),
                            );
                        });
                    }
                }
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(egui::RichText::new("🎨").size(48.0));
                    ui.add_space(10.0);
                    ui.heading("Palettes");
                    ui.add_space(10.0);
                    ui.label("System palette viewer");
                    ui.label(egui::RichText::new("Load a ROM to see palette data").weak());
                });
            }
        });
}

/// Render the SNES Layers tab
fn render_snes_layers_tab(ui: &mut Ui, tab_manager: &mut TabManager) {
    use egui::ScrollArea;

    let available_height = ui.available_height();
    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .max_height(available_height)
        .show(ui, |ui| {
            if let Some(ref sys_data) = tab_manager.system_tile_data {
                if let crate::egui_ui::SystemTileData::SNES(snes_data) = sys_data {
                    // Render the SNES tilemap viewer
                    tab_manager.render_snes_tilemaps(ui, snes_data);
                } else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(40.0);
                        ui.label(egui::RichText::new("📐").size(48.0));
                        ui.add_space(10.0);
                        ui.heading("No SNES Data");
                        ui.add_space(10.0);
                        ui.label("This tab is only available for SNES");
                    });
                }
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(egui::RichText::new("📐").size(48.0));
                    ui.add_space(10.0);
                    ui.heading("Layers");
                    ui.add_space(10.0);
                    ui.label("SNES background layer viewer");
                    ui.label("Load a SNES ROM to see layer data");
                });
            }
        });
}

/// Render the PC BDA/EBDA tab
fn render_pc_bda_tab(ui: &mut Ui, tab_manager: &mut TabManager) {
    use egui::ScrollArea;

    let available_height = ui.available_height();
    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .max_height(available_height)
        .show(ui, |ui| {
            if let Some(ref bda_data) = tab_manager.pc_bda_data {
                // Header
                ui.heading("🖥️ PC BIOS Data Area (BDA) Inspector");
                ui.separator();
                ui.add_space(10.0);

                // System Information Summary
                ui.heading("System Information");
                ui.add_space(5.0);

                egui::Grid::new("inspector_pc_bda_summary_grid")
                    .num_columns(2)
                    .spacing([40.0, 8.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Memory Size:").strong());
                        ui.label(format!("{} KB", bda_data.memory_size_kb));
                        ui.end_row();

                        ui.label(egui::RichText::new("Video Mode:").strong());
                        ui.label(format!("0x{:02X}", bda_data.video_mode));
                        ui.end_row();

                        ui.label(egui::RichText::new("Video Columns:").strong());
                        ui.label(format!("{}", bda_data.video_columns));
                        ui.end_row();

                        ui.label(egui::RichText::new("Serial Ports:").strong());
                        ui.label(format!("{}", bda_data.num_serial_ports));
                        ui.end_row();

                        ui.label(egui::RichText::new("Parallel Ports:").strong());
                        ui.label(format!("{}", bda_data.num_parallel_ports));
                        ui.end_row();

                        ui.label(egui::RichText::new("Hard Drives:").strong());
                        ui.label(format!("{}", bda_data.num_hard_drives));
                        ui.end_row();

                        ui.label(egui::RichText::new("Equipment Word:").strong());
                        ui.label(format!("0x{:04X}", bda_data.equipment_word));
                        ui.end_row();

                        ui.label(egui::RichText::new("EBDA Segment:").strong());
                        ui.label(format!("0x{:04X}", bda_data.ebda_segment));
                        ui.end_row();
                    });

                ui.add_space(15.0);
                ui.separator();
                ui.add_space(10.0);

                // Equipment Word Breakdown
                ui.heading("Equipment Word (0x0410-0x0411)");
                ui.add_space(5.0);
                ui.label("Bit flags indicating installed hardware:");
                ui.add_space(5.0);

                let eq = bda_data.equipment_word;
                egui::Grid::new("inspector_pc_equipment_bits_grid")
                    .num_columns(2)
                    .spacing([40.0, 8.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label("Bit 0: Floppy drives installed");
                        ui.label(if (eq & 0x0001) != 0 {
                            "✓ Yes"
                        } else {
                            "✗ No"
                        });
                        ui.end_row();

                        ui.label("Bit 1: Math coprocessor");
                        ui.label(if (eq & 0x0002) != 0 {
                            "✓ Yes"
                        } else {
                            "✗ No"
                        });
                        ui.end_row();

                        ui.label("Bits 2-3: System RAM");
                        let ram_size = (eq >> 2) & 0x03;
                        ui.label(match ram_size {
                            0 => "16 KB",
                            1 => "32 KB",
                            2 => "48 KB",
                            3 => "64 KB or more",
                            _ => unreachable!(),
                        });
                        ui.end_row();

                        ui.label("Bits 4-5: Initial video mode");
                        let video = (eq >> 4) & 0x03;
                        ui.label(match video {
                            0 => "Reserved",
                            1 => "40x25 CGA color",
                            2 => "80x25 CGA color",
                            3 => "80x25 MDA mono",
                            _ => unreachable!(),
                        });
                        ui.end_row();

                        ui.label("Bits 6-7: Floppy drive count");
                        let floppy_count = ((eq >> 6) & 0x03).wrapping_add(1);
                        ui.label(if (eq & 0x0001) != 0 {
                            format!("{}", floppy_count)
                        } else {
                            "0".to_string()
                        });
                        ui.end_row();

                        ui.label("Bit 8: DMA controller (0 = present)");
                        ui.label(if (eq & 0x0100) == 0 {
                            "✓ Present (bit = 0)"
                        } else {
                            "✗ Not present (bit = 1)"
                        });
                        ui.end_row();

                        ui.label("Bits 9-11: Serial ports");
                        ui.label(format!("{}", bda_data.num_serial_ports));
                        ui.end_row();

                        ui.label("Bit 12: Game port");
                        ui.label(if (eq & 0x1000) != 0 {
                            "✓ Yes"
                        } else {
                            "✗ No"
                        });
                        ui.end_row();

                        ui.label("Bit 13: Serial printer");
                        ui.label(if (eq & 0x2000) != 0 {
                            "✓ Yes"
                        } else {
                            "✗ No"
                        });
                        ui.end_row();

                        ui.label("Bits 14-15: Parallel ports");
                        ui.label(format!("{}", bda_data.num_parallel_ports));
                        ui.end_row();
                    });

                ui.add_space(15.0);
                ui.separator();
                ui.add_space(10.0);

                // BDA Memory Map
                ui.heading("BDA Memory Map (0x0400-0x04FF)");
                ui.add_space(5.0);
                ui.label("Key locations in the BIOS Data Area:");
                ui.add_space(5.0);

                egui::Grid::new("inspector_pc_bda_map_grid")
                    .num_columns(3)
                    .spacing([20.0, 8.0])
                    .striped(true)
                    .show(ui, |ui| {
                        // Header row
                        ui.label(egui::RichText::new("Address").strong());
                        ui.label(egui::RichText::new("Description").strong());
                        ui.label(egui::RichText::new("Value").strong());
                        ui.end_row();

                        // Helper function to read word from BDA
                        let read_word = |offset: usize| -> u16 {
                            if offset + 1 < bda_data.bda_raw.len() {
                                bda_data.bda_raw[offset] as u16
                                    | ((bda_data.bda_raw[offset + 1] as u16) << 8)
                            } else {
                                0
                            }
                        };

                        // Helper function to read byte from BDA
                        let read_byte = |offset: usize| -> u8 {
                            if offset < bda_data.bda_raw.len() {
                                bda_data.bda_raw[offset]
                            } else {
                                0
                            }
                        };

                        // COM port addresses
                        ui.label("0x400-0x407");
                        ui.label("COM1-COM4 I/O ports");
                        ui.label(format!(
                            "COM1: 0x{:04X}, COM2: 0x{:04X}",
                            read_word(0x00),
                            read_word(0x02)
                        ));
                        ui.end_row();

                        // LPT port addresses
                        ui.label("0x408-0x40F");
                        ui.label("LPT1-LPT4 I/O ports");
                        ui.label(format!("LPT1: 0x{:04X}", read_word(0x08)));
                        ui.end_row();

                        // Equipment word
                        ui.label("0x410-0x411");
                        ui.label("Equipment word");
                        ui.label(format!("0x{:04X}", bda_data.equipment_word));
                        ui.end_row();

                        // Memory size
                        ui.label("0x413-0x414");
                        ui.label("Memory size (KB)");
                        ui.label(format!("{} KB", bda_data.memory_size_kb));
                        ui.end_row();

                        // Keyboard shift flags
                        ui.label("0x417");
                        ui.label("Keyboard shift flags");
                        ui.label(format!("0x{:02X}", read_byte(0x17)));
                        ui.end_row();

                        // Keyboard buffer
                        ui.label("0x41A-0x41D");
                        ui.label("Keyboard buffer head/tail");
                        ui.label(format!(
                            "Head: 0x{:04X}, Tail: 0x{:04X}",
                            read_word(0x1A),
                            read_word(0x1C)
                        ));
                        ui.end_row();

                        // Video mode
                        ui.label("0x449");
                        ui.label("Current video mode");
                        ui.label(format!("0x{:02X}", bda_data.video_mode));
                        ui.end_row();

                        // Video columns
                        ui.label("0x44A");
                        ui.label("Video columns");
                        ui.label(format!("{}", bda_data.video_columns));
                        ui.end_row();

                        // Video page buffer size
                        ui.label("0x44C-0x44D");
                        ui.label("Video page buffer size");
                        ui.label(format!("0x{:04X} bytes", read_word(0x4C)));
                        ui.end_row();

                        // Cursor positions (showing page 0 only)
                        ui.label("0x450-0x45F");
                        ui.label("Cursor positions (8 pages)");
                        ui.label(format!(
                            "Page 0: Col {}, Row {}",
                            read_byte(0x50),
                            read_byte(0x51)
                        ));
                        ui.end_row();

                        // Cursor shape
                        ui.label("0x460-0x461");
                        ui.label("Cursor shape");
                        ui.label(format!(
                            "Start: {}, End: {}",
                            read_byte(0x60),
                            read_byte(0x61)
                        ));
                        ui.end_row();

                        // Active video page
                        ui.label("0x462");
                        ui.label("Active video page");
                        ui.label(format!("{}", read_byte(0x62)));
                        ui.end_row();

                        // Video adapter I/O port
                        ui.label("0x463-0x464");
                        ui.label("Video adapter I/O port");
                        ui.label(format!("0x{:04X}", read_word(0x63)));
                        ui.end_row();

                        // Timer ticks
                        ui.label("0x46C-0x46F");
                        ui.label("Timer ticks since midnight");
                        let ticks = read_byte(0x6C) as u32
                            | ((read_byte(0x6D) as u32) << 8)
                            | ((read_byte(0x6E) as u32) << 16)
                            | ((read_byte(0x6F) as u32) << 24);
                        ui.label(format!("0x{:08X} ({} ticks)", ticks, ticks));
                        ui.end_row();

                        // Hard drive count
                        ui.label("0x475");
                        ui.label("Hard drive count");
                        ui.label(format!("{}", bda_data.num_hard_drives));
                        ui.end_row();

                        // Keyboard buffer start/end
                        ui.label("0x480-0x483");
                        ui.label("Keyboard buffer start/end");
                        ui.label(format!(
                            "Start: 0x{:04X}, End: 0x{:04X}",
                            read_word(0x80),
                            read_word(0x82)
                        ));
                        ui.end_row();
                    });

                ui.add_space(15.0);
                ui.separator();
                ui.add_space(10.0);

                // Raw BDA hex dump (collapsible)
                egui::CollapsingHeader::new("Raw BDA Memory (0x0400-0x04FF)")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.add_space(5.0);
                        ui.label("256 bytes of BIOS Data Area:");
                        ui.add_space(5.0);

                        egui::ScrollArea::vertical()
                            .max_height(300.0)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.monospace("Addr    ");
                                    for i in 0..16 {
                                        ui.monospace(format!("{:02X} ", i));
                                    }
                                    ui.monospace("  ASCII");
                                });

                                for row in 0..16 {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 0.0;
                                        ui.monospace(format!("0x04{:02X}  ", row * 16));

                                        let mut ascii_str = String::new();
                                        for col in 0..16 {
                                            let idx = row * 16 + col;
                                            let byte = bda_data.bda_raw[idx];
                                            ui.monospace(format!("{:02X} ", byte));

                                            // ASCII representation
                                            if (0x20..=0x7E).contains(&byte) {
                                                ascii_str.push(byte as char);
                                            } else {
                                                ascii_str.push('.');
                                            }
                                        }
                                        ui.monospace(format!("  {}", ascii_str));
                                    });
                                }
                            });
                    });

                ui.add_space(15.0);
                ui.separator();
                ui.add_space(10.0);

                // Raw EBDA hex dump (collapsible)
                egui::CollapsingHeader::new(format!(
                    "Extended BIOS Data Area (0x{:04X}:0x0000)",
                    bda_data.ebda_segment
                ))
                .default_open(false)
                .show(ui, |ui| {
                    ui.add_space(5.0);
                    ui.label("1KB Extended BIOS Data Area:");
                    ui.add_space(5.0);

                    egui::ScrollArea::vertical()
                        .max_height(300.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.monospace("Offset  ");
                                for i in 0..16 {
                                    ui.monospace(format!("{:02X} ", i));
                                }
                                ui.monospace("  ASCII");
                            });

                            for row in 0..64 {
                                // 1KB = 64 rows of 16 bytes
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.monospace(format!("0x{:04X}  ", row * 16));

                                    let mut ascii_str = String::new();
                                    for col in 0..16 {
                                        let idx = row * 16 + col;
                                        if idx < bda_data.ebda_raw.len() {
                                            let byte = bda_data.ebda_raw[idx];
                                            ui.monospace(format!("{:02X} ", byte));

                                            // ASCII representation
                                            if (0x20..=0x7E).contains(&byte) {
                                                ascii_str.push(byte as char);
                                            } else {
                                                ascii_str.push('.');
                                            }
                                        } else {
                                            ui.monospace("   ");
                                            ascii_str.push(' ');
                                        }
                                    }
                                    ui.monospace(format!("  {}", ascii_str));
                                });
                            }
                        });
                });

                ui.add_space(10.0);
            } else {
                // No BDA data available
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(egui::RichText::new("🖥️").size(48.0));
                    ui.add_space(10.0);
                    ui.heading("No BDA Data Available");
                    ui.add_space(10.0);
                    ui.label("Load a PC system to see BIOS Data Area information");
                });
            }
        });
}

/// Render the ColecoVision VDP tab
fn render_colecovision_vdp_tab(ui: &mut Ui, tab_manager: &mut TabManager) {
    egui::ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            if let Some(ref sys_data) = tab_manager.system_tile_data {
                if let SystemTileData::ColecoVision(colecovision_data) = sys_data {
                    ui.heading("TMS9918A VDP Registers");
                    ui.add_space(10.0);

                    egui::Grid::new("colecovision_vdp_registers")
                        .num_columns(2)
                        .striped(true)
                        .show(ui, |ui| {
                            for (i, &reg) in colecovision_data.registers.iter().enumerate() {
                                ui.monospace(format!("R{}", i));
                                ui.monospace(format!("${:02X} ({})", reg, reg));
                                ui.end_row();
                            }
                        });

                    ui.add_space(20.0);
                    ui.heading("Graphics Mode");
                    ui.add_space(5.0);

                    // Decode graphics mode from registers
                    let reg0 = colecovision_data.registers.first().copied().unwrap_or(0);
                    let reg1 = colecovision_data.registers.get(1).copied().unwrap_or(0);

                    let m1 = (reg0 & 0x02) != 0;
                    let m2 = (reg1 & 0x08) != 0;
                    let m3 = (reg1 & 0x10) != 0;

                    let mode_name = match (m3, m2, m1) {
                        (false, false, false) => "Graphics I",
                        (false, false, true) => "Text",
                        (false, true, false) => "Graphics II",
                        (true, false, false) => "Multicolor",
                        _ => "Invalid",
                    };

                    ui.label(format!("Mode: {}", mode_name));
                    ui.label(format!("M1: {}, M2: {}, M3: {}", m1, m2, m3));

                    ui.add_space(10.0);

                    // Display enable flags
                    ui.heading("Display Settings");
                    ui.add_space(5.0);

                    egui::Grid::new("colecovision_vdp_settings")
                        .num_columns(2)
                        .striped(true)
                        .show(ui, |ui| {
                            ui.label("Blank");
                            ui.label(if (reg1 & 0x40) != 0 {
                                "Enabled"
                            } else {
                                "Disabled"
                            });
                            ui.end_row();

                            ui.label("Frame Interrupt");
                            ui.label(if (reg1 & 0x20) != 0 {
                                "Enabled"
                            } else {
                                "Disabled"
                            });
                            ui.end_row();

                            ui.label("Sprites");
                            ui.label(if (reg1 & 0x02) != 0 {
                                "Enabled"
                            } else {
                                "Disabled"
                            });
                            ui.end_row();

                            ui.label("Sprite Size");
                            ui.label(if (reg1 & 0x02) != 0 { "16x16" } else { "8x8" });
                            ui.end_row();

                            ui.label("Sprite Magnification");
                            ui.label(if (reg1 & 0x01) != 0 { "2x" } else { "1x" });
                            ui.end_row();
                        });
                } else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(40.0);
                        ui.label(egui::RichText::new("📺").size(48.0));
                        ui.add_space(10.0);
                        ui.heading("No VDP Data Available");
                        ui.add_space(10.0);
                        ui.label("Load a ColecoVision game to see VDP information");
                    });
                }
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(egui::RichText::new("📺").size(48.0));
                    ui.add_space(10.0);
                    ui.heading("No VDP Data Available");
                    ui.add_space(10.0);
                    ui.label("Load a ColecoVision game to see VDP information");
                });
            }
        });
}

/// Render the unified Cartridge tab (for all cartridge-based systems)
fn render_cartridge_tab(ui: &mut Ui, tab_manager: &mut TabManager) {
    use egui::ScrollArea;

    let available_height = ui.available_height();
    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .max_height(available_height)
        .show(ui, |ui| {
            if let Some(ref cart_data) = tab_manager.cartridge_data {
                // Header
                ui.heading(format!("📦 {} Cartridge Information", cart_data.system_name));
                ui.separator();
                ui.add_space(10.0);

                // Mount Status Section
                ui.heading("Mount Status");
                ui.add_space(5.0);

                // Find the cartridge mount point from mount_info
                // Note: SMS uses lowercase "cartridge" ID, others use "Cartridge"
                let cartridge_mount = tab_manager
                    .mount_info
                    .iter()
                    .find(|m| m.id.eq_ignore_ascii_case("Cartridge"));

                if let Some(mount) = cartridge_mount {
                    egui::Grid::new("inspector_cart_mount_grid")
                        .num_columns(2)
                        .spacing([40.0, 8.0])
                        .striped(true)
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new("Slot:").strong());
                            ui.label(&mount.name);
                            ui.end_row();

                            ui.label(egui::RichText::new("Status:").strong());
                            if mount.mounted_file.is_some() {
                                ui.label(
                                    egui::RichText::new("✅ Mounted")
                                        .color(egui::Color32::from_rgb(100, 200, 100)),
                                );
                            } else {
                                ui.label(
                                    egui::RichText::new("⚠️ Empty")
                                        .color(egui::Color32::from_rgb(200, 200, 100)),
                                );
                            }
                            ui.end_row();

                            if let Some(ref file_path) = mount.mounted_file {
                                let filename = std::path::Path::new(file_path)
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or(file_path);

                                ui.label(egui::RichText::new("File:").strong());
                                ui.label(
                                    egui::RichText::new(filename)
                                        .monospace()
                                        .color(egui::Color32::from_rgb(100, 200, 100)),
                                );
                                ui.end_row();

                                if filename != file_path {
                                    ui.label("");
                                    ui.label(
                                        egui::RichText::new(file_path)
                                            .weak()
                                            .italics()
                                            .size(10.0),
                                    );
                                    ui.end_row();
                                }
                            }

                            ui.label(egui::RichText::new("Accepted:").strong());
                            ui.label(
                                egui::RichText::new(mount.extensions.join(", "))
                                    .monospace()
                                    .size(12.0),
                            );
                            ui.end_row();
                        });
                }

                ui.add_space(15.0);
                ui.separator();
                ui.add_space(10.0);

                // ROM Information
                ui.heading("ROM Information");
                ui.add_space(5.0);

                egui::Grid::new("inspector_cart_rom_grid")
                    .num_columns(2)
                    .spacing([40.0, 8.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("CRC32:").strong());
                        ui.monospace(format!("0x{:08X}", cart_data.crc32));
                        ui.end_row();

                        ui.label(egui::RichText::new("Size:").strong());
                        ui.label(format!(
                            "{} KB ({} bytes)",
                            cart_data.rom_size / 1024,
                            cart_data.rom_size
                        ));
                        ui.end_row();
                    });

                // NES-specific information (if available)
                if cart_data.nes_mapper.is_some() {
                    ui.add_space(15.0);
                    ui.separator();
                    ui.add_space(10.0);

                    ui.heading("NES Mapper Configuration");
                    ui.add_space(5.0);

                    egui::Grid::new("inspector_cart_nes_mapper_grid")
                        .num_columns(2)
                        .spacing([40.0, 8.0])
                        .striped(true)
                        .show(ui, |ui| {
                            if let Some(mapper) = cart_data.nes_mapper {
                                ui.label(egui::RichText::new("Mapper:").strong());
                                if let Some(submapper) = cart_data.nes_submapper {
                                    if submapper > 0 {
                                        ui.label(format!(
                                            "{} (Mapper {}, Submapper {})",
                                            cart_data.nes_mapper_name.as_deref().unwrap_or("Unknown"),
                                            mapper,
                                            submapper
                                        ));
                                    } else {
                                        ui.label(format!(
                                            "{} ({})",
                                            cart_data.nes_mapper_name.as_deref().unwrap_or("Unknown"),
                                            mapper
                                        ));
                                    }
                                } else {
                                    ui.label(format!(
                                        "{} ({})",
                                        cart_data.nes_mapper_name.as_deref().unwrap_or("Unknown"),
                                        mapper
                                    ));
                                }
                                ui.end_row();
                            }

                            if let Some(ref mirroring) = cart_data.nes_mirroring {
                                ui.label(egui::RichText::new("Mirroring:").strong());
                                ui.label(mirroring);
                                ui.end_row();
                            }

                            if let Some(ref timing) = cart_data.nes_timing {
                                ui.label(egui::RichText::new("Timing:").strong());
                                ui.label(timing);
                                ui.end_row();
                            }

                            if let Some(prg_size) = cart_data.nes_prg_size {
                                ui.label(egui::RichText::new("PRG ROM:").strong());
                                ui.label(format!("{} KB ({} bytes)", prg_size / 1024, prg_size));
                                ui.end_row();
                            }

                            if let Some(chr_size) = cart_data.nes_chr_size {
                                ui.label(egui::RichText::new("CHR ROM:").strong());
                                if chr_size > 0 {
                                    ui.label(format!("{} KB ({} bytes)", chr_size / 1024, chr_size));
                                } else {
                                    ui.label("CHR-RAM (no CHR ROM)");
                                }
                                ui.end_row();
                            }

                            if let Some(ref board) = cart_data.nes_board_name {
                                ui.label(egui::RichText::new("Board:").strong());
                                ui.label(board);
                                ui.end_row();
                            }
                        });

                    // Database Overrides Section (NES-specific)
                    if cart_data.nes_db_mapper_override || cart_data.nes_db_mirroring_override {
                        ui.add_space(15.0);
                        ui.separator();
                        ui.add_space(10.0);

                        ui.heading("ROM Database Overrides");
                        ui.add_space(5.0);
                        ui.label(
                            egui::RichText::new(
                                "⚠ This ROM has known incorrect header information",
                            )
                            .color(egui::Color32::from_rgb(255, 200, 100)),
                        );
                        ui.add_space(5.0);

                        egui::Grid::new("inspector_cart_nes_db_grid")
                            .num_columns(3)
                            .spacing([20.0, 8.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new("Property").strong());
                                ui.label(egui::RichText::new("Header Value").strong());
                                ui.label(egui::RichText::new("Corrected Value").strong());
                                ui.end_row();

                                if cart_data.nes_db_mapper_override {
                                    ui.label("Mapper:");
                                    if let (Some(h_mapper), Some(h_submapper)) = (
                                        cart_data.nes_header_mapper,
                                        cart_data.nes_header_submapper,
                                    ) {
                                        if h_submapper > 0 {
                                            ui.label(format!("{}.{}", h_mapper, h_submapper));
                                        } else {
                                            ui.label(format!("{}", h_mapper));
                                        }
                                    } else {
                                        ui.label("?");
                                    }

                                    if let (Some(mapper), Some(submapper)) =
                                        (cart_data.nes_mapper, cart_data.nes_submapper)
                                    {
                                        if submapper > 0 {
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "{}.{} ✓",
                                                    mapper, submapper
                                                ))
                                                .color(egui::Color32::from_rgb(100, 255, 100)),
                                            );
                                        } else {
                                            ui.label(
                                                egui::RichText::new(format!("{} ✓", mapper))
                                                    .color(egui::Color32::from_rgb(100, 255, 100)),
                                            );
                                        }
                                    }
                                    ui.end_row();
                                }

                                if cart_data.nes_db_mirroring_override {
                                    ui.label("Mirroring:");
                                    if let Some(ref h_mirroring) = cart_data.nes_header_mirroring {
                                        ui.label(h_mirroring);
                                    } else {
                                        ui.label("?");
                                    }
                                    if let Some(ref mirroring) = cart_data.nes_mirroring {
                                        ui.label(
                                            egui::RichText::new(format!("{} ✓", mirroring))
                                                .color(egui::Color32::from_rgb(100, 255, 100)),
                                        );
                                    }
                                    ui.end_row();
                                }
                            });

                        ui.add_space(10.0);
                        ui.label(
                            egui::RichText::new(
                                "Values shown above are from the ROM database and override the iNES header.",
                            )
                            .weak()
                            .italics(),
                        );
                    } else {
                        ui.add_space(15.0);
                        ui.separator();
                        ui.add_space(10.0);

                        ui.heading("Header Information");
                        ui.add_space(5.0);
                        ui.label(
                            egui::RichText::new(
                                "✓ Header information is correct (no database overrides needed)",
                            )
                            .color(egui::Color32::from_rgb(100, 255, 100)),
                        );
                    }

                    ui.add_space(15.0);
                    ui.separator();
                    ui.add_space(10.0);

                    ui.heading("About");
                    ui.add_space(5.0);
                    ui.label(
                        "The CRC32 checksum is calculated from the entire ROM file (including iNES header).",
                    );
                    ui.label(
                        "The ROM database can override incorrect mapper or mirroring values from the header.",
                    );
                    ui.label("See crates/systems/nes/src/rom_db.rs to add new ROM database entries.");
                }

                // SNES-specific information (if available)
                if cart_data.snes_mapping_mode.is_some() {
                    ui.add_space(15.0);
                    ui.separator();
                    ui.add_space(10.0);

                    ui.heading("SNES Cartridge Configuration");
                    ui.add_space(5.0);

                    egui::Grid::new("inspector_cart_snes_config_grid")
                        .num_columns(2)
                        .spacing([40.0, 8.0])
                        .striped(true)
                        .show(ui, |ui| {
                            if let Some(ref mapping_mode) = cart_data.snes_mapping_mode {
                                ui.label(egui::RichText::new("Mapping Mode:").strong());
                                ui.label(mapping_mode);
                                ui.end_row();
                            }

                            if let Some(ref chip_type) = cart_data.snes_chip_type {
                                ui.label(egui::RichText::new("Enhancement Chip:").strong());
                                ui.label(chip_type);
                                ui.end_row();
                            }

                            if let Some(has_smc) = cart_data.snes_has_smc_header {
                                ui.label(egui::RichText::new("SMC Header:").strong());
                                if has_smc {
                                    ui.label("Present (512 bytes)");
                                } else {
                                    ui.label("None");
                                }
                                ui.end_row();
                            }
                        });

                    ui.add_space(15.0);
                    ui.separator();
                    ui.add_space(10.0);

                    ui.heading("About");
                    ui.add_space(5.0);
                    ui.label(
                        "The CRC32 checksum is calculated from the entire ROM file (including SMC header if present).",
                    );
                    ui.label(
                        "SMC headers are 512-byte copier headers that are automatically detected and skipped during ROM loading.",
                    );
                }
            } else {
                // No cartridge data available
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(egui::RichText::new("📦").size(48.0));
                    ui.add_space(10.0);
                    ui.heading("No Cartridge Loaded");
                    ui.add_space(10.0);
                    ui.label("Load a ROM to see cartridge information");
                });
            }
        });
}

/// Render the GBA OAM (Object Attribute Memory) tab
fn render_gba_oam_tab(ui: &mut Ui, tab_manager: &TabManager) {
    use egui::ScrollArea;

    ui.heading("GBA OAM (Object Attribute Memory)");
    ui.separator();

    if let Some(SystemTileData::GBA(ref data)) = tab_manager.system_tile_data {
        // Display basic OAM info
        ui.label(format!("OAM Size: {} bytes (128 sprites)", data.oam.len()));
        ui.separator();

        // Display sprite information
        ui.label("Sprite OAM Entries:");

        ScrollArea::vertical().max_height(500.0).show(ui, |ui| {
            use egui_extras::{Column, TableBuilder};

            TableBuilder::new(ui)
                .striped(true)
                .column(Column::auto().at_least(40.0)) // Index
                .column(Column::auto().at_least(60.0)) // Y
                .column(Column::auto().at_least(60.0)) // X
                .column(Column::auto().at_least(80.0)) // Tile
                .column(Column::auto().at_least(120.0)) // Size
                .column(Column::auto().at_least(100.0)) // Flags
                .header(20.0, |mut header| {
                    header.col(|ui| {
                        ui.strong("#");
                    });
                    header.col(|ui| {
                        ui.strong("Y");
                    });
                    header.col(|ui| {
                        ui.strong("X");
                    });
                    header.col(|ui| {
                        ui.strong("Tile");
                    });
                    header.col(|ui| {
                        ui.strong("Size");
                    });
                    header.col(|ui| {
                        ui.strong("Flags");
                    });
                })
                .body(|mut body| {
                    // Each OAM entry is 8 bytes
                    for sprite_idx in 0..128 {
                        let offset = sprite_idx * 8;
                        if offset + 5 < data.oam.len() {
                            let attr0 =
                                u16::from_le_bytes([data.oam[offset], data.oam[offset + 1]]);
                            let attr1 =
                                u16::from_le_bytes([data.oam[offset + 2], data.oam[offset + 3]]);
                            let attr2 =
                                u16::from_le_bytes([data.oam[offset + 4], data.oam[offset + 5]]);

                            let y = (attr0 & 0xFF) as u8;
                            let x = attr1 & 0x1FF;
                            let tile_num = attr2 & 0x3FF;

                            // Decode size (depends on shape and size bits)
                            let shape = (attr0 >> 14) & 0x3;
                            let size = (attr1 >> 14) & 0x3;
                            let size_str = match (shape, size) {
                                (0, 0) => "8x8",
                                (0, 1) => "16x16",
                                (0, 2) => "32x32",
                                (0, 3) => "64x64",
                                (1, 0) => "16x8",
                                (1, 1) => "32x8",
                                (1, 2) => "32x16",
                                (1, 3) => "64x32",
                                (2, 0) => "8x16",
                                (2, 1) => "8x32",
                                (2, 2) => "16x32",
                                (2, 3) => "32x64",
                                _ => "?",
                            };

                            let mode = (attr0 >> 8) & 0x3;
                            let mode_str = match mode {
                                0 => "Normal",
                                1 => "Semi-Transparent",
                                2 => "OBJ Window",
                                3 => "Prohibited",
                                _ => "?",
                            };

                            let palette = if attr0 & (1 << 13) != 0 {
                                "256-color"
                            } else {
                                &format!("16-color/{}", (attr2 >> 12) & 0xF)
                            };

                            let hflip = if attr1 & (1 << 12) != 0 { "H" } else { "" };
                            let vflip = if attr1 & (1 << 13) != 0 { "V" } else { "" };
                            let flip = if !hflip.is_empty() || !vflip.is_empty() {
                                format!("{}{}", hflip, vflip)
                            } else {
                                "-".to_string()
                            };

                            body.row(18.0, |mut row| {
                                row.col(|ui| {
                                    ui.label(format!("{}", sprite_idx));
                                });
                                row.col(|ui| {
                                    ui.label(format!("{}", y));
                                });
                                row.col(|ui| {
                                    ui.label(format!("{}", x));
                                });
                                row.col(|ui| {
                                    ui.label(format!("${:03X}", tile_num));
                                });
                                row.col(|ui| {
                                    ui.label(size_str);
                                });
                                row.col(|ui| {
                                    ui.label(format!("{} {} Flip:{}", mode_str, palette, flip));
                                });
                            });
                        }
                    }
                });
        });
    } else {
        ui.label("No GBA system data available");
    }
}

/// Render the GBA BG Layers tab
fn render_gba_bg_layers_tab(ui: &mut Ui, tab_manager: &TabManager) {
    ui.heading("GBA Background Layers");
    ui.separator();

    if let Some(SystemTileData::GBA(ref data)) = tab_manager.system_tile_data {
        // Display DISPCNT
        ui.label(format!("DISPCNT: ${:04X}", data.dispcnt));

        let bg_mode = data.dispcnt & 0x7;
        ui.label(format!("BG Mode: {}", bg_mode));

        // Which layers are enabled
        ui.label("Enabled Layers:");
        ui.horizontal(|ui| {
            for i in 0..4 {
                let enabled = (data.dispcnt & (1 << (8 + i))) != 0;
                if enabled {
                    ui.label(format!("BG{}", i));
                }
            }
            if data.dispcnt & (1 << 12) != 0 {
                ui.label("OBJ");
            }
        });

        ui.separator();

        // Display each BG layer configuration
        let bg_cnts = [data.bg0cnt, data.bg1cnt, data.bg2cnt, data.bg3cnt];

        for (i, &bgcnt) in bg_cnts.iter().enumerate() {
            ui.collapsing(format!("BG{} Configuration", i), |ui| {
                ui.label(format!("BGxCNT: ${:04X}", bgcnt));

                let priority = bgcnt & 0x3;
                let char_base = ((bgcnt >> 2) & 0x3) * 0x4000;
                let mosaic = (bgcnt >> 6) & 0x1;
                let palette_mode = if (bgcnt >> 7) & 0x1 != 0 {
                    "256-color"
                } else {
                    "16-color"
                };
                let screen_base = ((bgcnt >> 8) & 0x1F) * 0x800;
                let screen_size = (bgcnt >> 14) & 0x3;

                ui.label(format!("Priority: {}", priority));
                ui.label(format!("Character Base: ${:05X}", char_base));
                ui.label(format!("Screen Base: ${:05X}", screen_base));
                ui.label(format!("Palette Mode: {}", palette_mode));
                ui.label(format!("Screen Size: {}", screen_size));
                ui.label(format!(
                    "Mosaic: {}",
                    if mosaic != 0 { "Yes" } else { "No" }
                ));

                // Scroll position
                let (scroll_x, scroll_y) = data.bg_scroll[i];
                ui.label(format!("Scroll: X={}, Y={}", scroll_x, scroll_y));
            });
        }

        ui.separator();

        // Color effects
        ui.collapsing("Color Special Effects", |ui| {
            ui.label(format!("BLDCNT: ${:04X}", data.bldcnt));
            ui.label(format!("BLDALPHA: ${:04X}", data.bldalpha));

            let effect = (data.bldcnt >> 6) & 0x3;
            let effect_str = match effect {
                0 => "None",
                1 => "Alpha Blending",
                2 => "Brightness Increase",
                3 => "Brightness Decrease",
                _ => "?",
            };
            ui.label(format!("Effect Mode: {}", effect_str));

            if effect == 1 {
                let eva = data.bldalpha & 0x1F;
                let evb = (data.bldalpha >> 8) & 0x1F;
                ui.label(format!("EVA (1st target): {}/16", eva));
                ui.label(format!("EVB (2nd target): {}/16", evb));
            }
        });
    } else {
        ui.label("No GBA system data available");
    }
}

/// Render the PS1 GPU inspector tab
fn render_ps1_gpu_tab(ui: &mut Ui, tab_manager: &mut TabManager) {
    use egui::ScrollArea;

    let available_height = ui.available_height();
    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .max_height(available_height)
        .show(ui, |ui| {
            if let Some(ref data) = tab_manager.ps1_gpu_data {
                // Header
                ui.heading("🎮 PS1 GPU Inspector");
                ui.separator();
                ui.add_space(10.0);

                // GPUSTAT register
                ui.heading("GPUSTAT Register");
                ui.add_space(5.0);

                egui::Grid::new("inspector_ps1_gpustat_grid")
                    .num_columns(2)
                    .spacing([40.0, 8.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("GPUSTAT:").strong());
                        ui.label(format!("0x{:08X}", data.gpustat));
                        ui.end_row();

                        ui.label(egui::RichText::new("IRQ:").strong());
                        ui.label(if data.irq {
                            "✓ Active"
                        } else {
                            "✗ Inactive"
                        });
                        ui.end_row();
                    });

                ui.add_space(15.0);
                ui.separator();
                ui.add_space(10.0);

                // Display Configuration
                ui.heading("Display Configuration");
                ui.add_space(5.0);

                egui::Grid::new("inspector_ps1_display_grid")
                    .num_columns(2)
                    .spacing([40.0, 8.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("VRAM Start:").strong());
                        ui.label(format!(
                            "({}, {})",
                            data.display_vram_x, data.display_vram_y
                        ));
                        ui.end_row();

                        ui.label(egui::RichText::new("H Range:").strong());
                        ui.label(format!(
                            "{} - {}",
                            data.display_horiz_start, data.display_horiz_end
                        ));
                        ui.end_row();

                        ui.label(egui::RichText::new("V Range:").strong());
                        ui.label(format!(
                            "{} - {}",
                            data.display_vert_start, data.display_vert_end
                        ));
                        ui.end_row();

                        ui.label(egui::RichText::new("H Resolution:").strong());
                        ui.label(&data.hres);
                        ui.end_row();

                        ui.label(egui::RichText::new("V Resolution:").strong());
                        ui.label(&data.vres);
                        ui.end_row();

                        ui.label(egui::RichText::new("Video Standard:").strong());
                        ui.label(if data.is_pal { "PAL" } else { "NTSC" });
                        ui.end_row();

                        ui.label(egui::RichText::new("Color Depth:").strong());
                        ui.label(if data.display_24bit {
                            "24-bit"
                        } else {
                            "15-bit"
                        });
                        ui.end_row();

                        ui.label(egui::RichText::new("Interlace:").strong());
                        ui.label(if data.interlace {
                            "✓ Enabled"
                        } else {
                            "✗ Disabled"
                        });
                        ui.end_row();

                        ui.label(egui::RichText::new("Display:").strong());
                        ui.label(if data.display_disabled {
                            "✗ Disabled"
                        } else {
                            "✓ Enabled"
                        });
                        ui.end_row();
                    });

                ui.add_space(15.0);
                ui.separator();
                ui.add_space(10.0);

                // Draw Area
                ui.heading("Draw Area");
                ui.add_space(5.0);

                egui::Grid::new("inspector_ps1_draw_area_grid")
                    .num_columns(2)
                    .spacing([40.0, 8.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Top-Left:").strong());
                        ui.label(format!("({}, {})", data.draw_area_left, data.draw_area_top));
                        ui.end_row();

                        ui.label(egui::RichText::new("Bottom-Right:").strong());
                        ui.label(format!(
                            "({}, {})",
                            data.draw_area_right, data.draw_area_bottom
                        ));
                        ui.end_row();

                        ui.label(egui::RichText::new("Draw Offset:").strong());
                        ui.label(format!("({}, {})", data.draw_offset_x, data.draw_offset_y));
                        ui.end_row();
                    });

                ui.add_space(15.0);
                ui.separator();
                ui.add_space(10.0);

                // Texture Settings
                ui.heading("Texture Settings");
                ui.add_space(5.0);

                egui::Grid::new("inspector_ps1_texture_grid")
                    .num_columns(2)
                    .spacing([40.0, 8.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Texpage Base:").strong());
                        ui.label(format!("({}, {})", data.texpage_x, data.texpage_y));
                        ui.end_row();

                        ui.label(egui::RichText::new("Texture Depth:").strong());
                        ui.label(&data.tex_depth);
                        ui.end_row();

                        ui.label(egui::RichText::new("Semi-Transparency:").strong());
                        ui.label(&data.semi_transparency);
                        ui.end_row();

                        ui.label(egui::RichText::new("Dithering:").strong());
                        ui.label(if data.dithering {
                            "✓ Enabled"
                        } else {
                            "✗ Disabled"
                        });
                        ui.end_row();

                        ui.label(egui::RichText::new("Set Mask Bit:").strong());
                        ui.label(if data.set_mask_bit {
                            "✓ Yes"
                        } else {
                            "✗ No"
                        });
                        ui.end_row();

                        ui.label(egui::RichText::new("Check Mask Bit:").strong());
                        ui.label(if data.check_mask_bit {
                            "✓ Yes"
                        } else {
                            "✗ No"
                        });
                        ui.end_row();
                    });

                ui.add_space(10.0);

                // Texture Window (collapsible)
                egui::CollapsingHeader::new("Texture Window")
                    .default_open(false)
                    .show(ui, |ui| {
                        egui::Grid::new("inspector_ps1_texwindow_grid")
                            .num_columns(2)
                            .spacing([40.0, 8.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new("Mask X:").strong());
                                ui.label(format!("0x{:02X}", data.tex_window_mask_x));
                                ui.end_row();

                                ui.label(egui::RichText::new("Mask Y:").strong());
                                ui.label(format!("0x{:02X}", data.tex_window_mask_y));
                                ui.end_row();

                                ui.label(egui::RichText::new("Offset X:").strong());
                                ui.label(format!("0x{:02X}", data.tex_window_offset_x));
                                ui.end_row();

                                ui.label(egui::RichText::new("Offset Y:").strong());
                                ui.label(format!("0x{:02X}", data.tex_window_offset_y));
                                ui.end_row();
                            });
                    });

                ui.add_space(15.0);
                ui.separator();
                ui.add_space(10.0);

                // Timing
                ui.heading("Timing");
                ui.add_space(5.0);

                egui::Grid::new("inspector_ps1_timing_grid")
                    .num_columns(2)
                    .spacing([40.0, 8.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Scanline:").strong());
                        ui.label(format!("{}", data.scanline));
                        ui.end_row();

                        ui.label(egui::RichText::new("VBlank:").strong());
                        ui.label(if data.in_vblank {
                            "✓ In VBlank"
                        } else {
                            "✗ Active"
                        });
                        ui.end_row();
                    });

                ui.add_space(15.0);
                ui.separator();
                ui.add_space(10.0);

                // GPUSTAT bit breakdown (collapsible)
                egui::CollapsingHeader::new("GPUSTAT Bit Breakdown")
                    .default_open(false)
                    .show(ui, |ui| {
                        let s = data.gpustat;
                        egui::Grid::new("inspector_ps1_gpustat_bits_grid")
                            .num_columns(2)
                            .spacing([40.0, 8.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.label("Bits 0-3: Texture page X base");
                                ui.label(format!("{} (N*64)", s & 0xF));
                                ui.end_row();

                                ui.label("Bit 4: Texture page Y base");
                                ui.label(format!("{} (N*256)", (s >> 4) & 1));
                                ui.end_row();

                                ui.label("Bits 5-6: Semi-transparency");
                                ui.label(match (s >> 5) & 3 {
                                    0 => "B/2+F/2",
                                    1 => "B+F",
                                    2 => "B-F",
                                    3 => "B+F/4",
                                    _ => unreachable!(),
                                });
                                ui.end_row();

                                ui.label("Bits 7-8: Texture depth");
                                ui.label(match (s >> 7) & 3 {
                                    0 => "4-bit CLUT",
                                    1 => "8-bit CLUT",
                                    2 => "15-bit direct",
                                    3 => "Reserved",
                                    _ => unreachable!(),
                                });
                                ui.end_row();

                                ui.label("Bit 9: Dither 24→15 bit");
                                ui.label(if (s >> 9) & 1 != 0 {
                                    "✓ On"
                                } else {
                                    "✗ Off"
                                });
                                ui.end_row();

                                ui.label("Bit 10: Drawing to display");
                                ui.label(if (s >> 10) & 1 != 0 {
                                    "✓ Allowed"
                                } else {
                                    "✗ Not allowed"
                                });
                                ui.end_row();

                                ui.label("Bit 11: Set mask bit");
                                ui.label(if (s >> 11) & 1 != 0 {
                                    "✓ Yes"
                                } else {
                                    "✗ No"
                                });
                                ui.end_row();

                                ui.label("Bit 12: Check mask bit");
                                ui.label(if (s >> 12) & 1 != 0 {
                                    "✓ Yes"
                                } else {
                                    "✗ No"
                                });
                                ui.end_row();

                                ui.label("Bit 13: Interlace field");
                                ui.label(if (s >> 13) & 1 != 0 { "Odd" } else { "Even" });
                                ui.end_row();

                                ui.label("Bit 14: Reverse flag");
                                ui.label(format!("{}", (s >> 14) & 1));
                                ui.end_row();

                                ui.label("Bit 15: Texture disable");
                                ui.label(if (s >> 15) & 1 != 0 {
                                    "✓ Disabled"
                                } else {
                                    "✗ Enabled"
                                });
                                ui.end_row();

                                ui.label("Bits 17-18: H resolution");
                                ui.label(match (s >> 17) & 3 {
                                    0 => "256",
                                    1 => "320",
                                    2 => "512",
                                    3 => "640",
                                    _ => unreachable!(),
                                });
                                ui.end_row();

                                ui.label("Bit 19: V resolution");
                                ui.label(if (s >> 19) & 1 != 0 { "480" } else { "240" });
                                ui.end_row();

                                ui.label("Bit 20: Video mode");
                                ui.label(if (s >> 20) & 1 != 0 { "PAL" } else { "NTSC" });
                                ui.end_row();

                                ui.label("Bit 21: Color depth");
                                ui.label(if (s >> 21) & 1 != 0 {
                                    "24-bit"
                                } else {
                                    "15-bit"
                                });
                                ui.end_row();

                                ui.label("Bit 22: Vertical interlace");
                                ui.label(if (s >> 22) & 1 != 0 {
                                    "✓ On"
                                } else {
                                    "✗ Off"
                                });
                                ui.end_row();

                                ui.label("Bit 23: Display enable");
                                ui.label(if (s >> 23) & 1 != 0 {
                                    "✗ Disabled"
                                } else {
                                    "✓ Enabled"
                                });
                                ui.end_row();

                                ui.label("Bit 24: IRQ");
                                ui.label(if (s >> 24) & 1 != 0 {
                                    "✓ Active"
                                } else {
                                    "✗ Inactive"
                                });
                                ui.end_row();

                                ui.label("Bit 25: DMA / Data request");
                                ui.label(format!("{}", (s >> 25) & 1));
                                ui.end_row();

                                ui.label("Bit 26: Ready for CMD");
                                ui.label(if (s >> 26) & 1 != 0 {
                                    "✓ Ready"
                                } else {
                                    "✗ Busy"
                                });
                                ui.end_row();

                                ui.label("Bit 27: Ready for VRAM");
                                ui.label(if (s >> 27) & 1 != 0 {
                                    "✓ Ready"
                                } else {
                                    "✗ Busy"
                                });
                                ui.end_row();

                                ui.label("Bit 28: Ready for DMA");
                                ui.label(if (s >> 28) & 1 != 0 {
                                    "✓ Ready"
                                } else {
                                    "✗ Busy"
                                });
                                ui.end_row();

                                ui.label("Bits 29-30: DMA direction");
                                ui.label(match (s >> 29) & 3 {
                                    0 => "Off",
                                    1 => "FIFO",
                                    2 => "CPU→GP0",
                                    3 => "VRAM→CPU",
                                    _ => unreachable!(),
                                });
                                ui.end_row();

                                ui.label("Bit 31: Interlace (odd line)");
                                ui.label(format!("{}", (s >> 31) & 1));
                                ui.end_row();
                            });
                    });

                ui.add_space(10.0);
            } else {
                // No GPU data available
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(egui::RichText::new("🎮").size(48.0));
                    ui.add_space(10.0);
                    ui.heading("No GPU Data Available");
                    ui.add_space(10.0);
                    ui.label("Load a PS1 game to see GPU state information");
                });
            }
        });
}

/// Render the NES Sprite 0 Hit debugger/configuration tab.
///
/// Shows the current sprite 0 hit status (live, each frame) and lets the user
/// tweak the three configurable knobs of the hit-detection algorithm.  Changes
/// are dispatched as `DebugAction::SetNesPpuConfig` so main.rs can forward them
/// to the running NES system.
fn render_nes_sprite0_tab(ui: &mut Ui, tab_manager: &mut TabManager) {
    use crate::egui_ui::tabs::DebugAction;
    use egui::ScrollArea;

    let available_height = ui.available_height();
    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .max_height(available_height)
        .show(ui, |ui| {
            // ── Live status ─────────────────────────────────────────────────
            if let Some(crate::egui_ui::SystemTileData::NES(ref nes)) =
                tab_manager.system_tile_data
            {
                // Sync the local config copy from the emulator (read-only snapshot).
                // We only overwrite if the user hasn't already made a local edit this frame.
                let emulator_config = nes.sprite0_config.clone();
                if tab_manager.nes_sprite0_config != emulator_config
                    && tab_manager.pending_debug_action.is_none()
                {
                    tab_manager.nes_sprite0_config = emulator_config;
                }

                let status = &nes.sprite0_status;

                ui.heading("🎯 Sprite 0 Hit Debugger");
                ui.separator();
                ui.add_space(6.0);

                // Status panel
                ui.heading("Current Frame Status");
                ui.add_space(4.0);
                egui::Grid::new("nes_sprite0_status_grid")
                    .num_columns(2)
                    .spacing([40.0, 6.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Hit flag active:").strong());
                        let hit_text = if status.hit_active {
                            egui::RichText::new("✅ SET").color(egui::Color32::GREEN)
                        } else {
                            egui::RichText::new("❌ CLEAR").color(egui::Color32::GRAY)
                        };
                        ui.label(hit_text);
                        ui.end_row();

                        ui.label(egui::RichText::new("Last hit scanline:").strong());
                        ui.label(match status.last_hit_scanline {
                            Some(sl) => format!("{sl}"),
                            None => "—".to_string(),
                        });
                        ui.end_row();

                        ui.label(egui::RichText::new("Last hit dot:").strong());
                        ui.label(match status.last_hit_dot {
                            Some(d) => format!("{d}"),
                            None => "—".to_string(),
                        });
                        ui.end_row();

                        ui.label(egui::RichText::new("Pending hit:").strong());
                        ui.label(if status.pending {
                            match status.pending_pos {
                                Some((sl, x)) => {
                                    let fire_dot = (x as isize)
                                        .saturating_add(1)
                                        .saturating_add(
                                            tab_manager.nes_sprite0_config.hit_dot_offset
                                                as isize,
                                        )
                                        .max(0);
                                    format!("scanline {sl}, x={x} (fires at dot {fire_dot})")
                                }
                                None => "yes (unknown position)".to_string(),
                            }
                        } else {
                            "none".to_string()
                        });
                        ui.end_row();
                    });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(egui::RichText::new("🎯").size(48.0));
                    ui.add_space(10.0);
                    ui.heading("No NES Data");
                    ui.add_space(10.0);
                    ui.label("Load a NES ROM to use this tab.");
                });
                return;
            }

            // ── Configuration ────────────────────────────────────────────────
            ui.heading("⚙️ Hit Detection Configuration");
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Adjust these options to debug games with sprite 0 hit issues \
                     (e.g. Bee 52, Battletoads).  Changes take effect immediately.",
                )
                .weak(),
            );
            ui.add_space(8.0);

            let mut cfg = tab_manager.nes_sprite0_config.clone();
            let mut changed = false;

            // — VBlank early clear ———————————————————————————————————————
            ui.group(|ui| {
                ui.label(egui::RichText::new("VBlank early clear").strong());
                ui.add_space(2.0);
                ui.label(
                    "When ON (default), the sprite 0 hit flag is cleared at the start of VBlank \
                     (scanline 241, dot 1) in addition to the hardware-accurate clear on the \
                     pre-render scanline.  This prevents Battletoads from reading a stale hit \
                     flag from the previous frame.  Toggle OFF to test hardware-accurate behaviour.",
                );
                ui.add_space(4.0);
                if ui
                    .checkbox(&mut cfg.vblank_early_clear, "Clear at VBlank start (default: ON)")
                    .changed()
                {
                    changed = true;
                }
            });

            ui.add_space(8.0);

            // — Dot offset ———————————————————————————————————————————————
            ui.group(|ui| {
                ui.label(egui::RichText::new("Hit timing offset (dots)").strong());
                ui.add_space(2.0);
                ui.label(
                    "Shifts the dot at which the hit flag is set relative to the \
                     hardware-accurate value of dot = sprite_x + 1.  Default: 0.  \
                     Increase if the hit fires too early; decrease if too late.",
                );
                ui.add_space(4.0);
                let mut offset_i32 = cfg.hit_dot_offset as i32;
                if ui
                    .add(
                        egui::Slider::new(&mut offset_i32, -4..=4)
                            .text("dots")
                            .clamping(egui::SliderClamping::Always),
                    )
                    .changed()
                {
                    cfg.hit_dot_offset = offset_i32 as i8;
                    changed = true;
                }
            });

            ui.add_space(8.0);

            // — Left column suppression ——————————————————————————————————
            ui.group(|ui| {
                ui.label(egui::RichText::new("Left-column suppression").strong());
                ui.add_space(2.0);
                ui.label(
                    "When ON (default, hardware-accurate), sprite 0 hits are suppressed \
                     in pixels 0–7 if either PPUMASK bit 1 (show BG left) or bit 2 \
                     (show sprites left) is clear.  Toggle OFF to bypass this for debugging.",
                );
                ui.add_space(4.0);
                if ui
                    .checkbox(
                        &mut cfg.left_col_suppression,
                        "Suppress hits in left 8 pixels when clipping active (default: ON)",
                    )
                    .changed()
                {
                    changed = true;
                }
            });

            if changed {
                tab_manager.nes_sprite0_config = cfg.clone();
                tab_manager.pending_debug_action = Some(DebugAction::SetNesPpuConfig(cfg));
            }

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(4.0);

            // Reference / help text
            ui.label(
                egui::RichText::new(
                    "Reference: https://www.nesdev.org/wiki/PPU_OAM#Sprite_zero_hits",
                )
                .weak()
                .small(),
            );
            ui.label(
                egui::RichText::new(
                    "PAL NES: pre-render scanline 311, 312 total scanlines, no odd-frame skip.",
                )
                .weak()
                .small(),
            );
        });
}

/// Render the C64 VIC-II inspector tab
fn render_c64_vic_tab(ui: &mut Ui, tab_manager: &TabManager) {
    use egui::ScrollArea;

    // C64 hardware color palette (VICE-style, RGBA 0xRRGGBB)
    let palette: [u32; 16] = [
        0x000000, // 0: Black
        0xFFFFFF, // 1: White
        0x880000, // 2: Red
        0xAAFFEE, // 3: Cyan
        0xCC44CC, // 4: Purple
        0x00CC55, // 5: Green
        0x0000AA, // 6: Blue
        0xEEEE77, // 7: Yellow
        0xDD8855, // 8: Orange
        0x664400, // 9: Brown
        0xFF7777, // 10: Light Red
        0x333333, // 11: Dark Grey
        0x777777, // 12: Medium Grey
        0xAAFF66, // 13: Light Green
        0x0088FF, // 14: Light Blue
        0xBBBBBB, // 15: Light Grey
    ];
    let color_names = [
        "Black",
        "White",
        "Red",
        "Cyan",
        "Purple",
        "Green",
        "Blue",
        "Yellow",
        "Orange",
        "Brown",
        "Light Red",
        "Dark Grey",
        "Med. Grey",
        "Light Green",
        "Light Blue",
        "Light Grey",
    ];

    let available_height = ui.available_height();
    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .max_height(available_height)
        .show(ui, |ui| {
            if let Some(crate::egui_ui::SystemTileData::C64(data)) =
                tab_manager.system_tile_data.as_ref()
            {
                let r = &data.vic_regs;

                ui.heading("📺 VIC-II State");
                ui.separator();
                ui.add_space(6.0);

                // ---- Timing ----
                egui::CollapsingHeader::new("⏱ Timing")
                    .default_open(true)
                    .show(ui, |ui| {
                        let raster_irq_lo = r[0x12] as u32;
                        let raster_irq_hi = ((r[0x11] >> 7) & 1) as u32;
                        let raster_irq = raster_irq_lo | (raster_irq_hi << 8);

                        egui::Grid::new("vic_timing_grid")
                            .num_columns(2)
                            .spacing([20.0, 4.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong("Raster line:");
                                ui.monospace(format!("{}", data.raster_line));
                                ui.end_row();
                                ui.strong("IRQ raster:");
                                ui.monospace(format!("{} (${:X})", raster_irq, raster_irq));
                                ui.end_row();
                                ui.strong("Cycles:");
                                ui.monospace(format!("{}", data.total_cycles));
                                ui.end_row();
                            });
                    });

                ui.add_space(4.0);

                // ---- Display mode ----
                egui::CollapsingHeader::new("🖥 Display Mode")
                    .default_open(true)
                    .show(ui, |ui| {
                        let d011 = r[0x11];
                        let d016 = r[0x16];
                        let den = d011 & 0x10 != 0;
                        let bmm = d011 & 0x20 != 0; // Bitmap mode
                        let ecm = d011 & 0x40 != 0; // Extended color mode
                        let mcm = d016 & 0x10 != 0; // Multicolor mode
                        let rsel = d011 & 0x08 != 0; // 25/24 rows
                        let csel = d016 & 0x08 != 0; // 40/38 cols
                        let yscroll = d011 & 0x07;
                        let xscroll = d016 & 0x07;

                        let mode_name = match (ecm, bmm, mcm) {
                            (false, false, false) => "Standard Character",
                            (false, false, true) => "Multicolor Character",
                            (false, true, false) => "Standard Bitmap",
                            (false, true, true) => "Multicolor Bitmap",
                            (true, false, false) => "Extended Background Color",
                            _ => "Invalid",
                        };

                        egui::Grid::new("vic_mode_grid")
                            .num_columns(2)
                            .spacing([20.0, 4.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong("Mode:");
                                ui.label(mode_name);
                                ui.end_row();
                                ui.strong("DEN:");
                                ui.label(if den { "✅ On" } else { "❌ Off" });
                                ui.end_row();
                                ui.strong("ECM:");
                                ui.label(if ecm { "✅" } else { "❌" });
                                ui.end_row();
                                ui.strong("BMM:");
                                ui.label(if bmm { "✅" } else { "❌" });
                                ui.end_row();
                                ui.strong("MCM:");
                                ui.label(if mcm { "✅" } else { "❌" });
                                ui.end_row();
                                ui.strong("RSEL (rows):");
                                ui.label(if rsel { "25" } else { "24" });
                                ui.end_row();
                                ui.strong("CSEL (cols):");
                                ui.label(if csel { "40" } else { "38" });
                                ui.end_row();
                                ui.strong("YSCROLL:");
                                ui.monospace(format!("{}", yscroll));
                                ui.end_row();
                                ui.strong("XSCROLL:");
                                ui.monospace(format!("{}", xscroll));
                                ui.end_row();
                            });
                    });

                ui.add_space(4.0);

                // ---- Colors ----
                egui::CollapsingHeader::new("🎨 Colors")
                    .default_open(true)
                    .show(ui, |ui| {
                        let border_idx = (r[0x20] & 0x0F) as usize;
                        let bg0_idx = (r[0x21] & 0x0F) as usize;
                        let bg1_idx = (r[0x22] & 0x0F) as usize;
                        let bg2_idx = (r[0x23] & 0x0F) as usize;
                        let bg3_idx = (r[0x24] & 0x0F) as usize;

                        let swatch_color = |idx: usize| -> egui::Color32 {
                            let rgb = palette[idx];
                            egui::Color32::from_rgb(
                                ((rgb >> 16) & 0xFF) as u8,
                                ((rgb >> 8) & 0xFF) as u8,
                                (rgb & 0xFF) as u8,
                            )
                        };

                        egui::Grid::new("vic_colors_grid")
                            .num_columns(3)
                            .spacing([12.0, 4.0])
                            .striped(true)
                            .show(ui, |ui| {
                                for (label, idx) in [
                                    ("Border ($D020):", border_idx),
                                    ("BG Color 0 ($D021):", bg0_idx),
                                    ("BG Color 1 ($D022):", bg1_idx),
                                    ("BG Color 2 ($D023):", bg2_idx),
                                    ("BG Color 3 ($D024):", bg3_idx),
                                ] {
                                    ui.strong(label);
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::vec2(18.0, 14.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(rect, 2.0, swatch_color(idx));
                                    ui.painter().rect_stroke(
                                        rect,
                                        2.0,
                                        egui::Stroke::new(1.0_f32, egui::Color32::DARK_GRAY),
                                        egui::StrokeKind::Inside,
                                    );
                                    ui.label(format!("{} ({})", color_names[idx], idx));
                                    ui.end_row();
                                }
                            });

                        ui.add_space(6.0);
                        ui.label("C64 Palette:");
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            for (i, &rgb) in palette.iter().enumerate() {
                                let color = egui::Color32::from_rgb(
                                    ((rgb >> 16) & 0xFF) as u8,
                                    ((rgb >> 8) & 0xFF) as u8,
                                    (rgb & 0xFF) as u8,
                                );
                                let (rect, resp) = ui.allocate_exact_size(
                                    egui::vec2(24.0, 18.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(rect, 2.0, color);
                                ui.painter().rect_stroke(
                                    rect,
                                    2.0,
                                    egui::Stroke::new(1.0_f32, egui::Color32::DARK_GRAY),
                                    egui::StrokeKind::Inside,
                                );
                                resp.on_hover_text(format!("{}: {}", i, color_names[i]));
                            }
                        });
                    });

                ui.add_space(4.0);

                // ---- Memory layout ----
                egui::CollapsingHeader::new("💾 Memory Layout")
                    .default_open(true)
                    .show(ui, |ui| {
                        let d018 = r[0x18];
                        let screen_base = ((d018 >> 4) & 0x0F) as u32 * 0x400;
                        let char_base = ((d018 >> 1) & 0x07) as u32 * 0x800;

                        egui::Grid::new("vic_mem_grid")
                            .num_columns(2)
                            .spacing([20.0, 4.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong("$D018 (Video matrix/char base):");
                                ui.monospace(format!("${:02X}", d018));
                                ui.end_row();
                                ui.strong("Screen memory (within VIC bank):");
                                ui.monospace(format!("${:04X}", screen_base));
                                ui.end_row();
                                ui.strong("Char/bitmap base (within VIC bank):");
                                ui.monospace(format!("${:04X}", char_base));
                                ui.end_row();
                            });
                    });

                ui.add_space(4.0);

                // ---- Sprites ----
                egui::CollapsingHeader::new("👾 Sprites")
                    .default_open(false)
                    .show(ui, |ui| {
                        let sp_enable = r[0x15];
                        let sp_mc = r[0x1C];
                        let sp_exp_x = r[0x1D];
                        let sp_exp_y = r[0x17];
                        let sp_priority = r[0x1B];
                        let sp_sp_coll = r[0x1E];
                        let sp_bg_coll = r[0x1F];

                        egui::Grid::new("vic_sprite_overview")
                            .num_columns(2)
                            .spacing([20.0, 4.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong("Enable ($D015):");
                                ui.monospace(format!("${:02X} ({:08b}b)", sp_enable, sp_enable));
                                ui.end_row();
                                ui.strong("Multicolor ($D01C):");
                                ui.monospace(format!("${:02X}", sp_mc));
                                ui.end_row();
                                ui.strong("X-expand ($D01D):");
                                ui.monospace(format!("${:02X}", sp_exp_x));
                                ui.end_row();
                                ui.strong("Y-expand ($D017):");
                                ui.monospace(format!("${:02X}", sp_exp_y));
                                ui.end_row();
                                ui.strong("Priority ($D01B):");
                                ui.monospace(format!("${:02X}", sp_priority));
                                ui.end_row();
                                ui.strong("SP-SP collision ($D01E):");
                                ui.monospace(format!("${:02X}", sp_sp_coll));
                                ui.end_row();
                                ui.strong("SP-BG collision ($D01F):");
                                ui.monospace(format!("${:02X}", sp_bg_coll));
                                ui.end_row();
                            });

                        ui.add_space(6.0);
                        ui.label("Per-sprite positions:");
                        egui::Grid::new("vic_sprite_pos")
                            .num_columns(5)
                            .spacing([8.0, 4.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong("#");
                                ui.strong("X");
                                ui.strong("Y");
                                ui.strong("En");
                                ui.strong("MC");
                                ui.end_row();
                                let x_msb = r[0x10]; // Sprite X MSBs
                                for i in 0..8_usize {
                                    let xlo = r[i * 2] as u32;
                                    let xhi = ((x_msb >> i) & 1) as u32;
                                    let x = xlo | (xhi << 8);
                                    let y = r[i * 2 + 1];
                                    let enabled = (sp_enable >> i) & 1 != 0;
                                    let multicolor = (sp_mc >> i) & 1 != 0;
                                    ui.label(format!("{}", i));
                                    ui.monospace(format!("{}", x));
                                    ui.monospace(format!("{}", y));
                                    ui.label(if enabled { "✅" } else { "❌" });
                                    ui.label(if multicolor { "MC" } else { "—" });
                                    ui.end_row();
                                }
                            });
                    });

                ui.add_space(4.0);

                // ---- IRQ ----
                egui::CollapsingHeader::new("🔔 IRQ")
                    .default_open(false)
                    .show(ui, |ui| {
                        let irq_flag = r[0x19];
                        let irq_mask = r[0x1A];
                        egui::Grid::new("vic_irq_grid")
                            .num_columns(2)
                            .spacing([20.0, 4.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong("IRQ flags ($D019):");
                                ui.monospace(format!("${:02X}", irq_flag));
                                ui.end_row();
                                ui.strong("IRQ mask ($D01A):");
                                ui.monospace(format!("${:02X}", irq_mask));
                                ui.end_row();
                                ui.strong("Raster IRQ:");
                                ui.label(if irq_mask & 0x01 != 0 {
                                    "enabled"
                                } else {
                                    "disabled"
                                });
                                ui.end_row();
                                ui.strong("Sprite-BG collision IRQ:");
                                ui.label(if irq_mask & 0x02 != 0 {
                                    "enabled"
                                } else {
                                    "disabled"
                                });
                                ui.end_row();
                                ui.strong("Sprite-Sprite collision IRQ:");
                                ui.label(if irq_mask & 0x04 != 0 {
                                    "enabled"
                                } else {
                                    "disabled"
                                });
                                ui.end_row();
                            });
                    });

                ui.add_space(4.0);

                // ---- Raw register dump ----
                egui::CollapsingHeader::new("🔬 Raw VIC-II Registers ($D000–$D02E)")
                    .default_open(false)
                    .show(ui, |ui| {
                        egui::Grid::new("vic_raw_regs")
                            .num_columns(4)
                            .spacing([8.0, 4.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong("Reg");
                                ui.strong("Hex");
                                ui.strong("Dec");
                                ui.strong("Bin");
                                ui.end_row();
                                for (i, &v) in r[..=0x2E].iter().enumerate() {
                                    ui.monospace(format!("$D{:03X}", i));
                                    ui.monospace(format!("${:02X}", v));
                                    ui.monospace(format!("{}", v));
                                    ui.monospace(format!("{:08b}", v));
                                    ui.end_row();
                                }
                            });
                    });
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(egui::RichText::new("📺").size(48.0));
                    ui.add_space(10.0);
                    ui.heading("VIC-II State");
                    ui.add_space(10.0);
                    ui.label("Load a C64 program to inspect the VIC-II video chip.");
                });
            }
        });
}

/// Render the N64 Video Interface (VI) inspector tab.
fn render_n64_vi_tab(ui: &mut Ui, tab_manager: &TabManager) {
    egui::ScrollArea::vertical()
        .id_salt("n64_vi_scroll")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            if let Some(vi) = &tab_manager.n64_vi_data {
                render_n64_vi_content(ui, vi);
            } else {
                ui.centered_and_justified(|ui| {
                    ui.label("Load an N64 ROM to see Video Interface information.");
                });
            }
        });
}

/// Render the C64 SID inspector tab
fn render_c64_sid_tab(ui: &mut Ui, tab_manager: &TabManager) {
    use egui::ScrollArea;

    let available_height = ui.available_height();
    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .max_height(available_height)
        .show(ui, |ui| {
            if let Some(crate::egui_ui::SystemTileData::C64(data)) =
                tab_manager.system_tile_data.as_ref()
            {
                let r = &data.sid_regs;

                ui.heading("🎵 SID State");
                ui.separator();
                ui.add_space(6.0);

                // Helper: decode waveform name
                let waveform_name = |ctrl: u8| -> &'static str {
                    match (ctrl >> 4) & 0x0F {
                        0x00 => "Off",
                        0x01 => "Triangle",
                        0x02 => "Sawtooth",
                        0x04 => "Pulse",
                        0x08 => "Noise",
                        0x03 => "Tri+Saw",
                        0x05 => "Tri+Pulse",
                        0x06 => "Saw+Pulse",
                        0x09 => "Tri+Noise",
                        _ => "Combined",
                    }
                };

                // Voice details
                for voice_idx in 0..3_usize {
                    let base = voice_idx * 7;
                    let freq_lo = r[base] as u16;
                    let freq_hi = r[base + 1] as u16;
                    let freq = (freq_hi << 8) | freq_lo;
                    let pw_lo = r[base + 2] as u16;
                    let pw_hi = (r[base + 3] & 0x0F) as u16;
                    let pw = (pw_hi << 8) | pw_lo;
                    let ctrl = r[base + 4];
                    let ad = r[base + 5];
                    let sr = r[base + 6];
                    let attack = (ad >> 4) & 0x0F;
                    let decay = ad & 0x0F;
                    let sustain = (sr >> 4) & 0x0F;
                    let release_val = sr & 0x0F;
                    let gate = ctrl & 0x01 != 0;
                    let sync = ctrl & 0x02 != 0;
                    let ring = ctrl & 0x04 != 0;
                    let test = ctrl & 0x08 != 0;
                    // Frequency in Hz (PAL: 985248 Hz clock, 16-bit divider)
                    let freq_hz = if freq > 0 {
                        (freq as f32 * 985_248.0) / 16_777_216.0
                    } else {
                        0.0
                    };

                    egui::CollapsingHeader::new(format!(
                        "Voice {} — {} ({:.1} Hz)",
                        voice_idx + 1,
                        waveform_name(ctrl),
                        freq_hz
                    ))
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::Grid::new(format!("sid_voice_{}_grid", voice_idx))
                            .num_columns(2)
                            .spacing([20.0, 4.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong("Frequency ($00/$01):");
                                ui.monospace(format!("${:04X} ({:.2} Hz)", freq, freq_hz));
                                ui.end_row();
                                ui.strong("Pulse width ($02/$03):");
                                ui.monospace(format!("${:03X}", pw));
                                ui.end_row();
                                ui.strong("Waveform:");
                                ui.label(waveform_name(ctrl));
                                ui.end_row();
                                ui.strong("Gate:");
                                ui.label(if gate { "✅ On" } else { "❌ Off" });
                                ui.end_row();
                                ui.strong("Sync:");
                                ui.label(if sync { "✅" } else { "❌" });
                                ui.end_row();
                                ui.strong("Ring mod:");
                                ui.label(if ring { "✅" } else { "❌" });
                                ui.end_row();
                                ui.strong("Test bit:");
                                ui.label(if test { "✅" } else { "❌" });
                                ui.end_row();
                                ui.strong("Attack:");
                                ui.monospace(format!("{}", attack));
                                ui.end_row();
                                ui.strong("Decay:");
                                ui.monospace(format!("{}", decay));
                                ui.end_row();
                                ui.strong("Sustain:");
                                ui.monospace(format!("{}", sustain));
                                ui.end_row();
                                ui.strong("Release:");
                                ui.monospace(format!("{}", release_val));
                                ui.end_row();
                                ui.strong("Control byte ($04):");
                                ui.monospace(format!("${:02X} ({:08b}b)", ctrl, ctrl));
                                ui.end_row();
                            });

                        // Envelope bar (sustain level visualisation)
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.strong("Sustain level:");
                            let frac = sustain as f32 / 15.0;
                            let desired = egui::vec2(120.0, 14.0);
                            let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
                            ui.painter()
                                .rect_filled(rect, 2.0, egui::Color32::from_gray(40));
                            let fill = egui::Rect::from_min_size(
                                rect.min,
                                egui::vec2(rect.width() * frac, rect.height()),
                            );
                            ui.painter().rect_filled(
                                fill,
                                2.0,
                                egui::Color32::from_rgb(100, 200, 100),
                            );
                            ui.label(format!("{}/15", sustain));
                        });
                    });

                    ui.add_space(4.0);
                }

                // ---- Filter ----
                egui::CollapsingHeader::new("🔀 Filter ($D415–$D418)")
                    .default_open(true)
                    .show(ui, |ui| {
                        let fc_lo = (r[0x15] & 0x07) as u16;
                        let fc_hi = r[0x16] as u16;
                        let cutoff = (fc_hi << 3) | fc_lo;
                        let res_filt = r[0x17];
                        let resonance = (res_filt >> 4) & 0x0F;
                        let filt_v1 = res_filt & 0x01 != 0;
                        let filt_v2 = res_filt & 0x02 != 0;
                        let filt_v3 = res_filt & 0x04 != 0;
                        let filt_ext = res_filt & 0x08 != 0;
                        let mode_vol = r[0x18];
                        let lp = mode_vol & 0x10 != 0;
                        let bp = mode_vol & 0x20 != 0;
                        let hp = mode_vol & 0x40 != 0;
                        let v3off = mode_vol & 0x80 != 0;
                        let volume = mode_vol & 0x0F;
                        let cutoff_hz = cutoff as f32 * 985_248.0 / (2048.0 * 2048.0);

                        egui::Grid::new("sid_filter_grid")
                            .num_columns(2)
                            .spacing([20.0, 4.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong("Cutoff ($D415/$D416):");
                                ui.monospace(format!("{} ({:.0} Hz approx.)", cutoff, cutoff_hz));
                                ui.end_row();
                                ui.strong("Resonance:");
                                ui.monospace(format!("{}", resonance));
                                ui.end_row();
                                ui.strong("Filter routing:");
                                ui.label(format!(
                                    "V1:{} V2:{} V3:{} Ext:{}",
                                    if filt_v1 { "✅" } else { "❌" },
                                    if filt_v2 { "✅" } else { "❌" },
                                    if filt_v3 { "✅" } else { "❌" },
                                    if filt_ext { "✅" } else { "❌" },
                                ));
                                ui.end_row();
                                ui.strong("Filter mode:");
                                let mode_str = match (hp, bp, lp) {
                                    (false, false, false) => "Off".to_string(),
                                    (false, false, true) => "Low-pass".to_string(),
                                    (false, true, false) => "Band-pass".to_string(),
                                    (true, false, false) => "High-pass".to_string(),
                                    (false, true, true) => "LP + BP".to_string(),
                                    (true, false, true) => "Notch (HP+LP)".to_string(),
                                    (true, true, false) => "HP + BP".to_string(),
                                    (true, true, true) => "All-pass".to_string(),
                                };
                                ui.label(mode_str);
                                ui.end_row();
                                ui.strong("Voice 3 disconnect:");
                                ui.label(if v3off { "✅" } else { "❌" });
                                ui.end_row();
                                ui.strong("Master volume:");
                                ui.monospace(format!("{}/15", volume));
                                ui.end_row();
                            });

                        // Volume bar
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.strong("Volume:");
                            let frac = volume as f32 / 15.0;
                            let desired = egui::vec2(120.0, 14.0);
                            let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
                            ui.painter()
                                .rect_filled(rect, 2.0, egui::Color32::from_gray(40));
                            let fill = egui::Rect::from_min_size(
                                rect.min,
                                egui::vec2(rect.width() * frac, rect.height()),
                            );
                            ui.painter().rect_filled(
                                fill,
                                2.0,
                                egui::Color32::from_rgb(100, 200, 255),
                            );
                            ui.label(format!("{}/15", volume));
                        });
                    });

                ui.add_space(4.0);

                // ---- Raw SID register dump ----
                egui::CollapsingHeader::new("🔬 Raw SID Registers ($D400–$D41C)")
                    .default_open(false)
                    .show(ui, |ui| {
                        egui::Grid::new("sid_raw_regs")
                            .num_columns(4)
                            .spacing([8.0, 4.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong("Reg");
                                ui.strong("Hex");
                                ui.strong("Dec");
                                ui.strong("Bin");
                                ui.end_row();
                                for (i, &v) in r[..=0x1C].iter().enumerate() {
                                    ui.monospace(format!("$D4{:02X}", i));
                                    ui.monospace(format!("${:02X}", v));
                                    ui.monospace(format!("{}", v));
                                    ui.monospace(format!("{:08b}", v));
                                    ui.end_row();
                                }
                            });
                    });
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(egui::RichText::new("🎵").size(48.0));
                    ui.add_space(10.0);
                    ui.heading("SID State");
                    ui.add_space(10.0);
                    ui.label("Load a C64 program to inspect the SID audio chip.");
                });
            }
        });
}

fn render_n64_vi_content(ui: &mut Ui, vi: &super::tabs::N64ViData) {
    ui.heading("📺 Video Interface (VI)");
    ui.separator();
    ui.add_space(4.0);

    // --- Display configuration ---
    ui.group(|ui| {
        ui.label(egui::RichText::new("Display Configuration").strong());
        ui.add_space(4.0);
        egui::Grid::new("n64_vi_display_grid")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label(egui::RichText::new("Video Standard:").strong());
                ui.label(&vi.video_standard);
                ui.end_row();

                ui.label(egui::RichText::new("Display Enabled:").strong());
                ui.label(if vi.display_enabled {
                    "✅ Yes"
                } else {
                    "❌ No"
                });
                ui.end_row();

                ui.label(egui::RichText::new("Resolution:").strong());
                ui.label(format!("{}×{}", vi.display_width, vi.display_height));
                ui.end_row();

                ui.label(egui::RichText::new("Color Depth:").strong());
                let depth_str = match vi.color_depth {
                    0 => "Blank (disabled)",
                    1 => "Reserved",
                    2 => "16-bit (RGBA5551)",
                    3 => "32-bit (RGBA8888)",
                    _ => "Unknown",
                };
                ui.label(depth_str);
                ui.end_row();

                ui.label(egui::RichText::new("Framebuffer Addr:").strong());
                ui.label(egui::RichText::new(format!("0x{:08X}", vi.origin)).monospace());
                ui.end_row();

                ui.label(egui::RichText::new("Framebuffer Width:").strong());
                ui.label(format!("{} px", vi.width));
                ui.end_row();
            });
    });

    ui.add_space(6.0);

    // --- Timing ---
    ui.group(|ui| {
        ui.label(egui::RichText::new("Timing Registers").strong());
        ui.add_space(4.0);
        egui::Grid::new("n64_vi_timing_grid")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label(egui::RichText::new("VI_V_SYNC:").strong());
                ui.label(egui::RichText::new(format!("0x{:03X}", vi.v_sync)).monospace());
                ui.end_row();

                ui.label(egui::RichText::new("VI_H_SYNC:").strong());
                ui.label(egui::RichText::new(format!("0x{:03X}", vi.h_sync)).monospace());
                ui.end_row();

                ui.label(egui::RichText::new("VI_H_START:").strong());
                ui.label(egui::RichText::new(format!("0x{:08X}", vi.h_start)).monospace());
                ui.end_row();

                ui.label(egui::RichText::new("VI_V_START:").strong());
                ui.label(egui::RichText::new(format!("0x{:08X}", vi.v_start)).monospace());
                ui.end_row();

                ui.label(egui::RichText::new("VI_X_SCALE:").strong());
                ui.label(egui::RichText::new(format!("0x{:04X}", vi.x_scale)).monospace());
                ui.end_row();

                ui.label(egui::RichText::new("VI_Y_SCALE:").strong());
                ui.label(egui::RichText::new(format!("0x{:04X}", vi.y_scale)).monospace());
                ui.end_row();

                ui.label(egui::RichText::new("VI_INTR:").strong());
                ui.label(
                    egui::RichText::new(format!("0x{:03X} (scanline {})", vi.intr, vi.intr >> 1))
                        .monospace(),
                );
                ui.end_row();

                ui.label(egui::RichText::new("VI_CURRENT:").strong());
                ui.label(egui::RichText::new(format!("scanline {}", vi.current)).monospace());
                ui.end_row();
            });
    });

    ui.add_space(6.0);

    // --- Status register bit breakdown ---
    ui.group(|ui| {
        ui.label(egui::RichText::new("VI_STATUS Bits").strong());
        ui.add_space(4.0);
        let s = vi.status;
        egui::Grid::new("n64_vi_status_grid")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label("Raw value:");
                ui.label(egui::RichText::new(format!("0x{:08X}", s)).monospace());
                ui.end_row();
                ui.label("Bits [1:0] Color type:");
                ui.label(match s & 0x3 {
                    0 => "0 – blank",
                    1 => "1 – reserved",
                    2 => "2 – 16bpp",
                    3 => "3 – 32bpp",
                    _ => "?",
                });
                ui.end_row();
                ui.label("Bit 2 Gamma dither:");
                ui.label(if (s >> 2) & 1 != 0 { "on" } else { "off" });
                ui.end_row();
                ui.label("Bit 3 Gamma correct:");
                ui.label(if (s >> 3) & 1 != 0 { "on" } else { "off" });
                ui.end_row();
                ui.label("Bit 4 Divot filter:");
                ui.label(if (s >> 4) & 1 != 0 { "on" } else { "off" });
                ui.end_row();
                ui.label("Bit 6 Serrate:");
                ui.label(if (s >> 6) & 1 != 0 { "on" } else { "off" });
                ui.end_row();
                let aa = (s >> 8) & 0x3;
                ui.label("Bits [9:8] AA mode:");
                ui.label(match aa {
                    0 => "0 – AA & resampling",
                    1 => "1 – AA & no resampling",
                    2 => "2 – no AA & resampling",
                    3 => "3 – no AA & no resampling",
                    _ => "?",
                });
                ui.end_row();
            });
    });
}

/// Render the N64 Reality Display Processor (RDP) inspector tab.
fn render_n64_rdp_tab(ui: &mut Ui, tab_manager: &TabManager) {
    egui::ScrollArea::vertical()
        .id_salt("n64_rdp_scroll")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            if let Some(rdp) = &tab_manager.n64_rdp_data {
                render_n64_rdp_content(ui, rdp);
            } else {
                ui.centered_and_justified(|ui| {
                    ui.label("Load an N64 ROM to see RDP information.");
                });
            }
        });
}

fn render_n64_rdp_content(ui: &mut Ui, rdp: &super::tabs::N64RdpData) {
    ui.heading("🖼️ Reality Display Processor (RDP)");
    ui.separator();
    ui.add_space(4.0);

    // --- Renderer info ---
    ui.group(|ui| {
        ui.label(egui::RichText::new("Renderer").strong());
        ui.add_space(4.0);
        egui::Grid::new("n64_rdp_renderer_grid")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label(egui::RichText::new("Backend:").strong());
                ui.label(rdp.renderer_name);
                ui.end_row();

                ui.label(egui::RichText::new("RSP:").strong());
                ui.label(if rdp.rsp_halted { "halted" } else { "running" });
                ui.end_row();

                ui.label(egui::RichText::new("RSP PC:").strong());
                ui.label(egui::RichText::new(format!("0x{:03X}", rdp.rsp_pc)).monospace());
                ui.end_row();
            });
    });

    ui.add_space(6.0);

    // --- Framebuffer ---
    ui.group(|ui| {
        ui.label(egui::RichText::new("Framebuffer").strong());
        ui.add_space(4.0);
        egui::Grid::new("n64_rdp_fb_grid")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label(egui::RichText::new("Color Image Addr:").strong());
                ui.label(
                    egui::RichText::new(format!("0x{:08X}", rdp.color_image_addr)).monospace(),
                );
                ui.end_row();

                ui.label(egui::RichText::new("Color Image Width:").strong());
                ui.label(format!("{} px", rdp.color_image_width));
                ui.end_row();

                ui.label(egui::RichText::new("Pixel Size:").strong());
                let size_str = match rdp.color_image_size {
                    0 => "4 bpp",
                    1 => "8 bpp",
                    2 => "16 bpp",
                    3 => "32 bpp",
                    _ => "unknown",
                };
                ui.label(size_str);
                ui.end_row();

                ui.label(egui::RichText::new("Z-Buffer:").strong());
                ui.label(if rdp.zbuffer_enabled {
                    "✅ Enabled"
                } else {
                    "❌ Disabled"
                });
                ui.end_row();
            });
    });

    ui.add_space(6.0);

    // --- DPC command registers ---
    ui.group(|ui| {
        ui.label(egui::RichText::new("DPC Command Registers").strong());
        ui.add_space(4.0);
        egui::Grid::new("n64_rdp_dpc_grid")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label(egui::RichText::new("DPC_START:").strong());
                ui.label(egui::RichText::new(format!("0x{:08X}", rdp.dpc_start)).monospace());
                ui.end_row();

                ui.label(egui::RichText::new("DPC_END:").strong());
                ui.label(egui::RichText::new(format!("0x{:08X}", rdp.dpc_end)).monospace());
                ui.end_row();
            });
    });

    ui.add_space(6.0);

    // --- Status register breakdown ---
    ui.group(|ui| {
        ui.label(egui::RichText::new("DPC_STATUS Bits").strong());
        ui.add_space(4.0);
        let s = rdp.status;
        egui::Grid::new("n64_rdp_status_grid")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label("Raw value:");
                ui.label(egui::RichText::new(format!("0x{:08X}", s)).monospace());
                ui.end_row();
                ui.label("Bit 0 XBUS_DMEM_DMA:");
                ui.label(if s & (1 << 0) != 0 { "on" } else { "off" });
                ui.end_row();
                ui.label("Bit 1 FREEZE:");
                ui.label(if s & (1 << 1) != 0 { "on" } else { "off" });
                ui.end_row();
                ui.label("Bit 2 FLUSH:");
                ui.label(if s & (1 << 2) != 0 { "on" } else { "off" });
                ui.end_row();
                ui.label("Bit 3 START_GCLK:");
                ui.label(if s & (1 << 3) != 0 { "on" } else { "off" });
                ui.end_row();
                ui.label("Bit 4 TMEM_BUSY:");
                ui.label(if s & (1 << 4) != 0 { "busy" } else { "idle" });
                ui.end_row();
                ui.label("Bit 5 PIPE_BUSY:");
                ui.label(if s & (1 << 5) != 0 { "busy" } else { "idle" });
                ui.end_row();
                ui.label("Bit 6 CMD_BUSY:");
                ui.label(if s & (1 << 6) != 0 { "busy" } else { "idle" });
                ui.end_row();
                ui.label("Bit 7 CBUF_READY:");
                ui.label(if s & (1 << 7) != 0 {
                    "ready"
                } else {
                    "not ready"
                });
                ui.end_row();
                ui.label("Bit 8 DMA_BUSY:");
                ui.label(if s & (1 << 8) != 0 { "busy" } else { "idle" });
                ui.end_row();
                ui.label("Bit 9 END_VALID:");
                ui.label(if s & (1 << 9) != 0 { "on" } else { "off" });
                ui.end_row();
                ui.label("Bit 10 START_VALID:");
                ui.label(if s & (1 << 10) != 0 { "on" } else { "off" });
                ui.end_row();
            });
    });
}

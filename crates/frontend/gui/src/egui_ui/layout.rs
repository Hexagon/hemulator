//! Main egui application layout with docking support

use super::archive_dialog::ArchiveDialog;
use super::dock_layout::{DockLayout, InspectorTabViewer, PropertyTabViewer};
use super::input_dialog::InputDialog;
use super::menu_bar::MenuBar;
use super::new_pc_dialog::NewPcDialog;
use super::package_dialog::PackageDialog;
use super::property_pane::PropertyPane;
use super::status_bar::StatusBarWidget;
use super::tabs::TabManager;
use crate::screen::Screen;
use crate::settings::{Panels, ScalingMode};
use egui::{CentralPanel, Context, Panel, Popup};
use egui_dock::{DockArea, Style};

/// Main egui application state
pub struct EguiApp {
    pub menu_bar: MenuBar,
    pub tab_manager: TabManager,
    pub property_pane: PropertyPane,
    pub status_bar: StatusBarWidget,
    pub dock_layout: DockLayout,
    pub input_dialog: InputDialog,
    pub new_pc_dialog: NewPcDialog,
    pub archive_dialog: ArchiveDialog,
    pub package_dialog: PackageDialog,
    /// Without menus: they come when the pointer is at the top
    pub picture_only: bool,
    /// The menus never come (`--no-gui`)
    pub no_gui: bool,
    menu_called: bool,

    /// Picture of the emulated system
    pub screen: Screen,
}

impl EguiApp {
    pub fn new() -> Self {
        Self {
            menu_bar: MenuBar::new(),
            tab_manager: TabManager::new(),
            property_pane: PropertyPane::new(),
            status_bar: StatusBarWidget::new(),
            dock_layout: DockLayout::new(),
            input_dialog: InputDialog::default(),
            new_pc_dialog: NewPcDialog::default(),
            archive_dialog: ArchiveDialog::default(),
            package_dialog: PackageDialog::default(),
            picture_only: false,
            no_gui: false,
            menu_called: false,
            screen: Screen::default(),
        }
    }

    /// Update recent files list for the menu
    pub fn update_recent_files(&mut self, recent_files: Vec<String>) {
        self.tab_manager.recent_files.clone_from(&recent_files);
        self.menu_bar.set_recent_files(recent_files);
    }

    /// Open these panels to the right, and close the others.
    pub fn show_panels(&mut self, panels: Panels) {
        self.property_pane.panels = panels;
        self.menu_bar.panels = panels;
    }

    /// Update whether a system is currently loaded and its name
    pub fn set_system_loaded(&mut self, loaded: bool, system_name: &str) {
        self.menu_bar.set_system_loaded(loaded);
        self.tab_manager.system_loaded = loaded;
        self.tab_manager.system_name = system_name.to_string();
    }

    /// Render the UI
    #[allow(deprecated)] // Panel::show() is deprecated in egui 0.34 in favour of show_inside(),
                         // but show_inside() requires &mut Ui rather than &Context, which
                         // requires a larger refactor of the rendering pipeline.
    pub fn ui(&mut self, ctx: &Context, scaling_mode: ScalingMode) {
        let fg_color = egui::Color32::from_rgb(224, 224, 224);
        let white_color = egui::Color32::from_rgb(255, 255, 255);
        let panel_bg = egui::Color32::from_rgb(70, 70, 70);
        let dock_fill_color = egui::Color32::from_rgb(60, 60, 60);
        let main_bg_color = egui::Color32::from_rgb(0, 0, 0);

        // Set brighter text color globally
        let mut style = (*ctx.global_style()).clone();
        style.visuals.override_text_color = Some(fg_color);

        // Also brighten weak text color
        style.visuals.weak_text_alpha = 0.85;

        style.visuals.panel_fill = panel_bg;

        // Brighter widget text colors
        style.visuals.widgets.noninteractive.fg_stroke.color = fg_color;
        style.visuals.widgets.inactive.fg_stroke.color = fg_color;
        style.visuals.widgets.hovered.fg_stroke.color = white_color;
        style.visuals.widgets.active.fg_stroke.color = white_color;
        ctx.set_global_style(style);

        if self.picture_only {
            let pointer = ctx.pointer_latest_pos().map(|pointer| pointer.y);
            let near = if self.menu_called { 40.0 } else { 2.0 };
            self.menu_called =
                pointer.is_some_and(|y| y < near) || self.menu_called && Popup::is_any_open(ctx);
        }
        let show_menu = !self.picture_only || self.menu_called && !self.no_gui;

        ctx.root_ui(|ui| {
            // Top menu bar
            if show_menu {
                Panel::top("menu_bar")
                    .frame(egui::Frame::new().fill(panel_bg))
                    .show(ui, |ui| {
                        self.menu_bar.ui(ui);
                    });
            }

            // Bottom status bar
            // Update status bar with current FPS from property pane
            self.status_bar.set_fps(self.property_pane.fps);
            if !self.picture_only {
                Panel::bottom("status_bar")
                    .frame(egui::Frame::new().fill(dock_fill_color))
                    .show(ui, |ui| {
                        self.status_bar.ui(ui);
                    });
            }

            // Inspector dock at bottom (if visible)
            if self.dock_layout.inspector_visible && !self.picture_only {
                Panel::bottom("inspector_dock")
                    .default_size(250.0)
                    .min_size(100.0)
                    .resizable(true)
                    .frame(egui::Frame::new().fill(dock_fill_color))
                    .show(ui, |ui| {
                        let mut inspector_viewer = InspectorTabViewer {
                            tab_manager: &mut self.tab_manager,
                        };

                        DockArea::new(&mut self.dock_layout.inspector_state)
                            .style(Style::from_egui(ui.style().as_ref()))
                            .show_close_buttons(false)
                            .show_leaf_close_all_buttons(false)
                            .show_leaf_collapse_buttons(false)
                            .show_inside(ui, &mut inspector_viewer);
                    });
            }

            // Property pane as a dockable right panel (only shown if any section visible)
            if self.property_pane.any_section_visible() && !self.picture_only {
                Panel::right("property_dock")
                    .default_size(300.0)
                    .min_size(200.0)
                    .max_size(500.0)
                    .resizable(true)
                    .frame(egui::Frame::new().fill(dock_fill_color))
                    .show(ui, |ui| {
                        let mut property_viewer = PropertyTabViewer {
                            property_pane: &mut self.property_pane,
                        };

                        DockArea::new(&mut self.dock_layout.property_state)
                            .style(Style::from_egui(ui.style().as_ref()))
                            .show_close_buttons(false)
                            .show_leaf_close_all_buttons(false)
                            .show_leaf_collapse_buttons(false)
                            .show_inside(ui, &mut property_viewer);
                    });
            }

            // Central panel with main tabs (Emulator, NewProject, Help, About)
            CentralPanel::default()
                .frame(egui::Frame::new().fill(main_bg_color))
                .show(ui, |ui| {
                    self.tab_manager.ui(ui, &self.screen, scaling_mode);
                    if let Some(action) = self.tab_manager.pending_menu_action.take() {
                        self.menu_bar.pending_action = Some(action);
                    }
                });
        });
    }
}

impl Default for EguiApp {
    fn default() -> Self {
        Self::new()
    }
}

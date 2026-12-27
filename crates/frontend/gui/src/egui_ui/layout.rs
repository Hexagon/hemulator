//! Main egui application layout with docking support

use super::archive_dialog::ArchiveDialog;
use super::command_palette::CommandPalette;
use super::dock_layout::{DockLayout, InspectorTabViewer, MainTabViewer};
use super::input_dialog::InputDialog;
use super::menu_bar::MenuBar;
use super::new_pc_dialog::NewPcDialog;
use super::package_dialog::PackageDialog;
use super::property_pane::PropertyPane;
use super::settings_tab::SettingsTab;
use super::status_bar::StatusBarWidget;
use super::tabs::TabManager;
use super::{side_bar, theme};
use crate::commands::Command;
use crate::screen::Screen;
use crate::settings::{Panels, ScalingMode, SidePanel};
use egui::{CentralPanel, Color32, Context, Frame, Id, Margin, Panel, Popup};
use egui_dock::DockArea;

fn fill(color: Color32) -> Frame {
    Frame::new().fill(color)
}

/// Main egui application state
pub struct EguiApp {
    pub menu_bar: MenuBar,
    pub command_palette: CommandPalette,
    pub tab_manager: TabManager,
    pub property_pane: PropertyPane,
    pub status_bar: StatusBarWidget,
    pub dock_layout: DockLayout,
    settings_tab: SettingsTab,
    pub input_dialog: InputDialog,
    pub new_pc_dialog: NewPcDialog,
    pub archive_dialog: ArchiveDialog,
    pub package_dialog: PackageDialog,
    /// Without menus: they come when the pointer is at the top
    pub picture_only: bool,
    /// The menus never come (`--no-gui`)
    pub no_gui: bool,
    menu_called: bool,
    side_panel: SidePanel,
    themed: bool,

    /// Picture of the emulated system
    pub screen: Screen,
}

impl EguiApp {
    pub fn new() -> Self {
        Self {
            menu_bar: MenuBar::new(),
            command_palette: CommandPalette::default(),
            tab_manager: TabManager::new(),
            property_pane: PropertyPane::new(),
            status_bar: StatusBarWidget::new(),
            dock_layout: DockLayout::new(),
            settings_tab: SettingsTab::default(),
            input_dialog: InputDialog::default(),
            new_pc_dialog: NewPcDialog::default(),
            archive_dialog: ArchiveDialog::default(),
            package_dialog: PackageDialog::default(),
            picture_only: false,
            no_gui: false,
            menu_called: false,
            side_panel: SidePanel::Hidden,
            themed: false,
            screen: Screen::default(),
        }
    }

    /// Update recent files list for the menu
    pub fn update_recent_files(&mut self, recent_files: Vec<String>) {
        self.tab_manager.recent_files.clone_from(&recent_files);
        self.menu_bar.set_recent_files(recent_files);
    }

    /// Show this panel to the left of the picture, or none.
    pub fn show_side_panel(&mut self, panel: SidePanel) {
        self.side_panel = panel;
        self.menu_bar.side_panel = panel;
    }

    pub fn side_panel(&self) -> SidePanel {
        self.side_panel
    }

    fn side_panel_open(&self) -> bool {
        matches!(self.side_panel, SidePanel::Machine | SidePanel::SaveStates)
    }

    /// Open these parts of the panel for the machine, and close the others.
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
        if !self.themed {
            theme::install(ctx);
            self.themed = true;
        }

        self.tab_manager.emulator_pointer = None;
        if self.picture_only {
            let pointer = ctx.pointer_latest_pos().map(|pointer| pointer.y);
            let near = if self.menu_called { 40.0 } else { 2.0 };
            self.menu_called =
                pointer.is_some_and(|y| y < near) || self.menu_called && Popup::is_any_open(ctx);
        }
        let show_menu = !self.picture_only || self.menu_called && !self.no_gui;

        if self.command_palette.is_open() {
            let items = self.menu_bar.palette_items();
            if let Some(command) = self.command_palette.show(ctx, &items) {
                self.menu_bar.run(command);
            }
        }

        ctx.root_ui(|ui| {
            if show_menu {
                Panel::top("menu_bar")
                    .frame(fill(theme::PANEL).inner_margin(Margin::symmetric(8, 4)))
                    .show(ui, |ui| self.menu_bar.ui(ui));
            }
            if self.picture_only {
                CentralPanel::default()
                    .frame(fill(Color32::BLACK))
                    .show(ui, |ui| {
                        self.tab_manager.picture(ui, &self.screen, scaling_mode)
                    });
                return;
            }

            self.status_bar.set_fps(self.property_pane.fps);
            self.status_bar.show_emulation = self.tab_manager.system_loaded;
            Panel::bottom("status_bar")
                .frame(fill(theme::STATUS).inner_margin(Margin::symmetric(10, 2)))
                .show_separator_line(false)
                .show(ui, |ui| self.status_bar.ui(ui));

            let mut command = None;
            Panel::left("icon_bar")
                .exact_size(side_bar::WIDTH)
                .resizable(false)
                .frame(fill(theme::PANEL))
                .show(ui, |ui| {
                    let inspector = self.dock_layout.inspector_visible;
                    command = side_bar::icon_bar(ui, self.side_panel, inspector);
                });
            if self.side_panel_open() {
                let width = ui.available_width();
                Panel::left("side_panel")
                    .default_size(280.0_f32.min(width * 0.5))
                    .size_range(180.0_f32.min(width * 0.5)..=(width * 0.6).min(600.0))
                    .resizable(true)
                    .frame(fill(theme::PANEL))
                    .show(ui, |ui| match self.side_panel {
                        SidePanel::SaveStates => {
                            let slots = self.menu_bar.save_slots.as_deref();
                            command = command.take().or(side_bar::save_states(ui, slots));
                        }
                        _ => {
                            let before = self.property_pane.panels;
                            self.property_pane.ui(ui);
                            if self.property_pane.panels != before {
                                command = Some(Command::ShowPanels(self.property_pane.panels));
                            }
                        }
                    });
            }

            if self.dock_layout.inspector_visible {
                Panel::bottom("inspector_dock")
                    .default_size(250.0)
                    .min_size(100.0)
                    .resizable(true)
                    .frame(fill(theme::PANEL))
                    .show(ui, |ui| {
                        let mut inspector_viewer = InspectorTabViewer {
                            tab_manager: &mut self.tab_manager,
                        };
                        DockArea::new(&mut self.dock_layout.inspector_state)
                            .id(Id::unique("inspector"))
                            .style(theme::dock_style(ui, theme::PANEL, 10))
                            .show_close_buttons(false)
                            .show_leaf_close_all_buttons(false)
                            .show_leaf_collapse_buttons(false)
                            .show_inside(ui, &mut inspector_viewer);
                    });
            }

            CentralPanel::default()
                .frame(fill(theme::BACKGROUND))
                .show(ui, |ui| {
                    if let Some(tab) = self.tab_manager.take_requested_tab() {
                        self.dock_layout.show_tab(tab);
                    }
                    let mut viewer = MainTabViewer {
                        tab_manager: &mut self.tab_manager,
                        settings_tab: &mut self.settings_tab,
                        menu_bar: &self.menu_bar,
                        property_pane: &mut self.property_pane,
                        screen: &self.screen,
                        scaling_mode,
                    };
                    DockArea::new(&mut self.dock_layout.main_state)
                        .id(Id::unique("main"))
                        .style(theme::dock_style(ui, theme::BACKGROUND, 0))
                        .show_leaf_close_all_buttons(false)
                        .show_leaf_collapse_buttons(false)
                        .draggable_tabs(true)
                        .show_inside(ui, &mut viewer);
                });
            let command = command.or(self.tab_manager.pending_menu_action.take());
            if let Some(command) = command {
                self.menu_bar.run(command);
            }
        });
    }
}

impl Default for EguiApp {
    fn default() -> Self {
        Self::new()
    }
}

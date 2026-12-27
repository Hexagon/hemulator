//! Tabs in the middle of the window and in the panel at the bottom

use super::inspector_tabs::{get_tabs_for_system, render_inspector_tab, InspectorTab};
use super::menu_bar::MenuBar;
use super::property_pane::PropertyPane;
use super::settings_tab::SettingsTab;
use super::tabs::{Tab, TabManager};
use super::theme::icons;
use crate::rom_detect::SystemType;
use crate::screen::Screen;
use crate::settings::ScalingMode;
use egui::Ui;
use egui_dock::{DockState, TabViewer};

/// State for the docking system
pub struct DockLayout {
    /// Inspector dock state (contains system-specific tabs)
    pub inspector_state: DockState<InspectorTab>,

    /// The tabs in the middle
    pub main_state: DockState<Tab>,

    /// Whether the inspector dock is visible
    pub inspector_visible: bool,

    /// Current system type (determines which tabs are shown)
    pub current_system: Option<SystemType>,
}

impl DockLayout {
    pub fn new() -> Self {
        // Start with just generic tabs (Log, Debug, Memory)
        let inspector_state = DockState::new(get_tabs_for_system(None));

        Self {
            inspector_state,
            main_state: DockState::new(vec![Tab::Emulator]),
            inspector_visible: false, // Hidden by default
            current_system: None,
        }
    }

    /// Update the inspector tabs based on the current system.
    ///
    /// Note: This method rebuilds the `inspector_state` `DockState` whenever the
    /// system type changes. As a result, any user customizations to the inspector
    /// dock layout (such as tab reordering, split arrangements, or panel sizes)
    /// are reset when switching to a different system type.
    pub fn update_system(&mut self, system_type: SystemType) {
        if self.current_system.as_ref() != Some(&system_type) {
            // Rebuild the inspector with tabs for this system. This also resets
            // any existing inspector dock layout customizations.
            self.inspector_state = DockState::new(get_tabs_for_system(Some(&system_type)));
            self.current_system = Some(system_type);
        }
    }

    /// Clear the current system (show only generic tabs).
    ///
    /// Note: This method also rebuilds the `inspector_state` `DockState`, which
    /// resets any user customizations to the inspector dock layout and restores
    /// the default generic inspector tabs.
    pub fn clear_system(&mut self) {
        if self.current_system.is_some() {
            self.current_system = None;
            // Rebuild with only generic tabs. This also resets any existing
            // inspector dock layout customizations.
            self.inspector_state = DockState::new(get_tabs_for_system(None));
        }
    }

    /// Go to a tab in the middle, and open it first if it is not there.
    pub fn show_tab(&mut self, tab: Tab) {
        match self.main_state.find_tab(&tab) {
            Some(place) => {
                let _ = self.main_state.set_active_tab(place);
            }
            None => self.main_state.push_to_focused_leaf(tab),
        }
    }

    pub fn toggle_inspector(&mut self) {
        self.inspector_visible = !self.inspector_visible;
    }

    pub fn show_inspector(&mut self) {
        self.inspector_visible = true;
    }

    pub fn hide_inspector(&mut self) {
        self.inspector_visible = false;
    }
}

impl Default for DockLayout {
    fn default() -> Self {
        Self::new()
    }
}

/// TabViewer implementation for Inspector tabs
pub struct InspectorTabViewer<'a> {
    pub tab_manager: &'a mut TabManager,
}

impl<'a> TabViewer for InspectorTabViewer<'a> {
    type Tab = InspectorTab;

    fn id(&mut self, tab: &mut Self::Tab) -> egui::Id {
        egui::Id::unique(tab.title())
    }

    fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
        tab.title().into()
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Self::Tab) {
        render_inspector_tab(tab, ui, self.tab_manager);
    }

    // Prevent closing tabs - they're always visible
    fn closeable(&mut self, _tab: &mut Self::Tab) -> bool {
        false
    }
}

/// Tabs in the middle of the window: the picture, and what is opened beside it
pub struct MainTabViewer<'a> {
    pub tab_manager: &'a mut TabManager,
    pub settings_tab: &'a mut SettingsTab,
    pub menu_bar: &'a MenuBar,
    pub property_pane: &'a mut PropertyPane,
    pub screen: &'a Screen,
    pub scaling_mode: ScalingMode,
}

impl TabViewer for MainTabViewer<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Self::Tab) -> egui::Id {
        egui::Id::unique(match tab {
            Tab::Emulator => "emulator",
            Tab::Settings => "settings",
            Tab::About => "about",
        })
    }

    fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
        match tab {
            Tab::Emulator => self.tab_manager.picture_title().into(),
            Tab::Settings => format!("{}  Settings", icons::GEAR).into(),
            Tab::About => format!("{}  About", icons::INFO).into(),
        }
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Self::Tab) {
        match tab {
            Tab::Emulator => self.tab_manager.picture(ui, self.screen, self.scaling_mode),
            Tab::Settings => {
                let pane = &mut *self.property_pane;
                let menu = self.menu_bar;
                let command = self.settings_tab.ui(ui, menu, self.scaling_mode, pane);
                if command.is_some() {
                    self.tab_manager.pending_menu_action = command;
                }
            }
            Tab::About => {
                egui::Frame::new()
                    .inner_margin(16)
                    .show(ui, |ui| self.tab_manager.render_about_tab(ui));
            }
        }
    }

    fn is_closeable(&self, tab: &Self::Tab) -> bool {
        *tab != Tab::Emulator
    }

    fn allowed_in_windows(&self, _tab: &mut Self::Tab) -> bool {
        false
    }

    fn scroll_bars(&self, _tab: &Self::Tab) -> [bool; 2] {
        [false, false]
    }
}

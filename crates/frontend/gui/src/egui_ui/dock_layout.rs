//! Tabs in the middle of the window and in the panel at the bottom

use super::inspector_tabs::{get_tabs_for_system, render_inspector_tab, InspectorTab};
use super::library_tab::LibraryTab;
use super::machine_view::{MachineId, MachineView};
use super::menu_bar::MenuBar;
use super::property_pane::PropertyPane;
use super::settings_tab::SettingsTab;
use super::tabs::{Tab, TabManager};
use super::theme::icons;
use crate::rom_detect::SystemType;
use crate::settings::ScalingMode;
use egui::Ui;
use egui_dock::widgets::tab_viewer::OnCloseResponse;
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
            main_state: DockState::new(vec![Tab::Machine(0)]),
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
        if self.main_state.find_tab(&tab).is_none() {
            self.main_state.push_to_focused_leaf(tab);
        }
        if let Some(place) = self.main_state.find_tab(&tab) {
            let _ = self.main_state.set_active_tab(place);
            self.main_state
                .set_focused_node_and_surface(place.node_path());
        }
    }

    /// The machine in the tab that has the focus
    pub fn focused_machine(&mut self) -> Option<MachineId> {
        match self.main_state.find_active_focused() {
            Some((_, Tab::Machine(id))) => Some(*id),
            _ => None,
        }
    }

    /// The tabs that can be seen: more than one if the user has put them beside each other
    pub fn open_tabs(&self) -> impl Iterator<Item = &Tab> {
        let leaves = self.main_state.iter_leaves();
        leaves.filter_map(|(_, leaf)| leaf.tabs.get(leaf.active.0))
    }

    /// The tab of the inspector in front
    pub fn open_inspector_tab(&self) -> Option<&InspectorTab> {
        let mut leaves = self.inspector_state.iter_leaves();
        leaves.find_map(|(_, leaf)| leaf.tabs.get(leaf.active.0))
    }

    pub fn show_inspector_tab(&mut self, tab: &InspectorTab) {
        self.show_inspector();
        if let Some(place) = self.inspector_state.find_tab(tab) {
            let _ = self.inspector_state.set_active_tab(place);
        }
    }

    /// Any machine, for when the active one is closed
    pub fn first_machine(&self) -> Option<MachineId> {
        let mut tabs = self.main_state.iter_all_tabs();
        tabs.find_map(|(_, tab)| match tab {
            Tab::Machine(id) => Some(*id),
            _ => None,
        })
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
        // The panel is low, and the tab has a name.
        let heading = egui::FontId::proportional(15.0);
        let styles = &mut ui.style_mut().text_styles;
        styles.insert(egui::TextStyle::Heading, heading);
        render_inspector_tab(tab, ui, self.tab_manager);
    }

    fn scroll_bars(&self, tab: &Self::Tab) -> [bool; 2] {
        // These fill the panel, and what is in them scrolls.
        let fills = matches!(
            tab,
            InspectorTab::Log | InspectorTab::Debug | InspectorTab::Memory
        );
        [!fills; 2]
    }

    // Prevent closing tabs - they're always visible
    fn closeable(&mut self, _tab: &mut Self::Tab) -> bool {
        false
    }
}

/// Tabs in the middle of the window: the picture, and what is opened beside it
pub struct MainTabViewer<'a> {
    pub tab_manager: &'a mut TabManager,
    pub library_tab: &'a mut LibraryTab,
    pub settings_tab: &'a mut SettingsTab,
    pub menu_bar: &'a MenuBar,
    pub property_pane: &'a mut PropertyPane,
    pub machines: &'a mut [MachineView],
    pub scaling_mode: ScalingMode,
    /// There is only the library, so there is nothing to close.
    pub only_library: bool,
    pub closed: &'a mut Vec<MachineId>,
    pub add_tab: &'a mut bool,
}

impl MainTabViewer<'_> {
    fn machine(&mut self, id: MachineId) -> Option<&mut MachineView> {
        self.machines.iter_mut().find(|view| view.id == id)
    }
}

impl TabViewer for MainTabViewer<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Self::Tab) -> egui::Id {
        match tab {
            Tab::Machine(id) => egui::Id::unique(("machine", *id)),
            Tab::Library => egui::Id::unique("library"),
            Tab::Settings => egui::Id::unique("settings"),
            Tab::About => egui::Id::unique("about"),
        }
    }

    fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
        match tab {
            Tab::Machine(id) => {
                let view = self.machine(*id);
                view.map(|view| view.tab_title()).unwrap_or_default().into()
            }
            Tab::Library => format!("{}  Library", icons::BOOKS).into(),
            Tab::Settings => format!("{}  Settings", icons::GEAR).into(),
            Tab::About => format!("{}  About", icons::INFO).into(),
        }
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Self::Tab) {
        match tab {
            Tab::Machine(id) => {
                let Some(view) = self.machines.iter_mut().find(|view| view.id == *id) else {
                    return;
                };
                view.visible = true;
                if view.loaded {
                    self.tab_manager.picture(ui, view, self.scaling_mode);
                    return;
                }
                let command = self.library_tab.ui(ui);
                if command.is_some() {
                    self.tab_manager.pending_menu_action = command;
                }
            }
            Tab::Library => {}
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
        !matches!(tab, Tab::Machine(_)) || !self.only_library
    }

    fn on_close(&mut self, tab: &mut Self::Tab) -> OnCloseResponse {
        if let Tab::Machine(id) = tab {
            self.closed.push(*id);
        }
        OnCloseResponse::Close
    }

    fn on_add(&mut self, _path: egui_dock::NodePath) {
        *self.add_tab = true;
    }

    fn on_tab_button(&mut self, tab: &mut Self::Tab, response: &egui::Response) {
        if let Tab::Machine(id) = tab {
            if let Some(view) = self.machine(*id).filter(|view| view.loaded) {
                let text = format!("{}: {}", view.system_name, view.name());
                response.clone().on_hover_text(text);
            }
        }
    }

    fn context_menu(&mut self, ui: &mut Ui, tab: &mut Self::Tab, _path: egui_dock::NodePath) {
        let Tab::Machine(id) = tab else { return };
        if let Some(view) = self.machine(*id).filter(|view| view.loaded) {
            let mut runs = view.runs_hidden();
            if ui.checkbox(&mut runs, "Run when hidden").changed() {
                view.runs_hidden = Some(runs);
                ui.close();
            }
        }
    }

    fn allowed_in_windows(&self, _tab: &mut Self::Tab) -> bool {
        false
    }

    fn scroll_bars(&self, _tab: &Self::Tab) -> [bool; 2] {
        [false, false]
    }
}

//! Main egui application layout with docking support

use super::archive_dialog::ArchiveDialog;
use super::command_palette::CommandPalette;
use super::dock_layout::{DockLayout, InspectorTabViewer, MainTabViewer};
use super::input_panel::{InputPanel, InputView};
use super::library_tab::LibraryTab;
use super::machine_view::{MachineId, MachineView};
use super::menu_bar::MenuBar;
use super::new_machine_dialog::NewMachineDialog;
use super::new_pc_dialog::NewPcDialog;
use super::package_dialog::PackageDialog;
use super::property_pane::PropertyPane;
use super::settings_tab::SettingsTab;
use super::side_bar::{self, DebuggerAction, Shown};
use super::status_bar::StatusBarWidget;
use super::tabs::{Tab, TabManager};
use super::theme;
use crate::commands::Command;
use crate::settings::{Panels, PictureFrame, ScalingMode, SidePanel};
use egui::{
    Align2, Area, CentralPanel, Color32, Context, Frame, Id, Margin, Panel, Popup, RichText,
    Stroke, StrokeKind,
};
use egui_dock::{DockArea, DockState};

/// Seconds that a notice stays on the picture
const NOTICE_TIME: f64 = 5.0;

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
    pub library_tab: LibraryTab,
    settings_tab: SettingsTab,
    pub input_panel: InputPanel,
    pub new_machine_dialog: NewMachineDialog,
    pub new_pc_dialog: NewPcDialog,
    pub archive_dialog: ArchiveDialog,
    pub package_dialog: PackageDialog,
    /// Without menus: they come when the pointer is at the top
    pub picture_only: bool,
    /// The menus never come (`--no-gui`)
    pub no_gui: bool,
    menu_called: bool,
    /// Text on the picture when there is no status bar, and the time it ends
    notice: Option<(String, f64)>,
    /// Warnings that need to be read even if another status message arrives.
    machine_warnings: Vec<String>,
    /// The panel beside a machine
    side_panel: SidePanel,
    /// The user has opened it beside the library or another tab without a machine, which
    /// has the window for itself otherwise.
    panel_beside: bool,
    /// The user has opened it while there was only the picture.
    pub panel_called: bool,
    themed: bool,

    machines: Vec<MachineView>,
    /// Tabs that the user has closed
    closed: Vec<MachineId>,
    /// The user wants an empty tab
    add_tab: bool,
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
            library_tab: LibraryTab::default(),
            settings_tab: SettingsTab::default(),
            input_panel: InputPanel::default(),
            new_machine_dialog: NewMachineDialog::default(),
            new_pc_dialog: NewPcDialog::default(),
            archive_dialog: ArchiveDialog::default(),
            package_dialog: PackageDialog::default(),
            picture_only: false,
            no_gui: false,
            menu_called: false,
            notice: None,
            machine_warnings: Vec::new(),
            side_panel: SidePanel::Hidden,
            panel_beside: false,
            panel_called: false,
            themed: false,
            machines: vec![MachineView::new(0)],
            closed: Vec::new(),
            add_tab: false,
        }
    }

    /// Show a text on the picture for some seconds, as long as there is no status bar
    pub fn show_notice(&mut self, ctx: &Context, text: impl Into<String>) {
        self.notice = Some((text.into(), ctx.input(|input| input.time) + NOTICE_TIME));
    }

    /// Show failed machine settings and project warnings where they can be read in full.
    /// Keep them in the log and status bar, too, including when there is no GUI.
    pub fn report_machine_warnings(&mut self, warnings: Vec<String>) {
        if warnings.is_empty() {
            return;
        }
        for warning in &warnings {
            self.tab_manager.add_log(warning.clone());
        }
        self.status_bar.set_warning(warnings.join(" | "));
        if !self.no_gui {
            self.machine_warnings.extend(warnings);
        }
    }

    fn show_machine_warnings(&mut self, ctx: &Context) {
        if self.no_gui || self.machine_warnings.is_empty() {
            return;
        }
        let mut open = true;
        let mut dismiss = false;
        egui::Window::new("Machine warnings")
            .open(&mut open)
            .collapsible(false)
            .default_width(480.0)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height((ctx.content_rect().height() - 150.0).max(100.0))
                    .show(ui, |ui| {
                        for warning in &self.machine_warnings {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("{}  {warning}", theme::icons::WARNING))
                                        .color(theme::AMBER),
                                )
                                .wrap(),
                            );
                            ui.separator();
                        }
                    });
                dismiss = ui.button("OK").clicked();
            });
        if !open || dismiss {
            self.machine_warnings.clear();
        }
    }

    /// The machine that gets the input. There always is one, which can be an empty tab.
    pub fn machine(&mut self) -> &mut MachineView {
        let id = self.tab_manager.active_machine;
        let place = self.machines.iter().position(|view| view.id == id);
        &mut self.machines[place.unwrap_or(0)]
    }

    pub fn machine_of(&mut self, id: MachineId) -> Option<&mut MachineView> {
        self.machines.iter_mut().find(|view| view.id == id)
    }

    /// Open a tab for a machine and go to it.
    pub fn add_machine(&mut self, view: MachineView) {
        let tab = Tab::Machine(view.id);
        self.machines.push(view);
        self.dock_layout.show_tab(tab);
    }

    /// Replace all machines, by those of the last time the program ran.
    pub fn set_machines(
        &mut self,
        views: Vec<MachineView>,
        mut layout: DockState<Tab>,
        active: MachineId,
    ) {
        layout.retain_tabs(|tab| match tab {
            Tab::Machine(id) => views.iter().any(|view| view.id == *id),
            Tab::Library => false,
            Tab::Settings | Tab::About => true,
        });
        self.dock_layout.main_state = layout;
        // Each one has a tab, whatever the file says.
        let active = views.iter().find(|view| view.id == active);
        let active = active.or(views.first()).map(|view| view.id);
        for id in views.iter().map(|view| view.id).chain(active) {
            self.dock_layout.show_tab(Tab::Machine(id));
        }
        self.machines = views;
    }

    /// Go to an empty tab, if there is one.
    pub fn show_empty_tab(&mut self) -> bool {
        let empty = self.machines.iter().find(|view| !view.loaded);
        let tab = empty.map(|view| Tab::Machine(view.id));
        tab.inspect(|tab| self.dock_layout.show_tab(*tab)).is_some()
    }

    /// Go to the next machine, or the last with `back`.
    pub fn show_next_machine(&mut self, back: bool) {
        let tabs = self.dock_layout.main_state.iter_all_tabs();
        let ids: Vec<_> = tabs
            .filter_map(|(_, tab)| match tab {
                Tab::Machine(id) => Some(*id),
                _ => None,
            })
            .collect();
        let active = self.tab_manager.active_machine;
        let place = ids.iter().position(|id| *id == active).unwrap_or(0);
        let step = if back { ids.len() - 1 } else { 1 };
        self.dock_layout
            .show_tab(Tab::Machine(ids[(place + step) % ids.len()]));
    }

    /// Close the tab of the active machine.
    pub fn close_machine(&mut self) {
        let id = self.tab_manager.active_machine;
        if let Some(place) = self.dock_layout.main_state.find_tab(&Tab::Machine(id)) {
            self.dock_layout.main_state.remove_tab(place);
        }
        self.closed.push(id);
    }

    /// Machines whose tabs have been closed since the last call. They are gone from the
    /// window.
    pub fn take_closed(&mut self) -> Vec<MachineView> {
        let closed = std::mem::take(&mut self.closed);
        let is_closed = |view: &mut MachineView| closed.contains(&view.id);
        self.machines.extract_if(.., is_closed).collect()
    }

    /// Whether the user has asked for an empty tab since the last call
    pub fn take_add_tab(&mut self) -> bool {
        std::mem::take(&mut self.add_tab)
    }

    /// The machine that is to get the input: the one in the tab that has the focus, or
    /// the last one while that is another tab
    pub fn chosen_machine(&mut self) -> Option<MachineId> {
        let active = self.tab_manager.active_machine;
        let is_open = self.machines.iter().any(|view| view.id == active);
        self.dock_layout
            .focused_machine()
            .or(is_open.then_some(active))
            .or_else(|| self.dock_layout.first_machine())
    }

    /// Keep what is set in the inspector for the machine that is active until now.
    pub fn put_inspector_away(&mut self) {
        let id = self.tab_manager.active_machine;
        if let Some(view) = self.machines.iter_mut().find(|view| view.id == id) {
            self.tab_manager.swap_inspector(&mut view.inspector);
        } else {
            self.tab_manager.swap_inspector(&mut Default::default());
        }
    }

    /// Bring back what was set for the machine that is active from now on.
    pub fn bring_inspector(&mut self) {
        self.put_inspector_away();
    }

    /// Show another frame around the picture
    pub fn set_picture_frame(&mut self, frame: PictureFrame) {
        self.menu_bar.picture_frame = frame;
        self.tab_manager.picture_frame = frame;
    }

    pub fn set_square_pixels(&mut self, square: bool) {
        for view in &mut self.machines {
            view.screen.square_pixels = square;
        }
    }

    /// Update recent files list for the menu
    pub fn update_recent_files(&mut self, recent_files: Vec<String>) {
        self.library_tab.set_recent(&recent_files);
        self.menu_bar.set_recent_files(recent_files);
    }

    /// The panel that is beside each machine, for the settings
    pub fn chosen_side_panel(&self) -> SidePanel {
        self.side_panel
    }

    /// Have this panel beside each machine, or none. Beside other tabs nothing changes.
    pub fn choose_side_panel(&mut self, panel: SidePanel) {
        self.side_panel = panel;
    }

    /// Show this panel now, or none. That there is none beside the library says nothing
    /// about the machines.
    pub fn show_side_panel(&mut self, panel: SidePanel) {
        let is_open = panel != SidePanel::Hidden;
        self.panel_called = is_open && (self.picture_only || self.panel_called) && !self.no_gui;
        self.panel_beside = is_open && !self.shows_machine();
        if is_open || self.shows_machine() {
            self.side_panel = panel;
        }
    }

    /// Show a panel, or the one from before, or hide it.
    pub fn toggle_side_panel(&mut self) {
        self.show_side_panel(match (self.side_panel(), self.side_panel) {
            (SidePanel::Hidden, SidePanel::Hidden | SidePanel::Unset) => SidePanel::Machine,
            (SidePanel::Hidden, last) => last,
            _ => SidePanel::Hidden,
        });
    }

    /// The panel that is shown
    pub fn side_panel(&self) -> SidePanel {
        match self.side_panel {
            SidePanel::Unset => SidePanel::Hidden,
            panel if self.panel_beside || self.shows_machine() => panel,
            _ => SidePanel::Hidden,
        }
    }

    /// Give the window to the tabs without a machine again.
    pub fn close_panel_beside(&mut self) {
        self.panel_beside = false;
    }

    /// Whether a machine can be seen in one of the tabs
    fn shows_machine(&self) -> bool {
        self.dock_layout.open_tabs().any(|tab| match tab {
            Tab::Machine(id) => self.is_loaded(*id),
            _ => false,
        })
    }

    fn is_loaded(&self, id: MachineId) -> bool {
        self.machines
            .iter()
            .any(|view| view.id == id && view.loaded)
    }

    /// What the icons at the left edge mark
    fn shown(&self) -> Shown {
        let panel = self.side_panel();
        let is_alone = panel == SidePanel::Hidden;
        let mut tabs = self.dock_layout.open_tabs();
        let is_library = |tab: &Tab| matches!(tab, Tab::Machine(id) if !self.is_loaded(*id));
        Shown {
            panel,
            library: is_alone && self.dock_layout.open_tabs().any(is_library),
            settings: is_alone && tabs.any(|tab| *tab == Tab::Settings),
        }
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
        self.property_pane.has_machine = loaded;
        let view = self.machine();
        view.loaded = loaded;
        if view.system_name != system_name {
            view.system_name = system_name.to_string();
        }
    }

    /// Render the UI
    #[allow(deprecated)] // Panel::show() is deprecated in egui 0.34 in favour of show_inside(),
                         // but show_inside() requires &mut Ui rather than &Context, which
                         // requires a larger refactor of the rendering pipeline.
    pub fn ui(&mut self, ctx: &Context, scaling_mode: ScalingMode, input: &mut InputView) {
        if !self.themed {
            theme::install(ctx);
            self.themed = true;
        }

        if self.shows_machine() {
            self.panel_beside = false;
        }
        let shown = self.shown();
        self.menu_bar.side_panel = shown.panel;
        self.menu_bar.has_side_panel = self.side_panel != SidePanel::Hidden;
        if shown.panel != SidePanel::Input || self.picture_only {
            self.input_panel.stop_capture();
        }

        self.tab_manager.emulator_pointer = None;
        self.machines
            .iter_mut()
            .for_each(|view| view.visible = false);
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

        if let Some(command) = self.new_machine_dialog.show(ctx) {
            self.menu_bar.run(command);
        }

        ctx.root_ui(|ui| {
            if show_menu {
                Panel::top("menu_bar")
                    .frame(fill(theme::PANEL).inner_margin(Margin::symmetric(8, 4)))
                    .show(ui, |ui| self.menu_bar.ui(ui));
            }
            let time = ctx.input(|input| input.time);
            self.notice.take_if(|(_, end)| time >= *end);
            if self.picture_only {
                CentralPanel::default()
                    .frame(fill(Color32::BLACK))
                    .show(ui, |ui| {
                        let id = self.tab_manager.active_machine;
                        if let Some(view) = self.machines.iter_mut().find(|v| v.id == id) {
                            view.visible = true;
                            if view.loaded {
                                self.tab_manager.picture(ui, view, scaling_mode);
                            }
                        }
                    });
                if let Some((text, _)) = &self.notice {
                    Area::new(Id::unique("notice"))
                        .anchor(Align2::CENTER_TOP, [0.0, 48.0])
                        .interactable(false)
                        .show(ctx, |ui| {
                            fill(theme::PANEL).inner_margin(12).show(ui, |ui| {
                                ui.label(RichText::new(text).size(18.0).color(theme::STRONG));
                            });
                        });
                }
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
                    command = side_bar::icon_bar(ui, shown);
                });
            // Its icon opens and closes the debugger with the inspector.
            if let Some(Command::ShowSidePanel(panel)) = &command {
                if *panel == SidePanel::Debugger {
                    self.dock_layout.show_inspector();
                } else if shown.panel == SidePanel::Debugger && *panel == SidePanel::Hidden {
                    self.dock_layout.hide_inspector();
                }
            }
            if shown.panel != SidePanel::Hidden {
                let width = ui.available_width();
                Panel::left("side_panel")
                    .default_size(280.0_f32.min(width * 0.5))
                    .size_range(180.0_f32.min(width * 0.5)..=(width * 0.6).min(600.0))
                    .resizable(true)
                    .frame(fill(theme::PANEL))
                    .show(ui, |ui| match shown.panel {
                        SidePanel::SaveStates => {
                            let slots = self.menu_bar.save_slots.as_deref();
                            command = command.take().or(side_bar::save_states(ui, slots));
                        }
                        SidePanel::Input => self.input_panel.ui(ui, input),
                        SidePanel::Debugger => {
                            let picked = self.debugger(ui);
                            command = command.take().or(picked);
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
                let panel = if self.menu_bar.inspector_beside {
                    let width = ui.available_width();
                    Panel::right("inspector_beside")
                        .default_size(width * 0.45)
                        .size_range(200.0_f32.min(width * 0.5)..=width * 0.8)
                } else {
                    Panel::bottom("inspector_dock")
                        .default_size(250.0)
                        .min_size(100.0)
                };
                panel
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
                        library_tab: &mut self.library_tab,
                        settings_tab: &mut self.settings_tab,
                        menu_bar: &self.menu_bar,
                        property_pane: &mut self.property_pane,
                        only_library: self.machines.len() == 1 && !self.machines[0].loaded,
                        machines: &mut self.machines,
                        scaling_mode,
                        closed: &mut self.closed,
                        add_tab: &mut self.add_tab,
                    };
                    DockArea::new(&mut self.dock_layout.main_state)
                        .id(Id::unique("main"))
                        .style(theme::dock_style(ui, theme::BACKGROUND, 0))
                        .show_leaf_close_all_buttons(false)
                        .show_leaf_collapse_buttons(false)
                        .draggable_tabs(true)
                        .show_add_buttons(true)
                        .show_inside(ui, &mut viewer);
                });
            let command = command.or(self.tab_manager.pending_menu_action.take());
            if let Some(command) = command {
                self.menu_bar.run(command);
            }
        });
        self.show_machine_warnings(ctx);
        focus_ring(ctx);
    }
}

impl EguiApp {
    /// The panel for the debugger. Returns what the user picked.
    fn debugger(&mut self, ui: &mut egui::Ui) -> Option<Command> {
        let dock = &mut self.dock_layout;
        let tabs = dock.inspector_state.iter_all_tabs();
        let tabs: Vec<_> = tabs.map(|(_, tab)| tab.clone()).collect();
        let open = dock.open_inspector_tab().filter(|_| dock.inspector_visible);
        let is_beside = self.menu_bar.inspector_beside;
        let is_loaded = self.tab_manager.system_loaded;
        let is_paused = is_loaded.then_some(self.menu_bar.current_speed == 0);
        match side_bar::debugger(ui, &tabs, open, is_beside, is_paused)? {
            DebuggerAction::Run(command) => Some(command),
            DebuggerAction::ShowTab(tab) => {
                dock.show_inspector_tab(&tab);
                None
            }
        }
    }
}

/// Show which control the keys go to.
fn focus_ring(ctx: &Context) {
    let focused = ctx.memory(|memory| memory.focused());
    if let Some(control) = focused.and_then(|id| ctx.read_response(id)) {
        let painter = ctx
            .layer_painter(control.layer_id)
            .with_clip_rect(control.interact_rect);
        let stroke = Stroke::new(1.0, theme::STRONG);
        painter.rect_stroke(control.rect, 2.0, stroke, StrokeKind::Inside);
    }
}

impl Default for EguiApp {
    fn default() -> Self {
        Self::new()
    }
}

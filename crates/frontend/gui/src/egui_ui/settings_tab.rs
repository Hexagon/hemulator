//! Tab with the settings of the program, with a search

use super::menu_bar::MenuBar;
use super::property_pane::PropertyPane;
use super::theme;
use crate::commands::Command;
use crate::display_filter::DisplayFilter;
use crate::settings::{PictureFrame, ScalingMode};
use egui::{ComboBox, Frame, RichText, ScrollArea, Slider, TextEdit, Ui};

#[derive(Clone, Copy)]
enum Setting {
    Filter,
    Scaling,
    PictureFrame,
    SquarePixels,
    Gpu,
    Volume,
    Mute,
    Mouse,
    MouseSpeed,
    Buttons,
    InterfaceSize,
    SidePanel,
    Reopen,
    DataFolder,
}

/// Group, name, description, and other words that find it
const SETTINGS: [(Setting, &str, &str, &str, &str); 14] = [
    (
        Setting::Filter,
        "Display",
        "Filter",
        "The look of an old screen. A project can have its own.",
        "crt shader scanlines trinitron vga lcd monitor",
    ),
    (
        Setting::Scaling,
        "Display",
        "Scaling",
        "How the picture fills its place in the window.",
        "size zoom stretch fit original aspect",
    ),
    (
        Setting::PictureFrame,
        "Display",
        "Frame",
        "What is drawn around the picture, such as the case of an old television.",
        "border bezel tv monitor arcade handheld decoration",
    ),
    (
        Setting::SquarePixels,
        "Display",
        "Square pixels",
        "Fit without the pixel shape of the original TV or monitor.",
        "aspect ratio",
    ),
    (
        Setting::Gpu,
        "Display",
        "3D with the graphics card",
        "The Voodoo cards and the GeForce 3 in a PC are drawn by the graphics card of this computer when that is faster than its processor. The picture is the same. The N64 needs it for higher resolutions than the original.",
        "gpu 3dfx nvidia n64 resolution accelerator vulkan direct3d metal hardware",
    ),
    (Setting::Volume, "Sound", "Volume", "", "audio loud"),
    (Setting::Mute, "Sound", "Mute", "", "audio silent off"),
    (
        Setting::Mouse,
        "Input",
        "Mouse",
        "Let the emulated machine use the mouse. A project can have its own.",
        "pointer light gun paddle capture",
    ),
    (
        Setting::MouseSpeed,
        "Input",
        "Mouse speed",
        "How far the emulated mouse moves.",
        "sensitivity pointer",
    ),
    (
        Setting::Buttons,
        "Input",
        "Keys and gamepads",
        "Which keys and buttons the emulated controllers have, and the key for shortcuts.",
        "keyboard controller joystick bindings mapping host player",
    ),
    (
        Setting::InterfaceSize,
        "Window",
        "Size",
        "Texts and controls of this window. The picture of the machine stays as it is.",
        "zoom scale font big small dpi",
    ),
    (
        Setting::SidePanel,
        "Window",
        "Side panel",
        "The panel to the left of the picture, with the media and hardware of the machine.",
        "bar hide show",
    ),
    (
        Setting::Reopen,
        "Window",
        "Open the last machines at start",
        "The machines are turned on again, they do not go on where they were.",
        "restore tabs session",
    ),
    (
        Setting::DataFolder,
        "Files",
        "Data folder",
        "The folder with settings, saved games, screenshots and printouts.",
        "config.json directory",
    ),
];

/// Whether every word of the search is in one of the texts
fn fits(query: &str, texts: [&str; 4]) -> bool {
    let texts = texts.map(str::to_lowercase);
    let query = query.to_lowercase();
    let mut words = query.split_whitespace();
    words.all(|word| texts.iter().any(|text| text.contains(word)))
}

#[derive(Default)]
pub struct SettingsTab {
    query: String,
}

impl SettingsTab {
    /// Returns what the user changed.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        menu: &MenuBar,
        scaling: ScalingMode,
        pane: &mut PropertyPane,
    ) -> Option<Command> {
        let mut command = None;
        Frame::new().inner_margin(20).show(ui, |ui| {
            let search = TextEdit::singleline(&mut self.query)
                .hint_text("Search settings")
                .margin(egui::vec2(8.0, 6.0))
                .desired_width(f32::INFINITY);
            ui.add(search);
            ui.add_space(8.0);
            ScrollArea::vertical()
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    let mut last_group = "";
                    let mut found = false;
                    for (setting, group, name, description, words) in SETTINGS {
                        if !fits(&self.query, [group, name, description, words]) {
                            continue;
                        }
                        found = true;
                        if group != last_group {
                            ui.add_space(10.0);
                            ui.label(RichText::new(group).size(18.0).strong());
                            ui.separator();
                            last_group = group;
                        }
                        ui.add_space(4.0);
                        ui.label(RichText::new(name).strong());
                        if !description.is_empty() {
                            ui.label(RichText::new(description).color(theme::DIM));
                        }
                        let changed = control(ui, setting, menu, scaling, pane);
                        command = changed.or(command.take());
                        ui.add_space(10.0);
                    }
                    if !found {
                        ui.label(RichText::new("No setting fits the search").weak());
                    }
                });
        });
        command
    }
}

fn control(
    ui: &mut Ui,
    setting: Setting,
    menu: &MenuBar,
    scaling: ScalingMode,
    pane: &mut PropertyPane,
) -> Option<Command> {
    const WIDTH: f32 = 240.0;
    match setting {
        Setting::Filter => {
            let mut filter = menu.current_filter;
            ComboBox::from_id_salt("setting_filter")
                .width(WIDTH)
                .selected_text(filter.name())
                .show_ui(ui, |ui| {
                    for choice in DisplayFilter::ALL {
                        ui.selectable_value(&mut filter, choice, choice.name())
                            .on_hover_text(choice.description());
                    }
                });
            (filter != menu.current_filter).then_some(Command::SetDisplayFilter(filter))
        }
        Setting::Scaling => {
            let mut mode = scaling;
            ComboBox::from_id_salt("setting_scaling")
                .width(WIDTH)
                .selected_text(mode.name())
                .show_ui(ui, |ui| {
                    for choice in [
                        ScalingMode::Original,
                        ScalingMode::Fit,
                        ScalingMode::Stretch,
                    ] {
                        ui.selectable_value(&mut mode, choice, choice.name());
                    }
                });
            (mode != scaling).then_some(Command::SetScaling(mode))
        }
        Setting::PictureFrame => {
            let mut frame = menu.picture_frame;
            ComboBox::from_id_salt("setting_picture_frame")
                .width(WIDTH)
                .selected_text(frame.name())
                .show_ui(ui, |ui| {
                    for choice in PictureFrame::ALL {
                        ui.selectable_value(&mut frame, choice, choice.name());
                    }
                });
            (frame != menu.picture_frame).then_some(Command::SetPictureFrame(frame))
        }
        Setting::SquarePixels => {
            let mut on = menu.square_pixels;
            let changed = ui.checkbox(&mut on, "Use square pixels").changed();
            changed.then_some(Command::ToggleSquarePixels)
        }
        Setting::Volume => {
            let mut volume = menu.volume;
            let slider = ui.add(Slider::new(&mut volume, 0..=100).suffix("%"));
            let done = !slider.dragged();
            let changed = slider.changed() || slider.drag_stopped();
            changed.then_some(Command::SetVolume(volume, done))
        }
        Setting::Gpu => {
            let mut on = menu.use_gpu;
            let changed = ui.checkbox(&mut on, "Use the graphics card").changed();
            changed.then_some(Command::ToggleGpu)
        }
        Setting::Mute => {
            let mut on = menu.muted;
            let changed = ui.checkbox(&mut on, "Turn the sound off").changed();
            changed.then_some(Command::ToggleMute)
        }
        Setting::Mouse => {
            ui.checkbox(&mut pane.mouse_enabled, "Use the mouse");
            None
        }
        Setting::MouseSpeed => {
            let slider = Slider::new(&mut pane.mouse_sensitivity, 0.1..=5.0).step_by(0.1);
            ui.add_enabled(pane.mouse_enabled, slider);
            None
        }
        Setting::Buttons => {
            let clicked = ui.button("Configure...").clicked();
            clicked.then_some(Command::ConfigureInput)
        }
        Setting::InterfaceSize => {
            let mut picked = None;
            ComboBox::from_id_salt("interface_size")
                .selected_text(format!("{} %", menu.interface_size))
                .show_ui(ui, |ui| {
                    for size in [80, 90, 100, 110, 125, 150, 175, 200] {
                        let text = format!("{size} %");
                        if ui
                            .selectable_label(menu.interface_size == size, text)
                            .clicked()
                        {
                            picked = Some(Command::SetInterfaceSize(size));
                        }
                    }
                });
            picked
        }
        Setting::SidePanel => {
            let mut on = menu.has_side_panel;
            let text = "Show the side panel beside a machine";
            let changed = ui.checkbox(&mut on, text).changed();
            changed.then_some(Command::KeepSidePanel(on))
        }
        Setting::Reopen => {
            let mut on = menu.reopen_machines;
            let changed = ui.checkbox(&mut on, "Open the machines again").changed();
            changed.then_some(Command::ToggleReopenMachines)
        }
        Setting::DataFolder => {
            let clicked = ui.button("Open Data Folder").clicked();
            clicked.then_some(Command::OpenDataFolder)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_found_by_any_of_their_words() {
        let find = |query| -> Vec<_> {
            let fitting = SETTINGS
                .into_iter()
                .filter(|(_, group, name, text, words)| fits(query, [group, name, text, words]));
            fitting.map(|(_, _, name, _, _)| name).collect()
        };
        assert_eq!(find("").len(), SETTINGS.len());
        assert_eq!(find("CRT"), ["Filter"]);
        assert_eq!(find("mouse speed"), ["Mouse speed"]);
        assert_eq!(find("sound"), ["Volume", "Mute"]);
        assert!(find("nothing").is_empty());
    }
}

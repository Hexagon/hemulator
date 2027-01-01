//! The New PC guide: choose a preset, a hard disk and what to install from.

use super::property_pane::{size_label, FAT32_NOTE, HARD_DISK_SIZES_MB};
use crate::pc_presets::{PcPreset, PC_PRESETS};
use egui::{Button, RichText, Ui};
use emu_frontend::new_pc::NewPcRequest;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub enum NewPcAction {
    /// Ask for the file or folder of this mount point.
    ChooseMedia(&'static str),
    Create(NewPcRequest),
}

/// Dialog state (lives in `EguiApp`)
pub struct NewPcDialog {
    open: bool,
    request: NewPcRequest,
}

impl Default for NewPcDialog {
    fn default() -> Self {
        let preset = &PC_PRESETS[0];
        Self {
            open: false,
            request: NewPcRequest {
                preset,
                hard_disk_mb: Some(preset.hard_disk_mb),
                media: BTreeMap::new(),
            },
        }
    }
}

impl NewPcDialog {
    pub fn open(&mut self) {
        *self = Self {
            open: true,
            ..Self::default()
        };
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn set_media(&mut self, mount_id: &'static str, path: PathBuf) {
        self.request.media.insert(mount_id, path);
    }

    fn choose_preset(&mut self, preset: &'static PcPreset) {
        self.request.preset = preset;
        self.request.hard_disk_mb = Some(preset.hard_disk_mb);
    }

    /// What to create. A CD that was chosen for another preset is left out.
    fn request(&self) -> NewPcRequest {
        let mut request = self.request.clone();
        if !request.preset.has_cd_rom {
            request.media.remove("CDROM");
        }
        request
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<NewPcAction> {
        if !self.open {
            return None;
        }
        let mut open = true;
        let mut action = None;
        egui::Window::new("New PC")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                // The buttons below stay in sight in a small window.
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height((ctx.content_rect().height() - 150.0).max(100.0))
                    .show(ui, |ui| action = self.choices(ui));
                ui.separator();
                action = self.buttons(ui).or(action.take());
            });
        self.open &= open;
        action
    }

    fn choices(&mut self, ui: &mut Ui) -> Option<NewPcAction> {
        let mut action = None;

        ui.label(RichText::new("1. Hardware").strong());
        for preset in &PC_PRESETS {
            let picked = self.request.preset == preset;
            if ui.radio(picked, preset.name).clicked() && !picked {
                self.choose_preset(preset);
            }
        }
        ui.add_space(3.0);
        let preset = self.request.preset;
        let motherboard = format!("Motherboard: {}", preset.motherboard());
        ui.label(RichText::new(motherboard).weak());
        ui.label(RichText::new(preset.hardware).weak());
        if let Some(missing) = preset.missing() {
            let note = format!("{missing} The processor is emulated instead, which is slow.");
            ui.label(RichText::new(note).color(super::theme::AMBER));
        }
        ui.label(RichText::new(format!("Screen filter: {}", preset.filter.name())).weak());

        ui.add_space(8.0);
        ui.label(RichText::new("2. Hard disk C:").strong());
        let size = &mut self.request.hard_disk_mb;
        let label = |size: Option<u32>| size.map_or("None".into(), size_label);
        egui::ComboBox::from_id_salt("new_pc_hard_disk")
            .width(260.0)
            .selected_text(label(*size))
            .show_ui(ui, |ui| {
                let sizes = HARD_DISK_SIZES_MB.map(Some);
                for choice in sizes.into_iter().chain([None]) {
                    ui.selectable_value(size, choice, label(choice));
                }
            });
        if size.is_some_and(|mb| mb > emu_pc::MAX_FAT16_MB) {
            ui.label(RichText::new(FAT32_NOTE).weak());
        }

        ui.add_space(8.0);
        ui.label(RichText::new("3. Install from").strong());
        ui.label(RichText::new(self.request.preset.first_step).weak());
        ui.add_space(3.0);
        egui::Grid::new("new_pc_media")
            .num_columns(3)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                for (id, name) in [
                    ("FloppyA", "Floppy A:"),
                    ("CDROM", "CD-ROM"),
                    (emu_pc::FOLDER_MOUNT, "Folder as D:"),
                ] {
                    if id == "CDROM" && !self.request.preset.has_cd_rom {
                        continue;
                    }
                    ui.label(name);
                    if ui.button("Choose...").clicked() {
                        action = Some(NewPcAction::ChooseMedia(id));
                    }
                    ui.horizontal(|ui| self.chosen_media(ui, id));
                    ui.end_row();
                }
            });
        ui.label(RichText::new("Change disks later under View > Mount Points.").weak());
        action
    }

    fn buttons(&mut self, ui: &mut Ui) -> Option<NewPcAction> {
        let mut action = None;
        ui.horizontal(|ui| {
            let create = Button::new(RichText::new("Create and Start...").strong());
            let create = ui
                .add(create)
                .on_hover_text("Choose where to save the PC: a project file and its hard disk");
            if create.clicked() {
                action = Some(NewPcAction::Create(self.request()));
            }
            if ui.button("Cancel").clicked() {
                self.open = false;
            }
        });
        action
    }

    fn chosen_media(&mut self, ui: &mut Ui, id: &'static str) {
        let Some(path) = self.request.media.get(id) else {
            ui.label(RichText::new("None").weak());
            return;
        };
        let remove = ui.small_button("Remove").clicked();
        let name = path.file_name().unwrap_or(path.as_os_str());
        ui.add(egui::Label::new(name.to_string_lossy()).truncate())
            .on_hover_text(path.to_string_lossy());
        if remove {
            self.request.media.remove(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preset_brings_its_disk_size_and_drives() {
        let mut dialog = NewPcDialog::default();
        dialog.choose_preset(&PC_PRESETS[3]);
        assert_eq!(dialog.request().hard_disk_mb, Some(504));
        dialog.set_media("CDROM", "win95.iso".into());
        dialog.set_media("FloppyA", "boot.img".into());
        assert_eq!(dialog.request().media.len(), 2);

        dialog.choose_preset(&PC_PRESETS[0]);
        let request = dialog.request();
        assert_eq!(request.hard_disk_mb, Some(20));
        assert!(!request.media.contains_key("CDROM"));

        dialog.open();
        assert!(dialog.request().media.is_empty());
    }

    #[test]
    fn suggested_disk_sizes_are_in_the_list() {
        for preset in &PC_PRESETS {
            assert!(HARD_DISK_SIZES_MB.contains(&preset.hard_disk_mb));
        }
    }
}

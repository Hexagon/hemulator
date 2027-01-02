//! The New PC guide: choose a preset, a hard disk and what to install from.

use super::property_pane::{size_label, BLANK_DISK_SIZES_GB, FAT32_NOTE, HARD_DISK_SIZES_MB};
use crate::pc_presets::{self, PcKind, PcPreset, PC_PRESETS};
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

/// Where a preset can be installed from: mount points and their names
fn drives(preset: &PcPreset) -> Vec<(&'static str, &'static str)> {
    let disc = preset.has_cd_rom;
    match preset.kind {
        PcKind::Classic => [
            Some(("FloppyA", "Floppy A:")),
            disc.then_some(("CDROM", "CD-ROM")),
            Some((emu_pc::FOLDER_MOUNT, "Folder as D:")),
        ]
        .into_iter()
        .flatten()
        .collect(),
        PcKind::Pc64 => vec![("CDROM", "DVD or CD")],
    }
}

/// Sizes of hard disks for a preset, in MB
fn disk_sizes(preset: &PcPreset) -> Vec<u32> {
    match preset.kind {
        PcKind::Classic => HARD_DISK_SIZES_MB.to_vec(),
        PcKind::Pc64 => BLANK_DISK_SIZES_GB.map(|gb| gb * 1024).to_vec(),
    }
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

    /// Open with the first preset of this kind.
    pub fn open_at(&mut self, kind: PcKind) {
        self.open();
        if let Some(preset) = pc_presets::all().find(|preset| preset.kind == kind) {
            self.choose_preset(preset);
        }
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

    /// What to create. What was chosen for a drive of another preset is left out.
    fn request(&self) -> NewPcRequest {
        let mut request = self.request.clone();
        let drives = drives(request.preset);
        request
            .media
            .retain(|id, _| drives.iter().any(|(drive, _)| drive == id));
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
        for preset in pc_presets::all() {
            let picked = self.request.preset == preset;
            if ui.radio(picked, preset.name).clicked() && !picked {
                self.choose_preset(preset);
            }
        }
        ui.add_space(3.0);
        let preset = self.request.preset;
        if let Some(motherboard) = preset.motherboard() {
            ui.label(RichText::new(format!("Motherboard: {motherboard}")).weak());
        }
        ui.label(RichText::new(preset.hardware).weak());
        if let Some(missing) = preset.missing() {
            ui.label(RichText::new(missing).color(super::theme::AMBER));
        }
        ui.label(RichText::new(format!("Screen filter: {}", preset.filter.name())).weak());

        ui.add_space(8.0);
        let is_classic = preset.kind == PcKind::Classic;
        let title = if is_classic {
            "2. Hard disk C:"
        } else {
            "2. Hard disk"
        };
        ui.label(RichText::new(title).strong());
        let size = &mut self.request.hard_disk_mb;
        let label = |size: Option<u32>| match size {
            Some(mb) if is_classic => size_label(mb),
            Some(mb) => format!("{} GB", mb / 1024),
            None => "None".into(),
        };
        egui::ComboBox::from_id_salt("new_pc_hard_disk")
            .width(260.0)
            .selected_text(label(*size))
            .show_ui(ui, |ui| {
                let sizes = disk_sizes(preset).into_iter().map(Some);
                for choice in sizes.chain([None]) {
                    ui.selectable_value(size, choice, label(choice));
                }
            });
        if !is_classic {
            ui.label(RichText::new("The file grows as it is filled.").weak());
        } else if size.is_some_and(|mb| mb > emu_pc::MAX_FAT16_MB) {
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
                for (id, name) in drives(self.request.preset) {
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
    use crate::pc_presets::PC64_PRESETS;

    #[test]
    fn a_preset_brings_its_disk_size_and_drives() {
        let mut dialog = NewPcDialog::default();
        dialog.choose_preset(&PC_PRESETS[5]);
        assert_eq!(dialog.request().hard_disk_mb, Some(504));
        dialog.set_media("CDROM", "win95.iso".into());
        dialog.set_media("FloppyA", "boot.img".into());
        assert_eq!(dialog.request().media.len(), 2);

        dialog.choose_preset(&PC_PRESETS[0]);
        let request = dialog.request();
        assert_eq!(request.hard_disk_mb, Some(20));
        assert!(!request.media.contains_key("CDROM"));

        // The PC of today has no floppy drive.
        dialog.choose_preset(&PC64_PRESETS[0]);
        let request = dialog.request();
        assert_eq!(Vec::from_iter(request.media.keys()), [&"CDROM"]);

        dialog.open();
        assert!(dialog.request().media.is_empty());
        dialog.open_at(PcKind::Pc64);
        assert_eq!(dialog.request().preset, &PC64_PRESETS[0]);
    }

    #[test]
    fn suggested_disk_sizes_are_in_the_list() {
        for preset in pc_presets::all() {
            assert!(disk_sizes(preset).contains(&preset.hard_disk_mb));
        }
    }
}

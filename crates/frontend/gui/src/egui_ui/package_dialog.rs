//! Exporting a package: what goes in it.

use egui::{Button, Color32, RichText, Ui};
use emu_core::MountKind;
use std::path::PathBuf;

/// A file of the running system that can go in a package
#[derive(Debug, Clone, PartialEq)]
pub struct PackageItem {
    pub mount_id: String,
    /// Name of the mount point
    pub mount: String,
    pub kind: MountKind,
    /// The file, or the folder that is a drive of the PC
    pub path: PathBuf,
    /// `None` if the file is missing
    pub size: Option<u64>,
    pub included: bool,
    /// Why it is not included unless the user wants it
    pub note: Option<&'static str>,
}

/// Dialog state (lives in `EguiApp`)
#[derive(Default)]
pub struct PackageDialog {
    /// The files to choose from while the dialog is open
    items: Option<Vec<PackageItem>>,
}

impl PackageDialog {
    pub fn open(&mut self, items: Vec<PackageItem>) {
        self.items = Some(items);
    }

    pub fn close(&mut self) {
        self.items = None;
    }

    /// Returns the items when the user wants to export.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Vec<PackageItem>> {
        let items = self.items.as_mut()?;
        let mut open = true;
        let mut export = false;
        let mut cancel = false;
        egui::Window::new("Export as Package")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(460.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                ui.label("The settings of the machine and these files become one file:");
                ui.add_space(3.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height((ctx.content_rect().height() - 260.0).max(100.0))
                    .show(ui, |ui| {
                        for item in items.iter_mut() {
                            item_ui(ui, item);
                        }
                        if items.is_empty() {
                            ui.label(RichText::new("No files").weak());
                        }
                    });
                ui.separator();
                for text in [
                    "Shut down Windows or DOS programs in the machine first. A disk \
                     that is in use is packed as it is after a power cut.",
                    "Before you share a package: most systems and games are protected by \
                     copyright, and a disk can hold product keys, passwords and your own files.",
                ] {
                    ui.label(RichText::new(text).weak());
                    ui.add_space(3.0);
                }
                ui.horizontal(|ui| {
                    let button = Button::new(RichText::new("Export...").strong());
                    let button = ui.add_enabled(is_complete(items), button);
                    let button = button.on_disabled_hover_text("Untick the files that are missing");
                    export = button.clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        if export {
            return Some(items.clone());
        }
        if cancel || !open {
            self.close();
        }
        None
    }
}

/// Whether nothing that is missing is to be packed
fn is_complete(items: &[PackageItem]) -> bool {
    items
        .iter()
        .all(|item| !item.included || item.size.is_some())
}

fn item_ui(ui: &mut Ui, item: &mut PackageItem) {
    let name = item.path.file_name().unwrap_or(item.path.as_os_str());
    let mount = item.mount.trim_end_matches(':');
    let text = format!("{mount}: {}", name.to_string_lossy());
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            match item.size {
                Some(size) => ui.label(RichText::new(size_text(size)).weak()),
                None => ui.label(RichText::new("Missing").color(Color32::LIGHT_RED)),
            };
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.checkbox(&mut item.included, "");
                ui.add(egui::Label::new(text).truncate())
                    .on_hover_text(item.path.to_string_lossy());
            });
        });
    });
    if let Some(note) = item.note {
        ui.indent("note", |ui| ui.label(RichText::new(note).weak().small()));
    }
}

/// A size in the largest unit that fits
pub fn size_text(size: u64) -> String {
    match size {
        0..1024 => format!("{size} bytes"),
        1024..0x10_0000 => format!("{} KB", size >> 10),
        0x10_0000..0x4000_0000 => format!("{:.1} MB", size as f64 / 1_048_576.0),
        _ => format!("{:.1} GB", size as f64 / 1_073_741_824.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_files_have_to_be_unticked() {
        let mut item = PackageItem {
            mount_id: "FloppyA".into(),
            mount: "Floppy Drive A:".into(),
            kind: MountKind::Disk,
            path: "a.img".into(),
            size: None,
            included: true,
            note: None,
        };
        assert!(!is_complete(std::slice::from_ref(&item)));
        item.included = false;
        assert!(is_complete(std::slice::from_ref(&item)));
    }

    #[test]
    fn sizes_are_short() {
        let sizes = [0, 1023, 1_474_560, 504 << 20, 3 << 30].map(size_text);
        let expected = ["0 bytes", "1023 bytes", "1.4 MB", "504.0 MB", "3.0 GB"];
        assert_eq!(sizes, expected);
    }
}

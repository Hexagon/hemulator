//! Choosing a file in an archive that has several, such as the disks of a game.

use egui::{Button, RichText, TextEdit};
use std::path::{Path, PathBuf};

/// What the file is for
#[derive(Debug, Clone, PartialEq)]
pub enum FilePurpose {
    /// Start this game
    Game,
    /// Put it in this mount point
    Mount(String),
}

/// Lists longer than this get a field to search in
const LONG_LIST: usize = 15;

/// Dialog state (lives in `EguiApp`)
#[derive(Default)]
pub struct ArchiveDialog {
    request: Option<Request>,
}

struct Request {
    purpose: FilePurpose,
    archive: PathBuf,
    files: Vec<PathBuf>,
    search: String,
}

impl ArchiveDialog {
    /// Ask for one of `files`, which are in `archive`.
    pub fn open(&mut self, purpose: FilePurpose, archive: PathBuf, files: Vec<PathBuf>) {
        self.request = Some(Request {
            purpose,
            archive,
            files,
            search: String::new(),
        });
    }

    pub fn close(&mut self) {
        self.request = None;
    }

    /// Returns the chosen file, once.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<(FilePurpose, PathBuf)> {
        let request = self.request.as_mut()?;
        let mut open = true;
        let mut chosen = None;
        let title = match request.purpose {
            FilePurpose::Game => "Choose a game",
            FilePurpose::Mount(_) => "Choose a file",
        };
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                let name = request.archive.file_name().unwrap_or_default();
                let count = request.files.len();
                let text = format!("{} has {count} files:", name.to_string_lossy());
                ui.label(RichText::new(text).weak());
                if count > LONG_LIST {
                    let field = TextEdit::singleline(&mut request.search).hint_text("Search");
                    ui.add(field.desired_width(f32::INFINITY));
                }
                ui.add_space(3.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height((ctx.content_rect().height() - 150.0).max(100.0))
                    .show(ui, |ui| {
                        for file in request.matches() {
                            let button = Button::new(request.label_of(file));
                            let button = ui.add(button.truncate().frame(false));
                            if button.on_hover_text(request.name_of(file)).clicked() {
                                chosen = Some((request.purpose.clone(), file.clone()));
                            }
                        }
                    });
            });
        if chosen.is_some() || !open {
            self.close();
        }
        chosen
    }
}

impl Request {
    /// Name in the archive, with its folders
    fn name_of(&self, file: &Path) -> String {
        let name = file.strip_prefix(&self.archive).unwrap_or(file);
        name.to_string_lossy().into_owned()
    }

    /// The name comes first, so that it is seen when the folders are long. They
    /// are left out if they are the same for all files.
    fn label_of(&self, file: &Path) -> String {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let folder = file.parent();
        if self.files.iter().all(|other| other.parent() == folder) {
            return name.into_owned();
        }
        match folder.map(|folder| self.name_of(folder)) {
            Some(folder) if !folder.is_empty() => format!("{name} ({folder})"),
            _ => name.into_owned(),
        }
    }

    fn matches(&self) -> impl Iterator<Item = &PathBuf> {
        let search = self.search.trim().to_lowercase();
        let files = self.files.iter();
        files.filter(move |file| self.name_of(file).to_lowercase().contains(&search))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_looks_at_the_name_in_the_archive() {
        let archive = PathBuf::from("/games/Snake pack.zip");
        let files = ["Snake.nes", "more/Tennis.nes"].map(|name| archive.join(name));
        let mut request = Request {
            purpose: FilePurpose::Game,
            archive,
            files: files.to_vec(),
            search: String::new(),
        };
        assert_eq!(request.matches().count(), 2);
        request.search = " snake".into();
        assert_eq!(request.matches().collect::<Vec<_>>(), [&files[0]]);
        request.search = "MORE".into();
        assert_eq!(request.matches().collect::<Vec<_>>(), [&files[1]]);

        assert_eq!(request.label_of(&files[0]), "Snake.nes");
        assert_eq!(request.label_of(&files[1]), "Tennis.nes (more)");
        request.files.remove(0);
        assert_eq!(request.label_of(&files[1]), "Tennis.nes");
    }
}

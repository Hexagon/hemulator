//! What a tab without a machine shows: the user's games and projects, those used last and
//! what is in the folders of the library, and ways to open others

use super::start_page;
use super::theme::{self, icons};
use crate::commands::Command;
use egui::text::{LayoutJob, TextFormat};
use egui::{
    pos2, vec2, Align2, Button, Color32, ColorImage, ComboBox, FontId, Frame, Rect, Role,
    ScrollArea, Sense, Stroke, StrokeKind, TextEdit, TextureHandle, TextureOptions, Ui, UiBuilder,
    WidgetInfo,
};
use emu_frontend::library::{self, Found, Game};
use emu_frontend::rom_detect::{Kind, SystemType};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

const CARD: egui::Vec2 = vec2(168.0, 168.0);
const PICTURE_HEIGHT: f32 = 118.0;
const GAP: f32 = 12.0;
const HEADING_HEIGHT: f32 = 38.0;
const NOTE_HEIGHT: f32 = 26.0;
/// Pictures read from the disk for each time the window is drawn
const PICTURES_AT_ONCE: usize = 4;

/// The games of one search
#[derive(Default)]
struct Games {
    recent: Vec<Game>,
    folders: Vec<Folder>,
}

struct Folder {
    path: PathBuf,
    games: Vec<Game>,
    is_missing: bool,
}

#[derive(Default)]
pub struct LibraryTab {
    recent: Vec<PathBuf>,
    folders: Vec<PathBuf>,
    /// What is shown is out of date.
    is_old: bool,
    games: Games,
    /// The search that is going on. Its games replace the others when it is done.
    search: Option<(Receiver<Found>, Games)>,
    /// `None` for a game without a picture
    pictures: HashMap<PathBuf, Option<TextureHandle>>,
    query: String,
    system: Option<SystemType>,
}

enum Row<'a> {
    /// Name, number of games, and the folder if it is one
    Heading(&'a str, usize, Option<&'a Folder>),
    Note(&'static str),
    Cards(Vec<&'a Game>),
}

impl Row<'_> {
    fn height(&self) -> f32 {
        match self {
            Self::Heading(..) => HEADING_HEIGHT,
            Self::Note(_) => NOTE_HEIGHT,
            Self::Cards(_) => CARD.y + GAP,
        }
    }
}

impl LibraryTab {
    pub fn set_recent(&mut self, recent: &[String]) {
        self.recent = recent.iter().map(PathBuf::from).collect();
        self.is_old = true;
    }

    pub fn set_folders(&mut self, folders: &[String]) {
        self.folders = folders.iter().map(PathBuf::from).collect();
        self.is_old = true;
    }

    /// The picture of a game has changed, or that of all.
    pub fn forget_picture(&mut self, game: Option<&Path>) {
        match game {
            Some(game) => {
                self.pictures.remove(game);
            }
            None => self.pictures.clear(),
        }
    }

    /// Take in what the search has found, and start one if it is needed.
    fn update(&mut self, ui: &Ui) {
        if std::mem::take(&mut self.is_old) {
            let folder = |path: &PathBuf| Folder {
                path: path.clone(),
                games: Vec::new(),
                is_missing: false,
            };
            let games = Games {
                recent: Vec::new(),
                folders: self.folders.iter().map(folder).collect(),
            };
            let found = library::search(self.recent.clone(), self.folders.clone());
            self.search = Some((found, games));
        }
        let Some((search, games)) = &mut self.search else {
            return;
        };
        loop {
            match search.try_recv() {
                Ok(Found::Recent(game)) => games.recent.push(game),
                Ok(Found::InFolder(number, game)) => games.folders[number].games.push(game),
                Ok(Found::NoFolder(number)) => games.folders[number].is_missing = true,
                Err(TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                    return;
                }
                Err(TryRecvError::Disconnected) => break,
            }
        }
        self.games = std::mem::take(games);
        self.search = None;
    }

    /// Returns what the user picked.
    pub fn ui(&mut self, ui: &mut Ui) -> Option<Command> {
        self.update(ui);
        if self.recent.is_empty() && self.folders.is_empty() {
            return start_page::start_page(ui);
        }
        let mut command = None;
        Frame::new().inner_margin(20).show(ui, |ui| {
            command = self.tools(ui);
            ui.add_space(8.0);
            command = self.list(ui).or(command.take());
        });
        command
    }

    /// Search, filter and buttons
    fn tools(&mut self, ui: &mut Ui) -> Option<Command> {
        let mut command = None;
        ui.horizontal_wrapped(|ui| {
            let search = TextEdit::singleline(&mut self.query)
                .hint_text("Search the library")
                .margin(vec2(8.0, 6.0))
                .desired_width(240.0);
            ui.add(search);

            let folders = self.games.folders.iter().flat_map(|folder| &folder.games);
            let games = || self.games.recent.iter().chain(folders.clone());
            let systems = SystemType::ALL.into_iter();
            let systems = systems.filter(|system| games().any(|game| game.system == Some(*system)));
            let system = &mut self.system;
            let all = "All systems";
            ComboBox::from_id_salt("library_system")
                .width(130.0)
                .selected_text(system.map_or(all, SystemType::name))
                .show_ui(ui, |ui| {
                    ui.selectable_value(system, None, all);
                    for choice in systems {
                        ui.selectable_value(system, Some(choice), choice.name());
                    }
                });

            for (icon, name, hint, picked) in [
                (
                    icons::GAME_CONTROLLER,
                    "Open Game...",
                    "Load a ROM, disk or CD image. The system is detected.",
                    Command::OpenGame,
                ),
                (
                    icons::FOLDER_OPEN,
                    "Open Project...",
                    "Load a saved .hemu project",
                    Command::OpenProject,
                ),
                (
                    icons::PLUS,
                    "New Machine...",
                    "Choose a system, and see what it needs",
                    Command::NewMachine,
                ),
                (
                    icons::FOLDER_PLUS,
                    "Add Folder...",
                    "Show the games in a folder here. They stay where they are.",
                    Command::AddLibraryFolder,
                ),
            ] {
                let button = ui.button(format!("{icon}  {name}"));
                if button.on_hover_text(hint).clicked() {
                    command = Some(picked);
                }
            }
            if self.search.is_some() {
                ui.spinner().on_hover_text("Looking for games");
            } else {
                let button = ui.button(icons::ARROWS_CLOCKWISE);
                let name = "Look in the folders again";
                button.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
                self.is_old |= button.on_hover_text(name).clicked();
            }
        });
        command
    }

    fn fits(&self, game: &Game) -> bool {
        let system = game.system.map_or("", SystemType::name).to_lowercase();
        let name = game.name.to_lowercase();
        let query = self.query.to_lowercase();
        let mut words = query.split_whitespace();
        words.all(|word| name.contains(word) || system.contains(word))
            && (self.system.is_none() || game.system == self.system)
    }

    /// `columns` cards beside each other
    fn rows<'a>(&self, games: &'a Games, is_done: bool, columns: usize) -> Vec<Row<'a>> {
        let mut rows = Vec::new();
        let mut add = |name, all: &'a [Game], folder: Option<&'a Folder>| {
            let fitting: Vec<_> = all.iter().filter(|game| self.fits(game)).collect();
            if fitting.is_empty() && folder.is_none() {
                return;
            }
            rows.push(Row::Heading(name, fitting.len(), folder));
            if folder.is_some_and(|folder| folder.is_missing) {
                rows.push(Row::Note("The folder cannot be read"));
            } else if all.is_empty() && is_done {
                rows.push(Row::Note("No games found"));
            }
            let cards = fitting.chunks(columns);
            rows.extend(cards.map(|cards| Row::Cards(cards.to_vec())));
        };
        add("Recently Used", &games.recent, None);
        for folder in &games.folders {
            let name = folder.path.file_name().and_then(|name| name.to_str());
            let name = name.or(folder.path.to_str()).unwrap_or("Folder");
            add(name, &folder.games, Some(folder));
        }
        rows
    }

    fn list(&mut self, ui: &mut Ui) -> Option<Command> {
        let mut command = None;
        if self.folders.is_empty() {
            let text =
                "Add a folder to see the games in it. They stay where they are, and nothing \
                 is changed or downloaded.";
            ui.weak(text);
            ui.add_space(8.0);
        }
        // The first search is shown as it goes on.
        let games = std::mem::take(&mut self.games);
        let is_first = games.recent.is_empty() && games.folders.is_empty();
        let search = self.search.take();
        let shown = match &search {
            Some((_, coming)) if is_first => coming,
            _ => &games,
        };
        let is_searching = search.is_some();
        let width = ui.available_width() - 12.0;
        let columns = (((width + GAP) / (CARD.x + GAP)) as usize).max(1);
        let rows = self.rows(shown, !is_searching, columns);
        let height: f32 = rows.iter().map(Row::height).sum();
        let mut to_read = PICTURES_AT_ONCE;
        ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show_viewport(ui, |ui, seen| {
                ui.set_height(height);
                let start = ui.max_rect().min;
                let mut y = 0.0;
                for (number, row) in rows.into_iter().enumerate() {
                    let area = seen.expand(CARD.y);
                    let is_seen = y + row.height() >= area.min.y && y <= area.max.y;
                    let place = start + vec2(0.0, y);
                    y += row.height();
                    if !is_seen {
                        continue;
                    }
                    match row {
                        Row::Heading(name, count, folder) => {
                            let picked = heading(ui, place, width, name, count, folder);
                            command = picked.or(command.take());
                        }
                        Row::Note(text) => {
                            let font = FontId::proportional(13.0);
                            let painter = ui.painter();
                            painter.text(place, Align2::LEFT_TOP, text, font, theme::DIM);
                        }
                        Row::Cards(cards) => {
                            for (column, game) in cards.into_iter().enumerate() {
                                let place = place + vec2(column as f32 * (CARD.x + GAP), 0.0);
                                let picture = self.picture(ui, game, &mut to_read);
                                if card(ui, (number, column), place, game, picture) {
                                    let path = game.path.to_string_lossy().into_owned();
                                    command = Some(Command::OpenRecentFile(path));
                                }
                            }
                        }
                    }
                }
            });
        self.games = games;
        self.search = search;
        command
    }

    fn picture(&mut self, ui: &Ui, game: &Game, to_read: &mut usize) -> Option<TextureHandle> {
        if let Some(picture) = self.pictures.get(&game.path) {
            return picture.clone();
        }
        if *to_read == 0 {
            ui.ctx().request_repaint();
            return None;
        }
        *to_read -= 1;
        let picture = library::picture(&game.path).map(|(width, height, pixels)| {
            let image = ColorImage::from_rgb([width, height], &pixels);
            let name = game.path.to_string_lossy();
            ui.ctx().load_texture(name, image, TextureOptions::LINEAR)
        });
        self.pictures.insert(game.path.clone(), picture.clone());
        picture
    }
}

fn heading(
    ui: &mut Ui,
    place: egui::Pos2,
    width: f32,
    name: &str,
    count: usize,
    folder: Option<&Folder>,
) -> Option<Command> {
    let mut command = None;
    let area = Rect::from_min_size(place, vec2(width, HEADING_HEIGHT - 8.0));
    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        ui.horizontal_centered(|ui| {
            let label = ui.heading(name);
            ui.weak(count.to_string());
            let Some(folder) = folder else { return };
            let path = folder.path.to_string_lossy().into_owned();
            label.on_hover_text(&path);
            let button = ui.add(Button::new(icons::X).frame(false));
            let name = "Remove the folder from the library. The files stay.";
            button.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
            if button.on_hover_text(name).clicked() {
                command = Some(Command::RemoveLibraryFolder(path));
            }
        });
    });
    command
}

/// One line that ends with "…" if it is too long
fn line(ui: &Ui, place: egui::Pos2, text: &str, size: f32, color: Color32) {
    let format = TextFormat::simple(FontId::proportional(size), color);
    let mut job = LayoutJob::single_section(text.to_string(), format);
    job.wrap = egui::text::TextWrapping::truncate_at_width(CARD.x - 16.0);
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(place, galley, color);
}

/// A game with its picture. Returns whether it was picked.
fn card(
    ui: &mut Ui,
    place_in_list: (usize, usize),
    place: egui::Pos2,
    game: &Game,
    picture: Option<TextureHandle>,
) -> bool {
    let rect = Rect::from_min_size(place, CARD);
    let response = ui.interact(rect, ui.scope_id().with(place_in_list), Sense::click());
    let system = game.system.map_or("", SystemType::name);
    response.widget_info(|| {
        let name = format!("{}, {system}", game.name);
        WidgetInfo::labeled(Role::Button, true, name)
    });
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let is_chosen = response.hovered() || response.has_focus();
    let (fill, edge) = match is_chosen {
        true => (theme::SELECTED, theme::ACCENT),
        false => (theme::RAISED, theme::LINE),
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 4.0, fill);
    let screen = Rect::from_min_size(place, vec2(CARD.x, PICTURE_HEIGHT));
    let round = egui::CornerRadius {
        nw: 4,
        ne: 4,
        ..Default::default()
    };
    if let Some(picture) = picture {
        painter.rect_filled(screen, round, Color32::BLACK);
        let size = picture.resolution_vec2();
        let size = size * (screen.width() / size.x).min(screen.height() / size.y);
        let area = Rect::from_center_size(screen.center(), size);
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        painter.image(picture.id(), area, whole, Color32::WHITE);
    } else {
        painter.rect_filled(screen, round, theme::PANEL);
        let icon = match game.system {
            Some(system) if system.kind() == Kind::Computer => icons::DESKTOP,
            _ => icons::GAME_CONTROLLER,
        };
        let font = FontId::proportional(40.0);
        painter.text(
            screen.center(),
            Align2::CENTER_CENTER,
            icon,
            font,
            theme::DIM,
        );
    }
    let stroke = Stroke::new(1.0, edge);
    painter.rect_stroke(rect, 4.0, stroke, StrokeKind::Inside);
    let text = place + vec2(8.0, PICTURE_HEIGHT + 7.0);
    line(ui, text, &game.name, 13.5, theme::STRONG);
    line(ui, text + vec2(0.0, 20.0), system, 12.0, theme::DIM);
    let path = game.path.to_string_lossy();
    response.on_hover_text(path).clicked()
}

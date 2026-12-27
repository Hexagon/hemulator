//! Search field for everything the program can do

use super::theme::{self, icons};
use crate::commands::Command;
use egui::{vec2, Align2, Area, Context, FontId, Frame, Id, Key, Modifiers, Order, Role};
use egui::{RichText, ScrollArea, Sense, TextEdit, Ui, WidgetInfo};

/// Something to pick
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub title: String,
    pub description: String,
    /// The keys for it, if there are any
    pub shortcut: String,
    pub command: Command,
}

#[derive(Default)]
pub struct CommandPalette {
    open: bool,
    query: String,
    selected: usize,
    just_opened: bool,
}

/// How well `title` fits what the user wrote: every word has to be in it, and words
/// that begin like the search count the most.
fn score(title: &str, query: &str) -> Option<usize> {
    let title = title.to_lowercase();
    let mut score = 0;
    for part in query.to_lowercase().split_whitespace() {
        let begins = |word: &str| word.starts_with(part);
        let words = || title.split(|c: char| !c.is_alphanumeric());
        score += if title.starts_with(part) {
            3
        } else if words().any(begins) {
            2
        } else if title.contains(part) {
            1
        } else {
            return None;
        };
    }
    Some(score)
}

/// The items that fit the search, the best first
fn search<'a>(items: &'a [Item], query: &str) -> Vec<&'a Item> {
    let fitting = items.iter();
    let fitting = fitting.filter_map(|item| Some((score(&item.title, query)?, item)));
    let mut fitting: Vec<_> = fitting.collect();
    fitting.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    fitting.into_iter().map(|(_, item)| item).collect()
}

impl CommandPalette {
    pub fn toggle(&mut self) {
        *self = Self {
            open: !self.open,
            just_opened: true,
            ..Default::default()
        };
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Returns what the user picked.
    pub fn show(&mut self, ctx: &Context, items: &[Item]) -> Option<Command> {
        if !self.open {
            return None;
        }
        let key = |key| ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key));
        let (up, down) = (key(Key::ArrowUp), key(Key::ArrowDown));
        let (enter, escape) = (key(Key::Enter), key(Key::Escape));

        let mut picked = None;
        let width = 600.0_f32.min(ctx.content_rect().width() - 24.0);
        let area = Area::new(Id::unique("command_palette"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 4.0))
            .show(ctx, |ui| {
                Frame::popup(ui.style()).inner_margin(6).show(ui, |ui| {
                    ui.set_width(width);
                    let field = TextEdit::singleline(&mut self.query)
                        .hint_text("Search commands, systems and recent games")
                        .margin(vec2(8.0, 6.0))
                        .desired_width(f32::INFINITY);
                    let field = ui.add(field);
                    field.request_focus();
                    if field.changed() {
                        self.selected = 0;
                    }
                    let found = search(items, &self.query);
                    let last = found.len().saturating_sub(1);
                    if down {
                        self.selected = if self.selected >= last {
                            0
                        } else {
                            self.selected + 1
                        };
                    } else if up {
                        self.selected = self.selected.checked_sub(1).unwrap_or(last);
                    }
                    self.selected = self.selected.min(last);
                    if enter {
                        picked = found.get(self.selected).map(|item| item.command.clone());
                    }
                    ui.add_space(4.0);
                    if found.is_empty() {
                        ui.label(RichText::new("Nothing found").weak());
                    }
                    ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (i, item) in found.iter().enumerate() {
                            let selected = i == self.selected;
                            let row = row(ui, item, selected);
                            if selected && (up || down) {
                                row.scroll_to_me(None);
                            }
                            if row.clicked() {
                                picked = Some(item.command.clone());
                            }
                        }
                    });
                });
            });
        // The click that opens it is outside too.
        let left = area.response.clicked_elsewhere() && !std::mem::take(&mut self.just_opened);
        self.just_opened = false;
        if picked.is_some() || escape || left {
            self.open = false;
        }
        picked
    }
}

fn row(ui: &mut Ui, item: &Item, selected: bool) -> egui::Response {
    let size = vec2(ui.available_width(), 25.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &item.title));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        if selected || response.hovered() {
            painter.rect_filled(rect, 4.0, theme::SELECTED);
        }
        let (left, right) = (rect.left_center(), rect.right_center());
        let font = FontId::proportional(13.0);
        let title = Align2::LEFT_CENTER;
        painter.text(
            left + vec2(8.0, 0.0),
            title,
            &item.title,
            font.clone(),
            theme::TEXT,
        );
        let keys = Align2::RIGHT_CENTER;
        painter.text(
            right - vec2(8.0, 0.0),
            keys,
            &item.shortcut,
            font,
            theme::DIM,
        );
    }
    if item.description.is_empty() {
        response
    } else {
        response.on_hover_text(&item.description)
    }
}

/// The field in the menu bar that opens the search. Returns whether it was clicked.
pub fn field(ui: &mut Ui, shortcut: &str) -> bool {
    let space = ui.available_rect_before_wrap();
    let window = ui.ctx().content_rect();
    // In the middle of the window, or as near as the menus let it
    let width = 420.0_f32.min(space.width() - 16.0);
    if width < 60.0 {
        return false;
    }
    let left = (window.center().x - width / 2.0).max(space.left() + 8.0);
    let rect = egui::Rect::from_min_size(
        egui::pos2(left, space.center().y - 11.0),
        vec2(width.min(space.right() - left), 22.0),
    );
    let text = format!("{}  Search", icons::MAGNIFYING_GLASS);
    let button = egui::Button::new(RichText::new(text).color(theme::DIM))
        .fill(theme::RAISED)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .shortcut_text(shortcut);
    ui.put(rect, button)
        .on_hover_text("Search commands, systems and recent games")
        .clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str) -> Item {
        Item {
            title: title.into(),
            description: String::new(),
            shortcut: String::new(),
            command: Command::About,
        }
    }

    #[test]
    fn the_best_match_comes_first() {
        let items = ["Save Project...", "Reset", "Open Project...", "New PC..."].map(item);
        let titles = |query| -> Vec<_> {
            let found = search(&items, query).into_iter();
            found.map(|item| item.title.as_str()).collect()
        };
        assert_eq!(
            titles(""),
            items.iter().map(|i| &i.title).collect::<Vec<_>>()
        );
        assert_eq!(titles("OP pro"), ["Open Project..."]);
        assert_eq!(
            titles("p"),
            ["Save Project...", "Open Project...", "New PC..."]
        );
        assert_eq!(titles("res"), ["Reset"]);
        assert!(titles("nothing").is_empty());
    }

    #[test]
    fn keys_choose_and_enter_picks() {
        let ctx = Context::default();
        let items = [
            Item {
                command: Command::Reset,
                ..item("Reset")
            },
            Item {
                command: Command::About,
                ..item("About")
            },
        ];
        let mut palette = CommandPalette::default();
        palette.toggle();
        let mut press = |key: Option<Key>| {
            let event = key.map(|key| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
            let input = egui::RawInput {
                events: event.into_iter().collect(),
                ..Default::default()
            };
            ctx.begin_pass(input);
            let picked = palette.show(&ctx, &items);
            ctx.end_pass().textures_delta.clear();
            (picked, palette.is_open())
        };
        assert_eq!(press(None), (None, true));
        assert_eq!(press(Some(Key::ArrowDown)), (None, true));
        assert_eq!(press(Some(Key::Enter)), (Some(Command::About), false));
    }
}

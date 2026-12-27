//! Inspector tabs of the PC Engine: tiles, sprites and colours

use super::pixel_canvas::PixelCanvas;
use egui::{Color32, Id, Response, RichText, ScrollArea, Sense, Ui, Vec2};
use emu_pcengine::vdc::{tile_dots, Sprite};

/// Points on the screen for a dot
const SCALE: f32 = 2.0;

#[derive(Clone)]
pub struct PcEngineTileData {
    /// Video memory and sprite table of each video controller. The SuperGrafx has two.
    pub chips: Vec<(Vec<u16>, Vec<u16>)>,
    /// 0xAARRGGBB: 16 palettes with 16 colours for the background, and as many for the
    /// sprites
    pub colors: Vec<u32>,
}

impl PcEngineTileData {
    fn color(&self, n: usize) -> Color32 {
        let [_, r, g, b] = self.colors.get(n).copied().unwrap_or(0).to_be_bytes();
        Color32::from_rgb(r, g, b)
    }

    fn sprites(&self, chip: usize) -> Vec<Sprite> {
        let entries = self.chips[chip].1.as_chunks::<4>().0;
        entries.iter().map(|&entry| Sprite::new(entry)).collect()
    }
}

/// A choice that is remembered until the program ends
fn choose(ui: &mut Ui, label: &str, count: usize) -> usize {
    let id = Id::unique(("pcengine_inspector", label));
    let mut chosen = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or(0);
    // A console with fewer chips can have been started.
    chosen = chosen.min(count - 1);
    if count > 1 {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{label}:"));
            for n in 0..count {
                ui.selectable_value(&mut chosen, n, n.to_string());
            }
        });
    }
    ui.data_mut(|d| d.insert_temp(id, chosen));
    chosen
}

/// Draw the canvas. Returns the cell under the pointer too.
fn show(
    ui: &mut Ui,
    canvas: PixelCanvas,
    id: &str,
    size: [usize; 2],
    cell: [usize; 2],
) -> (Response, Option<[usize; 2]>) {
    let size = Vec2::from(size.map(|dots| dots as f32)) * SCALE;
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let id = Id::unique(("pcengine_inspector", id));
    canvas.paint(ui.ctx(), &painter, id, response.rect);
    let position = response.hover_pos().filter(|p| response.rect.contains(*p));
    let hovered = position.map(|position| {
        // The lower and right edges are part of the rectangle.
        let dot = ((position - response.rect.min) / SCALE).max(Vec2::ZERO);
        let last = size / SCALE - Vec2::splat(1.0);
        let dot = dot.min(last);
        [dot.x as usize / cell[0], dot.y as usize / cell[1]]
    });
    (response, hovered)
}

fn tab(ui: &mut Ui, title: &str, contents: impl FnOnce(&mut Ui)) {
    ScrollArea::both().auto_shrink([false; 2]).show(ui, |ui| {
        ui.heading(title);
        ui.separator();
        contents(ui);
    });
}

/// The whole video memory as tiles
pub fn tiles(ui: &mut Ui, data: &PcEngineTileData) {
    const COLUMNS: usize = 64;
    tab(ui, "🎨 PC Engine Tiles", |ui| {
        let chip = choose(ui, "Video controller", data.chips.len());
        let palette = choose(ui, "Palette", 32);
        ui.label(RichText::new("0 to 15 are for the background, 16 to 31 for sprites").weak());
        let vram = &data.chips[chip].0;
        let count = vram.len() / 16;
        let size = [COLUMNS * 8, count.div_ceil(COLUMNS) * 8];
        let mut canvas = PixelCanvas::new(size[0], size[1], Color32::BLACK);
        let colors: Vec<_> = (0..16).map(|n| data.color(palette * 16 + n)).collect();
        for tile in 0..count {
            let (left, top) = (tile % COLUMNS * 8, tile / COLUMNS * 8);
            for (n, dot) in tile_dots(vram, tile).into_iter().enumerate() {
                canvas.set(left + n % 8, top + n / 8, colors[dot as usize]);
            }
        }
        let (response, hovered) = show(ui, canvas, "tiles", size, [8, 8]);
        if let Some([x, y]) = hovered {
            let tile = y * COLUMNS + x;
            response.on_hover_text(format!("Tile ${tile:03X} at ${:04X}", tile * 16));
        }
    });
}

/// The 64 sprites as they are seen
pub fn sprites(ui: &mut Ui, data: &PcEngineTileData) {
    const COLUMNS: usize = 16;
    /// The largest sprite, and a line between them
    const CELL: [usize; 2] = [33, 65];
    tab(ui, "👾 PC Engine Sprites", |ui| {
        let chip = choose(ui, "Video controller", data.chips.len());
        ui.label(RichText::new("Point at a sprite for its place and size").weak());
        let sprites = data.sprites(chip);
        let size = [COLUMNS * CELL[0], sprites.len().div_ceil(COLUMNS) * CELL[1]];
        let mut canvas = PixelCanvas::new(size[0], size[1], Color32::DARK_GRAY);
        for (n, sprite) in sprites.iter().enumerate() {
            let (left, top) = (n % COLUMNS * CELL[0], n / COLUMNS * CELL[1]);
            for y in 0..CELL[1] - 1 {
                for x in 0..CELL[0] - 1 {
                    canvas.set(left + x, top + y, Color32::BLACK);
                }
            }
            let width = sprite.width as usize;
            let dots = sprite.dots(&data.chips[chip].0);
            for (at, dot) in dots.into_iter().enumerate().filter(|(_, dot)| *dot != 0) {
                let color = data.color(256 + sprite.palette as usize * 16 + dot as usize);
                canvas.set(left + at % width, top + at / width, color);
            }
        }
        let (response, hovered) = show(ui, canvas, "sprites", size, CELL);
        if let Some(n) = hovered.map(|[x, y]| y * COLUMNS + x) {
            if let Some(sprite) = sprites.get(n) {
                response.on_hover_text(describe(n, sprite));
            }
        }
    });
}

fn describe(n: usize, sprite: &Sprite) -> String {
    let flip = match (sprite.flip_x, sprite.flip_y) {
        (false, false) => "",
        (true, false) => ", mirrored",
        (false, true) => ", upside down",
        (true, true) => ", mirrored and upside down",
    };
    format!(
        "Sprite {n}: {}x{} at {}, {}\nPattern ${:03X} at ${:04X}, palette {}{flip}\n{} the background",
        sprite.width,
        sprite.height,
        // From the corner of the picture
        sprite.x as i32 - 32,
        sprite.y as i32 - 64,
        sprite.pattern,
        sprite.pattern as usize * 64,
        sprite.palette,
        if sprite.in_front { "In front of" } else { "Behind" },
    )
}

/// All colours
pub fn palettes(ui: &mut Ui, data: &PcEngineTileData) {
    tab(ui, "🎨 PC Engine Palettes", |ui| {
        ui.horizontal_top(|ui| {
            for (title, first) in [("Background", 0), ("Sprites", 256)] {
                ui.vertical(|ui| {
                    ui.strong(title);
                    for palette in 0..16 {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.label(RichText::new(format!("{palette:2} ")).monospace());
                            for n in 0..16 {
                                let color = data.color(first + palette * 16 + n);
                                let (rect, response) =
                                    ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                ui.painter().rect_filled(rect, 0.0, color);
                                let [r, g, b, _] = color.to_array();
                                response.on_hover_text(format!(
                                    "Palette {palette}, color {n}: #{r:02X}{g:02X}{b:02X}"
                                ));
                            }
                        });
                    }
                });
                ui.add_space(16.0);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_about_a_sprite() {
        let sprite = Sprite::new([64 + 100, 32 + 50, 0x10 << 1, 0x9085]);
        assert_eq!(
            describe(3, &sprite),
            "Sprite 3: 16x32 at 50, 100\nPattern $010 at $0400, palette 5, upside down\n\
             In front of the background"
        );
        // Outside the picture
        let sprite = Sprite::new([0; 4]);
        assert!(describe(0, &sprite).contains("16x16 at -32, -64"));
    }

    /// The tabs draw what the console has, with one and with two video controllers.
    #[test]
    fn tabs_are_drawn() {
        for model in [
            emu_pcengine::Model::SuperGrafx,
            emu_pcengine::Model::PcEngine,
        ] {
            let mut system = emu_pcengine::PcEngineSystem::new();
            system.set_model(Some(model));
            let chips = (0..).map_while(|n| system.video_memory(n));
            let data = PcEngineTileData {
                chips: chips.map(|(v, s)| (v.to_vec(), s.to_vec())).collect(),
                colors: system.colors(),
            };
            assert_eq!(data.sprites(0).len(), 64);
            let ctx = egui::Context::default();
            for tab in [tiles, sprites, palettes] {
                let mut output = ctx.run_ui(Default::default(), |ui| tab(ui, &data));
                assert!(!output.shapes.is_empty());
                output.textures_delta.clear();
            }
        }
    }
}

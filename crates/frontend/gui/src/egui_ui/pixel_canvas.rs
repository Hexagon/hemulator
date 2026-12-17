//! CPU-side pixel buffer that is drawn as a single texture.
//!
//! Inspector viewers (nametables, tilemaps, playfields, ...) used to paint every
//! emulated pixel as its own `rect_filled` shape. A 2x2 NES nametable view is
//! 245,760 shapes per frame, which egui has to tessellate every frame and
//! dominates GUI frame time. Writing the pixels into a buffer and drawing one
//! textured quad is orders of magnitude cheaper.

use egui::{Color32, ColorImage, Context, Id, Painter, Rect, TextureHandle, TextureOptions};

pub struct PixelCanvas {
    width: usize,
    height: usize,
    pixels: Vec<Color32>,
}

impl PixelCanvas {
    pub fn new(width: usize, height: usize, fill: Color32) -> Self {
        Self {
            width,
            height,
            pixels: vec![fill; width * height],
        }
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, color: Color32) {
        if x < self.width && y < self.height {
            self.pixels[y * self.width + x] = color;
        }
    }

    /// Blend black with the given alpha over a rectangle (equivalent to painting a
    /// translucent black rect on top), without adding extra shapes.
    pub fn darken_rect(&mut self, x: usize, y: usize, w: usize, h: usize, alpha: u8) {
        let keep = 255 - alpha as u16;
        for row in y..(y + h).min(self.height) {
            for col in x..(x + w).min(self.width) {
                let p = &mut self.pixels[row * self.width + col];
                let scale = |c: u8| ((c as u16 * keep) / 255) as u8;
                *p = Color32::from_rgba_premultiplied(
                    scale(p.r()),
                    scale(p.g()),
                    scale(p.b()),
                    p.a(),
                );
            }
        }
    }

    /// Upload the buffer to a texture cached under `id` and draw it into `rect`
    /// with nearest-neighbour filtering.
    pub fn paint(self, ctx: &Context, painter: &Painter, id: Id, rect: Rect) {
        if self.width == 0 || self.height == 0 {
            return;
        }
        let image = ColorImage::new([self.width, self.height], self.pixels);
        let texture = match ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
            Some(mut texture) => {
                texture.set(image, TextureOptions::NEAREST);
                texture
            }
            None => {
                let texture = ctx.load_texture(
                    format!("pixel_canvas_{id:?}"),
                    image,
                    TextureOptions::NEAREST,
                );
                ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
                texture
            }
        };
        painter.image(
            texture.id(),
            rect,
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }
}

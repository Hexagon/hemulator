//! GPU rasterizer: polygons, rectangles and the shared pixel pipeline.
//!
//! Rasterization rules, verified pixel-exact against JaCzekanski ps1-tests
//! real-hardware VRAM dumps (gpu/triangle, gpu/uv-interpolation):
//! - a pixel (x, y) is covered when it lies inside all three edges; pixels
//!   exactly on an edge are drawn only for top and left edges, so the
//!   right and bottom edges are excluded;
//! - colour and texture coordinates use per-triangle gradients in .12 fixed
//!   point, `d = (attribute cross product << 12) / area` truncated toward
//!   zero, and are evaluated from the first vertex:
//!   `(a0 << 12) + dx * (x - x0) + dy * (y - y0) + 0x800 >> 12`;
//! - quads are drawn as the triangles (v0, v1, v2) and (v1, v2, v3);
//! - polygons wider than 1023 or taller than 511 pixels are not drawn.
//!
//! Pixel pipeline (psx-spx "GPU Rendering"): texture blending is
//! `texel5 * colour8 >> 7`; dithering (shaded or texture-blended polygons
//! only, never rectangles) adds the 4x4 matrix to the 8-bit value before
//! the reduction to 5 bits; texel 0000h is transparent; semi-transparency
//! applies to textured pixels only where the texel's bit 15 is set; the
//! written mask bit is the texel's bit 15 or the forced mask bit.

use super::{
    blend_semi_transparent, Gpu, SemiTransparency, TextureDepth, DITHER_TABLE, VRAM_WIDTH,
};

/// One polygon vertex (screen position after the drawing offset).
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Vertex {
    pub x: i32,
    pub y: i32,
    pub color: [i32; 3],
    pub u: i32,
    pub v: i32,
}

/// Texture source for a primitive.
#[derive(Debug, Clone, Copy)]
pub(super) struct TexSource {
    pub page_x: u32,
    pub page_y: u32,
    pub depth: TextureDepth,
    pub clut_x: u32,
    pub clut_y: u32,
    /// CLUT attribute as given in the command (cache tag).
    pub clut_attr: u32,
    /// Raw texture (no blending with the primitive colour).
    pub raw: bool,
}

/// Per-primitive pixel options.
#[derive(Debug, Clone, Copy)]
pub(super) struct PixelMode {
    pub semi: bool,
    pub dither: bool,
}

impl Gpu {
    // ------------------------------------------------------------------
    // Pixel pipeline
    // ------------------------------------------------------------------

    /// Fetch a texel (16-bit VRAM value, CLUT resolved) after the texture
    /// window.
    pub(super) fn fetch_texel(&self, u: i32, v: i32, tex: &TexSource) -> u16 {
        let u = u as u8;
        let v = v as u8;
        let u = (u & !(self.tex_window_mask_x * 8))
            | ((self.tex_window_offset_x & self.tex_window_mask_x) * 8);
        let v = (v & !(self.tex_window_mask_y * 8))
            | ((self.tex_window_offset_y & self.tex_window_mask_y) * 8);
        let (u, v) = (u as u32, v as u32);
        let row = ((tex.page_y + v) & 0x1FF) as usize * VRAM_WIDTH;
        // Palette entries come from the CLUT cache (see `load_clut`).
        let clut =
            |index: u32| -> u16 { self.clut_cache.get(index as usize).copied().unwrap_or(0) };
        match tex.depth {
            TextureDepth::T4Bit => {
                let w = self.vram[row + ((tex.page_x + u / 4) & 0x3FF) as usize];
                clut(((w >> ((u & 3) * 4)) & 0xF) as u32)
            }
            TextureDepth::T8Bit => {
                let w = self.vram[row + ((tex.page_x + u / 2) & 0x3FF) as usize];
                clut(((w >> ((u & 1) * 8)) & 0xFF) as u32)
            }
            TextureDepth::T15Bit => self.vram[row + ((tex.page_x + u) & 0x3FF) as usize],
        }
    }

    /// Fill the CLUT cache for a 4/8-bit textured primitive: reload when
    /// the CLUT position differs or more entries are needed than cached.
    pub(super) fn load_clut(&mut self, tex: &TexSource) {
        let needed = match tex.depth {
            TextureDepth::T4Bit => 16,
            TextureDepth::T8Bit => 256,
            TextureDepth::T15Bit => return,
        };
        if self.clut_cache.len() >= needed && self.clut_cache_tag == tex.clut_attr {
            return;
        }
        let row = (tex.clut_y & 0x1FF) as usize * VRAM_WIDTH;
        self.clut_cache = (0..needed as u32)
            .map(|i| self.vram[row + ((tex.clut_x + i) & 0x3FF) as usize])
            .collect();
        self.clut_cache_tag = tex.clut_attr;
    }

    /// Shade and write one pixel. `color` is the 8-bit primitive colour;
    /// `texel` the fetched texel for textured primitives (`None` otherwise).
    pub(super) fn plot(
        &mut self,
        x: i32,
        y: i32,
        color: [i32; 3],
        texel: Option<(u16, bool)>,
        mode: PixelMode,
    ) {
        let idx = (y as usize & 0x1FF) * VRAM_WIDTH + (x as usize & 0x3FF);
        let dst = self.vram[idx];
        if self.check_mask_bit && dst & 0x8000 != 0 {
            return;
        }
        let dith = if mode.dither {
            DITHER_TABLE[(y & 3) as usize][(x & 3) as usize] as i32
        } else {
            0
        };
        let (rgb, semi, mask) = match texel {
            Some((t, raw)) => {
                let t5 = [t & 0x1F, (t >> 5) & 0x1F, (t >> 10) & 0x1F];
                let rgb = if raw {
                    t5.map(|c| c as i32)
                } else {
                    let mut out = [0; 3];
                    for i in 0..3 {
                        let c8 = ((t5[i] as i32 * color[i]) >> 4) + dith;
                        out[i] = c8.clamp(0, 255) >> 3;
                    }
                    out
                };
                (rgb, mode.semi && t & 0x8000 != 0, t & 0x8000 != 0)
            }
            None => (
                color.map(|c| (c + dith).clamp(0, 255) >> 3),
                mode.semi,
                false,
            ),
        };
        let mut pixel = (rgb[0] | rgb[1] << 5 | rgb[2] << 10) as u16;
        if semi {
            let m = match self.semi_transparency {
                SemiTransparency::Average => 0,
                SemiTransparency::Add => 1,
                SemiTransparency::Sub => 2,
                SemiTransparency::AddQuarter => 3,
            };
            pixel = blend_semi_transparent(m, pixel, dst);
        }
        if mask || self.set_mask_bit {
            pixel |= 0x8000;
        }
        self.vram[idx] = pixel;
    }

    fn in_draw_area(&self, x: i32, y: i32) -> bool {
        x >= self.draw_area_left as i32
            && x <= self.draw_area_right as i32
            && y >= self.draw_area_top as i32
            && y <= self.draw_area_bottom as i32
    }

    // ------------------------------------------------------------------
    // Polygons
    // ------------------------------------------------------------------

    /// GP0(20h..3Fh): decode and draw a polygon command from `gp0_buffer`.
    pub(super) fn gp0_polygon(&mut self) {
        let cmd = self.gp0_buffer[0] >> 24;
        let gouraud = cmd & 0x10 != 0;
        let quad = cmd & 0x08 != 0;
        let textured = cmd & 0x04 != 0;
        let semi = cmd & 0x02 != 0;
        let raw = cmd & 0x01 != 0;
        let count = if quad { 4 } else { 3 };

        let mut verts = [Vertex::default(); 4];
        let mut words = self.gp0_buffer.iter().copied();
        let mut clut = 0u32;
        let mut page = None;
        for (i, vert) in verts.iter_mut().enumerate().take(count) {
            let color_word = if i == 0 || gouraud {
                words.next().unwrap_or(0)
            } else {
                self.gp0_buffer[0]
            };
            vert.color = [
                (color_word & 0xFF) as i32,
                ((color_word >> 8) & 0xFF) as i32,
                ((color_word >> 16) & 0xFF) as i32,
            ];
            let (x, y) = self.decode_vertex(words.next().unwrap_or(0));
            vert.x = x;
            vert.y = y;
            if textured {
                let t = words.next().unwrap_or(0);
                vert.u = (t & 0xFF) as i32;
                vert.v = ((t >> 8) & 0xFF) as i32;
                match i {
                    0 => clut = t >> 16,
                    1 => page = Some(t >> 16),
                    _ => {}
                }
            }
        }
        if !gouraud {
            for v in verts.iter_mut().skip(1) {
                v.color = verts_color0(&self.gp0_buffer);
            }
        }

        let tex = if textured {
            // The polygon's texpage attribute updates the draw mode.
            if let Some(p) = page {
                self.apply_texpage(p);
            }
            (!self.texture_disable).then(|| TexSource {
                page_x: self.texpage_x * 64,
                page_y: self.texpage_y,
                depth: self.tex_depth(),
                clut_x: (clut & 0x3F) * 16,
                clut_y: (clut >> 6) & 0x1FF,
                clut_attr: clut & 0x7FFF,
                raw,
            })
        } else {
            None
        };
        if let Some(t) = &tex {
            self.load_clut(t);
        }
        let mode = PixelMode {
            semi,
            dither: self.dithering && (gouraud || tex.is_some_and(|t| !t.raw)),
        };
        self.draw_triangle([verts[0], verts[1], verts[2]], gouraud, tex, mode);
        if quad {
            self.draw_triangle([verts[1], verts[2], verts[3]], gouraud, tex, mode);
        }
    }

    /// Texpage attribute (polygon texcoord word 1, bits 16-31) into the
    /// draw mode: page, semi-transparency mode, depth and texture disable.
    pub(super) fn apply_texpage(&mut self, p: u32) {
        self.texpage_x = p & 0xF;
        self.texpage_y = ((p >> 4) & 1) * 256;
        self.semi_transparency = match (p >> 5) & 3 {
            0 => SemiTransparency::Average,
            1 => SemiTransparency::Add,
            2 => SemiTransparency::Sub,
            _ => SemiTransparency::AddQuarter,
        };
        self.tex_depth_bits = ((p >> 7) & 3) as u8;
        // The bit only latches while GP1(09h) allows it; otherwise any
        // write clears it.
        self.texture_disable = self.texture_disable_allowed && p & (1 << 11) != 0;
    }

    /// Texture colour depth selected by the current texpage.
    pub(super) fn tex_depth(&self) -> TextureDepth {
        match self.tex_depth_bits {
            0 => TextureDepth::T4Bit,
            1 => TextureDepth::T8Bit,
            _ => TextureDepth::T15Bit,
        }
    }

    pub(super) fn draw_triangle(
        &mut self,
        v: [Vertex; 3],
        gouraud: bool,
        tex: Option<TexSource>,
        mode: PixelMode,
    ) {
        let min_x = v[0].x.min(v[1].x).min(v[2].x);
        let max_x = v[0].x.max(v[1].x).max(v[2].x);
        let min_y = v[0].y.min(v[1].y).min(v[2].y);
        let max_y = v[0].y.max(v[1].y).max(v[2].y);
        if max_x - min_x >= 1024 || max_y - min_y >= 512 {
            return;
        }
        let (x0, y0) = (v[0].x as i64, v[0].y as i64);
        let (x1, y1) = (v[1].x as i64, v[1].y as i64);
        let (x2, y2) = (v[2].x as i64, v[2].y as i64);
        let area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
        if area == 0 {
            return;
        }

        // Attributes: r, g, b, u, v.
        let attr = |vx: &Vertex| -> [i64; 5] {
            [
                vx.color[0] as i64,
                vx.color[1] as i64,
                vx.color[2] as i64,
                vx.u as i64,
                vx.v as i64,
            ]
        };
        let (a0, a1, a2) = (attr(&v[0]), attr(&v[1]), attr(&v[2]));
        let mut gx = [0i64; 5];
        let mut gy = [0i64; 5];
        for i in 0..5 {
            let nx = ((a1[i] - a0[i]) * (y2 - y0) - (a2[i] - a0[i]) * (y1 - y0)) << 12;
            let ny = ((a2[i] - a0[i]) * (x1 - x0) - (a1[i] - a0[i]) * (x2 - x0)) << 12;
            gx[i] = nx / area; // Rust division truncates toward zero
            gy[i] = ny / area;
        }

        // Edges oriented so that inside is >= 0; pixels on an edge belong to
        // it only for top/left edges.
        let sign = if area > 0 { 1 } else { -1 };
        let edges = [(0usize, 1usize), (1, 2), (2, 0)];
        let mut e = [(0i64, 0i64, 0i64, false); 3];
        for (k, &(a, b)) in edges.iter().enumerate() {
            let (ax, ay) = (v[a].x as i64, v[a].y as i64);
            let (bx, by) = (v[b].x as i64, v[b].y as i64);
            let dx = (bx - ax) * sign;
            let dy = (by - ay) * sign;
            // w(x, y) = dx * (y - ay) - dy * (x - ax)
            let include_zero = dy < 0 || (dy == 0 && dx > 0);
            e[k] = (dx, dy, dx * -ay + dy * ax, include_zero);
        }

        let left = min_x.max(self.draw_area_left as i32);
        let right = max_x.min(self.draw_area_right as i32);
        let top = min_y.max(self.draw_area_top as i32);
        let bottom = max_y.min(self.draw_area_bottom as i32);
        for y in top..=bottom {
            let yl = y as i64;
            for x in left..=right {
                let xl = x as i64;
                let inside = e.iter().all(|&(dx, dy, c, inc)| {
                    let w = dx * yl - dy * xl + c;
                    w > 0 || (w == 0 && inc)
                });
                if !inside {
                    continue;
                }
                let val = |i: usize| -> i32 {
                    (((a0[i] << 12) + gx[i] * (xl - x0) + gy[i] * (yl - y0) + 0x800) >> 12) as i32
                };
                let color = if gouraud {
                    [val(0), val(1), val(2)]
                } else {
                    v[0].color
                };
                self.draw_px += 1;
                let texel = match &tex {
                    Some(t) => {
                        let texel = self.fetch_texel(val(3), val(4), t);
                        if texel == 0 {
                            continue;
                        }
                        Some((texel, t.raw))
                    }
                    None => None,
                };
                self.plot(x, y, color, texel, mode);
            }
        }
    }

    // ------------------------------------------------------------------
    // Rectangles
    // ------------------------------------------------------------------

    /// GP0(60h..7Fh): rectangles (never dithered; texture coordinates step
    /// by one texel per pixel, mirrored by the GP0(E1h) flip bits).
    pub(super) fn gp0_rectangle(&mut self) {
        let cmd = self.gp0_buffer[0] >> 24;
        let textured = cmd & 0x04 != 0;
        let semi = cmd & 0x02 != 0;
        let raw = cmd & 0x01 != 0;
        let color = verts_color0(&self.gp0_buffer);
        let (x, y) = self.decode_vertex(self.gp0_buffer[1]);
        let mut n = 2;
        let (mut u0, mut v0, mut clut) = (0i32, 0i32, 0u32);
        if textured {
            let t = self.gp0_buffer[2];
            u0 = (t & 0xFF) as i32;
            v0 = ((t >> 8) & 0xFF) as i32;
            clut = t >> 16;
            n = 3;
        }
        let (w, h) = match (cmd >> 3) & 3 {
            0 => {
                let s = self.gp0_buffer[n];
                ((s & 0x3FF) as i32, ((s >> 16) & 0x1FF) as i32)
            }
            1 => (1, 1),
            2 => (8, 8),
            _ => (16, 16),
        };
        let tex = (textured && !self.texture_disable).then(|| TexSource {
            page_x: self.texpage_x * 64,
            page_y: self.texpage_y,
            depth: self.tex_depth(),
            clut_x: (clut & 0x3F) * 16,
            clut_y: (clut >> 6) & 0x1FF,
            clut_attr: clut & 0x7FFF,
            raw,
        });
        if let Some(t) = &tex {
            self.load_clut(t);
        }
        let mode = PixelMode {
            semi,
            dither: false,
        };
        // Flipped rectangles count down from the odd texel of the start
        // pair (Jakub gpu/texture-flip on a v2 GPU).
        let (du, dv) = (
            if self.rect_flip_x { -1 } else { 1 },
            if self.rect_flip_y { -1 } else { 1 },
        );
        if self.rect_flip_x {
            u0 |= 1;
        }
        if self.rect_flip_y {
            v0 |= 1;
        }
        for row in 0..h {
            let py = y + row;
            for col in 0..w {
                let px = x + col;
                if !self.in_draw_area(px, py) {
                    continue;
                }
                self.draw_px += 1;
                let texel = match &tex {
                    Some(t) => {
                        let texel = self.fetch_texel(u0 + col * du, v0 + row * dv, t);
                        if texel == 0 {
                            continue;
                        }
                        Some((texel, t.raw))
                    }
                    None => None,
                };
                self.plot(px, py, color, texel, mode);
            }
        }
    }
}

/// Colour of the first vertex (command word bits 0-23).
fn verts_color0(buf: &[u32]) -> [i32; 3] {
    let w = buf[0];
    [
        (w & 0xFF) as i32,
        ((w >> 8) & 0xFF) as i32,
        ((w >> 16) & 0xFF) as i32,
    ]
}

impl Gpu {
    // ------------------------------------------------------------------
    // Lines
    // ------------------------------------------------------------------

    /// GP0(40h..5Fh): first segment of a line or polyline from `gp0_buffer`.
    /// Polylines continue in `Gp0Mode::Polyline` via [`Gpu::polyline_vertex`].
    pub(super) fn gp0_line(&mut self) {
        let cmd = self.gp0_buffer[0] >> 24;
        let shaded = cmd & 0x10 != 0;
        let c0 = unpack_color(self.gp0_buffer[0]);
        let v0 = self.decode_vertex(self.gp0_buffer[1]);
        let (c1, v1) = if shaded {
            (
                unpack_color(self.gp0_buffer[2]),
                self.decode_vertex(self.gp0_buffer[3]),
            )
        } else {
            (c0, self.decode_vertex(self.gp0_buffer[2]))
        };
        self.line_semi = cmd & 0x02 != 0;
        self.draw_line(v0, c0, v1, c1);
        self.polyline_last = (v1, c1);
    }

    /// Next vertex of a polyline (colour already resolved).
    pub(super) fn polyline_vertex(&mut self, vertex_word: u32, color: [i32; 3]) {
        let v1 = self.decode_vertex(vertex_word);
        let (v0, c0) = self.polyline_last;
        self.draw_line(v0, c0, v1, color);
        self.polyline_last = (v1, color);
    }

    /// Draw one line segment, endpoints included.
    ///
    /// Hardware-fitted stepping (matches the reference VRAM of the
    /// JaCzekanski `gpu/lines` test in every direction): the major axis
    /// takes `k = max(|dx|, |dy|)` steps; X advances by
    /// `trunc((dx << 16) / k)` from a bias of `0x7FFF`, Y by the quotient
    /// rounded away from zero from a bias of `0x8000`. Colours step by the
    /// truncated quotient from a bias of `0x8000`. Lines are always
    /// dithered when dithering is enabled, including flat lines.
    pub(super) fn draw_line(&mut self, v0: (i32, i32), c0: [i32; 3], v1: (i32, i32), c1: [i32; 3]) {
        let dx = (v1.0 - v0.0) as i64;
        let dy = (v1.1 - v0.1) as i64;
        if dx.abs() >= 1024 || dy.abs() >= 512 {
            return;
        }
        let k = dx.abs().max(dy.abs());
        let (sx, sy, sc) = if k == 0 {
            (0, 0, [0i64; 3])
        } else {
            let div_away = |n: i64| {
                if n >= 0 {
                    (n + k - 1) / k
                } else {
                    (n - k + 1) / k
                }
            };
            let mut sc = [0i64; 3];
            for i in 0..3 {
                sc[i] = (((c1[i] - c0[i]) as i64) << 16) / k;
            }
            ((dx << 16) / k, div_away(dy << 16), sc)
        };
        let mut x = ((v0.0 as i64) << 16) + 0x7FFF;
        let mut y = ((v0.1 as i64) << 16) + 0x8000;
        let mut c = c0.map(|v| ((v as i64) << 16) + 0x8000);
        let mode = PixelMode {
            semi: self.line_semi,
            dither: self.dithering,
        };
        for _ in 0..=k {
            let px = (x >> 16) as i32;
            let py = (y >> 16) as i32;
            if self.in_draw_area(px, py) {
                self.draw_px += 1;
                let col = c.map(|v| (v >> 16) as i32);
                self.plot(px, py, col, None, mode);
            }
            x += sx;
            y += sy;
            for i in 0..3 {
                c[i] += sc[i];
            }
        }
    }
}

/// Unpack the 24-bit RGB colour of a GP0 word.
pub(super) fn unpack_color(word: u32) -> [i32; 3] {
    [
        (word & 0xFF) as i32,
        ((word >> 8) & 0xFF) as i32,
        ((word >> 16) & 0xFF) as i32,
    ]
}

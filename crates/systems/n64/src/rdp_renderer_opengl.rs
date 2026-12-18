//! OpenGL RDP Renderer - GPU-accelerated rasterization
//!
//! This module implements the `RdpRenderer` trait using OpenGL for hardware-accelerated
//! rendering. This provides better performance than software rasterization for complex 3D scenes.
//!
//! **Architecture**:
//! - Uses OpenGL 3.3 Core Profile
//! - Renders to FBO (Framebuffer Object) for offscreen rendering
//! - Supports flat and Gouraud shading via separate shader programs
//! - Hardware depth testing for Z-buffer
//! - Pixels read back to Frame for compatibility with current API
//!
//! **Integration**:
//! - Requires OpenGL context from frontend (SDL2)
//! - Feature-gated behind `opengl` feature flag
//! - Falls back to software renderer if GL context unavailable

use super::rdp_renderer::{RdpRenderer, ScissorBox};

use emu_core::types::Frame;

use glow::HasContext;

/// Wrapper for glow::Context that implements Send
/// Safety: OpenGL contexts are generally safe to send between threads as long as
/// they're not actively being used on multiple threads simultaneously. The RDP
/// renderer is only used from the emulation thread, so this is safe.
struct SendContext(glow::Context);

unsafe impl Send for SendContext {}

impl std::ops::Deref for SendContext {
    type Target = glow::Context;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Shader program type for different rendering modes

#[derive(Debug, Clone, Copy, PartialEq)]
enum ShaderProgram {
    Flat,     // Solid color triangles
    Gouraud,  // Per-vertex color interpolation
    Textured, // Textured triangles (decal – texture only)
    #[allow(dead_code)]
    TexturedShaded, // Textured triangles multiplied by per-vertex shade colour
}

/// OpenGL-based RDP renderer
pub struct OpenGLRdpRenderer {
    gl: SendContext,
    width: u32,
    height: u32,
    framebuffer: Frame,

    // OpenGL resources
    fbo: glow::Framebuffer,
    color_texture: glow::Texture,
    depth_renderbuffer: glow::Renderbuffer,

    // Shader programs
    flat_program: glow::Program,
    gouraud_program: glow::Program,
    textured_program: glow::Program,
    /// Texture × shade (MODULATE) shader – multiplies texel colour by per-vertex shade colour.
    textured_shaded_program: glow::Program,
    current_program: ShaderProgram,

    // Cached uniform locations (queried once at init, re-used every draw call)
    flat_color_loc: Option<glow::UniformLocation>,
    textured_texture_loc: Option<glow::UniformLocation>,
    #[allow(dead_code)]
    textured_shaded_texture_loc: Option<glow::UniformLocation>,

    // Vertex data
    vao: glow::VertexArray,
    vbo: glow::Buffer,

    // Dynamic texture for CPU-sampled textures
    dynamic_texture: glow::Texture,
    dynamic_texture_width: u32,
    dynamic_texture_height: u32,

    // Z-buffer state
    zbuffer_enabled: bool,

    // Alpha-blend state
    alpha_blend_enabled: bool,

    /// Whether the FBO is currently bound (avoids redundant bind/unbind per draw)
    fbo_bound: bool,

    /// Whether the GPU framebuffer has been modified since the last read_pixels
    dirty: bool,

    // ── TMEM texture cache ────────────────────────────────────────────────────
    /// Set to `true` by `notify_tmem_loaded()` and cleared after each texture
    /// upload.  When `false` and dimensions match, `upload_dynamic_texture`
    /// skips both CPU sampling and `tex_image_2d`, reusing the existing GPU
    /// texture from the previous draw.
    tmem_dirty: bool,
    /// Whether the current dynamic texture uses bilinear (GL_LINEAR) sampling.
    texture_filter_linear: bool,

    // ── GL render-state cache ─────────────────────────────────────────────────
    /// Cached GL SCISSOR_TEST enable/disable state (avoid driver round-trips).
    scissor_test_enabled: bool,
    /// Cached GL DEPTH_TEST enable/disable state.
    depth_test_enabled: bool,
    /// Cached GL BLEND enable/disable state.
    blend_enabled: bool,
    /// Cached scissor rectangle `(x, y, width, height)` in GL convention
    /// (y from bottom, height upwards).  `None` means unknown / never set.
    current_scissor: Option<(i32, i32, i32, i32)>,
}

impl OpenGLRdpRenderer {
    /// Create a new OpenGL renderer with the given GL context
    pub fn new(gl: glow::Context, width: u32, height: u32) -> Result<Self, String> {
        let gl = SendContext(gl);
        unsafe {
            // Create framebuffer for offscreen rendering
            let fbo = gl
                .create_framebuffer()
                .map_err(|e| format!("Failed to create framebuffer: {}", e))?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));

            // Create color texture
            let color_texture = gl
                .create_texture()
                .map_err(|e| format!("Failed to create texture: {}", e))?;
            gl.bind_texture(glow::TEXTURE_2D, Some(color_texture));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(color_texture),
                0,
            );

            // Create depth renderbuffer
            let depth_renderbuffer = gl
                .create_renderbuffer()
                .map_err(|e| format!("Failed to create renderbuffer: {}", e))?;
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth_renderbuffer));
            gl.renderbuffer_storage(
                glow::RENDERBUFFER,
                glow::DEPTH_COMPONENT16,
                width as i32,
                height as i32,
            );
            gl.framebuffer_renderbuffer(
                glow::FRAMEBUFFER,
                glow::DEPTH_ATTACHMENT,
                glow::RENDERBUFFER,
                Some(depth_renderbuffer),
            );

            // Check framebuffer status
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                return Err(format!("Framebuffer incomplete: status = 0x{:X}", status));
            }

            // Create shader programs
            let flat_program = create_flat_program(&gl)?;
            let gouraud_program = create_gouraud_program(&gl)?;
            let textured_program = create_textured_program(&gl)?;
            let textured_shaded_program = create_textured_shaded_program(&gl)?;

            // Cache uniform locations once — calling get_uniform_location on every draw
            // call is expensive (driver round-trip).  Query them here and reuse.
            let flat_color_loc = gl.get_uniform_location(flat_program, "uColor");
            let textured_texture_loc = gl.get_uniform_location(textured_program, "uTexture");
            let textured_shaded_texture_loc =
                gl.get_uniform_location(textured_shaded_program, "uTexture");

            // Create VAO and VBO
            let vao = gl
                .create_vertex_array()
                .map_err(|e| format!("Failed to create VAO: {}", e))?;
            let vbo = gl
                .create_buffer()
                .map_err(|e| format!("Failed to create VBO: {}", e))?;

            // Create dynamic texture for CPU-sampled textures
            let dynamic_texture = gl
                .create_texture()
                .map_err(|e| format!("Failed to create dynamic texture: {}", e))?;
            gl.bind_texture(glow::TEXTURE_2D, Some(dynamic_texture));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );

            // Set viewport
            gl.viewport(0, 0, width as i32, height as i32);

            // Unbind framebuffer
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);

            Ok(Self {
                gl,
                width,
                height,
                framebuffer: Frame::new(width, height),
                fbo,
                color_texture,
                depth_renderbuffer,
                flat_program,
                gouraud_program,
                textured_program,
                textured_shaded_program,
                current_program: ShaderProgram::Flat,
                flat_color_loc,
                textured_texture_loc,
                textured_shaded_texture_loc,
                vao,
                vbo,
                dynamic_texture,
                dynamic_texture_width: 0,
                dynamic_texture_height: 0,
                zbuffer_enabled: false,
                alpha_blend_enabled: false,
                fbo_bound: false,
                dirty: false,
                // TMEM cache: start dirty so the first draw always uploads
                tmem_dirty: true,
                texture_filter_linear: false,
                // GL state cache: unknown initial state, force-set on first use
                scissor_test_enabled: false,
                depth_test_enabled: false,
                blend_enabled: false,
                current_scissor: None,
            })
        }
    }

    /// Read pixels from framebuffer to CPU memory
    unsafe fn read_pixels(&mut self) {
        // Ensure FBO is bound for reading
        if !self.fbo_bound {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
        }

        // Read pixels in RGBA format
        let mut pixels = vec![0u8; (self.width * self.height * 4) as usize];
        self.gl.read_pixels(
            0,
            0,
            self.width as i32,
            self.height as i32,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(Some(&mut pixels)),
        );

        // Convert RGBA to ARGB and flip vertically (OpenGL Y is bottom-up)
        for y in 0..self.height {
            for x in 0..self.width {
                let src_idx = ((self.height - 1 - y) * self.width + x) * 4;
                let dst_idx = (y * self.width + x) as usize;

                let r = pixels[src_idx as usize];
                let g = pixels[src_idx as usize + 1];
                let b = pixels[src_idx as usize + 2];
                let a = pixels[src_idx as usize + 3];

                self.framebuffer.pixels[dst_idx] =
                    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
            }
        }

        self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        self.fbo_bound = false;
    }

    /// Bind the FBO if not already bound.  All draw calls use this to avoid
    /// redundant bind/unbind pairs on every primitive.
    #[inline]
    unsafe fn ensure_fbo_bound(&mut self) {
        if !self.fbo_bound {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            self.fbo_bound = true;
        }
    }

    // ── Cached GL state helpers ───────────────────────────────────────────────
    // Each helper calls the underlying GL function only when the desired state
    // differs from the cached value, eliminating redundant driver round-trips.

    #[inline]
    unsafe fn set_scissor_test(&mut self, enabled: bool) {
        if self.scissor_test_enabled != enabled {
            if enabled {
                self.gl.enable(glow::SCISSOR_TEST);
            } else {
                self.gl.disable(glow::SCISSOR_TEST);
            }
            self.scissor_test_enabled = enabled;
        }
    }

    #[inline]
    unsafe fn set_depth_test(&mut self, enabled: bool) {
        if self.depth_test_enabled != enabled {
            if enabled {
                self.gl.enable(glow::DEPTH_TEST);
            } else {
                self.gl.disable(glow::DEPTH_TEST);
            }
            self.depth_test_enabled = enabled;
        }
    }

    #[inline]
    unsafe fn set_blend(&mut self, enabled: bool) {
        if self.blend_enabled != enabled {
            if enabled {
                self.gl.enable(glow::BLEND);
            } else {
                self.gl.disable(glow::BLEND);
            }
            self.blend_enabled = enabled;
        }
    }

    /// Apply scissor rectangle only when it differs from the cached value.
    #[inline]
    unsafe fn apply_scissor(&mut self, x: i32, y: i32, w: i32, h: i32) {
        if self.current_scissor != Some((x, y, w, h)) {
            self.gl.scissor(x, y, w, h);
            self.current_scissor = Some((x, y, w, h));
        }
    }

    /// Convert screen coordinates to normalized device coordinates
    fn screen_to_ndc(&self, x: i32, y: i32) -> (f32, f32) {
        let nx = (x as f32 / self.width as f32) * 2.0 - 1.0;
        let ny = 1.0 - (y as f32 / self.height as f32) * 2.0;
        (nx, ny)
    }

    /// Convert ARGB color to RGBA vec4
    fn argb_to_rgba(color: u32) -> [f32; 4] {
        let a = ((color >> 24) & 0xFF) as f32 / 255.0;
        let r = ((color >> 16) & 0xFF) as f32 / 255.0;
        let g = ((color >> 8) & 0xFF) as f32 / 255.0;
        let b = (color & 0xFF) as f32 / 255.0;
        [r, g, b, a]
    }

    /// Convert Z-buffer depth (0-65535) to OpenGL depth (0.0-1.0)
    fn zbuffer_to_depth(z: u16) -> f32 {
        z as f32 / 65535.0
    }

    /// Upload texture data from CPU-sampled texture function.
    ///
    /// Skips the expensive CPU sampling and `tex_image_2d` call when the TMEM
    /// contents have not changed since the last upload (`tmem_dirty == false`)
    /// and the tile dimensions are identical.  This avoids re-uploading the
    /// same texture for every triangle in a batch.
    unsafe fn upload_dynamic_texture(
        &mut self,
        width: u32,
        height: u32,
        texture_fn: &dyn Fn(f32, f32) -> u32,
    ) {
        let dims_changed =
            width != self.dynamic_texture_width || height != self.dynamic_texture_height;

        // Skip upload if TMEM is unchanged and dimensions are the same
        if !self.tmem_dirty && !dims_changed {
            // Just bind the previously uploaded texture – no re-upload needed.
            self.gl
                .bind_texture(glow::TEXTURE_2D, Some(self.dynamic_texture));
            return;
        }

        // Update cached dimensions
        self.dynamic_texture_width = width;
        self.dynamic_texture_height = height;

        // Sample the texture function into a buffer
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        for y in 0..height {
            for x in 0..width {
                let color = texture_fn(x as f32, y as f32);
                let idx = ((y * width + x) * 4) as usize;

                // Convert ARGB to RGBA
                let a = ((color >> 24) & 0xFF) as u8;
                let r = ((color >> 16) & 0xFF) as u8;
                let g = ((color >> 8) & 0xFF) as u8;
                let b = (color & 0xFF) as u8;

                pixels[idx] = r;
                pixels[idx + 1] = g;
                pixels[idx + 2] = b;
                pixels[idx + 3] = a;
            }
        }

        // Upload to GPU
        self.gl
            .bind_texture(glow::TEXTURE_2D, Some(self.dynamic_texture));
        self.gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA as i32,
            width as i32,
            height as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(&pixels)),
        );

        // Mark TMEM as clean: the GPU texture now reflects current TMEM
        self.tmem_dirty = false;
    }
}

impl RdpRenderer for OpenGLRdpRenderer {
    fn init(&mut self, width: u32, height: u32) {
        unsafe {
            self.width = width;
            self.height = height;
            self.framebuffer = Frame::new(width, height);
            // Resizing detaches us from the current GL state; force a rebind on the next draw.
            self.fbo_bound = false;

            // Resize textures
            self.gl
                .bind_texture(glow::TEXTURE_2D, Some(self.color_texture));
            self.gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );

            self.gl
                .bind_renderbuffer(glow::RENDERBUFFER, Some(self.depth_renderbuffer));
            self.gl.renderbuffer_storage(
                glow::RENDERBUFFER,
                glow::DEPTH_COMPONENT16,
                width as i32,
                height as i32,
            );

            self.gl.viewport(0, 0, width as i32, height as i32);
        }
    }

    fn get_frame(&self) -> &Frame {
        &self.framebuffer
    }

    fn sync_framebuffer(&mut self) {
        if self.dirty {
            unsafe {
                self.read_pixels();
            }
            self.dirty = false;
        }
    }

    fn get_frame_mut(&mut self) -> &mut Frame {
        &mut self.framebuffer
    }

    fn clear(&mut self, color: u32) {
        unsafe {
            self.ensure_fbo_bound();

            let rgba = Self::argb_to_rgba(color);
            self.gl.clear_color(rgba[0], rgba[1], rgba[2], rgba[3]);
            self.gl
                .clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);

            self.dirty = true;
        }
    }

    fn fill_rect(
        &mut self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        color: u32,
        scissor: &ScissorBox,
    ) {
        unsafe {
            self.ensure_fbo_bound();

            // Enable scissor test
            self.set_scissor_test(true);
            self.apply_scissor(
                scissor.x_min as i32,
                (self.height - scissor.y_max) as i32,
                (scissor.x_max - scissor.x_min) as i32,
                (scissor.y_max - scissor.y_min) as i32,
            );

            // Use flat shader
            self.gl.use_program(Some(self.flat_program));
            self.current_program = ShaderProgram::Flat;

            // Set color uniform (use cached location)
            let rgba = Self::argb_to_rgba(color);
            self.gl.uniform_4_f32(
                self.flat_color_loc.as_ref(),
                rgba[0],
                rgba[1],
                rgba[2],
                rgba[3],
            );

            // Create rectangle as two triangles
            let (x0, y0) = self.screen_to_ndc(x as i32, y as i32);
            let (x1, y1) = self.screen_to_ndc((x + width) as i32, (y + height) as i32);

            #[rustfmt::skip]
            let vertices: [f32; 12] = [
                x0, y0,  // Triangle 1, Vertex 1
                x1, y0,  // Triangle 1, Vertex 2
                x0, y1,  // Triangle 1, Vertex 3
                x0, y1,  // Triangle 2, Vertex 1
                x1, y0,  // Triangle 2, Vertex 2
                x1, y1,  // Triangle 2, Vertex 3
            ];

            self.gl.bind_vertex_array(Some(self.vao));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            self.gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&vertices),
                glow::STREAM_DRAW,
            );

            // Position attribute
            self.gl.vertex_attrib_pointer_f32(
                0,
                2,
                glow::FLOAT,
                false,
                2 * std::mem::size_of::<f32>() as i32,
                0,
            );
            self.gl.enable_vertex_attrib_array(0);

            self.gl.draw_arrays(glow::TRIANGLES, 0, 6);

            self.gl.disable_vertex_attrib_array(0);
            self.set_scissor_test(false);
            self.dirty = true;
        }
    }

    fn set_pixel(&mut self, x: u32, y: u32, color: u32) {
        // For individual pixels, just update the frame directly (software fallback)
        if x < self.width && y < self.height {
            let idx = (y * self.width + x) as usize;
            if idx < self.framebuffer.pixels.len() {
                self.framebuffer.pixels[idx] = color;
            }
        }
    }

    fn draw_triangle(
        &mut self,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        color: u32,
        scissor: &ScissorBox,
    ) {
        unsafe {
            self.ensure_fbo_bound();

            // Enable scissor test
            self.set_scissor_test(true);
            self.apply_scissor(
                scissor.x_min as i32,
                (self.height - scissor.y_max) as i32,
                (scissor.x_max - scissor.x_min) as i32,
                (scissor.y_max - scissor.y_min) as i32,
            );

            // Use flat shader
            self.gl.use_program(Some(self.flat_program));
            self.current_program = ShaderProgram::Flat;

            // Set color uniform (use cached location)
            let rgba = Self::argb_to_rgba(color);
            self.gl.uniform_4_f32(
                self.flat_color_loc.as_ref(),
                rgba[0],
                rgba[1],
                rgba[2],
                rgba[3],
            );

            // Convert to NDC
            let (nx0, ny0) = self.screen_to_ndc(x0, y0);
            let (nx1, ny1) = self.screen_to_ndc(x1, y1);
            let (nx2, ny2) = self.screen_to_ndc(x2, y2);

            #[rustfmt::skip]
            let vertices: [f32; 6] = [
                nx0, ny0,
                nx1, ny1,
                nx2, ny2,
            ];

            self.gl.bind_vertex_array(Some(self.vao));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            self.gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&vertices),
                glow::STREAM_DRAW,
            );

            // Position attribute
            self.gl.vertex_attrib_pointer_f32(
                0,
                2,
                glow::FLOAT,
                false,
                2 * std::mem::size_of::<f32>() as i32,
                0,
            );
            self.gl.enable_vertex_attrib_array(0);

            self.gl.draw_arrays(glow::TRIANGLES, 0, 3);

            self.gl.disable_vertex_attrib_array(0);
            self.set_scissor_test(false);
            self.dirty = true;
        }
    }

    fn draw_triangle_zbuffer(
        &mut self,
        x0: i32,
        y0: i32,
        z0: u16,
        x1: i32,
        y1: i32,
        z1: u16,
        x2: i32,
        y2: i32,
        z2: u16,
        color: u32,
        scissor: &ScissorBox,
    ) {
        unsafe {
            self.ensure_fbo_bound();

            // Enable depth testing
            if self.zbuffer_enabled {
                self.set_depth_test(true);
                self.gl.depth_func(glow::LESS);
            }

            // Enable scissor test
            self.set_scissor_test(true);
            self.apply_scissor(
                scissor.x_min as i32,
                (self.height - scissor.y_max) as i32,
                (scissor.x_max - scissor.x_min) as i32,
                (scissor.y_max - scissor.y_min) as i32,
            );

            // Use flat shader
            self.gl.use_program(Some(self.flat_program));
            self.current_program = ShaderProgram::Flat;

            // Set color uniform (use cached location)
            let rgba = Self::argb_to_rgba(color);
            self.gl.uniform_4_f32(
                self.flat_color_loc.as_ref(),
                rgba[0],
                rgba[1],
                rgba[2],
                rgba[3],
            );

            // Convert to NDC and depth
            let (nx0, ny0) = self.screen_to_ndc(x0, y0);
            let (nx1, ny1) = self.screen_to_ndc(x1, y1);
            let (nx2, ny2) = self.screen_to_ndc(x2, y2);
            let d0 = Self::zbuffer_to_depth(z0);
            let d1 = Self::zbuffer_to_depth(z1);
            let d2 = Self::zbuffer_to_depth(z2);

            // Layout: x, y, depth  (3 floats per vertex)
            // Position is attribute 0 (2 floats), depth is attribute 2 (1 float).
            // Attribute 1 (colour) is not used by the flat shader, so we skip it.
            #[rustfmt::skip]
            let vertices: [f32; 9] = [
                nx0, ny0, d0,
                nx1, ny1, d1,
                nx2, ny2, d2,
            ];

            self.gl.bind_vertex_array(Some(self.vao));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            self.gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&vertices),
                glow::STREAM_DRAW,
            );

            let stride = 3 * std::mem::size_of::<f32>() as i32;

            // Position attribute (2 floats at offset 0)
            self.gl
                .vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
            self.gl.enable_vertex_attrib_array(0);

            // Depth attribute (1 float at offset 8 = 2 × sizeof(f32))
            self.gl.vertex_attrib_pointer_f32(
                2,
                1,
                glow::FLOAT,
                false,
                stride,
                2 * std::mem::size_of::<f32>() as i32,
            );
            self.gl.enable_vertex_attrib_array(2);

            self.gl.draw_arrays(glow::TRIANGLES, 0, 3);

            self.gl.disable_vertex_attrib_array(0);
            self.gl.disable_vertex_attrib_array(2);
            self.set_depth_test(false);
            self.set_scissor_test(false);
            self.dirty = true;
        }
    }

    fn draw_triangle_shaded(
        &mut self,
        x0: i32,
        y0: i32,
        c0: u32,
        x1: i32,
        y1: i32,
        c1: u32,
        x2: i32,
        y2: i32,
        c2: u32,
        scissor: &ScissorBox,
    ) {
        unsafe {
            self.ensure_fbo_bound();

            // Enable scissor test
            self.set_scissor_test(true);
            self.apply_scissor(
                scissor.x_min as i32,
                (self.height - scissor.y_max) as i32,
                (scissor.x_max - scissor.x_min) as i32,
                (scissor.y_max - scissor.y_min) as i32,
            );

            // Use Gouraud shader
            self.gl.use_program(Some(self.gouraud_program));
            self.current_program = ShaderProgram::Gouraud;

            // Convert to NDC and RGBA
            let (nx0, ny0) = self.screen_to_ndc(x0, y0);
            let (nx1, ny1) = self.screen_to_ndc(x1, y1);
            let (nx2, ny2) = self.screen_to_ndc(x2, y2);
            let rgba0 = Self::argb_to_rgba(c0);
            let rgba1 = Self::argb_to_rgba(c1);
            let rgba2 = Self::argb_to_rgba(c2);

            #[rustfmt::skip]
            let vertices: [f32; 18] = [
                nx0, ny0, rgba0[0], rgba0[1], rgba0[2], rgba0[3],
                nx1, ny1, rgba1[0], rgba1[1], rgba1[2], rgba1[3],
                nx2, ny2, rgba2[0], rgba2[1], rgba2[2], rgba2[3],
            ];

            self.gl.bind_vertex_array(Some(self.vao));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            self.gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&vertices),
                glow::STREAM_DRAW,
            );

            let stride = 6 * std::mem::size_of::<f32>() as i32;

            // Position attribute
            self.gl
                .vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
            self.gl.enable_vertex_attrib_array(0);

            // Color attribute
            self.gl.vertex_attrib_pointer_f32(
                1,
                4,
                glow::FLOAT,
                false,
                stride,
                2 * std::mem::size_of::<f32>() as i32,
            );
            self.gl.enable_vertex_attrib_array(1);

            self.gl.draw_arrays(glow::TRIANGLES, 0, 3);

            self.gl.disable_vertex_attrib_array(0);
            self.gl.disable_vertex_attrib_array(1);
            self.set_scissor_test(false);
            self.dirty = true;
        }
    }

    fn draw_triangle_shaded_zbuffer(
        &mut self,
        x0: i32,
        y0: i32,
        z0: u16,
        c0: u32,
        x1: i32,
        y1: i32,
        z1: u16,
        c1: u32,
        x2: i32,
        y2: i32,
        z2: u16,
        c2: u32,
        scissor: &ScissorBox,
    ) {
        unsafe {
            self.ensure_fbo_bound();

            // Enable depth testing
            if self.zbuffer_enabled {
                self.set_depth_test(true);
                self.gl.depth_func(glow::LESS);
            }

            // Enable scissor test
            self.set_scissor_test(true);
            self.apply_scissor(
                scissor.x_min as i32,
                (self.height - scissor.y_max) as i32,
                (scissor.x_max - scissor.x_min) as i32,
                (scissor.y_max - scissor.y_min) as i32,
            );

            // Use Gouraud shader
            self.gl.use_program(Some(self.gouraud_program));
            self.current_program = ShaderProgram::Gouraud;

            // Convert to NDC, depth, and RGBA
            let (nx0, ny0) = self.screen_to_ndc(x0, y0);
            let (nx1, ny1) = self.screen_to_ndc(x1, y1);
            let (nx2, ny2) = self.screen_to_ndc(x2, y2);
            let d0 = Self::zbuffer_to_depth(z0);
            let d1 = Self::zbuffer_to_depth(z1);
            let d2 = Self::zbuffer_to_depth(z2);
            let rgba0 = Self::argb_to_rgba(c0);
            let rgba1 = Self::argb_to_rgba(c1);
            let rgba2 = Self::argb_to_rgba(c2);

            #[rustfmt::skip]
            let vertices: [f32; 21] = [
                nx0, ny0, rgba0[0], rgba0[1], rgba0[2], rgba0[3], d0,
                nx1, ny1, rgba1[0], rgba1[1], rgba1[2], rgba1[3], d1,
                nx2, ny2, rgba2[0], rgba2[1], rgba2[2], rgba2[3], d2,
            ];

            self.gl.bind_vertex_array(Some(self.vao));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            self.gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&vertices),
                glow::STREAM_DRAW,
            );

            let stride = 7 * std::mem::size_of::<f32>() as i32;

            // Position attribute
            self.gl
                .vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
            self.gl.enable_vertex_attrib_array(0);

            // Color attribute
            self.gl.vertex_attrib_pointer_f32(
                1,
                4,
                glow::FLOAT,
                false,
                stride,
                2 * std::mem::size_of::<f32>() as i32,
            );
            self.gl.enable_vertex_attrib_array(1);

            // Depth attribute
            self.gl.vertex_attrib_pointer_f32(
                2,
                1,
                glow::FLOAT,
                false,
                stride,
                6 * std::mem::size_of::<f32>() as i32,
            );
            self.gl.enable_vertex_attrib_array(2);

            self.gl.draw_arrays(glow::TRIANGLES, 0, 3);

            self.gl.disable_vertex_attrib_array(0);
            self.gl.disable_vertex_attrib_array(1);
            self.gl.disable_vertex_attrib_array(2);
            self.set_depth_test(false);
            self.set_scissor_test(false);
            self.dirty = true;
        }
    }

    fn draw_triangle_textured(
        &mut self,
        x0: i32,
        y0: i32,
        s0: f32,
        t0: f32,
        x1: i32,
        y1: i32,
        s1: f32,
        t1: f32,
        x2: i32,
        y2: i32,
        s2: f32,
        t2: f32,
        texture: &dyn Fn(f32, f32) -> u32,
        scissor: &ScissorBox,
    ) {
        unsafe {
            self.ensure_fbo_bound();

            // Enable scissor test
            self.set_scissor_test(true);
            self.apply_scissor(
                scissor.x_min as i32,
                (self.height - scissor.y_max) as i32,
                (scissor.x_max - scissor.x_min) as i32,
                (scissor.y_max - scissor.y_min) as i32,
            );

            // Determine texture size based on texture coordinates
            // Use max coordinate as a heuristic for texture size
            let max_s = s0.max(s1).max(s2).ceil() as u32;
            let max_t = t0.max(t1).max(t2).ceil() as u32;
            let tex_width = max_s.max(1);
            let tex_height = max_t.max(1);

            // Upload texture data
            self.upload_dynamic_texture(tex_width, tex_height, texture);

            // Use textured shader
            self.gl.use_program(Some(self.textured_program));
            self.current_program = ShaderProgram::Textured;

            // Bind dynamic texture and set sampler uniform (use cached location)
            self.gl.active_texture(glow::TEXTURE0);
            self.gl
                .bind_texture(glow::TEXTURE_2D, Some(self.dynamic_texture));
            self.gl.uniform_1_i32(self.textured_texture_loc.as_ref(), 0);

            // Convert to NDC and normalize texture coordinates
            let (nx0, ny0) = self.screen_to_ndc(x0, y0);
            let (nx1, ny1) = self.screen_to_ndc(x1, y1);
            let (nx2, ny2) = self.screen_to_ndc(x2, y2);

            // Normalize texture coordinates to [0, 1] range
            let ns0 = s0 / tex_width as f32;
            let nt0 = t0 / tex_height as f32;
            let ns1 = s1 / tex_width as f32;
            let nt1 = t1 / tex_height as f32;
            let ns2 = s2 / tex_width as f32;
            let nt2 = t2 / tex_height as f32;

            #[rustfmt::skip]
            let vertices: [f32; 12] = [
                nx0, ny0, ns0, nt0,
                nx1, ny1, ns1, nt1,
                nx2, ny2, ns2, nt2,
            ];

            self.gl.bind_vertex_array(Some(self.vao));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            self.gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&vertices),
                glow::STREAM_DRAW,
            );

            let stride = 4 * std::mem::size_of::<f32>() as i32;

            // Position attribute
            self.gl
                .vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
            self.gl.enable_vertex_attrib_array(0);

            // Texture coordinate attribute
            self.gl.vertex_attrib_pointer_f32(
                1,
                2,
                glow::FLOAT,
                false,
                stride,
                2 * std::mem::size_of::<f32>() as i32,
            );
            self.gl.enable_vertex_attrib_array(1);

            self.gl.draw_arrays(glow::TRIANGLES, 0, 3);

            self.gl.disable_vertex_attrib_array(0);
            self.gl.disable_vertex_attrib_array(1);
            self.set_scissor_test(false);
            self.dirty = true;
        }
    }

    fn draw_triangle_textured_zbuffer(
        &mut self,
        x0: i32,
        y0: i32,
        z0: u16,
        s0: f32,
        t0: f32,
        x1: i32,
        y1: i32,
        z1: u16,
        s1: f32,
        t1: f32,
        x2: i32,
        y2: i32,
        z2: u16,
        s2: f32,
        t2: f32,
        texture: &dyn Fn(f32, f32) -> u32,
        scissor: &ScissorBox,
    ) {
        unsafe {
            self.ensure_fbo_bound();

            // Enable depth testing
            if self.zbuffer_enabled {
                self.set_depth_test(true);
                self.gl.depth_func(glow::LESS);
            }

            // Enable alpha blending if requested
            if self.alpha_blend_enabled {
                self.set_blend(true);
                self.gl
                    .blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            }

            // Enable scissor test
            self.set_scissor_test(true);
            self.apply_scissor(
                scissor.x_min as i32,
                (self.height - scissor.y_max) as i32,
                (scissor.x_max - scissor.x_min) as i32,
                (scissor.y_max - scissor.y_min) as i32,
            );

            // Determine texture size based on texture coordinates
            let max_s = s0.max(s1).max(s2).ceil() as u32;
            let max_t = t0.max(t1).max(t2).ceil() as u32;
            let tex_width = max_s.max(1);
            let tex_height = max_t.max(1);

            // Upload texture data
            self.upload_dynamic_texture(tex_width, tex_height, texture);

            // Use textured shader (cached sampler uniform)
            self.gl.use_program(Some(self.textured_program));
            self.current_program = ShaderProgram::Textured;

            // Bind dynamic texture and set sampler uniform (use cached location)
            self.gl.active_texture(glow::TEXTURE0);
            self.gl
                .bind_texture(glow::TEXTURE_2D, Some(self.dynamic_texture));
            self.gl.uniform_1_i32(self.textured_texture_loc.as_ref(), 0);

            // Convert to NDC, depth, and normalize texture coordinates
            let (nx0, ny0) = self.screen_to_ndc(x0, y0);
            let (nx1, ny1) = self.screen_to_ndc(x1, y1);
            let (nx2, ny2) = self.screen_to_ndc(x2, y2);
            let d0 = Self::zbuffer_to_depth(z0);
            let d1 = Self::zbuffer_to_depth(z1);
            let d2 = Self::zbuffer_to_depth(z2);

            // Normalize texture coordinates to [0, 1] range
            let ns0 = s0 / tex_width as f32;
            let nt0 = t0 / tex_height as f32;
            let ns1 = s1 / tex_width as f32;
            let nt1 = t1 / tex_height as f32;
            let ns2 = s2 / tex_width as f32;
            let nt2 = t2 / tex_height as f32;

            #[rustfmt::skip]
            let vertices: [f32; 15] = [
                nx0, ny0, ns0, nt0, d0,
                nx1, ny1, ns1, nt1, d1,
                nx2, ny2, ns2, nt2, d2,
            ];

            self.gl.bind_vertex_array(Some(self.vao));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            self.gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&vertices),
                glow::STREAM_DRAW,
            );

            let stride = 5 * std::mem::size_of::<f32>() as i32;

            // Position attribute
            self.gl
                .vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
            self.gl.enable_vertex_attrib_array(0);

            // Texture coordinate attribute
            self.gl.vertex_attrib_pointer_f32(
                1,
                2,
                glow::FLOAT,
                false,
                stride,
                2 * std::mem::size_of::<f32>() as i32,
            );
            self.gl.enable_vertex_attrib_array(1);

            // Depth attribute
            self.gl.vertex_attrib_pointer_f32(
                2,
                1,
                glow::FLOAT,
                false,
                stride,
                4 * std::mem::size_of::<f32>() as i32,
            );
            self.gl.enable_vertex_attrib_array(2);

            self.gl.draw_arrays(glow::TRIANGLES, 0, 3);

            self.gl.disable_vertex_attrib_array(0);
            self.gl.disable_vertex_attrib_array(1);
            self.gl.disable_vertex_attrib_array(2);
            self.set_depth_test(false);
            self.set_blend(false);
            self.set_scissor_test(false);
            self.dirty = true;
        }
    }

    fn clear_zbuffer(&mut self) {
        unsafe {
            self.ensure_fbo_bound();
            self.gl.clear(glow::DEPTH_BUFFER_BIT);
        }
    }

    fn set_zbuffer_enabled(&mut self, enabled: bool) {
        self.zbuffer_enabled = enabled;
    }

    fn set_alpha_blend(&mut self, enabled: bool) {
        self.alpha_blend_enabled = enabled;
    }

    fn draw_triangle_textured_shaded_zbuffer(
        &mut self,
        x0: i32,
        y0: i32,
        z0: u16,
        s0: f32,
        t0: f32,
        c0: u32,
        x1: i32,
        y1: i32,
        z1: u16,
        s1: f32,
        t1: f32,
        c1: u32,
        x2: i32,
        y2: i32,
        z2: u16,
        s2: f32,
        t2: f32,
        c2: u32,
        texture: &dyn Fn(f32, f32) -> u32,
        scissor: &ScissorBox,
    ) {
        unsafe {
            self.ensure_fbo_bound();

            if self.zbuffer_enabled {
                self.set_depth_test(true);
                self.gl.depth_func(glow::LESS);
            }

            if self.alpha_blend_enabled {
                self.set_blend(true);
                self.gl
                    .blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            }

            self.set_scissor_test(true);
            self.apply_scissor(
                scissor.x_min as i32,
                (self.height - scissor.y_max) as i32,
                (scissor.x_max - scissor.x_min) as i32,
                (scissor.y_max - scissor.y_min) as i32,
            );

            let max_s = s0.max(s1).max(s2).ceil() as u32;
            let max_t = t0.max(t1).max(t2).ceil() as u32;
            let tex_width = max_s.max(1);
            let tex_height = max_t.max(1);

            self.upload_dynamic_texture(tex_width, tex_height, texture);

            self.gl.use_program(Some(self.textured_shaded_program));
            self.current_program = ShaderProgram::TexturedShaded;

            // Bind dynamic texture and set sampler uniform (use cached location)
            self.gl.active_texture(glow::TEXTURE0);
            self.gl
                .bind_texture(glow::TEXTURE_2D, Some(self.dynamic_texture));
            self.gl
                .uniform_1_i32(self.textured_shaded_texture_loc.as_ref(), 0);

            let (nx0, ny0) = self.screen_to_ndc(x0, y0);
            let (nx1, ny1) = self.screen_to_ndc(x1, y1);
            let (nx2, ny2) = self.screen_to_ndc(x2, y2);
            let d0 = Self::zbuffer_to_depth(z0);
            let d1 = Self::zbuffer_to_depth(z1);
            let d2 = Self::zbuffer_to_depth(z2);

            let ns0 = s0 / tex_width as f32;
            let nt0 = t0 / tex_height as f32;
            let ns1 = s1 / tex_width as f32;
            let nt1 = t1 / tex_height as f32;
            let ns2 = s2 / tex_width as f32;
            let nt2 = t2 / tex_height as f32;

            let rgba0 = Self::argb_to_rgba(c0);
            let rgba1 = Self::argb_to_rgba(c1);
            let rgba2 = Self::argb_to_rgba(c2);

            // Layout per vertex: x, y, s, t, depth, r, g, b, a  (9 floats)
            #[rustfmt::skip]
            let vertices: [f32; 27] = [
                nx0, ny0, ns0, nt0, d0, rgba0[0], rgba0[1], rgba0[2], rgba0[3],
                nx1, ny1, ns1, nt1, d1, rgba1[0], rgba1[1], rgba1[2], rgba1[3],
                nx2, ny2, ns2, nt2, d2, rgba2[0], rgba2[1], rgba2[2], rgba2[3],
            ];

            self.gl.bind_vertex_array(Some(self.vao));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            self.gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&vertices),
                glow::STREAM_DRAW,
            );

            let stride = 9 * std::mem::size_of::<f32>() as i32;

            // Attribute 0: position (x, y)
            self.gl
                .vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
            self.gl.enable_vertex_attrib_array(0);

            // Attribute 1: texture coordinates (s, t)
            self.gl.vertex_attrib_pointer_f32(
                1,
                2,
                glow::FLOAT,
                false,
                stride,
                2 * std::mem::size_of::<f32>() as i32,
            );
            self.gl.enable_vertex_attrib_array(1);

            // Attribute 2: depth
            self.gl.vertex_attrib_pointer_f32(
                2,
                1,
                glow::FLOAT,
                false,
                stride,
                4 * std::mem::size_of::<f32>() as i32,
            );
            self.gl.enable_vertex_attrib_array(2);

            // Attribute 3: shade colour (r, g, b, a)
            self.gl.vertex_attrib_pointer_f32(
                3,
                4,
                glow::FLOAT,
                false,
                stride,
                5 * std::mem::size_of::<f32>() as i32,
            );
            self.gl.enable_vertex_attrib_array(3);

            self.gl.draw_arrays(glow::TRIANGLES, 0, 3);

            self.set_depth_test(false);
            self.set_blend(false);
            self.set_scissor_test(false);
            self.dirty = true;
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.init(width, height);
    }

    fn reset(&mut self) {
        self.clear(0xFF000000);
        self.clear_zbuffer();
        // Invalidate TMEM cache so the first draw after reset re-uploads
        self.tmem_dirty = true;
        // Reset GL state cache (clear / clear_zbuffer may leave unknown state)
        self.scissor_test_enabled = false;
        self.depth_test_enabled = false;
        self.blend_enabled = false;
        self.current_scissor = None;
    }

    fn name(&self) -> &'static str {
        "OpenGL RDP Renderer"
    }

    fn is_hardware_accelerated(&self) -> bool {
        true
    }

    fn notify_tmem_loaded(&mut self) {
        // Mark the GPU texture as stale so the next textured draw re-uploads it.
        self.tmem_dirty = true;
    }

    fn set_texture_filter(&mut self, bilinear: bool) {
        if self.texture_filter_linear == bilinear {
            return; // No change – avoid the GL call
        }
        self.texture_filter_linear = bilinear;
        let filter = if bilinear {
            glow::LINEAR
        } else {
            glow::NEAREST
        } as i32;
        unsafe {
            self.gl
                .bind_texture(glow::TEXTURE_2D, Some(self.dynamic_texture));
            self.gl
                .tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, filter);
            self.gl
                .tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, filter);
        }
    }
}

/// Helper function to compile a shader
unsafe fn compile_shader(
    gl: &SendContext,
    shader_type: u32,
    source: &str,
) -> Result<glow::Shader, String> {
    let shader = gl
        .create_shader(shader_type)
        .map_err(|e| format!("Failed to create shader: {}", e))?;

    gl.shader_source(shader, source);
    gl.compile_shader(shader);

    if !gl.get_shader_compile_status(shader) {
        let log = gl.get_shader_info_log(shader);
        gl.delete_shader(shader);
        return Err(format!("Shader compilation failed: {}", log));
    }

    Ok(shader)
}

/// Create flat shading program
fn create_flat_program(gl: &SendContext) -> Result<glow::Program, String> {
    unsafe {
        let vertex_shader =
            compile_shader(gl, glow::VERTEX_SHADER, include_str!("shaders/vertex.glsl"))?;

        let fragment_shader = compile_shader(
            gl,
            glow::FRAGMENT_SHADER,
            include_str!("shaders/fragment_flat.glsl"),
        )?;

        let program = gl
            .create_program()
            .map_err(|e| format!("Failed to create program: {}", e))?;

        gl.attach_shader(program, vertex_shader);
        gl.attach_shader(program, fragment_shader);
        gl.link_program(program);

        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("Program linking failed: {}", log));
        }

        gl.delete_shader(vertex_shader);
        gl.delete_shader(fragment_shader);

        Ok(program)
    }
}

/// Create Gouraud shading program
fn create_gouraud_program(gl: &SendContext) -> Result<glow::Program, String> {
    unsafe {
        let vertex_shader =
            compile_shader(gl, glow::VERTEX_SHADER, include_str!("shaders/vertex.glsl"))?;

        let fragment_shader = compile_shader(
            gl,
            glow::FRAGMENT_SHADER,
            include_str!("shaders/fragment_gouraud.glsl"),
        )?;

        let program = gl
            .create_program()
            .map_err(|e| format!("Failed to create program: {}", e))?;

        gl.attach_shader(program, vertex_shader);
        gl.attach_shader(program, fragment_shader);
        gl.link_program(program);

        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("Program linking failed: {}", log));
        }

        gl.delete_shader(vertex_shader);
        gl.delete_shader(fragment_shader);

        Ok(program)
    }
}

/// Create textured shading program
fn create_textured_program(gl: &SendContext) -> Result<glow::Program, String> {
    unsafe {
        let vertex_shader = compile_shader(
            gl,
            glow::VERTEX_SHADER,
            include_str!("shaders/vertex_textured.glsl"),
        )?;

        let fragment_shader = compile_shader(
            gl,
            glow::FRAGMENT_SHADER,
            include_str!("shaders/fragment_textured.glsl"),
        )?;

        let program = gl
            .create_program()
            .map_err(|e| format!("Failed to create program: {}", e))?;

        gl.attach_shader(program, vertex_shader);
        gl.attach_shader(program, fragment_shader);
        gl.link_program(program);

        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("Program linking failed: {}", log));
        }

        gl.delete_shader(vertex_shader);
        gl.delete_shader(fragment_shader);

        Ok(program)
    }
}

/// Create textured+shaded (MODULATE) program: out = texel × shade
fn create_textured_shaded_program(gl: &SendContext) -> Result<glow::Program, String> {
    unsafe {
        let vertex_shader = compile_shader(
            gl,
            glow::VERTEX_SHADER,
            include_str!("shaders/vertex_textured_shaded.glsl"),
        )?;

        let fragment_shader = compile_shader(
            gl,
            glow::FRAGMENT_SHADER,
            include_str!("shaders/fragment_textured_shaded.glsl"),
        )?;

        let program = gl
            .create_program()
            .map_err(|e| format!("Failed to create program: {}", e))?;

        gl.attach_shader(program, vertex_shader);
        gl.attach_shader(program, fragment_shader);
        gl.link_program(program);

        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("Program linking failed: {}", log));
        }

        gl.delete_shader(vertex_shader);
        gl.delete_shader(fragment_shader);

        Ok(program)
    }
}

/// Implement Drop to clean up OpenGL resources
impl Drop for OpenGLRdpRenderer {
    fn drop(&mut self) {
        unsafe {
            self.gl.delete_framebuffer(self.fbo);
            self.gl.delete_texture(self.color_texture);
            self.gl.delete_renderbuffer(self.depth_renderbuffer);
            self.gl.delete_program(self.flat_program);
            self.gl.delete_program(self.gouraud_program);
            self.gl.delete_program(self.textured_program);
            self.gl.delete_program(self.textured_shaded_program);
            self.gl.delete_vertex_array(self.vao);
            self.gl.delete_buffer(self.vbo);
            self.gl.delete_texture(self.dynamic_texture);
        }
    }
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)] // Test module for documentation purposes
    use super::*;

    #[test]
    fn test_opengl_renderer_creation_requires_context() {
        // This test documents that the OpenGL renderer now requires a GL context
        // We can't easily test actual OpenGL functionality in unit tests without
        // a headless GL context, so this is primarily documentation

        // Note: In the real application, the GL context comes from SDL2 frontend
        // The renderer is created like:
        // let gl = glow::Context::from_loader_function(...);
        // let renderer = OpenGLRdpRenderer::new(gl, 320, 240)?;
    }
}

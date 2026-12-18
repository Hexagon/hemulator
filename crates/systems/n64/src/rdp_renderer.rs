//! RDP Renderer Trait - Abstraction for different rendering backends
//!
//! This module provides a trait for pluggable RDP rendering backends,
//! allowing the N64 emulator to use either software rasterization or
//! hardware-accelerated (OpenGL) rendering.
//!
//! # Design Philosophy
//!
//! The RdpRenderer trait follows the common renderer pattern defined in
//! `emu_core::renderer::Renderer`. All emulated systems with graphics capabilities
//! follow the same architectural approach:
//!
//! - **Software Renderer**: CPU-based rasterization, maximum accuracy and compatibility
//! - **OpenGL Renderer**: GPU-accelerated rasterization for performance
//!
//! # Architecture
//!
//! ```text
//! RDP (state management) -> RdpRenderer trait -> {Software, OpenGL} implementations
//!                               ↓
//!                   (follows emu_core::renderer::Renderer pattern)
//! ```
//!
//! The RDP struct maintains state (registers, TMEM, scissor, etc.) and delegates
//! actual drawing operations to the renderer backend.
//!
//! # Core Methods (Common Pattern)
//!
//! Following the `emu_core::renderer::Renderer` pattern, all renderers provide:
//! - `get_frame()`: Get the current framebuffer
//! - `clear()`: Clear the framebuffer with a color
//! - `reset()`: Reset renderer to initial state
//! - `name()`: Get renderer name for debugging/UI
//! - `is_hardware_accelerated()`: Check if GPU-accelerated
//! - `resize()`: Resize the renderer
//!
//! # N64-Specific Methods
//!
//! In addition to the common pattern, RDP renderers provide:
//! - Triangle rasterization (flat, shaded, textured, with/without Z-buffer)
//! - Rectangle filling with scissor clipping
//! - Z-buffer operations (clear, enable/disable)
//! - Texture sampling and mapping

use emu_core::types::Frame;

/// Scissor box for clipping (shared between RDP and renderers)
#[derive(Debug, Clone, Copy)]
pub struct ScissorBox {
    pub x_min: u32,
    pub y_min: u32,
    pub x_max: u32,
    pub y_max: u32,
}

/// Trait for RDP rendering backends
///
/// This trait abstracts the actual rasterization work, allowing different
/// implementations (software vs. hardware-accelerated) to be used interchangeably.
pub trait RdpRenderer: Send {
    /// Initialize the renderer with the given dimensions
    #[allow(dead_code)]
    fn init(&mut self, width: u32, height: u32);

    /// Get the current framebuffer
    fn get_frame(&self) -> &Frame;

    /// Sync GPU framebuffer to CPU (no-op for software renderers).
    /// Must be called before `get_frame()` on GPU-backed renderers.
    fn sync_framebuffer(&mut self) {}

    /// Get mutable access to the framebuffer
    #[allow(dead_code)]
    fn get_frame_mut(&mut self) -> &mut Frame;

    /// Clear the framebuffer with a color
    fn clear(&mut self, color: u32);

    /// Fill a rectangle with a color
    fn fill_rect(
        &mut self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        color: u32,
        scissor: &ScissorBox,
    );

    /// Set a single pixel
    fn set_pixel(&mut self, x: u32, y: u32, color: u32);

    /// Draw a flat-shaded triangle (no Z-buffer)
    #[allow(clippy::too_many_arguments)]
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
    );

    /// Draw a flat-shaded triangle with Z-buffer
    #[allow(clippy::too_many_arguments)]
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
    );

    /// Draw a Gouraud-shaded triangle (per-vertex color interpolation)
    #[allow(clippy::too_many_arguments)]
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
    );

    /// Draw a Gouraud-shaded triangle with Z-buffer
    #[allow(clippy::too_many_arguments)]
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
    );

    /// Draw a textured triangle (with per-vertex texture coordinates)
    /// Texture coordinates (s, t) are in texel space (0-width, 0-height)
    #[allow(clippy::too_many_arguments)]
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
        texture: &dyn Fn(f32, f32) -> u32, // Texture sampling function
        scissor: &ScissorBox,
    );

    /// Draw a textured triangle with Z-buffer
    #[allow(clippy::too_many_arguments)]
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
        texture: &dyn Fn(f32, f32) -> u32, // Texture sampling function
        scissor: &ScissorBox,
    );

    /// Draw a textured+shaded triangle with Z-buffer (colour-combiner MODULATE).
    ///
    /// Each vertex carries both texture coordinates and a shade (RGBA) colour.
    /// The fragment colour is computed as `texel * shade`, implementing the
    /// N64 `G_CC_MODULATERGB` combine mode.  Pass `shade = 0xFFFFFFFF` for all
    /// vertices to fall back to straight texture (DECAL) behaviour.
    #[allow(clippy::too_many_arguments)]
    // TODO: Only reachable from the removed RSP HLE; the LLE RDP (M3) replaces it.
    #[allow(dead_code)]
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
    );

    /// Clear the Z-buffer to maximum depth (far plane)
    fn clear_zbuffer(&mut self);

    /// Enable or disable Z-buffer testing
    fn set_zbuffer_enabled(&mut self, enabled: bool);

    /// Enable or disable alpha blending for subsequent draw calls.
    ///
    /// When `enabled` is `true` the renderer uses standard src-alpha /
    /// (1 - src-alpha) blending so that partially-transparent texels are
    /// composited correctly over the existing framebuffer contents.
    fn set_alpha_blend(&mut self, enabled: bool);

    /// Notify the renderer that TMEM has been updated (LOAD_TILE / LOAD_BLOCK /
    /// LOAD_TLUT).  Hardware-accelerated renderers use this to invalidate any
    /// cached GPU texture so that the next draw call re-uploads the tile data.
    /// The default implementation is a no-op (software renderer never caches).
    fn notify_tmem_loaded(&mut self) {}

    /// Set the texture sampling filter for subsequent textured draw calls.
    ///
    /// When `bilinear` is `true` the renderer uses bilinear (GL_LINEAR)
    /// filtering; when `false` it uses nearest-neighbour (GL_NEAREST).
    /// The default implementation is a no-op (software renderer uses
    /// nearest-neighbour unconditionally).
    fn set_texture_filter(&mut self, _bilinear: bool) {}

    /// Resize the renderer to new dimensions
    #[allow(dead_code)]
    fn resize(&mut self, width: u32, height: u32);

    /// Reset the renderer to initial state
    fn reset(&mut self);

    /// Get the name of this renderer (for debugging/UI)
    #[allow(dead_code)]
    fn name(&self) -> &'static str;

    /// Check if this renderer is hardware-accelerated
    #[allow(dead_code)]
    fn is_hardware_accelerated(&self) -> bool {
        false
    }
}

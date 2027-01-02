//! The picture of the emulated system: scaling and display filters on the GPU
//!
//! ```text
//! System -> Frame -> Screen::show -> texture -> persistence -> filter -> window
//!                                               (if the filter    (at the resolution
//!                                                has afterglow)    of the window)
//! ```
//!
//! [`Screen`] is the part that the UI holds. It passes frames to a
//! [`gpu::Renderer`], which draws them from an egui paint callback in the same
//! OpenGL context as the rest of the window.

mod gpu;
pub mod surround;

use crate::display_filter::DisplayFilter;
use egui_glow::glow;
use emu_core::types::Frame;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Frames kept while nothing is drawn. More than this are run between two
/// drawn pictures only when the emulation catches up.
const MAX_PENDING: usize = 8;

#[derive(Default)]
struct Shared {
    /// Frames that are not on the GPU yet, oldest first
    pending: Vec<Arc<Frame>>,
    renderer: Option<gpu::Renderer>,
    /// Size of the last drawn picture in pixels of the window
    drawn_size: [i32; 2],
    problem: Option<String>,
}

impl Shared {
    /// Bring the GPU up to date. False if it cannot draw.
    fn update(&mut self, gl: &glow::Context, filter: DisplayFilter) -> bool {
        if self.renderer.is_none() {
            match gpu::Renderer::new(gl) {
                Ok(renderer) => self.renderer = Some(renderer),
                Err(e) => self.report(e),
            }
        }
        let Some(renderer) = &mut self.renderer else {
            return false;
        };
        let result = renderer.set_filter(gl, filter);
        for frame in self.pending.drain(..) {
            renderer.upload(gl, &frame);
        }
        if let Err(e) = result {
            self.report(e);
        }
        true
    }

    fn report(&mut self, problem: String) {
        eprintln!("Display: {problem}");
        self.problem = Some(problem);
    }
}

/// The screen of the emulated system. A clone shows the same.
#[derive(Default, Clone)]
pub struct Screen {
    shared: Arc<Mutex<Shared>>,
    frame: Option<Arc<Frame>>,
    filter: DisplayFilter,
    /// Width of a pixel of the frame divided by its height
    pixel_aspect: f64,
    /// Ignore `pixel_aspect`
    pub square_pixels: bool,
}

impl Screen {
    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Show the next frame. Call it for every emulated frame, also for those
    /// that are never drawn, so that filters with afterglow see all of them.
    /// `pixel_aspect` is what [`emu_core::System::pixel_aspect`] says.
    pub fn show(&mut self, frame: Frame, pixel_aspect: f64) {
        if frame.width == 0 || frame.height == 0 {
            return;
        }
        self.pixel_aspect = pixel_aspect;
        let frame = Arc::new(frame);
        self.frame = Some(Arc::clone(&frame));
        let mut shared = self.shared();
        if self.filter.persistence().is_none() {
            shared.pending.clear();
        } else if shared.pending.len() >= MAX_PENDING {
            shared.pending.remove(0);
        }
        shared.pending.push(frame);
    }

    /// Turn the screen off, for a new system
    pub fn clear(&mut self) {
        self.frame = None;
        let mut shared = self.shared();
        shared.pending.clear();
        if let Some(renderer) = &mut shared.renderer {
            renderer.forget_history();
        }
    }

    pub fn set_filter(&mut self, filter: DisplayFilter) {
        self.filter = filter;
    }

    /// The last frame, as the system made it
    pub fn frame(&self) -> Option<&Frame> {
        self.frame.as_deref()
    }

    /// Width of the picture divided by its height
    pub fn aspect_ratio(&self) -> f32 {
        let frame = self
            .frame()
            .map_or([1.0; 2], |f| [f.width as f64, f.height as f64]);
        let pixel = if self.square_pixels {
            1.0
        } else {
            self.pixel_aspect
        };
        (frame[0] / frame[1] * pixel) as f32
    }

    /// Width of a pixel of the frame divided by its height
    pub fn pixel_aspect(&self) -> f64 {
        self.pixel_aspect
    }

    /// Why the picture or the filter cannot be drawn, once for each problem
    pub fn take_problem(&mut self) -> Option<String> {
        self.shared().problem.take()
    }

    /// Draw the picture in `rect`
    pub fn paint(&self, painter: &egui::Painter, rect: egui::Rect) {
        let shared = Arc::clone(&self.shared);
        let filter = self.filter;
        let draw = move |info: egui::PaintCallbackInfo, painter: &egui_glow::Painter| {
            let gl = painter.gl();
            let mut shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
            if !shared.update(gl, filter) {
                return;
            }
            let viewport = info.viewport_in_pixels();
            let area = [
                viewport.left_px,
                viewport.from_bottom_px,
                viewport.width_px,
                viewport.height_px,
            ];
            shared.drawn_size = [area[2], area[3]];
            if let Some(renderer) = &mut shared.renderer {
                renderer.draw(gl, painter.intermediate_fbo(), area, info.pixels_per_point);
            }
        };
        painter.add(egui::PaintCallback {
            rect,
            callback: Arc::new(egui_glow::CallbackFn::new(draw)),
        });
    }

    /// The picture for a screenshot: the frame itself, or what the filter
    /// makes of it at the size it has in the window.
    pub fn capture(&self, gl: &glow::Context, pixels_per_point: f32) -> Result<Frame, String> {
        let frame = self.frame().ok_or("No frame to capture")?;
        let mut shared = self.shared();
        let size = shared.drawn_size;
        if self.filter == DisplayFilter::None || size[0] <= 0 || size[1] <= 0 {
            return Ok(frame.clone());
        }
        shared.update(gl, self.filter);
        match &mut shared.renderer {
            Some(renderer) => renderer.capture(gl, size, pixels_per_point),
            None => Ok(frame.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(color: u32) -> Frame {
        let mut frame = Frame::new(4, 2);
        frame.pixels.fill(color);
        frame
    }

    #[test]
    fn only_filters_with_afterglow_need_every_frame() {
        let mut screen = Screen::default();
        screen.show(frame(1), 1.0);
        screen.show(frame(2), 1.0);
        assert_eq!(screen.shared().pending.len(), 1);
        assert_eq!(screen.shared().pending[0].pixels[0], 2);

        screen.set_filter(DisplayFilter::PhosphorPersistence);
        for color in 3..20 {
            screen.show(frame(color), 1.0);
        }
        assert_eq!(screen.shared().pending.len(), MAX_PENDING);
        assert_eq!(screen.shared().pending[MAX_PENDING - 1].pixels[0], 19);
        assert_eq!(screen.frame().unwrap().pixels[0], 19);
    }

    #[test]
    fn a_cleared_screen_has_no_picture() {
        let mut screen = Screen::default();
        screen.show(frame(1), 1.0);
        screen.clear();
        assert!(screen.frame().is_none());
        assert!(screen.shared().pending.is_empty());
        screen.show(Frame::new(0, 0), 1.0);
        assert!(screen.frame().is_none());
    }

    #[test]
    fn pixels_have_the_shape_of_the_system() {
        let mut screen = Screen::default();
        screen.show(Frame::new(320, 200), 5.0 / 6.0);
        assert!((screen.aspect_ratio() - 4.0 / 3.0).abs() < 1e-6);
        screen.square_pixels = true;
        assert!((screen.aspect_ratio() - 1.6).abs() < 1e-6);
    }
}

//! Window backend abstraction
//!
//! An SDL2 window that egui draws in with OpenGL, and the keys and gamepads that
//! the emulated systems read from it.

mod desktop_help;
mod sdl2_egui_backend;
mod sdl2_keys;

pub use emu_frontend::keys::{key_to_string, string_to_key, Key};
pub use sdl2_egui_backend::Sdl2EguiBackend;
pub use sdl2_keys::key_of_scancode;

/// If an OpenGL renderer name belongs to a program that draws on the CPU
pub fn is_software_gpu(name: &str) -> bool {
    let name = name.to_lowercase();
    let programs = [
        "llvmpipe",
        "softpipe",
        "swiftshader",
        "swrast",
        "software rasterizer",
        "gdi generic",
        "basic render",
    ];
    programs.iter().any(|program| name.contains(program))
}

/// Window backend trait
pub trait WindowBackend {
    /// Check if a key is currently pressed
    fn is_key_down(&self, key: Key) -> bool;

    /// Check if a key was just pressed (with repeat control)
    fn is_key_pressed(&self, key: Key, allow_repeat: bool) -> bool;

    /// Get current window size
    fn get_size(&self) -> (usize, usize);

    /// Get the backend name (for debugging)
    fn name(&self) -> &str;

    /// Downcast to Any for accessing backend-specific methods
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;

    /// Downcast to Any (immutable) for accessing backend-specific methods
    fn as_any(&self) -> &dyn std::any::Any;

    /// Connected gamepads (SDL GameController instance id, name), in
    /// connection order
    fn gamepads(&self) -> Vec<(u32, String)> {
        Vec::new()
    }

    /// Whether gamepad `pad` has SDL GameController button `button` down
    fn gamepad_button_down(&self, _pad: u32, _button: u8) -> bool {
        false
    }

    /// Value of SDL GameController axis `axis` on gamepad `pad`
    /// (-32768..=32767, triggers 0..=32767)
    fn gamepad_axis_value(&self, _pad: u32, _axis: u8) -> i16 {
        0
    }

    /// Shake gamepad `pad` with its slow and fast motor. It stops soon unless this
    /// is called again.
    fn set_rumble(&mut self, _pad: u32, _strength: [u16; 2]) {}
}

//! Window backend abstraction
//!
//! This module provides an abstraction layer for window management and rendering,
//! via SDL2: a window with the whole user interface (OpenGL), and a plain one
//! for `--no-gui`.

use std::error::Error;

mod sdl2_backend;
mod sdl2_egui_backend;

pub use sdl2_backend::{key_of_scancode, Sdl2Backend};
pub use sdl2_egui_backend::Sdl2EguiBackend;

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

/// Common key codes used across backends
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    // Function keys
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,

    // Number keys
    Key0,
    Key1,
    Key2,
    Key3,
    Key4,
    Key5,
    Key6,
    Key7,
    Key8,
    Key9,

    // Letter keys
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,

    // Arrow keys
    Up,
    Down,
    Left,
    Right,

    // Special keys
    Escape,
    Enter,
    Space,
    Tab,
    Backspace,
    LeftShift,
    RightShift,
    LeftCtrl,
    RightCtrl,
    LeftAlt,
    RightAlt,

    // Punctuation and symbols
    Comma,
    Period,
    Slash,
    Semicolon,
    Apostrophe,
    LeftBracket,
    RightBracket,
    Backslash,
    Minus,
    Equals,
    Backtick,
}

/// Window backend trait
impl Key {
    /// Every key, for capturing a key press when rebinding
    pub const ALL: [Key; 74] = [
        Key::F1,
        Key::F2,
        Key::F3,
        Key::F4,
        Key::F5,
        Key::F6,
        Key::F7,
        Key::F8,
        Key::F9,
        Key::F10,
        Key::F11,
        Key::F12,
        Key::Key0,
        Key::Key1,
        Key::Key2,
        Key::Key3,
        Key::Key4,
        Key::Key5,
        Key::Key6,
        Key::Key7,
        Key::Key8,
        Key::Key9,
        Key::A,
        Key::B,
        Key::C,
        Key::D,
        Key::E,
        Key::F,
        Key::G,
        Key::H,
        Key::I,
        Key::J,
        Key::K,
        Key::L,
        Key::M,
        Key::N,
        Key::O,
        Key::P,
        Key::Q,
        Key::R,
        Key::S,
        Key::T,
        Key::U,
        Key::V,
        Key::W,
        Key::X,
        Key::Y,
        Key::Z,
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Escape,
        Key::Enter,
        Key::Space,
        Key::Tab,
        Key::Backspace,
        Key::LeftShift,
        Key::RightShift,
        Key::LeftCtrl,
        Key::RightCtrl,
        Key::LeftAlt,
        Key::RightAlt,
        Key::Comma,
        Key::Period,
        Key::Slash,
        Key::Semicolon,
        Key::Apostrophe,
        Key::LeftBracket,
        Key::RightBracket,
        Key::Backslash,
        Key::Minus,
        Key::Equals,
        Key::Backtick,
    ];
}

/// Config-file name of a key (inverse of [`string_to_key`])
pub fn key_to_string(key: Key) -> String {
    let s = format!("{:?}", key);
    match s.strip_prefix("Key") {
        Some(d) if d.len() == 1 => d.to_string(),
        _ => s,
    }
}

pub trait WindowBackend {
    /// Check if window is still open
    fn is_open(&self) -> bool;

    /// Check if a key is currently pressed
    fn is_key_down(&self, key: Key) -> bool;

    /// Check if a key was just pressed (with repeat control)
    fn is_key_pressed(&self, key: Key, allow_repeat: bool) -> bool;

    /// Update window with new frame buffer
    /// Buffer format: ARGB (0xAARRGGBB)
    fn update_with_buffer(
        &mut self,
        buffer: &[u32],
        width: usize,
        height: usize,
    ) -> Result<(), Box<dyn Error>>;

    /// Get current window size
    fn get_size(&self) -> (usize, usize);

    /// Process window events (for event-based backends like winit)
    fn poll_events(&mut self);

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
}

/// Convert a string key name to our unified Key enum
pub fn string_to_key(s: &str) -> Option<Key> {
    match s {
        "F1" => Some(Key::F1),
        "F2" => Some(Key::F2),
        "F3" => Some(Key::F3),
        "F4" => Some(Key::F4),
        "F5" => Some(Key::F5),
        "F6" => Some(Key::F6),
        "F7" => Some(Key::F7),
        "F8" => Some(Key::F8),
        "F9" => Some(Key::F9),
        "F10" => Some(Key::F10),
        "F11" => Some(Key::F11),
        "F12" => Some(Key::F12),
        "0" => Some(Key::Key0),
        "1" => Some(Key::Key1),
        "2" => Some(Key::Key2),
        "3" => Some(Key::Key3),
        "4" => Some(Key::Key4),
        "5" => Some(Key::Key5),
        "6" => Some(Key::Key6),
        "7" => Some(Key::Key7),
        "8" => Some(Key::Key8),
        "9" => Some(Key::Key9),
        "A" => Some(Key::A),
        "B" => Some(Key::B),
        "C" => Some(Key::C),
        "D" => Some(Key::D),
        "E" => Some(Key::E),
        "F" => Some(Key::F),
        "G" => Some(Key::G),
        "H" => Some(Key::H),
        "I" => Some(Key::I),
        "J" => Some(Key::J),
        "K" => Some(Key::K),
        "L" => Some(Key::L),
        "M" => Some(Key::M),
        "N" => Some(Key::N),
        "O" => Some(Key::O),
        "P" => Some(Key::P),
        "Q" => Some(Key::Q),
        "R" => Some(Key::R),
        "S" => Some(Key::S),
        "T" => Some(Key::T),
        "U" => Some(Key::U),
        "V" => Some(Key::V),
        "W" => Some(Key::W),
        "X" => Some(Key::X),
        "Y" => Some(Key::Y),
        "Z" => Some(Key::Z),
        "Up" => Some(Key::Up),
        "Down" => Some(Key::Down),
        "Left" => Some(Key::Left),
        "Right" => Some(Key::Right),
        "Escape" => Some(Key::Escape),
        "Enter" => Some(Key::Enter),
        "Space" => Some(Key::Space),
        "Tab" => Some(Key::Tab),
        "Backspace" => Some(Key::Backspace),
        "LeftShift" => Some(Key::LeftShift),
        "RightShift" => Some(Key::RightShift),
        "LeftCtrl" => Some(Key::LeftCtrl),
        "RightCtrl" => Some(Key::RightCtrl),
        "LeftAlt" => Some(Key::LeftAlt),
        "RightAlt" => Some(Key::RightAlt),
        "Comma" => Some(Key::Comma),
        "Period" => Some(Key::Period),
        "Slash" => Some(Key::Slash),
        "Semicolon" => Some(Key::Semicolon),
        "Apostrophe" => Some(Key::Apostrophe),
        "LeftBracket" => Some(Key::LeftBracket),
        "RightBracket" => Some(Key::RightBracket),
        "Backslash" => Some(Key::Backslash),
        "Minus" => Some(Key::Minus),
        "Equals" => Some(Key::Equals),
        "Backtick" => Some(Key::Backtick),
        _ => None,
    }
}

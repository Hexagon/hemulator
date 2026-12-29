//! What a running game can reach: the picture, the sound, the buttons and
//! a few things the console does for it.

use crate::audio::Audio;
use crate::video::Video;

/// The buttons, by bit
pub const BUTTONS: [&str; 12] = [
    "up", "down", "left", "right", "a", "b", "x", "y", "l", "r", "start", "select",
];

pub fn button_bit(name: &str) -> Option<u16> {
    BUTTONS.iter().position(|&b| b == name).map(|i| 1 << i)
}

/// Something a game asks of the console, done after the frame
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Request {
    /// Start built-in game number n
    Play(usize),
    /// Go back to the menu of built-in games
    Menu,
}

pub struct Machine {
    pub video: Video,
    pub audio: Audio,
    /// Buttons held in this frame and in the one before
    pub buttons: u16,
    pub previous: u16,
    pub frame: u64,
    pub rng: u64,
    pub request: Option<Request>,
    /// The names of the built-in games
    pub games: Vec<String>,
}

impl Machine {
    pub fn new(seed: u64) -> Self {
        Self {
            video: Video::new(),
            audio: Audio::new(),
            buttons: 0,
            previous: 0,
            frame: 0,
            rng: seed | 1,
            request: None,
            games: Vec::new(),
        }
    }

    /// A random number from 0 up to (not including) 1
    pub fn random(&mut self) -> f64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        (x >> 11) as f64 / (1u64 << 53) as f64
    }
}

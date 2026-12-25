//! Keyboard matrix of a home computer, typed on with the keyboard of the host

/// A key of the host, by its USB HID usage (which is also the SDL scancode), and
/// the row and column it closes
pub type Key = (u32, (u8, u8));

/// Pressed keys of a keyboard with up to 16 columns
#[derive(Debug, Clone)]
pub struct KeyMatrix {
    keys: &'static [Key],
    /// USB HID usages of the pressed keys. Two host keys can share a matrix
    /// position, so the matrix is derived from this.
    pressed: Vec<u32>,
}

impl KeyMatrix {
    pub fn new(keys: &'static [Key]) -> Self {
        Self {
            keys,
            pressed: Vec::new(),
        }
    }

    /// Press or release a key, given by its USB HID usage
    pub fn key_event(&mut self, usage: u32, pressed: bool) {
        self.pressed.retain(|&u| u != usage);
        if pressed {
            self.pressed.push(usage);
        }
    }

    pub fn release_all(&mut self) {
        self.pressed.clear();
    }

    /// A key of the host is down, whether it is in the matrix or not
    pub fn is_pressed(&self, usage: u32) -> bool {
        self.pressed.contains(&usage)
    }

    /// Columns of a row with a pressed key, as set bits
    pub fn row(&self, row: u8) -> u16 {
        if self.pressed.is_empty() {
            return 0;
        }
        self.keys
            .iter()
            .filter(|(usage, (r, _))| *r == row && self.is_pressed(*usage))
            .fold(0, |columns, (_, (_, column))| columns | 1 << column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: [Key; 4] = [(4, (0, 2)), (5, (0, 15)), (225, (6, 1)), (229, (6, 1))];

    #[test]
    fn keys_are_in_their_row() {
        let mut keys = KeyMatrix::new(&KEYS);
        keys.key_event(4, true);
        keys.key_event(5, true);
        assert_eq!(keys.row(0), 0x8004);
        assert_eq!(keys.row(6), 0);
        keys.key_event(4, false);
        assert_eq!(keys.row(0), 0x8000);
        keys.release_all();
        assert_eq!(keys.row(0), 0);
    }

    #[test]
    fn two_host_keys_on_one_position() {
        let mut keys = KeyMatrix::new(&KEYS);
        keys.key_event(225, true);
        keys.key_event(229, true);
        keys.key_event(225, false);
        assert_eq!(keys.row(6), 2);
    }
}

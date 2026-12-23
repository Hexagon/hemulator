//! Keyboard matrix and joysticks, as seen by CIA 1
//!
//! The keyboard is a matrix of 8 by 8 contacts between the two ports of
//! CIA 1. Joystick 2 is connected to port A as well, and joystick 1 to
//! port B, which is why it "types". RESTORE is wired to the NMI line.

/// Contacts and switches; nothing here is part of save states.
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    /// Pressed keys: a bit for every port B line, by port A line
    keys: [u8; 8],
    /// Joystick switches in ports 1 and 2: up, down, left, right, fire
    pub joysticks: [u8; 2],
    pub restore: bool,
}

impl Inputs {
    /// Press or release the key between port A line `column` and port B line
    /// `row`.
    pub fn set_key(&mut self, column: u8, row: u8, pressed: bool) {
        let keys = &mut self.keys[column as usize & 7];
        if pressed {
            *keys |= 1 << (row & 7);
        } else {
            *keys &= !(1 << (row & 7));
        }
    }

    pub fn release_all_keys(&mut self) {
        self.keys = [0; 8];
        self.restore = false;
    }

    /// Levels on the lines of ports A and B, given what CIA 1 drives. A
    /// pressed key connects two lines, and a low level wins.
    pub fn levels(&self, port_a: u8, port_b: u8) -> (u8, u8) {
        let mut a = port_a & !(self.joysticks[1] & 0x1F);
        let mut b = port_b & !(self.joysticks[0] & 0x1F);
        if self.keys == [0; 8] {
            return (a, b);
        }
        // Several keys can connect lines through each other ("ghosting")
        loop {
            let before = (a, b);
            for (column, &rows) in self.keys.iter().enumerate() {
                if rows == 0 {
                    continue;
                }
                if a >> column & 1 == 0 {
                    b &= !rows;
                } else if !b & rows != 0 {
                    a &= !(1 << column);
                    b &= !rows;
                }
            }
            if (a, b) == before {
                return before;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanning_and_ghosting() {
        let mut inputs = Inputs::default();
        inputs.set_key(1, 2, true);
        assert_eq!(inputs.levels(0xFD, 0xFF), (0xFD, 0xFB));
        assert_eq!(inputs.levels(0xFE, 0xFF), (0xFE, 0xFF));
        // The other way round
        assert_eq!(inputs.levels(0xFF, 0xFB), (0xFD, 0xFB));
        // Three corners of a rectangle close the fourth
        inputs.set_key(1, 5, true);
        inputs.set_key(6, 2, true);
        assert_eq!(inputs.levels(0xBF, 0xFF).1, 0xDB);
        inputs.release_all_keys();
        inputs.joysticks = [0x10, 0x01];
        assert_eq!(inputs.levels(0xFF, 0xFF), (0xFE, 0xEF));
    }
}

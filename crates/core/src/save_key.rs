//! SaveKey, and the memory of the AtariVox: 32 KB of EEPROM (24LC256) that is
//! plugged into the right joystick port of an Atari 2600 or 7800, for high scores
//!
//! The clock is on the line for right and the data on the one for left. The console
//! drives them like the rows of a keypad, which no game for joysticks does. So the
//! chip can stay connected beside the joystick, and a game that looks for it finds
//! it.
//!
//! # References
//!
//! - AtariAge, "SaveKey" and the driver `i2c.inc` by Alex Herbert
//! - Stella, `SaveKey.cxx`, for the lines

use crate::eeprom_24c::{Eeprom24c, Kind};
use crate::media::SaveFile;
use serde::{Deserialize, Serialize, Serializer};

/// The lines in the four bits of the port
const DATA: u8 = 0x04;
const CLOCK: u8 = 0x08;

/// A SaveKey. Save states have the transfer that goes on, but not the contents, so
/// that an old state does not take away the scores.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveKey {
    #[serde(serialize_with = "without_data")]
    chip: Eeprom24c,
    #[serde(skip)]
    file: SaveFile,
}

fn without_data<S: Serializer>(chip: &Eeprom24c, serializer: S) -> Result<S::Ok, S::Error> {
    chip.without_data().serialize(serializer)
}

impl Default for SaveKey {
    fn default() -> Self {
        Self {
            chip: Eeprom24c::new(Kind::C256),
            file: SaveFile::default(),
        }
    }
}

impl SaveKey {
    /// End the transfer that goes on, as when the power is turned off
    pub fn power_cycle(&mut self) {
        self.chip.power_cycle();
    }

    /// The console has written to the port. `driven` has the levels it gives the
    /// lines, with 1 where it only listens.
    pub fn drive(&mut self, driven: u8) {
        self.chip.set_lines(driven & CLOCK != 0, driven & DATA != 0);
    }

    /// Levels of the four lines, with a joystick at the same port. The joystick does
    /// not disturb a transfer.
    pub fn lines(&self, joystick: u8) -> u8 {
        if !self.chip.is_selected() {
            return joystick;
        }
        let data = if self.chip.output() { DATA } else { 0 };
        joystick & !(DATA | CLOCK) | data | CLOCK
    }

    /// Go on with the contents and the file of `old`, after this one was read from
    /// a save state.
    pub fn take_contents(&mut self, old: &mut SaveKey) {
        self.chip.take_data(&mut old.chip);
        self.file = std::mem::take(&mut old.file);
    }

    pub fn attach_file(&mut self, data: &[u8]) {
        self.file.attach(self.chip.data_mut(), data);
    }

    pub fn detach_file(&mut self) {
        self.file.detach();
    }

    pub fn has_file(&self) -> bool {
        self.file.is_attached()
    }

    /// The contents, if the save file does not have them
    pub fn unsaved(&self) -> Option<&[u8]> {
        let data = self.chip.data();
        self.file.is_outdated(data).then_some(data)
    }

    pub fn mark_saved(&mut self) {
        self.file.mark_saved(self.chip.data());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Send bytes the way a game does: a line that is let go is high
    fn send(key: &mut SaveKey, bytes: &[u8]) -> bool {
        let mut confirmed = true;
        for lines in [DATA, DATA | CLOCK, CLOCK, 0] {
            key.drive(lines);
        }
        for byte in bytes {
            for bit in (0..8).rev() {
                let data = if byte >> bit & 1 != 0 { DATA } else { 0 };
                for clock in [0, CLOCK, 0] {
                    key.drive(data | clock);
                }
            }
            key.drive(DATA);
            key.drive(DATA | CLOCK);
            confirmed &= key.lines(0x0F) & DATA == 0;
            key.drive(DATA);
        }
        confirmed
    }

    fn stop(key: &mut SaveKey) {
        for lines in [0, CLOCK, CLOCK | DATA] {
            key.drive(lines);
        }
    }

    #[test]
    fn a_state_has_the_transfer_but_not_the_contents() {
        let mut key = SaveKey::default();
        key.attach_file(&[]);
        assert!(send(&mut key, &[0xA0, 0, 3, 0x5A]));
        let state = serde_json::to_string(&key).unwrap();
        assert!(state.len() < 1000, "{state}");
        assert!(send(&mut key, &[0xA0, 0, 0, 0x11]));
        stop(&mut key);

        let mut loaded: SaveKey = serde_json::from_str(&state).unwrap();
        loaded.take_contents(&mut key);
        stop(&mut loaded);
        assert_eq!(loaded.unsaved().unwrap()[..4], [0x11, 0xFF, 0xFF, 0x5A]);
        loaded.mark_saved();
        assert!(loaded.unsaved().is_none() && loaded.has_file());
    }

    #[test]
    fn the_joystick_works_outside_of_transfers() {
        let mut key = SaveKey::default();
        assert_eq!(key.lines(0x03), 0x03);
        assert!(send(&mut key, &[0xA0]));
        assert_eq!(key.lines(0x02), 0x0E, "the lines for the chip are free");
        key.power_cycle();
        assert_eq!(key.lines(0x02), 0x02);
    }
}

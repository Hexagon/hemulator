//! Buzzer output: the divider gate of the SM510 and SM5A, and the melody
//! generator of the SM511 and SM512.

use super::{BuzzerSource, Sm5xx};

/// Clocks per quarter period for each note, one row per quarter. The rows
/// differ so that the average period hits the note as closely as possible.
/// Note 0 is a rest and 1 ends the melody.
const TONE_CYCLES: [[u8; 16]; 4] = [
    [0, 0, 7, 8, 8, 9, 9, 10, 11, 11, 12, 13, 14, 14, 0, 0],
    [0, 0, 8, 8, 9, 9, 10, 11, 11, 12, 13, 13, 14, 15, 0, 0],
    [0, 0, 8, 8, 9, 9, 10, 10, 11, 12, 12, 13, 14, 15, 0, 0],
    [0, 0, 8, 9, 9, 10, 10, 11, 11, 12, 13, 14, 14, 15, 0, 0],
];

impl Sm5xx {
    /// Update the R pins. Runs on every crystal clock.
    pub(super) fn clock_sound(&mut self) {
        if self.model.has_melody_rom() {
            self.clock_melody();
            return;
        }
        let gate = match self.buzzer {
            BuzzerSource::Direct => None,
            BuzzerSource::Divider(bit) => Some((self.div >> bit) as u8 & 1),
        };
        self.r_out = if self.model.is_sm500_type() {
            // R1 can be gated, R2-R4 are plain outputs. All are inverted.
            (gate.unwrap_or(1) | 0xE) & !self.r & 0xF
        } else {
            match gate {
                None => self.r & 3,
                // R2 has the inverse phase of R1
                Some(level) => (level | (level ^ 1) << 1) & self.r,
            }
        };
    }

    fn clock_melody(&mut self) {
        if self.melody_rom.is_empty() {
            return;
        }
        // Bits 0-3 note, bit 4 octave, bit 5 length
        let command = self
            .melody_rom
            .get(usize::from(self.melody_address))
            .copied()
            .unwrap_or(0);
        let note = usize::from(command & 0xF);
        let mut level = 0;

        match note {
            1 => self.melody_rd |= 2,
            2..=13 => {
                level = self.melody_duty_index & self.melody_rd & 1;
                self.melody_duty_count += 1;
                let octave_shift = !command >> 4 & 1;
                let quarter = TONE_CYCLES[usize::from(self.melody_duty_index)][note];
                if self.melody_duty_count >= quarter << octave_shift {
                    self.melody_duty_count = 0;
                    self.melody_duty_index = (self.melody_duty_index + 1) & 3;
                }
            }
            _ => {}
        }

        if self.div & 0x7F == 0 {
            let length = if command & 0x20 != 0 { 0x1F } else { 0x0F };
            self.melody_step_count = (self.melody_step_count + 1) & length;
            if self.melody_step_count == 0 {
                self.melody_address = self.melody_address.wrapping_add(1);
            }
        }
        self.r_out = level;
    }
}

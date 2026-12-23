//! Divider and timer
//!
//! Everything is derived from one 16-bit counter of CPU clocks. The timer counts
//! when the chosen bit of it falls, however that happens.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
enum Reload {
    #[default]
    None,
    /// TIMA has overflowed and is zero for a machine cycle.
    Pending,
    /// TIMA is loaded from TMA in this machine cycle.
    Active,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Timer {
    /// Clocks. DIV is the upper byte.
    pub counter: u16,
    tima: u8,
    tma: u8,
    tac: u8,
    reload: Reload,
}

impl Timer {
    /// Run for a machine cycle. True if the timer requests an interrupt.
    #[inline]
    pub fn tick(&mut self) -> bool {
        let is_reloaded = self.reload == Reload::Pending;
        self.reload = if is_reloaded {
            self.tima = self.tma;
            Reload::Active
        } else {
            Reload::None
        };
        self.set_counter(self.counter.wrapping_add(4));
        is_reloaded
    }

    /// Level of the input that counts when it falls
    fn input(&self) -> bool {
        let bit = [9, 3, 5, 7][self.tac as usize & 3];
        self.tac & 4 != 0 && self.counter >> bit & 1 != 0
    }

    fn count_if_fallen(&mut self, before: bool) {
        if before && !self.input() {
            self.tima = self.tima.wrapping_add(1);
            if self.tima == 0 {
                self.reload = Reload::Pending;
            }
        }
    }

    fn set_counter(&mut self, val: u16) {
        let before = self.input();
        self.counter = val;
        self.count_if_fallen(before);
    }

    pub fn read(&self, address: u16) -> u8 {
        match address & 3 {
            0 => (self.counter >> 8) as u8,
            1 => self.tima,
            2 => self.tma,
            _ => 0xF8 | self.tac,
        }
    }

    pub fn write(&mut self, address: u16, val: u8) {
        match address & 3 {
            0 => self.set_counter(0),
            1 => {
                // Prevents the reload, but does nothing while that happens.
                if self.reload != Reload::Active {
                    self.tima = val;
                    self.reload = Reload::None;
                }
            }
            2 => {
                self.tma = val;
                if self.reload == Reload::Active {
                    self.tima = val;
                }
            }
            _ => {
                let before = self.input();
                self.tac = val & 7;
                self.count_if_fallen(before);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_reloads_a_machine_cycle_later() {
        let mut timer = Timer::default();
        timer.write(6, 0x80);
        timer.write(5, 0xFF);
        timer.write(7, 5);
        for _ in 0..3 {
            assert!(!timer.tick());
        }
        assert!(!timer.tick());
        assert_eq!(timer.read(5), 0);
        assert!(timer.tick());
        assert_eq!(timer.read(5), 0x80);
    }

    #[test]
    fn reset_of_the_divider_can_count() {
        let mut timer = Timer::default();
        timer.write(7, 5);
        timer.tick();
        timer.tick();
        timer.write(4, 0);
        assert_eq!((timer.read(4), timer.read(5)), (0, 1));
    }
}

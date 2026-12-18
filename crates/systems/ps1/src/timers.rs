//! Root counters (timers 0-2).

use std::cell::Cell;

#[derive(Debug, Clone, Default)]
pub(crate) struct Timer {
    pub(crate) counter: u16,
    pub(crate) target: u16,
    pub(crate) mode: u16,
    /// IRQ flags: bit 0 = target reached, bit 1 = overflow reached
    /// Set by hardware, cleared by reading mode register.
    /// Uses Cell for interior mutability (read_mode clears flags via &self).
    pub(crate) irq_flags: Cell<u8>,
    /// Whether this timer's IRQ has already fired (one-shot mode)
    pub(crate) irq_fired: bool,
}

impl Timer {
    pub(crate) fn step(&mut self, ticks: u32) -> bool {
        let mut irq = false;
        for _ in 0..ticks {
            let prev = self.counter;
            self.counter = self.counter.wrapping_add(1);

            // Target reached
            if self.counter == self.target {
                self.irq_flags.set(self.irq_flags.get() | 1); // bit 10 in mode readback
                if self.mode & (1 << 3) != 0 {
                    irq = true;
                }
                if self.mode & (1 << 4) != 0 {
                    // Reset on target
                    self.counter = 0;
                }
            }

            // Overflow: counter wraps from 0xFFFF to 0x0000
            if prev == 0xFFFF && self.counter == 0 {
                self.irq_flags.set(self.irq_flags.get() | 2); // bit 11 in mode readback
                if self.mode & (1 << 5) != 0 {
                    irq = true;
                }
            }
        }

        // Handle one-shot vs repeat (bit 7 = repeat)
        if irq {
            let repeat = self.mode & (1 << 7) != 0;
            if !repeat && self.irq_fired {
                irq = false; // One-shot: only fire once
            } else {
                self.irq_fired = true;
            }
        }

        irq
    }

    /// Read mode register: returns mode with IRQ flags in bits 10-11,
    /// then clears those flags (hardware behavior per PSX-SPX docs).
    pub(crate) fn read_mode(&self) -> u16 {
        let flags = self.irq_flags.get();
        let val = self.mode
            | (if flags & 1 != 0 { 1 << 10 } else { 0 })
            | (if flags & 2 != 0 { 1 << 11 } else { 0 });
        self.irq_flags.set(0); // Cleared on read
        val
    }

    /// Write mode register: resets counter to 0 and clears IRQ flags.
    pub(crate) fn write_mode(&mut self, val: u16) {
        self.mode = val;
        self.counter = 0; // Writing mode resets counter
        self.irq_flags.set(0);
        self.irq_fired = false;
    }
}

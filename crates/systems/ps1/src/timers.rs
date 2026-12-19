//! Root counters (timers 0-2).
//!
//! Each counter is a 16-bit up-counter with a target value, a clock source
//! and a synchronisation mode tied to the video blanking signals:
//!
//! | Timer | Clock sources           | Sync signal |
//! |-------|-------------------------|-------------|
//! | 0     | system clock, dot clock | HBlank      |
//! | 1     | system clock, HBlank    | VBlank      |
//! | 2     | system clock, sysclk/8  | none (sync modes 0/3 stop the counter) |
//!
//! Mode register (`1F801104h + n*10h`):
//! - bit 0: sync enable, bits 1-2: sync mode
//! - bit 3: reset counter after reaching the target (else after 0xFFFF)
//! - bit 4: IRQ at target, bit 5: IRQ at 0xFFFF
//! - bit 6: repeat IRQ (else one-shot), bit 7: toggle bit 10 (else pulse)
//! - bits 8-9: clock source
//! - bit 10: interrupt request (0 = requested), read-only
//! - bit 11: reached target, bit 12: reached 0xFFFF (both cleared on read)
//!
//! Reference: <https://psx-spx.consoledev.net/timers/>

use std::cell::Cell;

/// One root counter.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Timer {
    index: usize,
    counter: u16,
    target: u16,
    /// Mode bits 0-9 as written.
    mode: u16,
    /// Bit 10: interrupt request line (true = no request).
    irq_line: bool,
    /// Bits 11-12, cleared when the mode register is read.
    reached: Cell<u16>,
    /// One-shot mode: the IRQ already fired since the last mode write.
    fired: bool,
    /// Counting is suspended by the sync mode.
    paused: bool,
    /// Sync mode 3 waits for the first blank before counting.
    waiting_for_blank: bool,
    /// Remainder for the system clock / 8 source.
    div8: u32,
}

impl Timer {
    fn new(index: usize) -> Self {
        Self {
            index,
            counter: 0,
            target: 0,
            mode: 0,
            irq_line: true,
            reached: Cell::new(0),
            fired: false,
            paused: false,
            waiting_for_blank: false,
            div8: 0,
        }
    }

    fn sync_enabled(&self) -> bool {
        self.mode & 1 != 0
    }

    fn sync_mode(&self) -> u16 {
        (self.mode >> 1) & 3
    }

    /// Current counter value.
    pub fn counter(&self) -> u16 {
        self.counter
    }

    /// Target value.
    pub fn target(&self) -> u16 {
        self.target
    }

    pub fn write_counter(&mut self, val: u16) {
        self.counter = val;
    }

    pub fn write_target(&mut self, val: u16) {
        self.target = val;
    }

    /// Read the mode register; clears the "reached" flags.
    pub fn read_mode(&self) -> u16 {
        let val = self.mode | ((self.irq_line as u16) << 10) | self.reached.get();
        self.reached.set(0);
        val
    }

    /// Write the mode register: resets the counter and the IRQ line.
    pub fn write_mode(&mut self, val: u16) {
        self.mode = val & 0x3FF;
        self.counter = 0;
        self.irq_line = true;
        self.fired = false;
        self.div8 = 0;
        self.paused = false;
        self.waiting_for_blank = false;
        if self.sync_enabled() {
            match (self.index, self.sync_mode()) {
                // Timer 2: sync modes 0 and 3 stop the counter
                (2, 0) | (2, 3) => self.paused = true,
                // Timer 0/1 mode 3: pause until the first blank
                (0, 3) | (1, 3) => {
                    self.paused = true;
                    self.waiting_for_blank = true;
                }
                // Mode 2 counts only inside blanking; assume outside until a blank starts
                (0, 2) | (1, 2) => self.paused = true,
                _ => {}
            }
        }
    }

    /// Clock source selects the system clock for this timer.
    fn uses_system_clock(&self) -> bool {
        let src = (self.mode >> 8) & 3;
        match self.index {
            0 | 1 => src & 1 == 0,
            _ => src < 2,
        }
    }

    /// Advance by `ticks` counter clocks. Returns true if an IRQ is raised.
    fn count(&mut self, ticks: u32) -> bool {
        if self.paused || ticks == 0 {
            return false;
        }
        let mut irq = false;
        let mut remaining = ticks;
        let reset_at_target = self.mode & (1 << 3) != 0;
        let t = self.target as u32;
        while remaining > 0 {
            let c = self.counter as u32;
            if (c == t && reset_at_target) || c == 0xFFFF {
                // The tick after reaching the target (with reset) or 0xFFFF wraps to 0.
                self.counter = 0;
                remaining -= 1;
                if t == 0 {
                    // Target 0 is reached on every tick from here on.
                    irq |= self.on_target();
                    if reset_at_target {
                        remaining = 0;
                    }
                }
                continue;
            }
            let to_target = if t > c { t - c } else { u32::MAX };
            let to_ffff = 0xFFFF - c;
            let step = remaining.min(to_target).min(to_ffff);
            self.counter = (c + step) as u16;
            remaining -= step;
            if step == to_target {
                irq |= self.on_target();
            }
            if step == to_ffff {
                self.reached.set(self.reached.get() | 1 << 12);
                if self.mode & (1 << 5) != 0 {
                    irq |= self.trigger_irq();
                }
            }
        }
        irq
    }

    fn on_target(&mut self) -> bool {
        self.reached.set(self.reached.get() | 1 << 11);
        self.mode & (1 << 4) != 0 && self.trigger_irq()
    }

    /// Update the IRQ line after a target/overflow event.
    fn trigger_irq(&mut self) -> bool {
        let repeat = self.mode & (1 << 6) != 0;
        if !repeat && self.fired {
            return false;
        }
        self.fired = true;
        if self.mode & (1 << 7) != 0 {
            // Toggle mode: the IRQ fires when the line goes low.
            self.irq_line = !self.irq_line;
            !self.irq_line
        } else {
            // Pulse mode: the line drops briefly and returns high.
            self.irq_line = true;
            true
        }
    }

    /// The blanking signal this timer syncs to started (true) or ended (false).
    fn blank(&mut self, start: bool) {
        if !self.sync_enabled() || self.index == 2 {
            return;
        }
        match self.sync_mode() {
            // Pause during blank
            0 => self.paused = start,
            // Reset counter at blank start
            1 => {
                if start {
                    self.counter = 0;
                }
            }
            // Reset at blank start, count only inside blank
            2 => {
                if start {
                    self.counter = 0;
                }
                self.paused = !start;
            }
            // Wait for the first blank, then free run
            _ => {
                if start && self.waiting_for_blank {
                    self.waiting_for_blank = false;
                    self.paused = false;
                }
            }
        }
    }
}

/// Inputs from the video timing generator for one time slice.
#[derive(Debug, Default, Clone, Copy)]
pub struct VideoTicks {
    /// Dot clocks elapsed.
    pub dots: u32,
    /// HBlank periods started.
    pub hblanks: u32,
}

/// The three root counters.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RootCounters {
    pub timers: [Timer; 3],
}

impl Default for RootCounters {
    fn default() -> Self {
        Self::new()
    }
}

impl RootCounters {
    pub fn new() -> Self {
        Self {
            timers: [Timer::new(0), Timer::new(1), Timer::new(2)],
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Register read (`addr` is the offset within 1F801100h..1F80112Fh).
    pub fn read(&self, offset: u32) -> u16 {
        let n = ((offset >> 4) & 3) as usize;
        if n > 2 {
            return 0;
        }
        let t = &self.timers[n];
        match offset & 0xF {
            0x0 => t.counter(),
            0x4 => t.read_mode(),
            0x8 => t.target(),
            _ => 0,
        }
    }

    /// Register write.
    pub fn write(&mut self, offset: u32, val: u16) {
        let n = ((offset >> 4) & 3) as usize;
        if n > 2 {
            return;
        }
        let t = &mut self.timers[n];
        match offset & 0xF {
            0x0 => t.write_counter(val),
            0x4 => t.write_mode(val),
            0x8 => t.write_target(val),
            _ => {}
        }
    }

    /// Advance all counters by `cycles` system clocks with the given video
    /// events. Returns a bitmask of timers that raised an IRQ (bit n = timer n).
    pub fn advance(&mut self, cycles: u32, video: VideoTicks) -> u8 {
        let mut irqs = 0u8;
        // Timer 0: system clock or dot clock
        let t0 = &mut self.timers[0];
        let ticks = if t0.uses_system_clock() {
            cycles
        } else {
            video.dots
        };
        if t0.count(ticks) {
            irqs |= 1;
        }
        // Timer 1: system clock or HBlank
        let t1 = &mut self.timers[1];
        let ticks = if t1.uses_system_clock() {
            cycles
        } else {
            video.hblanks
        };
        if t1.count(ticks) {
            irqs |= 2;
        }
        // Timer 2: system clock or system clock / 8
        let t2 = &mut self.timers[2];
        let ticks = if t2.uses_system_clock() {
            cycles
        } else {
            t2.div8 += cycles;
            let n = t2.div8 / 8;
            t2.div8 %= 8;
            n
        };
        if t2.count(ticks) {
            irqs |= 4;
        }
        irqs
    }

    /// HBlank started/ended (timer 0 sync).
    pub fn hblank(&mut self, start: bool) {
        self.timers[0].blank(start);
    }

    /// VBlank started/ended (timer 1 sync).
    pub fn vblank(&mut self, start: bool) {
        self.timers[1].blank(start);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sys(rc: &mut RootCounters, cycles: u32) -> u8 {
        rc.advance(cycles, VideoTicks::default())
    }

    #[test]
    fn free_running_counts_system_clock() {
        let mut rc = RootCounters::new();
        rc.write(0x24, 0); // timer 2 mode
        sys(&mut rc, 1000);
        assert_eq!(rc.read(0x20), 1000);
    }

    #[test]
    fn target_reset_and_irq_flags() {
        let mut rc = RootCounters::new();
        rc.write(0x08, 100);
        rc.write(0x04, (1 << 3) | (1 << 4) | (1 << 6)); // reset at target, IRQ at target, repeat
        assert_eq!(sys(&mut rc, 99), 0);
        assert_eq!(
            sys(&mut rc, 1),
            1,
            "IRQ when the counter reaches the target"
        );
        assert_eq!(rc.read(0x00), 100);
        assert_eq!(sys(&mut rc, 1), 0);
        assert_eq!(rc.read(0x00), 0, "reset on the next tick");
        assert_eq!(sys(&mut rc, 100), 1, "repeat mode fires again");
        let mode = rc.read(0x04);
        assert_ne!(mode & (1 << 11), 0, "reached-target flag");
        assert_eq!(rc.read(0x04) & (1 << 11), 0, "flag cleared on read");
    }

    #[test]
    fn one_shot_fires_once() {
        let mut rc = RootCounters::new();
        rc.write(0x08, 10);
        rc.write(0x04, (1 << 3) | (1 << 4)); // one-shot
        assert_eq!(sys(&mut rc, 10), 1);
        assert_eq!(sys(&mut rc, 11), 0);
    }

    #[test]
    fn overflow_wraps_and_sets_flag() {
        let mut rc = RootCounters::new();
        rc.write(0x04, 1 << 5); // IRQ at 0xFFFF
        rc.write(0x00, 0xFFF0);
        assert_eq!(sys(&mut rc, 0x0F), 1);
        assert_eq!(rc.read(0x00), 0xFFFF);
        sys(&mut rc, 1);
        assert_eq!(rc.read(0x00), 0);
        assert_ne!(rc.read(0x04) & (1 << 12), 0);
    }

    #[test]
    fn mode_write_sets_irq_line_high_and_resets_counter() {
        let mut rc = RootCounters::new();
        sys(&mut rc, 50);
        rc.write(0x14, 0);
        assert_eq!(rc.read(0x10), 0);
        assert_ne!(rc.read(0x14) & (1 << 10), 0);
    }

    #[test]
    fn toggle_mode_flips_irq_line() {
        let mut rc = RootCounters::new();
        rc.write(0x28, 4);
        rc.write(0x24, (1 << 3) | (1 << 4) | (1 << 6) | (1 << 7));
        assert_eq!(sys(&mut rc, 4), 4, "line goes low: IRQ");
        assert_eq!(rc.read(0x24) & (1 << 10), 0);
        assert_eq!(sys(&mut rc, 5), 0, "line goes high: no IRQ");
    }

    #[test]
    fn timer1_counts_hblanks() {
        let mut rc = RootCounters::new();
        rc.write(0x14, 1 << 8);
        rc.advance(
            5000,
            VideoTicks {
                dots: 0,
                hblanks: 3,
            },
        );
        assert_eq!(rc.read(0x10), 3);
    }

    #[test]
    fn timer0_dot_clock_and_hblank_reset() {
        let mut rc = RootCounters::new();
        rc.write(0x04, (1 << 8) | 1 | (1 << 1)); // dot clock, sync mode 1
        rc.advance(
            100,
            VideoTicks {
                dots: 40,
                hblanks: 0,
            },
        );
        assert_eq!(rc.read(0x00), 40);
        rc.hblank(true);
        assert_eq!(rc.read(0x00), 0);
    }

    #[test]
    fn timer2_div8_and_stop_mode() {
        let mut rc = RootCounters::new();
        rc.write(0x24, 2 << 8);
        sys(&mut rc, 80);
        assert_eq!(rc.read(0x20), 10);
        rc.write(0x24, 1); // sync enabled, mode 0: stopped
        sys(&mut rc, 80);
        assert_eq!(rc.read(0x20), 0);
    }

    #[test]
    fn timer1_sync_mode3_waits_for_vblank() {
        let mut rc = RootCounters::new();
        rc.write(0x14, 1 | (3 << 1));
        sys(&mut rc, 100);
        assert_eq!(rc.read(0x10), 0);
        rc.vblank(true);
        sys(&mut rc, 100);
        assert_eq!(rc.read(0x10), 100);
    }
}

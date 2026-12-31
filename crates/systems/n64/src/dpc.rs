//! DP command interface (DPC registers at 0x0410_0000): the front end that
//! feeds RDP commands from RDRAM or, over the XBUS, from RSP DMEM.
//!
//! Register semantics follow ares (ISC licence) `n64/rdp/io.cpp` and
//! n64brew "Reality Display Processor/Interface".

use serde::{Deserialize, Serialize};

/// DPC command interface state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommandInterface {
    pub start: u32,
    pub end: u32,
    pub current: u32,
    /// Counts RCP cycles (24 bits).
    clock: u32,
    /// Sub-cycle remainder of `clock` in timing units (3 per RCP cycle).
    clock_frac: u32,
    pub buffer_busy: bool,
    pub pipe_busy: bool,
    pub tmem_busy: bool,
    /// Commands come from RSP DMEM (XBUS) instead of RDRAM.
    pub xbus: bool,
    pub freeze: bool,
    pub flush: bool,
    pub start_valid: bool,
    pub end_valid: bool,
    pub start_gclk: bool,
    pub ready: bool,
    /// END of the buffer waiting its turn (while `end_valid`).
    #[serde(default)]
    next_end: u32,
    /// What the RDP has read of the command it is at. A buffer may end in the
    /// middle of one. The rest then follows in the next buffer, wherever that
    /// is, so this outlives START and END.
    #[serde(default)]
    pub unfinished: Vec<u32>,
}

impl Default for CommandInterface {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandInterface {
    pub fn new() -> Self {
        Self {
            start: 0,
            end: 0,
            current: 0,
            clock: 0,
            clock_frac: 0,
            buffer_busy: false,
            pipe_busy: false,
            tmem_busy: false,
            xbus: false,
            freeze: false,
            flush: false,
            start_valid: false,
            end_valid: false,
            start_gclk: false,
            ready: true,
            next_end: 0,
            unfinished: Vec::new(),
        }
    }

    pub fn status(&self) -> u32 {
        self.xbus as u32
            | (self.freeze as u32) << 1
            | (self.flush as u32) << 2
            | (self.start_gclk as u32) << 3
            | (self.tmem_busy as u32) << 4
            | (self.pipe_busy as u32) << 5
            | (self.buffer_busy as u32) << 6
            | (self.ready as u32) << 7
            // DMA_BUSY: the buffer is still being read. Microcode that sends
            // commands from DMEM waits for that before it uses the memory again.
            | (self.pending() as u32) << 8
            | (self.end_valid as u32) << 9
            | (self.start_valid as u32) << 10
    }

    /// Read DPC register `reg` (0..7).
    pub fn read(&self, reg: u32) -> u32 {
        match reg & 7 {
            0 => self.start,
            1 if self.end_valid => self.next_end,
            1 => self.end,
            2 => self.current,
            3 => self.status(),
            4 => self.clock & 0xFF_FFFF,
            5 => self.buffer_busy as u32,
            6 => self.pipe_busy as u32,
            _ => self.tmem_busy as u32,
        }
    }

    /// Write DPC register `reg`. Returns true when queued commands should
    /// be processed now.
    pub fn write(&mut self, reg: u32, data: u32) -> bool {
        match reg & 7 {
            0 => {
                if !self.start_valid {
                    self.start = data & 0xFF_FFF8;
                }
                self.start_valid = true;
                false
            }
            1 => {
                let end = data & 0xFF_FFF8;
                if self.start_valid && self.end > self.current {
                    // The current buffer is still being read: the new one
                    // waits until it is done.
                    self.next_end = end;
                    self.end_valid = true;
                    return false;
                }
                self.end = end;
                if self.start_valid {
                    self.current = self.start;
                    self.start_valid = false;
                    // This END replaces one still waiting. Left valid, it
                    // would replay the old buffer at the next START.
                    self.end_valid = false;
                }
                // Writing END starts the command engine even for an empty
                // range: hardware reports PIPE_BUSY|START_GCLK until the next
                // SYNC_FULL (n64-systemtest "RDP STATUS: Flags during a run").
                if !self.freeze {
                    self.pipe_busy = true;
                    self.start_gclk = true;
                }
                true
            }
            3 => {
                let b = |n: u32| data >> n & 1 != 0;
                let mut run = false;
                if b(0) {
                    self.xbus = false;
                }
                if b(1) {
                    self.xbus = true;
                }
                if b(2) {
                    self.freeze = false;
                    run = true;
                }
                if b(3) {
                    self.freeze = true;
                }
                if b(4) {
                    self.flush = false;
                }
                if b(5) {
                    self.flush = true;
                }
                if b(6) {
                    self.tmem_busy = false;
                }
                if b(7) {
                    self.pipe_busy = false;
                }
                if b(8) {
                    self.buffer_busy = false;
                }
                if b(9) {
                    self.clock = 0;
                    self.clock_frac = 0;
                }
                run
            }
            _ => false, // CURRENT, CLOCK and the busy counters are read-only
        }
    }

    /// Advance DPC_CLOCK by `units` (3 per RCP cycle).
    pub fn tick(&mut self, units: u32) {
        let total = self.clock_frac + units;
        self.clock = (self.clock + total / 3) & 0xFF_FFFF;
        self.clock_frac = total % 3;
    }

    /// Whether commands are waiting and the interface may run.
    pub fn pending(&self) -> bool {
        !self.freeze && self.end > self.current
    }

    /// Commands are waiting in this buffer or in the next one.
    pub fn has_more(&self) -> bool {
        self.pending() || self.end_valid && !self.freeze
    }

    /// Whether `unfinished` is a whole command.
    pub fn is_complete(&self) -> bool {
        let id = self.unfinished.first().map(|word| word >> 24);
        id.is_some_and(|id| self.unfinished.len() as u32 * 4 >= Self::command_size(id))
    }

    /// Go on with the waiting buffer once the current one has been read.
    /// Returns true when there was one.
    pub fn next_buffer(&mut self) -> bool {
        if !self.end_valid || self.freeze || self.pending() {
            return false;
        }
        self.current = self.start;
        self.end = self.next_end;
        self.start_valid = false;
        self.end_valid = false;
        true
    }

    /// Size in bytes of the RDP command with id `cmd`.
    pub fn command_size(cmd: u32) -> u32 {
        match cmd & 0x3F {
            0x08 => 32,
            0x09 => 48,
            0x0A => 96,
            0x0B => 112,
            0x0C => 96,
            0x0D => 112,
            0x0E => 160,
            0x0F => 176,
            0x24 | 0x25 => 16,
            _ => 8,
        }
    }

    /// Start of a run: mark the buffers busy.
    pub fn begin(&mut self) {
        self.buffer_busy = true;
        self.pipe_busy = true;
        self.start_gclk = true;
    }

    /// End of a run.
    pub fn finish(&mut self) {
        self.buffer_busy = false;
        self.ready = true;
    }

    /// SYNC_FULL reached: the pipeline is idle.
    pub fn sync_full(&mut self) {
        self.buffer_busy = false;
        self.pipe_busy = false;
        self.start_gclk = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_end_latch() {
        let mut c = CommandInterface::new();
        assert!(!c.write(0, 0x1000));
        assert_eq!(c.status() >> 10 & 1, 1, "start valid");
        // A second START before END is ignored
        c.write(0, 0x2000);
        assert_eq!(c.start, 0x1000);
        assert!(c.write(1, 0x1010));
        assert_eq!(c.current, 0x1000);
        assert!(c.pending());
        // END without new START continues from current
        c.current = 0x1010;
        c.write(1, 0x1020);
        assert_eq!(c.current, 0x1010);
    }

    /// An END written just after the current buffer ran out takes the place
    /// of the queued one (South Park wraps its command buffer like this).
    #[test]
    fn a_late_end_replaces_the_waiting_one() {
        let mut c = CommandInterface::new();
        c.write(0, 0x1000);
        c.write(1, 0x1100);
        c.write(0, 0x2000);
        c.write(1, 0x2010);
        assert_eq!(c.status() >> 9 & 1, 1, "end valid");
        c.current = 0x1100;
        c.write(1, 0x2020);
        assert_eq!((c.current, c.end), (0x2000, 0x2020));
        assert_eq!(c.status() >> 9 & 3, 0, "nothing waits");
        c.current = 0x2020;
        c.write(0, 0x2000);
        assert!(!c.next_buffer(), "the old END is not used again");
        c.write(1, 0x2008);
        assert_eq!((c.current, c.end), (0x2000, 0x2008));
    }

    /// Writing START and END while a buffer is being read queues a second
    /// one instead of dropping what is left of the first.
    #[test]
    fn second_buffer_waits() {
        let mut c = CommandInterface::new();
        c.write(0, 0x1000);
        c.write(1, 0x1010);
        c.write(0, 0x2000);
        assert!(!c.write(1, 0x2008));
        assert_eq!(c.status() >> 9 & 3, 3, "start and end valid");
        assert_eq!((c.current, c.end, c.read(1)), (0x1000, 0x1010, 0x2008));
        assert!(!c.next_buffer(), "first buffer not read yet");
        c.current = 0x1010;
        assert!(c.next_buffer());
        assert_eq!((c.current, c.end), (0x2000, 0x2008));
        assert_eq!(c.status() >> 9 & 3, 0);
    }

    /// Excitebike 64 changes the microcode within a picture. The new one starts
    /// its own ring of commands in DMEM when the RDP has read the old one.
    #[test]
    fn dma_is_busy_until_the_buffer_is_read() {
        let mut c = CommandInterface::new();
        let is_busy = |c: &CommandInterface| c.status() >> 8 & 1 != 0;
        c.write(0, 0x9F8);
        assert!(!is_busy(&c));
        c.write(1, 0xE40);
        assert!(is_busy(&c));
        c.current = 0xE38;
        assert!(is_busy(&c));
        c.current = 0xE40;
        assert!(!is_busy(&c));
    }

    /// The rest of a command can come later, and from another buffer.
    #[test]
    fn a_command_is_complete_with_its_last_word() {
        let mut c = CommandInterface::new();
        assert!(!c.is_complete());
        c.unfinished = vec![0xE400_0000, 0];
        assert!(!c.is_complete(), "half a texture rectangle");
        c.unfinished.extend([0, 0]);
        assert!(c.is_complete());
        c.unfinished = vec![0xE700_0000, 0];
        assert!(c.is_complete(), "SYNC_PIPE");
    }

    #[test]
    fn status_bits() {
        let mut c = CommandInterface::new();
        c.write(3, 1 << 1);
        assert!(c.xbus);
        c.write(3, 1 << 3);
        assert!(c.freeze);
        c.write(0, 0);
        c.write(1, 8);
        assert!(!c.pending(), "frozen");
        assert!(c.write(3, 1 << 2));
        assert!(c.pending());
    }

    /// Writing END, even for an empty range, reports PIPE_BUSY|START_GCLK
    /// until SYNC_FULL (n64-systemtest "RDP STATUS: Flags during a run").
    #[test]
    fn end_write_sets_pipe_busy_until_sync_full() {
        let mut c = CommandInterface::new();
        c.write(0, 0x100);
        c.write(1, 0x100);
        assert!(!c.pending());
        assert_eq!(c.status() & 0x28, 0x28);
        c.sync_full();
        assert_eq!(c.status() & 0x28, 0);
    }

    #[test]
    fn clock_counts_rcp_cycles() {
        let mut c = CommandInterface::new();
        c.tick(10);
        assert_eq!(c.read(4), 3);
        c.tick(2);
        assert_eq!(c.read(4), 4);
        c.write(3, 1 << 9);
        assert_eq!(c.read(4), 0);
    }
}

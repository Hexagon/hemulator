//! Intel 8237A DMA controller
//!
//! Four channels, each with a 16-bit base/current address and count, a
//! mode register (transfer type, auto-initialise, address decrement,
//! single/block/demand mode) and a mask bit. The chip only generates
//! 16-bit addresses; the system adds the high bits from its page registers
//! (and, for the PC/AT 16-bit controller, shifts the address left by one).
//!
//! Devices ask for one transfer cycle at a time with
//! [`Dma8237::next_address`], which returns the address to use, steps the
//! address and count, and reports terminal count (TC). At TC the channel
//! either reloads (auto-initialise) or masks itself, and the TC bit is set
//! in the status register.
//!
//! Requests by software, among them the ones that copy from memory to memory
//! with channels 0 and 1, need no device: the owner runs the cycles that
//! [`Dma8237::software_cycle`] returns.
//!
//! Register map (offset within the controller, 16 registers):
//! - 0/2/4/6: channel 0-3 address (two writes/reads, low then high)
//! - 1/3/5/7: channel 0-3 count
//! - 8: status (read) / command (write)
//! - 9: request (write)
//! - A: single mask bit (write)
//! - B: mode (write)
//! - C: clear byte pointer flip-flop (write)
//! - D: temporary register (read) / master clear (write)
//! - E: clear all mask bits (write)
//! - F: read all mask bits (read, 82374 and later) / write all mask bits
//!
//! Reference: Intel 8237A High Performance Programmable DMA Controller
//! datasheet (1993); OSDev wiki "ISA DMA".

/// Direction of a channel's transfers (mode bits 3-2)
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DmaTransfer {
    /// No memory access (address and count still step)
    Verify,
    /// Device to memory
    Write,
    /// Memory to device
    Read,
    /// Mode bits 11 (illegal)
    Illegal,
}

/// One cycle that the program asked for, without a device
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SoftwareCycle {
    /// Copy a byte from `from` on channel 0 to `to` on channel 1, and pass it
    /// to [`Dma8237::set_temporary`]
    Copy { from: u16, to: u16 },
    /// A cycle of a channel, where no device answers
    Channel {
        channel: usize,
        address: u16,
        transfer: DmaTransfer,
    },
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Channel {
    base_address: u16,
    base_count: u16,
    address: u16,
    count: u16,
    mode: u8,
    masked: bool,
    /// Software DMA request (request register)
    request: bool,
}

/// One 8237A controller
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Dma8237 {
    channels: [Channel; 4],
    flip_flop: bool,
    command: u8,
    /// Bits 0-3: TC reached, bits 4-7: request pending
    status: u8,
    temporary: u8,
}

impl Default for Dma8237 {
    fn default() -> Self {
        Self::new()
    }
}

impl Dma8237 {
    pub fn new() -> Self {
        let mut d = Self {
            channels: [Channel::default(); 4],
            flip_flop: false,
            command: 0,
            status: 0,
            temporary: 0,
        };
        d.master_clear();
        d
    }

    /// Master clear (also the power-on state): all channels masked
    pub fn master_clear(&mut self) {
        for c in &mut self.channels {
            c.masked = true;
            c.request = false;
        }
        self.flip_flop = false;
        self.command = 0;
        self.status = 0;
        self.temporary = 0;
    }

    /// Read register `reg` (0-15)
    pub fn read(&mut self, reg: u8) -> u8 {
        match reg & 0x0F {
            r @ 0..=7 => {
                let c = &self.channels[(r >> 1) as usize];
                let v = if r & 1 == 0 { c.address } else { c.count };
                let byte = if self.flip_flop { v >> 8 } else { v & 0xFF } as u8;
                self.flip_flop = !self.flip_flop;
                byte
            }
            0x8 => {
                // Reading status clears the TC bits
                let mut v = self.status & 0x0F;
                for (i, c) in self.channels.iter().enumerate() {
                    if c.request {
                        v |= 0x10 << i;
                    }
                }
                self.status &= !0x0F;
                v
            }
            0xD => self.temporary,
            0xF => self
                .channels
                .iter()
                .enumerate()
                .fold(0xF0, |m, (i, c)| m | ((c.masked as u8) << i)),
            _ => 0xFF,
        }
    }

    /// Write register `reg` (0-15)
    pub fn write(&mut self, reg: u8, value: u8) {
        match reg & 0x0F {
            r @ 0..=7 => {
                let hi = self.flip_flop;
                self.flip_flop = !self.flip_flop;
                let c = &mut self.channels[(r >> 1) as usize];
                let set = |v: u16| {
                    if hi {
                        (v & 0x00FF) | (value as u16) << 8
                    } else {
                        (v & 0xFF00) | value as u16
                    }
                };
                // Writes go to both the base and the current register
                if r & 1 == 0 {
                    c.base_address = set(c.base_address);
                    c.address = c.base_address;
                } else {
                    c.base_count = set(c.base_count);
                    c.count = c.base_count;
                }
            }
            0x8 => self.command = value,
            0x9 => self.channels[(value & 3) as usize].request = value & 0x04 != 0,
            0xA => self.channels[(value & 3) as usize].masked = value & 0x04 != 0,
            0xB => self.channels[(value & 3) as usize].mode = value,
            0xC => self.flip_flop = false,
            0xD => self.master_clear(),
            0xE => {
                for c in &mut self.channels {
                    c.masked = false;
                }
            }
            _ => {
                for (i, c) in self.channels.iter_mut().enumerate() {
                    c.masked = value & (1 << i) != 0;
                }
            }
        }
    }

    /// The controller is enabled (command bit 2 clear)
    pub fn enabled(&self) -> bool {
        self.command & 0x04 == 0
    }

    /// Whether `channel` would accept a transfer now
    pub fn channel_ready(&self, channel: usize) -> bool {
        self.enabled() && !self.channels[channel].masked
    }

    /// Transfer type programmed in `channel`'s mode register
    pub fn transfer_type(&self, channel: usize) -> DmaTransfer {
        match (self.channels[channel].mode >> 2) & 3 {
            0 => DmaTransfer::Verify,
            1 => DmaTransfer::Write,
            2 => DmaTransfer::Read,
            _ => DmaTransfer::Illegal,
        }
    }

    /// Current address and remaining count (count + 1 transfers left)
    pub fn channel_state(&self, channel: usize) -> (u16, u16) {
        let c = &self.channels[channel];
        (c.address, c.count)
    }

    /// One transfer cycle on `channel`: returns the 16-bit address to use
    /// and whether this was the last transfer (terminal count). `None`
    /// when the channel is masked or the controller disabled.
    pub fn next_address(&mut self, channel: usize) -> Option<(u16, bool)> {
        self.channel_ready(channel).then(|| self.step(channel))
    }

    /// The next cycle of the requests by software, which no mask stops. The
    /// owner calls this after writes to the registers, until it is `None`.
    pub fn software_cycle(&mut self) -> Option<SoftwareCycle> {
        const MEMORY_TO_MEMORY: u8 = 0x01;
        const HOLD_SOURCE: u8 = 0x02;
        if !self.enabled() {
            return None;
        }
        // The lowest channel has the highest priority
        let channel = self.channels.iter().position(|c| c.request)?;
        if channel == 0 && self.command & MEMORY_TO_MEMORY != 0 {
            let source = self.channels[0].address;
            let (from, _) = self.step(0);
            if self.command & HOLD_SOURCE != 0 {
                self.channels[0].address = source;
            }
            // Channel 1 has the count that ends the copy
            let (to, last) = self.step(1);
            self.channels[0].request = !last;
            return Some(SoftwareCycle::Copy { from, to });
        }
        let transfer = self.transfer_type(channel);
        let (address, _) = self.step(channel);
        Some(SoftwareCycle::Channel {
            channel,
            address,
            transfer,
        })
    }

    /// The byte that a copy from memory to memory has read
    pub fn set_temporary(&mut self, value: u8) {
        self.temporary = value;
    }

    /// Use the address of `channel`, and count
    fn step(&mut self, channel: usize) -> (u16, bool) {
        let c = &mut self.channels[channel];
        let addr = c.address;
        // Mode bit 5: address decrement
        c.address = if c.mode & 0x20 != 0 {
            c.address.wrapping_sub(1)
        } else {
            c.address.wrapping_add(1)
        };
        let tc = c.count == 0;
        c.count = c.count.wrapping_sub(1);
        if tc {
            self.status |= 1 << channel;
            c.request = false;
            if c.mode & 0x10 != 0 {
                // Auto-initialise
                c.address = c.base_address;
                c.count = c.base_count;
            } else {
                c.masked = true;
            }
        }
        (addr, tc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(d: &mut Dma8237, ch: u8, mode: u8, addr: u16, count: u16) {
        d.write(0xA, 0x04 | ch);
        d.write(0xC, 0);
        d.write(0xB, mode | ch);
        d.write(ch * 2, addr as u8);
        d.write(ch * 2, (addr >> 8) as u8);
        d.write(ch * 2 + 1, count as u8);
        d.write(ch * 2 + 1, (count >> 8) as u8);
        d.write(0xA, ch);
    }

    #[test]
    fn powers_up_masked() {
        let mut d = Dma8237::new();
        assert_eq!(d.next_address(2), None);
        assert_eq!(d.read(0xF) & 0x0F, 0x0F);
    }

    #[test]
    fn single_transfer_counts_to_terminal_count_and_masks() {
        let mut d = Dma8237::new();
        // Channel 2, write (device -> memory), single mode, 3 bytes at 1000h
        program(&mut d, 2, 0x44, 0x1000, 2);
        assert_eq!(d.transfer_type(2), DmaTransfer::Write);
        assert_eq!(d.next_address(2), Some((0x1000, false)));
        assert_eq!(d.next_address(2), Some((0x1001, false)));
        assert_eq!(d.next_address(2), Some((0x1002, true)));
        assert_eq!(d.next_address(2), None, "masked after TC");
        assert_eq!(d.read(8) & 0x04, 0x04, "TC status");
        assert_eq!(d.read(8) & 0x04, 0, "cleared by the read");
    }

    #[test]
    fn auto_initialise_reloads() {
        let mut d = Dma8237::new();
        program(&mut d, 1, 0x58, 0x2000, 1); // read, auto-init
        assert_eq!(d.transfer_type(1), DmaTransfer::Read);
        d.next_address(1);
        assert_eq!(d.next_address(1), Some((0x2001, true)));
        assert_eq!(
            d.next_address(1),
            Some((0x2000, false)),
            "reloaded, still unmasked"
        );
    }

    #[test]
    fn address_decrement_and_readback() {
        let mut d = Dma8237::new();
        program(&mut d, 0, 0x64, 0x0010, 4); // decrement
        d.next_address(0);
        d.next_address(0);
        d.write(0xC, 0);
        assert_eq!(d.read(0), 0x0E);
        assert_eq!(d.read(0), 0x00);
        assert_eq!(d.read(1), 0x02, "count low");
        assert_eq!(d.read(1), 0x00);
    }

    #[test]
    fn mask_registers_and_disable() {
        let mut d = Dma8237::new();
        program(&mut d, 3, 0x44, 0, 10);
        d.write(0xF, 0x08);
        assert!(!d.channel_ready(3));
        d.write(0xE, 0);
        assert!(d.channel_ready(3));
        d.write(0x8, 0x04); // controller disable
        assert_eq!(d.next_address(3), None);
        d.write(0xD, 0); // master clear
        assert!(!d.channel_ready(3));
    }

    #[test]
    fn copies_from_memory_to_memory() {
        let mut memory: Vec<u8> = (0..64).collect();
        let mut run = |d: &mut Dma8237| {
            while let Some(cycle) = d.software_cycle() {
                let SoftwareCycle::Copy { from, to } = cycle else {
                    panic!("{cycle:?}");
                };
                let value = memory[from as usize];
                d.set_temporary(value);
                memory[to as usize] = value;
            }
            memory.clone()
        };
        let mut d = Dma8237::new();
        program(&mut d, 0, 0x88, 0x10, 0xFFFF);
        program(&mut d, 1, 0x84, 0x20, 3);
        d.write(0x8, 0x01);
        d.write(0xF, 0x0F);
        assert_eq!(d.software_cycle(), None, "not requested");
        d.write(0x9, 0x04); // The mask does not matter
        assert_eq!(run(&mut d)[0x20..0x25], [0x10, 0x11, 0x12, 0x13, 0x24]);
        assert_eq!(d.read(0xD), 0x13, "temporary register");
        assert_eq!(d.read(0x8), 0x02, "end of channel 1, no request left");
        // The address of the source is held: a fill
        program(&mut d, 0, 0x88, 0x08, 0xFFFF);
        program(&mut d, 1, 0x84, 0x30, 2);
        d.write(0x8, 0x03);
        d.write(0x9, 0x04);
        assert_eq!(run(&mut d)[0x30..0x34], [8, 8, 8, 0x33]);
    }

    #[test]
    fn a_program_can_request_a_channel() {
        let mut d = Dma8237::new();
        program(&mut d, 3, 0x84, 0x0100, 1);
        d.write(0x8, 0x04);
        d.write(0x9, 0x07);
        assert_eq!(d.software_cycle(), None, "controller disabled");
        assert_eq!(d.read(0x8), 0x80, "request pending");
        d.write(0x8, 0x00);
        for address in [0x0100, 0x0101] {
            assert_eq!(
                d.software_cycle(),
                Some(SoftwareCycle::Channel {
                    channel: 3,
                    address,
                    transfer: DmaTransfer::Write
                })
            );
        }
        assert_eq!(d.software_cycle(), None);
        assert_eq!(d.read(0x8), 0x08);
    }
}

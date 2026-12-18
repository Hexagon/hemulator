//! CD-ROM controller.

use std::cell::Cell;

/// Convert BCD byte to binary
pub(crate) fn bcd_to_bin(bcd: u8) -> u8 {
    (bcd >> 4) * 10 + (bcd & 0x0F)
}

/// Convert MSF (minute:second:frame in BCD) to LBA (logical block address)
pub(crate) fn msf_to_lba(mm: u8, ss: u8, ff: u8) -> u32 {
    let m = bcd_to_bin(mm) as u32;
    let s = bcd_to_bin(ss) as u32;
    let f = bcd_to_bin(ff) as u32;
    // Standard CD: LBA = (m*60+s)*75 + f - 150
    // The 150 offset accounts for the 2-second pregap
    let raw = (m * 60 + s) * 75 + f;
    raw.saturating_sub(150)
}

/// PS1 CD-ROM controller with FIFO management, two-stage responses, and sector reading.
///
/// The PS1 CD-ROM uses an asynchronous command/response model:
/// - Commands generate INT3 (acknowledge) immediately
/// - Many commands then generate a delayed INT2 (complete) or INT1 (data ready)
/// - The BIOS polls the status register and IRQ flags to detect responses
/// - Response and data FIFOs use `Cell<usize>` for interior mutability during `&self` reads
pub struct CdRom {
    /// Register bank index (0-3), written to 0x1F801800
    pub index: u8,
    /// Parameter FIFO (up to 16 bytes)
    pub params: Vec<u8>,
    /// Response FIFO
    pub(crate) response: Vec<u8>,
    /// Response read position (Cell for interior mutability during &self reads)
    pub(crate) response_pos: Cell<usize>,
    /// Data FIFO (sector data, up to 2048 bytes)
    pub data_fifo: Vec<u8>,
    /// Data FIFO read position
    pub data_fifo_pos: Cell<usize>,
    /// IRQ enable register (5 bits)
    pub irq_enable: u8,
    /// IRQ flag register (5 bits)
    pub irq_flag: u8,
    /// Seek target from Setloc (BCD: MM, SS, FF)
    pub(crate) seek_target: [u8; 3],
    /// Whether we're actively reading sectors
    pub read_active: bool,
    /// Current read position (LBA)
    pub read_lba: u32,
    /// Pending 2nd response data (for two-stage commands like GetID, Init)
    pub(crate) pending_response: Vec<u8>,
    /// Pending 2nd response IRQ type
    pub pending_irq: u8,
    /// Drive mode byte (set by SetMode command 0x0E)
    pub(crate) mode_byte: u8,
    /// Sector buffer (last read sector's user data)
    pub sector_buffer: Vec<u8>,
    /// Delay counter for pending response delivery (in scanlines)
    pub delivery_delay: u32,
    /// Whether the motor is spinning
    pub(crate) motor_on: bool,
    /// Disc image data
    pub disc_data: Vec<u8>,
    /// Detected sector size in disc image (2048 for ISO, 2352 for BIN)
    pub disc_sector_size: usize,
}

impl Default for CdRom {
    fn default() -> Self {
        Self::new()
    }
}

impl CdRom {
    pub fn new() -> Self {
        Self {
            index: 0,
            params: Vec::with_capacity(16),
            response: Vec::new(),
            response_pos: Cell::new(0),
            data_fifo: Vec::new(),
            data_fifo_pos: Cell::new(0),
            irq_enable: 0,
            irq_flag: 0,
            seek_target: [0; 3],
            read_active: false,
            read_lba: 0,
            pending_response: Vec::new(),
            pending_irq: 0,
            mode_byte: 0,
            sector_buffer: Vec::new(),
            delivery_delay: 0,
            motor_on: false,
            disc_data: Vec::new(),
            disc_sector_size: 2352,
        }
    }

    pub fn reset(&mut self) {
        let disc_data = std::mem::take(&mut self.disc_data);
        let disc_sector_size = self.disc_sector_size;
        *self = Self::new();
        self.disc_data = disc_data;
        self.disc_sector_size = disc_sector_size;
    }

    /// Compute the status register byte (0x1F801800 read)
    pub fn read_status(&self) -> u8 {
        let index = self.index & 3;
        let prmempt = if self.params.is_empty() { 1 << 3 } else { 0 };
        let prmwrdy = if self.params.len() < 16 { 1 << 4 } else { 0 };
        let rslrrdy = if self.response_pos.get() < self.response.len() {
            1 << 5
        } else {
            0
        };
        let drqsts = if self.data_fifo_pos.get() < self.data_fifo.len() {
            1 << 6
        } else {
            0
        };
        index | prmempt | prmwrdy | rslrrdy | drqsts
    }

    /// Read and pop a byte from the response FIFO (0x1F801801 read)
    pub fn read_response(&self) -> u8 {
        let pos = self.response_pos.get();
        if pos < self.response.len() {
            self.response_pos.set(pos + 1);
            self.response[pos]
        } else {
            0
        }
    }

    /// Read and pop a byte from the data FIFO (0x1F801802 read)
    pub fn read_data(&self) -> u8 {
        let pos = self.data_fifo_pos.get();
        if pos < self.data_fifo.len() {
            self.data_fifo_pos.set(pos + 1);
            self.data_fifo[pos]
        } else {
            0
        }
    }

    /// Read 4 bytes from the data FIFO as a little-endian word (for DMA channel 3)
    pub fn read_data_word(&self) -> u32 {
        let mut val = 0u32;
        for i in 0..4 {
            val |= (self.read_data() as u32) << (i * 8);
        }
        val
    }

    /// Get the drive status byte used in command responses
    pub(crate) fn stat_byte(&self) -> u8 {
        let mut stat = 0u8;
        if self.motor_on {
            stat |= 0x02;
        }
        if self.read_active {
            stat |= 0x20;
        }
        stat
    }

    /// Set the first response (clears previous, sets IRQ flag)
    pub(crate) fn set_response(&mut self, data: &[u8], irq: u8) {
        self.response.clear();
        self.response_pos.set(0);
        self.response.extend_from_slice(data);
        self.irq_flag = irq;
    }

    /// Queue a second response for delivery after IRQ acknowledge
    pub(crate) fn queue_pending(&mut self, data: &[u8], irq: u8) {
        self.pending_response.clear();
        self.pending_response.extend_from_slice(data);
        self.pending_irq = irq;
        self.delivery_delay = 50; // ~50 scanlines delay
    }

    /// Deliver pending 2nd response
    pub fn deliver_pending(&mut self) {
        if self.pending_irq != 0 {
            self.response.clear();
            self.response_pos.set(0);
            let pending = std::mem::take(&mut self.pending_response);
            self.response.extend_from_slice(&pending);
            self.irq_flag = self.pending_irq;
            self.pending_irq = 0;
            self.delivery_delay = 0;
        }
    }

    /// Load sector buffer into data FIFO (triggered by Request Register bit 7)
    pub fn load_data_fifo(&mut self) {
        if !self.sector_buffer.is_empty() {
            self.data_fifo.clear();
            self.data_fifo_pos.set(0);
            self.data_fifo.extend_from_slice(&self.sector_buffer);
        }
    }

    /// Read a sector's user data from the disc image (pure function, no &self)
    pub(crate) fn read_sector_data(lba: u32, disc_data: &[u8], sector_size: usize) -> Vec<u8> {
        let offset = lba as usize * sector_size;
        if offset >= disc_data.len() {
            return vec![0; 2048];
        }

        if sector_size == 2352 {
            // Raw sector: extract user data based on mode byte
            let mode = if offset + 15 < disc_data.len() {
                disc_data[offset + 15]
            } else {
                1
            };
            let data_offset = match mode {
                2 => 24, // Mode 2 Form 1: sync(12)+header(4)+subheader(8)+data
                _ => 16, // Mode 1: sync(12)+header(4)+data
            };
            let start = offset + data_offset;
            let end = (start + 2048).min(disc_data.len());
            if start < disc_data.len() {
                disc_data[start..end].to_vec()
            } else {
                vec![0; 2048]
            }
        } else {
            // ISO format: pure user data
            let end = (offset + 2048).min(disc_data.len());
            disc_data[offset..end].to_vec()
        }
    }

    /// Execute a CD-ROM command
    pub fn execute_command(&mut self, cmd: u8) {
        let stat = self.stat_byte();

        match cmd {
            0x01 => {
                // GetStat — returns drive status byte
                self.motor_on = true;
                let s = self.stat_byte();
                self.set_response(&[s], 3);
            }
            0x02 => {
                // Setloc(mm, ss, ff) — set seek target
                if self.params.len() >= 3 {
                    self.seek_target = [self.params[0], self.params[1], self.params[2]];
                }
                self.set_response(&[stat], 3);
            }
            0x03 => {
                // Play — start audio playback (stub)
                self.set_response(&[stat], 3);
            }
            0x06 => {
                // ReadN — read data sectors with retry
                self.motor_on = true;
                let lba = msf_to_lba(
                    self.seek_target[0],
                    self.seek_target[1],
                    self.seek_target[2],
                );
                self.read_lba = lba;
                self.read_active = true;
                let s = self.stat_byte();
                self.set_response(&[s], 3); // INT3: acknowledge
                                            // Load first sector and set delivery delay for INT1
                self.sector_buffer =
                    Self::read_sector_data(lba, &self.disc_data, self.disc_sector_size);
                self.delivery_delay = 100;
            }
            0x07 => {
                // MotorOn
                self.motor_on = true;
                let s = self.stat_byte();
                self.set_response(&[s], 3);
                let s2 = self.stat_byte();
                self.queue_pending(&[s2], 2);
            }
            0x08 => {
                // Stop
                self.motor_on = false;
                self.read_active = false;
                self.set_response(&[stat], 3);
                let s = self.stat_byte();
                self.queue_pending(&[s], 2);
            }
            0x09 => {
                // Pause
                self.read_active = false;
                self.set_response(&[stat], 3);
                let s = self.stat_byte();
                self.queue_pending(&[s], 2);
            }
            0x0A => {
                // Init — initialize controller
                self.motor_on = true;
                self.mode_byte = 0x20; // Default mode
                let s = self.stat_byte();
                self.set_response(&[s], 3);
                let s2 = self.stat_byte();
                self.queue_pending(&[s2], 2);
            }
            0x0B => {
                // Mute
                self.set_response(&[stat], 3);
            }
            0x0C => {
                // Demute
                self.set_response(&[stat], 3);
            }
            0x0D => {
                // SetFilter (file, channel from params)
                self.set_response(&[stat], 3);
            }
            0x0E => {
                // SetMode — set drive mode
                if !self.params.is_empty() {
                    self.mode_byte = self.params[0];
                }
                self.set_response(&[stat], 3);
            }
            0x0F => {
                // Getparam — returns mode, file, channel, etc.
                self.set_response(&[stat, self.mode_byte, 0x00, 0x00, 0x00], 3);
            }
            0x10 => {
                // GetlocL — get logical position (data sector header)
                self.set_response(&[0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], 3);
            }
            0x11 => {
                // GetlocP — get physical position (subQ data)
                self.set_response(&[0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], 3);
            }
            0x13 => {
                // GetTN — get first/last track numbers
                self.set_response(&[stat, 0x01, 0x01], 3);
            }
            0x14 => {
                // GetTD — get track start position
                self.set_response(&[stat, 0x00, 0x02], 3);
            }
            0x15 => {
                // SeekL — seek to data sector
                self.motor_on = true;
                let s = self.stat_byte();
                self.set_response(&[s], 3);
                let s2 = self.stat_byte();
                self.queue_pending(&[s2], 2);
            }
            0x16 => {
                // SeekP — seek to audio position
                self.motor_on = true;
                let s = self.stat_byte();
                self.set_response(&[s], 3);
                let s2 = self.stat_byte();
                self.queue_pending(&[s2], 2);
            }
            0x19 => {
                // Test — sub-function in param
                let sub = self.params.first().copied().unwrap_or(0);
                match sub {
                    0x20 => {
                        // Get BIOS date/version: 97/01/10 Rev C3
                        self.set_response(&[0x98, 0x06, 0x10, 0xC3], 3);
                    }
                    _ => {
                        self.set_response(&[0], 3);
                    }
                }
            }
            0x1A => {
                // GetID — identify disc
                self.motor_on = true;
                let s = self.stat_byte();
                self.set_response(&[s], 3); // INT3: acknowledge (always first)
                if self.disc_data.is_empty() {
                    // No disc: queue INT5 error response
                    self.queue_pending(&[0x11, 0x80], 5);
                } else {
                    // Game disc present: queue INT2 with disc info
                    // stat=0x02, flags=0(licensed), type=0x20(mode2), atip=0, "SCEA"
                    self.queue_pending(&[0x02, 0x00, 0x20, 0x00, b'S', b'C', b'E', b'A'], 2);
                }
            }
            0x1B => {
                // ReadS — read data sectors without retry (same as ReadN)
                self.motor_on = true;
                let lba = msf_to_lba(
                    self.seek_target[0],
                    self.seek_target[1],
                    self.seek_target[2],
                );
                self.read_lba = lba;
                self.read_active = true;
                let s = self.stat_byte();
                self.set_response(&[s], 3);
                self.sector_buffer =
                    Self::read_sector_data(lba, &self.disc_data, self.disc_sector_size);
                self.delivery_delay = 100;
            }
            0x1E => {
                // ReadTOC
                self.set_response(&[stat], 3);
                let s = self.stat_byte();
                self.queue_pending(&[s], 2);
            }
            _ => {
                // Unknown command — just acknowledge
                self.set_response(&[stat], 3);
            }
        }
        self.params.clear();
    }

    /// Step the CD-ROM controller (called per scanline).
    /// Returns true if a CD-ROM IRQ should be raised.
    pub fn step(&mut self) -> bool {
        if self.delivery_delay > 0 {
            self.delivery_delay -= 1;
            if self.delivery_delay == 0 {
                // Sector data delivery (read active, no other pending response)
                if self.read_active && self.pending_irq == 0 {
                    if self.irq_flag == 0 {
                        self.response.clear();
                        self.response_pos.set(0);
                        self.response.push(self.stat_byte());
                        self.irq_flag = 1; // INT1: data ready
                        return true;
                    } else {
                        // Previous IRQ not yet acknowledged, retry next scanline
                        self.delivery_delay = 1;
                    }
                }
                // Pending second response delivery
                if self.pending_irq != 0 {
                    if self.irq_flag == 0 {
                        self.deliver_pending();
                        return true;
                    } else {
                        // Previous IRQ not yet acknowledged, retry next scanline
                        self.delivery_delay = 1;
                    }
                }
            }
        }

        false
    }

    /// Advance to next sector after INT1 acknowledge (called from io_write_byte)
    pub fn advance_read(&mut self) {
        if self.read_active {
            self.read_lba += 1;
            self.sector_buffer =
                Self::read_sector_data(self.read_lba, &self.disc_data, self.disc_sector_size);
            self.delivery_delay = 100;
        }
    }
}

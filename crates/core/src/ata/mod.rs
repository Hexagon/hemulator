//! ATA/ATAPI (IDE) channel with up to two drives
//!
//! A channel has eight registers (1F0h-1F7h on a PC) and the device control
//! register (3F6h). Both drives see every register write; the DEV bit says
//! which of them executes commands and answers.
//!
//! - Hard disks: PIO commands of ATA-3 with CHS and LBA addresses. Their
//!   sectors belong to the system, which gives them out through [`AtaHost`].
//! - CD-ROM drives: packet commands, see [`atapi`].
//!
//! Data moves through the 16-bit data register (PIO), or with DMA if the channel
//! has a controller for it, see [`bus_master`]. Commands take a short time,
//! advanced by [`AtaChannel::advance`], and end with an interrupt.
//!
//! References: T10/X3T10 2008D ATA-3 (register set, protocols, IDENTIFY
//! DEVICE); SFF-8020i ATA Packet Interface for CD-ROMs, revision 2.6.

pub mod atapi;
pub mod bus_master;

use atapi::{Cdrom, Execution};

/// Bytes in a sector of a hard disk
pub const SECTOR: usize = 512;

/// Registers by offset from the base of the channel
pub const REG_DATA: u8 = 0;
pub const REG_ERROR: u8 = 1;
pub const REG_COUNT: u8 = 2;
pub const REG_LBA_LOW: u8 = 3;
pub const REG_LBA_MID: u8 = 4;
pub const REG_LBA_HIGH: u8 = 5;
pub const REG_DEVICE: u8 = 6;
pub const REG_STATUS: u8 = 7;

const BSY: u8 = 0x80;
const DRDY: u8 = 0x40;
const DSC: u8 = 0x10;
const DRQ: u8 = 0x08;
const ERR: u8 = 0x01;

/// Error register: command aborted, sector not found
const ABRT: u8 = 0x04;
const IDNF: u8 = 0x10;

/// Interrupt reason of ATAPI, in the sector count register
const REASON_COMMAND: u8 = 0x01;
const REASON_TO_HOST: u8 = 0x02;

/// Most sectors for READ/WRITE MULTIPLE
const MAX_MULTIPLE: u8 = 16;

/// Sectors that a drive has at a time for DMA
const DMA_BLOCK: u8 = 16;
/// Bytes of a CD that a drive has at a time for DMA
const DMA_CHUNK: usize = 0x8000;
/// Multiword DMA mode after a reset, as the BIOS sets it
const DMA_MODE: u8 = 2;
/// Ultra DMA mode after a reset, if the drive has it: 33 MB/s
const ULTRA_MODE: u8 = 2;

const COMMAND_NS: u64 = 20_000;
const SECTOR_NS: u64 = 40_000;

/// Shape of a hard disk
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiskGeometry {
    pub cylinders: u16,
    pub heads: u8,
    pub sectors: u8,
    /// Number of sectors that LBA addresses reach
    pub total: u32,
}

/// The hard disks' data
pub trait AtaHost {
    /// Fill `data` (whole sectors) from `lba`; false if it cannot be read
    fn read_sectors(&mut self, drive: usize, lba: u32, data: &mut [u8]) -> bool;
    fn write_sectors(&mut self, drive: usize, lba: u32, data: &[u8]) -> bool;
}

/// What is connected
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
enum Kind {
    #[default]
    None,
    Disk(DiskGeometry),
    Cdrom(Box<Cdrom>),
}

/// What happens after a delay, or when the buffer is used up
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
enum Work {
    #[default]
    None,
    /// End a command without data
    Complete,
    /// Get the next sectors for the host
    ReadDisk,
    /// Put the buffer on the disk
    WriteDisk,
    /// The buffer holds a command packet
    Packet,
    /// Give the host the next part of the answer to a packet
    PacketData,
    /// The buffer holds the data of a packet command
    PacketWrite,
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Drive {
    kind: Kind,
    status: u8,
    error: u8,
    features: u8,
    count: u8,
    lba: [u8; 3],
    device: u8,
    /// Data register: what the host reads or fills
    buffer: Vec<u8>,
    at: usize,
    /// The host fills the buffer
    writing: bool,
    /// When the buffer is used up
    after: Work,
    /// When the time is up
    pending: Work,
    delay_ns: u64,
    irq: bool,
    /// Sectors left of the command, and the next one
    left: u32,
    next: u32,
    /// Sectors per interrupt for this command, and as set
    block: u8,
    multiple: u8,
    /// Most bytes of a part of a packet command's data
    chunk: usize,
    /// The channel has a DMA controller
    has_dma: bool,
    /// Multiword DMA mode
    dma_mode: u8,
    /// It has Ultra DMA too
    #[serde(default)]
    has_ultra_dma: bool,
    /// Ultra DMA mode, in place of the multiword mode
    #[serde(default)]
    ultra_mode: Option<u8>,
    /// The data of this command moves with DMA
    is_dma: bool,
    /// Heads and sectors of the CHS translation
    heads: u8,
    sectors: u8,
}

/// Two drives and their registers
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct AtaChannel {
    drives: [Drive; 2],
    selected: usize,
    /// Device control: bit 1 = no interrupts, bit 2 = reset
    control: u8,
    has_dma: bool,
    #[serde(default)]
    has_ultra_dma: bool,
}

impl Drive {
    fn present(&self) -> bool {
        !matches!(self.kind, Kind::None)
    }

    /// The registers after a reset, by which drives are recognized
    fn signature(&mut self) {
        self.count = 1;
        self.device &= 0x10;
        self.lba = match self.kind {
            Kind::Cdrom(_) => [1, 0x14, 0xEB],
            _ => [1, 0, 0],
        };
    }

    fn reset(&mut self) {
        self.signature();
        self.error = 1;
        self.status = if matches!(self.kind, Kind::Disk(_)) {
            DRDY | DSC
        } else {
            0
        };
        self.stop();
        self.irq = false;
        self.multiple = 0;
        self.dma_mode = DMA_MODE;
        self.ultra_mode = self.has_ultra_dma.then_some(ULTRA_MODE);
        if let Kind::Disk(g) = self.kind {
            self.heads = g.heads;
            self.sectors = g.sectors;
        }
    }

    fn stop(&mut self) {
        self.buffer.clear();
        self.at = 0;
        self.after = Work::None;
        self.pending = Work::None;
        self.left = 0;
        self.is_dma = false;
    }

    fn wait(&mut self, work: Work, ns: u64) {
        self.status = (self.status | BSY) & !(DRQ | ERR);
        self.pending = work;
        self.delay_ns = ns;
    }

    fn complete(&mut self) {
        self.status = DRDY | DSC;
        self.irq = true;
    }

    fn fail(&mut self, error: u8) {
        self.stop();
        self.error = error;
        self.status = DRDY | DSC | ERR;
        self.irq = true;
    }

    /// Let the host read or fill the buffer
    fn transfer(&mut self, writing: bool, after: Work) {
        self.at = 0;
        self.writing = writing;
        self.after = after;
        self.status = DRDY | DSC | DRQ;
    }

    fn sector_address(&self) -> Option<u32> {
        let [low, mid, high] = self.lba;
        if self.device & 0x40 != 0 {
            return Some(u32::from_le_bytes([low, mid, high, self.device & 0x0F]));
        }
        let cylinder = u16::from_le_bytes([mid, high]) as u32;
        let head = (self.device & 0x0F) as u32;
        (low >= 1 && low <= self.sectors && head < self.heads as u32)
            .then(|| (cylinder * self.heads as u32 + head) * self.sectors as u32 + low as u32 - 1)
    }

    /// Show the address of `lba` in the registers
    fn set_sector_address(&mut self, lba: u32) {
        if self.device & 0x40 != 0 {
            let [a, b, c, d] = lba.to_le_bytes();
            self.lba = [a, b, c];
            self.device = self.device & 0xF0 | d & 0x0F;
            return;
        }
        let track = lba / self.sectors.max(1) as u32;
        let cylinder = (track / self.heads.max(1) as u32) as u16;
        let [low, high] = cylinder.to_le_bytes();
        self.lba = [(lba % self.sectors.max(1) as u32) as u8 + 1, low, high];
        self.device = self.device & 0xF0 | (track % self.heads.max(1) as u32) as u8;
    }

    /// Start a command that moves sectors. False if the address is wrong.
    fn start_sectors(&mut self, total: u32, block: u8) -> bool {
        let count = if self.count == 0 {
            256
        } else {
            self.count as u32
        };
        match self.sector_address() {
            Some(lba) if lba < total && count <= total - lba => {
                self.next = lba;
                self.left = count;
                self.block = block;
                true
            }
            _ => {
                self.fail(IDNF);
                false
            }
        }
    }

    fn block_sectors(&self) -> u32 {
        self.left.min(self.block.max(1) as u32)
    }

    fn command(&mut self, command: u8) {
        self.stop();
        self.irq = false;
        self.error = 0;
        self.status &= !(ERR | DRQ);
        match self.kind {
            Kind::None => {}
            Kind::Disk(geometry) => self.disk_command(command, geometry),
            Kind::Cdrom(_) => self.cdrom_command(command),
        }
    }

    fn disk_command(&mut self, command: u8, g: DiskGeometry) {
        match command {
            // READ SECTORS, READ MULTIPLE
            0x20 | 0x21 => {
                if self.start_sectors(g.total, 1) {
                    self.wait(Work::ReadDisk, COMMAND_NS);
                }
            }
            0xC4 if self.multiple != 0 => {
                if self.start_sectors(g.total, self.multiple) {
                    self.wait(Work::ReadDisk, COMMAND_NS);
                }
            }
            // WRITE SECTORS, WRITE MULTIPLE
            0x30 | 0x31 => {
                if self.start_sectors(g.total, 1) {
                    self.next_write();
                }
            }
            0xC5 if self.multiple != 0 => {
                if self.start_sectors(g.total, self.multiple) {
                    self.next_write();
                }
            }
            // READ DMA, WRITE DMA
            0xC8 | 0xC9 if self.has_dma => {
                if self.start_sectors(g.total, DMA_BLOCK) {
                    self.is_dma = true;
                    self.wait(Work::ReadDisk, COMMAND_NS);
                }
            }
            0xCA | 0xCB if self.has_dma => {
                if self.start_sectors(g.total, DMA_BLOCK) {
                    self.is_dma = true;
                    self.next_write();
                }
            }
            // READ VERIFY, SEEK
            0x40 | 0x41 => {
                if self.start_sectors(g.total, 1) {
                    self.set_sector_address(self.next + self.left - 1);
                    self.left = 0;
                    self.wait(Work::Complete, COMMAND_NS);
                }
            }
            0x70..=0x7F => match self.sector_address() {
                Some(lba) if lba < g.total => self.wait(Work::Complete, COMMAND_NS),
                _ => self.fail(IDNF),
            },
            // RECALIBRATE
            0x10..=0x1F => self.wait(Work::Complete, COMMAND_NS),
            // INITIALIZE DEVICE PARAMETERS
            0x91 => {
                self.heads = (self.device & 0x0F) + 1;
                self.sectors = self.count;
                self.wait(Work::Complete, COMMAND_NS);
            }
            0xC6 => {
                if self.count <= MAX_MULTIPLE && (self.count == 0 || self.count.is_power_of_two()) {
                    self.multiple = self.count;
                    self.wait(Work::Complete, COMMAND_NS);
                } else {
                    self.fail(ABRT);
                }
            }
            0xEC => {
                self.buffer = self.identify_disk(g);
                self.transfer(false, Work::None);
                self.irq = true;
            }
            _ => self.common_command(command),
        }
    }

    /// Commands that all drives have
    fn common_command(&mut self, command: u8) {
        match command {
            // Power management; CHECK POWER MODE answers "active"
            0x94..=0x99 | 0xE0..=0xE3 | 0xE5 | 0xE6 => {
                if matches!(command, 0x98 | 0xE5) {
                    self.count = 0xFF;
                }
                self.wait(Work::Complete, COMMAND_NS);
            }
            // FLUSH CACHE
            0xE7 => self.wait(Work::Complete, COMMAND_NS),
            // SET FEATURES: write cache, read ahead, PIO transfer modes
            0xEF => match (self.features, self.count) {
                (0x02 | 0x82 | 0x55 | 0xAA | 0x66 | 0xCC, _) | (0x03, 0x00..=0x0C) => {
                    self.wait(Work::Complete, COMMAND_NS)
                }
                // Multiword DMA modes
                (0x03, 0x20..=0x22) if self.has_dma => {
                    self.dma_mode = self.count & 7;
                    self.ultra_mode = None;
                    self.wait(Work::Complete, COMMAND_NS)
                }
                (0x03, 0x40..=0x42) if self.has_ultra_dma => {
                    self.ultra_mode = Some(self.count & 7);
                    self.wait(Work::Complete, COMMAND_NS)
                }
                _ => self.fail(ABRT),
            },
            _ => self.fail(ABRT),
        }
    }

    fn cdrom_command(&mut self, command: u8) {
        match command {
            // DEVICE RESET ends without an interrupt
            0x08 => {
                self.reset();
            }
            0xA0 => {
                // The host says how many bytes it takes at a time. The
                // registers later return the size of each part.
                self.chunk = match u16::from_le_bytes([self.lba[1], self.lba[2]]) {
                    0 | 0xFFFF => 0xFFFE,
                    n => (n & !1).max(2) as usize,
                };
                if self.has_dma && self.features & 1 != 0 {
                    self.is_dma = true;
                    self.chunk = DMA_CHUNK;
                }
                self.count = REASON_COMMAND;
                self.buffer = vec![0; atapi::PACKET_SIZE];
                self.transfer(true, Work::Packet);
            }
            0xA1 => {
                self.buffer = self.identify_cdrom();
                // Some drivers use one routine for this and for packets
                self.set_byte_count(self.buffer.len());
                self.transfer(false, Work::None);
                self.irq = true;
            }
            // IDENTIFY DEVICE and READ SECTORS are how a host finds out that
            // this is not a hard disk
            0xEC | 0x20 | 0x21 => {
                self.signature();
                self.fail(ABRT);
            }
            _ => self.common_command(command),
        }
    }

    fn next_write(&mut self) {
        self.buffer = vec![0; self.block_sectors() as usize * SECTOR];
        self.transfer(true, Work::WriteDisk);
    }

    /// The last byte of the buffer has been moved
    fn buffer_done(&mut self) {
        self.status &= !DRQ;
        match std::mem::take(&mut self.after) {
            Work::None => {}
            Work::Packet => self.wait(Work::Packet, COMMAND_NS),
            Work::PacketData => {
                let ns = match &self.kind {
                    Kind::Cdrom(cd) => cd.next_data_ns(),
                    _ => 0,
                };
                self.wait(Work::PacketData, ns.max(5_000));
            }
            Work::Complete => self.wait(Work::Complete, 0),
            work => {
                let sectors = (self.buffer.len() / SECTOR) as u64;
                self.wait(work, sectors.max(1) * SECTOR_NS);
            }
        }
    }

    fn work(&mut self, number: usize, host: &mut dyn AtaHost) {
        self.status &= !BSY;
        match std::mem::take(&mut self.pending) {
            Work::None => {}
            Work::Complete => self.complete(),
            Work::ReadDisk => {
                let n = self.block_sectors();
                self.buffer = vec![0; n as usize * SECTOR];
                if !host.read_sectors(number, self.next, &mut self.buffer) {
                    return self.fail(IDNF);
                }
                self.next += n;
                self.left -= n;
                self.set_sector_address(self.next - 1);
                self.count = self.left as u8;
                let after = match (self.left, self.is_dma) {
                    (0, false) => Work::None,
                    // The interrupt comes when the data has been moved
                    (0, true) => Work::Complete,
                    _ => Work::ReadDisk,
                };
                self.transfer(false, after);
                self.irq = !self.is_dma;
            }
            Work::WriteDisk => {
                if !host.write_sectors(number, self.next, &self.buffer) {
                    return self.fail(IDNF);
                }
                let n = (self.buffer.len() / SECTOR) as u32;
                self.next += n;
                self.left -= n;
                self.set_sector_address(self.next - 1);
                self.count = self.left as u8;
                if self.left == 0 {
                    self.status = DRDY | DSC;
                } else {
                    self.next_write();
                }
                self.irq = self.left == 0 || !self.is_dma;
            }
            Work::Packet => {
                let packet = std::mem::take(&mut self.buffer);
                let result = match &mut self.kind {
                    Kind::Cdrom(cd) => cd.execute(&packet),
                    _ => Execution::Done,
                };
                self.packet_result(result);
            }
            Work::PacketWrite => {
                let data = std::mem::take(&mut self.buffer);
                let result = match &mut self.kind {
                    Kind::Cdrom(cd) => cd.receive(&data),
                    _ => Execution::Done,
                };
                self.packet_result(result);
            }
            Work::PacketData => self.packet_result(Execution::Data),
        }
    }

    fn packet_result(&mut self, result: Execution) {
        match result {
            Execution::Wait(ns) => self.wait(Work::PacketData, ns),
            Execution::Data => {
                let Kind::Cdrom(cd) = &mut self.kind else {
                    return;
                };
                match cd.take_data(self.chunk) {
                    Ok(data) if data.is_empty() => self.packet_end(None),
                    Ok(data) => {
                        self.set_byte_count(data.len());
                        self.count = REASON_TO_HOST;
                        self.buffer = data;
                        self.transfer(false, Work::PacketData);
                        self.irq = !self.is_dma;
                    }
                    Err(key) => self.packet_end(Some(key)),
                }
            }
            Execution::Receive(size) => {
                self.set_byte_count(size);
                self.count = 0;
                self.buffer = vec![0; size];
                self.transfer(true, Work::PacketWrite);
                self.irq = !self.is_dma;
            }
            Execution::Done => self.packet_end(None),
            Execution::Failed(key) => self.packet_end(Some(key)),
        }
    }

    fn set_byte_count(&mut self, n: usize) {
        [self.lba[1], self.lba[2]] = (n as u16).to_le_bytes();
    }

    fn packet_end(&mut self, sense_key: Option<u8>) {
        self.stop();
        self.count = REASON_COMMAND | REASON_TO_HOST;
        self.status = DRDY | DSC;
        if let Some(key) = sense_key {
            self.error = key << 4 | ABRT;
            self.status |= ERR;
        }
        self.irq = true;
    }

    fn identify_disk(&self, g: DiskGeometry) -> Vec<u8> {
        let mut w = [0u16; 256];
        w[0] = 0x0040; // fixed drive
        w[1] = g.cylinders;
        w[3] = g.heads as u16;
        w[6] = g.sectors as u16;
        // Windows XP takes two disks with the same model and serial number for one, and
        // does not start the second. The first keeps its number: Windows knows it by that.
        let is_second = self.device & 0x10 != 0;
        let serial = if is_second { "HEMU0003" } else { "HEMU0001" };
        put_text(&mut w[10..20], serial);
        w[21] = 512; // buffer of 256 KB
        put_text(&mut w[23..27], "1.0");
        put_text(&mut w[27..47], "HEMULATOR HARD DISK");
        w[47] = 0x8000 | MAX_MULTIPLE as u16;
        w[49] = 0x0A00; // LBA, IORDY
        w[51] = 0x0200; // PIO mode 2 timing
        w[53] = 0x0003;
        let (heads, sectors) = (self.heads.max(1) as u32, self.sectors.max(1) as u32);
        let cylinders = (g.total / (heads * sectors)).min(0xFFFF);
        w[54] = cylinders as u16;
        w[55] = heads as u16;
        w[56] = sectors as u16;
        let capacity = cylinders * heads * sectors;
        w[57] = capacity as u16;
        w[58] = (capacity >> 16) as u16;
        if self.multiple != 0 {
            w[59] = 0x0100 | self.multiple as u16;
        }
        w[60] = g.total as u16;
        w[61] = (g.total >> 16) as u16;
        w[64] = 0x0003; // PIO modes 3 and 4
        w[67] = 120;
        w[68] = 120;
        w[80] = 0x000E; // ATA-1 to ATA-3
        self.identify_dma(&mut w);
        to_bytes(&w)
    }

    /// What drives say about DMA
    fn identify_dma(&self, w: &mut [u16; 256]) {
        if self.has_dma {
            w[49] |= 0x0100;
            w[53] |= 0x0002;
            // Multiword modes 0 to 2, and the one that is set
            w[63] = 0x0007;
            if self.ultra_mode.is_none() {
                w[63] |= 0x0100 << self.dma_mode;
            }
            w[65] = 120;
            w[66] = 120;
        }
        if self.has_ultra_dma {
            // ATA-4, which brought modes 0 to 2
            w[53] |= 0x0004;
            w[80] |= 0x0010;
            w[88] = 0x0007 | self.ultra_mode.map_or(0, |mode| 0x0100 << mode);
        }
    }

    fn identify_cdrom(&self) -> Vec<u8> {
        let mut w = [0u16; 256];
        // CD-ROM, removable, DRQ within 50 us of PACKET, 12-byte packets
        w[0] = 0x85C0;
        put_text(&mut w[10..20], "HEMU0002");
        put_text(&mut w[23..27], "1.0");
        put_text(&mut w[27..47], "HEMULATOR CD-ROM");
        w[49] = 0x0A00;
        w[51] = 0x0200;
        w[53] = 0x0002;
        w[64] = 0x0003;
        w[67] = 120;
        w[68] = 120;
        w[80] = 0x000E;
        self.identify_dma(&mut w);
        to_bytes(&w)
    }
}

/// Text in IDENTIFY data: the first character is in the high byte
fn put_text(words: &mut [u16], text: &str) {
    let mut bytes = text.bytes().chain(std::iter::repeat(b' '));
    for word in words {
        *word = u16::from_be_bytes([bytes.next().unwrap_or(0), bytes.next().unwrap_or(0)]);
    }
}

fn to_bytes(words: &[u16; 256]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

impl AtaChannel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the channel has a DMA controller, which the drives then support
    pub fn set_dma(&mut self, has_dma: bool) {
        self.has_dma = has_dma;
        for drive in &mut self.drives {
            drive.has_dma = has_dma;
        }
    }

    /// Whether that controller has Ultra DMA. After [`Self::set_dma`]
    pub fn set_ultra_dma(&mut self, has_ultra_dma: bool) {
        self.has_ultra_dma = has_ultra_dma;
        for drive in &mut self.drives {
            drive.has_ultra_dma = has_ultra_dma;
            drive.ultra_mode = has_ultra_dma.then_some(ULTRA_MODE);
        }
    }

    /// Whether the drive waits for the DMA controller: to move data to the memory
    /// (true) or from it
    pub fn dma_request(&self) -> Option<bool> {
        let drive = self.drive();
        (drive.is_dma && drive.status & DRQ != 0 && drive.after != Work::Packet)
            .then_some(!drive.writing)
    }

    /// The next data that the DMA controller reads or fills, at most `limit` bytes.
    /// [`Self::dma_moved`] follows.
    fn dma_data(&mut self, limit: usize) -> &mut [u8] {
        let drive = &mut self.drives[self.selected];
        let end = drive.buffer.len().min(drive.at + limit);
        &mut drive.buffer[drive.at..end]
    }

    fn dma_moved(&mut self, n: usize) {
        let drive = &mut self.drives[self.selected];
        drive.at += n;
        if drive.at >= drive.buffer.len() {
            drive.buffer_done();
        }
    }

    /// Connect a hard disk, or remove the drive
    pub fn set_disk(&mut self, drive: usize, geometry: Option<DiskGeometry>) {
        self.drives[drive] = Drive {
            kind: geometry.map_or(Kind::None, Kind::Disk),
            has_dma: self.has_dma,
            has_ultra_dma: self.has_ultra_dma,
            ..Drive::default()
        };
        self.drives[drive].reset();
    }

    /// Connect a CD-ROM drive
    pub fn set_cdrom(&mut self, drive: usize) {
        self.drives[drive] = Drive {
            kind: Kind::Cdrom(Box::default()),
            has_dma: self.has_dma,
            has_ultra_dma: self.has_ultra_dma,
            ..Drive::default()
        };
        self.drives[drive].reset();
    }

    pub fn cdrom(&self, drive: usize) -> Option<&Cdrom> {
        match &self.drives[drive].kind {
            Kind::Cdrom(cd) => Some(cd),
            _ => None,
        }
    }

    pub fn cdrom_mut(&mut self, drive: usize) -> Option<&mut Cdrom> {
        match &mut self.drives[drive].kind {
            Kind::Cdrom(cd) => Some(cd),
            _ => None,
        }
    }

    /// RESET# of the bus
    pub fn reset(&mut self) {
        self.control = 0;
        self.selected = 0;
        for drive in &mut self.drives {
            drive.device = 0;
            drive.reset();
            if let Kind::Cdrom(cd) = &mut drive.kind {
                cd.reset();
            }
        }
    }

    /// The interrupt request line
    pub fn irq(&self) -> bool {
        self.control & 0x02 == 0 && self.drives[self.selected].irq
    }

    fn drive(&self) -> &Drive {
        &self.drives[self.selected]
    }

    /// Drive 0 answers for a missing drive 1
    fn answering(&self) -> Option<&Drive> {
        let drive = self.drive();
        if drive.present() {
            return Some(drive);
        }
        None
    }

    /// The status register; reading it at [`REG_STATUS`] also ends the
    /// interrupt
    pub fn alternate_status(&self) -> u8 {
        match self.answering() {
            Some(drive) if self.control & 0x04 == 0 => drive.status,
            Some(_) => BSY,
            None if self.drives.iter().any(|d| d.present()) => 0,
            None => 0xFF,
        }
    }

    /// Read a register. The data register is read with
    /// [`AtaChannel::read_data`].
    pub fn read(&mut self, register: u8) -> u8 {
        if register == REG_DATA {
            return self.read_data() as u8;
        }
        let status = self.alternate_status();
        if register == REG_STATUS {
            self.drives[self.selected].irq = false;
            return status;
        }
        if !self.drives.iter().any(|d| d.present()) {
            return 0xFF;
        }
        let drive = self.drive();
        match register {
            REG_ERROR => drive.error,
            REG_COUNT => drive.count,
            REG_DEVICE => drive.device & 0x5F | 0xA0,
            r => drive.lba[(r - REG_LBA_LOW) as usize % 3],
        }
    }

    pub fn write(&mut self, register: u8, v: u8) {
        if register == REG_DATA {
            return self.write_data(v as u16);
        }
        if register == REG_STATUS {
            if self.control & 0x04 != 0 {
                return;
            }
            // EXECUTE DEVICE DIAGNOSTIC is for both drives
            if v == 0x90 {
                self.selected = 0;
                for drive in &mut self.drives {
                    drive.device &= !0x10;
                    drive.reset();
                }
                self.drives[0].irq = self.drives[0].present();
                return;
            }
            let drive = &mut self.drives[self.selected];
            if drive.status & BSY == 0 || (v == 0x08 && matches!(drive.kind, Kind::Cdrom(_))) {
                drive.command(v);
            }
            return;
        }
        if register == REG_DEVICE {
            self.selected = (v >> 4 & 1) as usize;
        }
        for drive in &mut self.drives {
            if drive.status & (BSY | DRQ) != 0 && register != REG_DEVICE {
                continue;
            }
            match register {
                REG_ERROR => drive.features = v,
                REG_COUNT => drive.count = v,
                REG_DEVICE => drive.device = v,
                r => drive.lba[(r - REG_LBA_LOW) as usize % 3] = v,
            }
        }
    }

    /// The device control register
    pub fn write_control(&mut self, v: u8) {
        let released = self.control & 0x04 != 0 && v & 0x04 == 0;
        self.control = v;
        if released {
            self.selected = 0;
            for drive in &mut self.drives {
                drive.device = 0;
                drive.reset();
            }
        }
    }

    /// Read the 16-bit data register
    pub fn read_data(&mut self) -> u16 {
        let drive = &mut self.drives[self.selected];
        if drive.status & DRQ == 0 || drive.writing {
            return if drive.present() { 0 } else { 0xFFFF };
        }
        let byte = |i: usize| drive.buffer.get(i).copied().unwrap_or(0);
        let v = u16::from_le_bytes([byte(drive.at), byte(drive.at + 1)]);
        drive.at += 2;
        if drive.at >= drive.buffer.len() {
            drive.buffer_done();
        }
        v
    }

    /// Whether the next word of [`Self::read_data`] or [`Self::write_data`] is neither the
    /// first nor the last of its block: it changes nothing but the place in the block.
    pub fn is_within_block(&self) -> bool {
        let drive = &self.drives[self.selected];
        drive.status & DRQ != 0 && drive.at > 0 && drive.at + 2 < drive.buffer.len()
    }

    pub fn write_data(&mut self, v: u16) {
        let drive = &mut self.drives[self.selected];
        if drive.status & DRQ == 0 || !drive.writing {
            return;
        }
        for byte in v.to_le_bytes() {
            if let Some(to) = drive.buffer.get_mut(drive.at) {
                *to = byte;
            }
            drive.at += 1;
        }
        if drive.at >= drive.buffer.len() {
            drive.buffer_done();
        }
    }

    /// Whether time has to pass for a drive ([`AtaChannel::advance`])
    pub fn busy(&self) -> bool {
        self.drives
            .iter()
            .any(|d| d.pending != Work::None || matches!(&d.kind, Kind::Cdrom(cd) if cd.busy()))
    }

    pub fn advance(&mut self, ns: u64, host: &mut dyn AtaHost) {
        for (number, drive) in self.drives.iter_mut().enumerate() {
            if let Kind::Cdrom(cd) = &mut drive.kind {
                cd.advance(ns);
            }
            if drive.pending != Work::None {
                if drive.delay_ns > ns {
                    drive.delay_ns -= ns;
                } else {
                    drive.delay_ns = 0;
                    drive.work(number, host);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;

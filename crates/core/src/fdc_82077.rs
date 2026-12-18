//! Intel 82077AA floppy disk controller (PC/AT mode)
//!
//! The controller sits at eight I/O ports (3F0h-3F7h on the PC):
//! - +2 DOR: drive select, reset (bit 2 low), DMA/IRQ gate, motor enables
//! - +4 MSR (read): RQM, DIO, non-DMA execution, busy, drive seeking bits;
//!   DSR (write): software reset and data rate
//! - +5 FIFO: command, execution (non-DMA) and result bytes
//! - +7 DIR (read): disk change; CCR (write): data rate
//!
//! Commands: READ DATA, READ DELETED DATA, WRITE DATA, WRITE DELETED DATA,
//! READ TRACK, VERIFY, FORMAT TRACK, READ ID, RECALIBRATE, SEEK (absolute
//! and relative), SENSE INTERRUPT STATUS, SENSE DRIVE STATUS, SPECIFY,
//! CONFIGURE, VERSION, DUMPREG, LOCK and PERPENDICULAR MODE. Scan commands
//! and undefined opcodes return ST0 = 80h (invalid command).
//!
//! Data moves by DMA (channel given to [`FdcHost::dma_transfer`]) or, after
//! SPECIFY with ND = 1, through the FIFO with the IRQ line signalling each
//! byte. Media are reached through [`FdcHost`], so the system keeps one
//! copy of each disk image. Commands finish after a short delay advanced by
//! [`Fdc82077::advance`], then raise the interrupt (when DOR bit 3 is set).
//!
//! References: Intel 82077AA CHMOS Single-Chip Floppy Disk Controller
//! datasheet (1994), sections 5-8 (registers, command set, result phase
//! sector/head/cylinder rules); OSDev wiki "Floppy Disk Controller".

/// Sector size code 2 = 512 bytes (the only size the PC media use)
const SECTOR: usize = 512;

/// Disk geometry of a drive's medium
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FloppyGeometry {
    pub cylinders: u8,
    pub heads: u8,
    pub sectors: u8,
}

/// What the controller needs from the system: the media in the drives and
/// a DMA channel.
pub trait FdcHost {
    /// Geometry of the disk in `drive` (0-3); `None` if the drive is empty
    fn geometry(&self, drive: u8) -> Option<FloppyGeometry>;
    /// Read one sector into `buf`; false if it does not exist
    fn read_sector(&mut self, drive: u8, c: u8, h: u8, s: u8, buf: &mut [u8]) -> bool;
    /// Write one sector; false if it does not exist or is protected
    fn write_sector(&mut self, drive: u8, c: u8, h: u8, s: u8, data: &[u8]) -> bool;
    /// The disk in `drive` is write protected
    fn write_protected(&self, _drive: u8) -> bool {
        false
    }
    /// Move bytes over the floppy DMA channel. `to_memory` true moves
    /// `buf` into memory (device to memory), false fills `buf` from memory.
    /// Returns the bytes moved before terminal count stopped the channel
    /// (and whether TC was reached); `None` if the channel is not ready.
    fn dma_transfer(&mut self, buf: &mut [u8], to_memory: bool) -> Option<(usize, bool)>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Command,
    /// Waiting for the drive/data (timer running)
    Busy,
    /// Non-DMA execution: bytes move through the FIFO
    PioRead,
    PioWrite,
    Result,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Read,
    Write,
    Verify,
    ReadTrack,
    Format,
    ReadId,
}

/// The 82077AA controller
#[derive(Debug, Clone)]
pub struct Fdc82077 {
    dor: u8,
    data_rate: u8,
    phase: Phase,
    command: Vec<u8>,
    result: Vec<u8>,
    result_pos: usize,
    /// Present cylinder number per drive
    pcn: [u8; 4],
    /// Disk change line per drive (set on media change, cleared by a step)
    disk_changed: [bool; 4],
    /// Interrupt request pending
    irq: bool,
    /// SENSE INTERRUPT results owed after a reset (polling)
    reset_sense: u8,
    /// Seek/recalibrate completions waiting for SENSE INTERRUPT
    seek_done: Vec<(u8, bool)>,
    /// SPECIFY: step rate, head unload, head load, non-DMA
    specify: [u8; 2],
    non_dma: bool,
    /// CONFIGURE: implied seek, FIFO disable, polling disable, threshold
    config: u8,
    pretrk: u8,
    lock: bool,
    perpendicular: u8,
    /// Drives seeking: target cylinder, recalibrate, time left
    seeking: [Option<(u8, bool, u64)>; 4],
    /// Pending operation and the time left before it runs
    pending: Option<Op>,
    delay_ns: u64,
    /// Non-DMA transfer buffer
    pio: Vec<u8>,
    pio_pos: usize,
    /// Transfer position: cylinder, head, sector of the next sector
    pos: (u8, u8, u8),
}

impl Default for Fdc82077 {
    fn default() -> Self {
        Self::new()
    }
}

impl Fdc82077 {
    pub fn new() -> Self {
        let mut f = Self {
            dor: 0x0C,
            data_rate: 0,
            phase: Phase::Command,
            command: Vec::new(),
            result: Vec::new(),
            result_pos: 0,
            pcn: [0; 4],
            disk_changed: [true; 4],
            irq: false,
            reset_sense: 0,
            seek_done: Vec::new(),
            specify: [0; 2],
            non_dma: false,
            config: 0x20,
            pretrk: 0,
            lock: false,
            perpendicular: 0,
            seeking: [None; 4],
            pending: None,
            delay_ns: 0,
            pio: Vec::new(),
            pio_pos: 0,
            pos: (0, 0, 1),
        };
        f.reset();
        f
    }

    /// Controller reset (DOR bit 2 low or DSR bit 7)
    fn reset(&mut self) {
        self.phase = Phase::Command;
        self.command.clear();
        self.result.clear();
        self.pending = None;
        self.seeking = [None; 4];
        self.seek_done.clear();
        self.non_dma = false;
        if !self.lock {
            self.config = 0x20;
            self.pretrk = 0;
        }
        self.perpendicular &= 0x7C;
    }

    /// Leaving reset raises an interrupt and owes four polling results
    fn end_reset(&mut self) {
        self.reset();
        self.reset_sense = 4;
        self.irq = true;
    }

    /// A seek or command is waiting for time to pass ([`Self::advance`])
    pub fn busy(&self) -> bool {
        self.pending.is_some() || self.seeking.iter().any(|s| s.is_some())
    }

    /// Interrupt line (gated by DOR bit 3)
    pub fn irq(&self) -> bool {
        let pio_req = matches!(self.phase, Phase::PioRead | Phase::PioWrite);
        (self.irq || pio_req) && self.dor & 0x08 != 0
    }

    /// The medium in `drive` was inserted or removed
    pub fn media_changed(&mut self, drive: u8) {
        self.disk_changed[(drive & 3) as usize] = true;
    }

    fn selected(&self) -> usize {
        (self.dor & 3) as usize
    }

    fn msr(&self) -> u8 {
        let mut v = 0;
        match self.phase {
            Phase::Command => v |= 0x80,
            Phase::Busy => v |= 0x10,
            Phase::PioRead => v |= 0x80 | 0x40 | 0x20 | 0x10,
            Phase::PioWrite => v |= 0x80 | 0x20 | 0x10,
            Phase::Result => v |= 0x80 | 0x40 | 0x10,
        }
        if self.phase == Phase::Command && !self.command.is_empty() {
            v |= 0x10;
        }
        // Drive busy bits while a drive seeks
        for (i, s) in self.seeking.iter().enumerate() {
            if s.is_some() {
                v |= 1 << i;
            }
        }
        v
    }

    /// Read port offset `reg` (0-7 from the base)
    pub fn read(&mut self, reg: u8) -> u8 {
        match reg & 7 {
            2 => self.dor,
            3 => 0,
            4 => self.msr(),
            5 => self.read_fifo(),
            7 => {
                // DIR: disk change of the selected drive
                if self.disk_changed[self.selected()] {
                    0x80
                } else {
                    0
                }
            }
            _ => 0xFF,
        }
    }

    /// Write port offset `reg` (0-7 from the base)
    pub fn write(&mut self, reg: u8, value: u8) {
        match reg & 7 {
            2 => {
                let was_reset = self.dor & 0x04 == 0;
                self.dor = value;
                if value & 0x04 == 0 {
                    self.reset();
                    self.irq = false;
                } else if was_reset {
                    self.end_reset();
                }
            }
            4 => {
                self.data_rate = value & 3;
                if value & 0x80 != 0 {
                    self.end_reset();
                }
            }
            5 => self.write_fifo(value),
            7 => self.data_rate = value & 3,
            _ => {}
        }
    }

    fn read_fifo(&mut self) -> u8 {
        match self.phase {
            Phase::Result => {
                self.irq = false;
                let v = self.result.get(self.result_pos).copied().unwrap_or(0);
                self.result_pos += 1;
                if self.result_pos >= self.result.len() {
                    self.phase = Phase::Command;
                    self.result.clear();
                }
                v
            }
            Phase::PioRead => {
                let v = self.pio.get(self.pio_pos).copied().unwrap_or(0);
                self.pio_pos += 1;
                if self.pio_pos >= self.pio.len() {
                    self.finish_pio();
                }
                v
            }
            _ => 0,
        }
    }

    fn write_fifo(&mut self, value: u8) {
        match self.phase {
            Phase::Command => {
                self.command.push(value);
                if self.command.len() >= command_length(self.command[0]) {
                    self.start_command();
                }
            }
            Phase::PioWrite => {
                if self.pio_pos < self.pio.len() {
                    self.pio[self.pio_pos] = value;
                    self.pio_pos += 1;
                }
                if self.pio_pos >= self.pio.len() {
                    self.begin(Op::Write, 10_000);
                }
            }
            _ => {}
        }
    }

    fn set_result(&mut self, bytes: &[u8], irq: bool) {
        self.result = bytes.to_vec();
        self.result_pos = 0;
        self.phase = Phase::Result;
        self.command.clear();
        if irq {
            self.irq = true;
        }
    }

    fn start_command(&mut self) {
        let cmd = self.command[0];
        self.irq = false;
        match cmd & 0x1F {
            0x03 => {
                // SPECIFY
                self.specify = [self.command[1], self.command[2]];
                self.non_dma = self.command[2] & 1 != 0;
                self.command.clear();
            }
            0x04 => {
                // SENSE DRIVE STATUS
                let st3 = self.st3(self.command[1]);
                self.set_result(&[st3], false);
            }
            0x07 => self.begin_seek(true),
            0x08 => {
                // SENSE INTERRUPT STATUS
                if self.reset_sense > 0 {
                    let drive = 4 - self.reset_sense;
                    self.reset_sense -= 1;
                    let pcn = self.pcn[drive as usize];
                    self.set_result(&[0xC0 | drive, pcn], false);
                } else if !self.seek_done.is_empty() {
                    let (drive, ok) = self.seek_done.remove(0);
                    let st0 = if ok { 0x20 } else { 0x70 } | drive;
                    let pcn = self.pcn[drive as usize];
                    self.set_result(&[st0, pcn], false);
                } else {
                    self.set_result(&[0x80], false);
                }
            }
            0x0F => self.begin_seek(false),
            0x0A => self.begin(Op::ReadId, 100_000),
            0x06 | 0x0C => self.begin(Op::Read, 100_000),
            0x05 | 0x09 => self.begin(Op::Write, 100_000),
            0x02 => self.begin(Op::ReadTrack, 100_000),
            0x16 => self.begin(Op::Verify, 100_000),
            0x0D => self.begin(Op::Format, 100_000),
            0x10 if cmd == 0x10 => self.set_result(&[0x90], false),
            0x0E if cmd == 0x0E => {
                // DUMPREG
                let r = [
                    self.pcn[0],
                    self.pcn[1],
                    self.pcn[2],
                    self.pcn[3],
                    self.specify[0],
                    self.specify[1],
                    self.command.get(6).copied().unwrap_or(0),
                    (self.lock as u8) << 7 | self.perpendicular & 0x7F,
                    self.config,
                    self.pretrk,
                ];
                self.set_result(&r, false);
            }
            0x13 if cmd == 0x13 => {
                // CONFIGURE
                self.config = self.command[2];
                self.pretrk = self.command[3];
                self.command.clear();
            }
            0x14 => {
                // LOCK (bit 7 of the opcode sets/clears)
                self.lock = cmd & 0x80 != 0;
                self.set_result(&[(self.lock as u8) << 4], false);
            }
            0x12 if cmd == 0x12 => {
                self.perpendicular = self.command[1];
                self.command.clear();
            }
            _ => self.set_result(&[0x80], false),
        }
    }

    fn begin(&mut self, op: Op, delay_ns: u64) {
        self.pending = Some(op);
        self.delay_ns = delay_ns;
        self.phase = Phase::Busy;
    }

    /// SEEK / RECALIBRATE: the drive steps while the controller accepts
    /// further commands; completion queues a SENSE INTERRUPT result
    fn begin_seek(&mut self, recalibrate: bool) {
        let drive = self.command[1] & 3;
        let p = self.pcn[drive as usize];
        let target = if recalibrate {
            0
        } else if self.command[0] & 0x80 != 0 {
            // Relative seek: bit 6 = direction (1 = inward)
            let n = self.command[2];
            if self.command[0] & 0x40 != 0 {
                p.saturating_add(n)
            } else {
                p.saturating_sub(n)
            }
        } else {
            self.command[2]
        };
        // Step rate from SPECIFY (SRT, 500 kb/s: 16 - SRT ms per step)
        let step_ns = (16 - (self.specify[0] >> 4) as u64) * 1_000_000;
        let steps = (target as i32 - p as i32).unsigned_abs() as u64;
        let steps = if recalibrate { steps.max(1) } else { steps };
        self.seeking[drive as usize] = Some((target, recalibrate, (steps * step_ns).max(100_000)));
        self.command.clear();
    }

    fn st3(&self, ds: u8) -> u8 {
        let drive = ds & 3;
        // Two-sided, ready, track 0, write protect
        let mut v = 0x28 | (ds & 0x07);
        if self.pcn[drive as usize] == 0 {
            v |= 0x10;
        }
        v
    }

    /// Advance time; finishes seeks and runs a pending command when its
    /// delay has passed
    pub fn advance(&mut self, ns: u64, host: &mut dyn FdcHost) {
        for drive in 0..4 {
            let Some((target, recal, left)) = self.seeking[drive] else {
                continue;
            };
            if left > ns {
                self.seeking[drive] = Some((target, recal, left - ns));
                continue;
            }
            self.seeking[drive] = None;
            // A step pulse with a disk present clears the disk change line
            if host.geometry(drive as u8).is_some() && (recal || target != self.pcn[drive]) {
                self.disk_changed[drive] = false;
            }
            self.pcn[drive] = target;
            self.seek_done.push((drive as u8, true));
            self.irq = true;
        }
        if self.pending.is_none() || self.phase != Phase::Busy {
            return;
        }
        if self.delay_ns > ns {
            self.delay_ns -= ns;
            return;
        }
        self.delay_ns = 0;
        let op = self.pending.take().unwrap();
        self.execute(op, host);
    }

    fn execute(&mut self, op: Op, host: &mut dyn FdcHost) {
        let c = self.command.clone();
        match op {
            Op::ReadId => {
                let drive = c[1] & 3;
                let head = (c[1] >> 2) & 1;
                let st0 = drive | head << 2;
                match host.geometry(drive) {
                    Some(_) => {
                        let cyl = self.pcn[drive as usize];
                        self.set_result(&[st0, 0, 0, cyl, head, 1, 2], true);
                    }
                    None => self.set_result(&[0x40 | st0, 0x01, 0, 0, head, 1, 2], true),
                }
            }
            Op::Write if !self.pio.is_empty() => {
                // Non-DMA write: the sector arrived through the FIFO
                self.finish_pio_write(host);
            }
            Op::Read | Op::Write | Op::Verify | Op::ReadTrack => self.transfer(op, host),
            Op::Format => self.format(host),
        }
    }

    /// Run a read/write/verify through DMA, or set up a non-DMA transfer
    fn transfer(&mut self, op: Op, host: &mut dyn FdcHost) {
        let c = self.command.clone();
        let mt = c[0] & 0x80 != 0;
        let drive = c[1] & 3;
        let head = (c[1] >> 2) & 1;
        let (cyl, h, r, n, eot) = (c[2], c[3], c[4], c[5], c[6]);
        let st0_base = drive | head << 2;
        let Some(geo) = host.geometry(drive) else {
            // No medium: the drive never finds an address mark
            self.set_result(&[0x40 | st0_base, 0x01, 0x00, cyl, h, r, n], true);
            return;
        };
        if op == Op::Write && host.write_protected(drive) {
            self.set_result(&[0x40 | st0_base, 0x02, 0x00, cyl, h, r, n], true);
            return;
        }
        let phys_cyl = self.pcn[drive as usize];
        let mut sector = if op == Op::ReadTrack { 1 } else { r };
        let mut cur_head = head;
        let mut buf = vec![0u8; SECTOR];
        let mut st1 = 0u8;
        let mut st2 = 0u8;
        let mut tc = false;
        if self.non_dma {
            // Non-DMA: run one sector at a time through the FIFO
            if n != 2 || cyl != phys_cyl || sector == 0 || sector > geo.sectors || head >= geo.heads
            {
                self.set_result(&[0x40 | st0_base, 0x04, 0x00, cyl, h, r, n], true);
                return;
            }
            self.pos = (cyl, h, sector);
            if op == Op::Write {
                self.pio = vec![0; SECTOR];
                self.pio_pos = 0;
                self.phase = Phase::PioWrite;
            } else {
                let ok = host.read_sector(drive, phys_cyl, cur_head, sector, &mut buf);
                if !ok {
                    self.set_result(&[0x40 | st0_base, 0x04, 0x00, cyl, h, r, n], true);
                    return;
                }
                self.pio = buf;
                self.pio_pos = 0;
                self.phase = Phase::PioRead;
            }
            return;
        }
        loop {
            if n != 2
                || cyl != phys_cyl
                || sector == 0
                || sector > geo.sectors
                || cur_head >= geo.heads
            {
                // No data: the ID was not found on this track
                st1 |= 0x04;
                if cyl != phys_cyl {
                    st2 |= 0x10;
                }
                break;
            }
            let moved = match op {
                Op::Write => match host.dma_transfer(&mut buf, false) {
                    Some((k, t)) => {
                        tc = t;
                        if k == SECTOR
                            && !host.write_sector(drive, phys_cyl, cur_head, sector, &buf)
                        {
                            st1 |= 0x04;
                            break;
                        }
                        k
                    }
                    None => break,
                },
                _ => {
                    if !host.read_sector(drive, phys_cyl, cur_head, sector, &mut buf) {
                        st1 |= 0x04;
                        break;
                    }
                    if op == Op::Verify {
                        SECTOR
                    } else {
                        match host.dma_transfer(&mut buf, true) {
                            Some((k, t)) => {
                                tc = t;
                                k
                            }
                            None => break,
                        }
                    }
                }
            };
            if moved < SECTOR && !tc {
                break;
            }
            // Next sector (82077 result-phase rules)
            if sector == eot {
                sector = 1;
                if mt && cur_head == 0 && geo.heads > 1 {
                    cur_head = 1;
                } else {
                    if mt {
                        cur_head = 0;
                    }
                    self.pos = (cyl.wrapping_add(1), cur_head, 1);
                    break;
                }
            } else {
                sector += 1;
            }
            self.pos = (cyl, cur_head, sector);
            if tc {
                break;
            }
        }
        let (rc, rh, rr) = if st1 != 0 {
            (cyl, cur_head, sector)
        } else {
            self.pos
        };
        let st0 = if st1 != 0 || st2 != 0 {
            0x40 | st0_base
        } else {
            st0_base
        };
        self.set_result(&[st0, st1, st2, rc, rh, rr, n], true);
    }

    fn finish_pio(&mut self) {
        // One sector read through the FIFO: report the next position
        let c = self.command.clone();
        let drive = c[1] & 3;
        let head = (c[1] >> 2) & 1;
        let (cyl, h, s) = self.pos;
        let eot = c[6];
        let next = if s >= eot {
            (cyl + 1, h, 1)
        } else {
            (cyl, h, s + 1)
        };
        self.pio.clear();
        self.pio_pos = 0;
        self.set_result(
            &[drive | head << 2, 0, 0, next.0, next.1, next.2, c[5]],
            true,
        );
    }

    fn finish_pio_write(&mut self, host: &mut dyn FdcHost) {
        let c = self.command.clone();
        let drive = c[1] & 3;
        let (cyl, h, s) = self.pos;
        let data = std::mem::take(&mut self.pio);
        let ok = host.write_sector(drive, cyl, h, s, &data);
        self.pio_pos = 0;
        if ok {
            self.pio = data;
            self.finish_pio();
        } else {
            self.set_result(&[0x40 | drive, 0x04, 0, cyl, h, s, c[5]], true);
        }
    }

    fn format(&mut self, host: &mut dyn FdcHost) {
        // FORMAT TRACK: HDS/DS, N, SC (sectors), GPL, filler
        let c = self.command.clone();
        let drive = c[1] & 3;
        let head = (c[1] >> 2) & 1;
        let st0_base = drive | head << 2;
        let (n, sc, filler) = (c[2], c[3], c[5]);
        if host.geometry(drive).is_none() || host.write_protected(drive) {
            self.set_result(&[0x40 | st0_base, 0x02, 0, 0, head, 1, n], true);
            return;
        }
        let cyl = self.pcn[drive as usize];
        let fill = vec![filler; SECTOR];
        for _ in 0..sc {
            // Four ID bytes per sector: C, H, R, N
            let mut id = [0u8; 4];
            match host.dma_transfer(&mut id, false) {
                Some((4, _)) => {
                    host.write_sector(drive, cyl, id[1], id[2], &fill);
                }
                _ => break,
            }
        }
        self.set_result(&[st0_base, 0, 0, cyl, head, 1, n], true);
    }
}

/// Bytes in the command phase of each command
fn command_length(cmd: u8) -> usize {
    match cmd & 0x1F {
        0x02 | 0x05 | 0x06 | 0x09 | 0x0C | 0x16 | 0x11 | 0x19 | 0x1D => 9,
        0x03 | 0x0F => 3,
        0x04 | 0x07 | 0x0A | 0x12 => 2,
        0x0D => 6,
        0x13 => 4,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One 1.44MB disk in drive 0 and a flat memory reached by "DMA"
    struct Host {
        disk: Vec<u8>,
        mem: Vec<u8>,
        dma_addr: usize,
        dma_left: usize,
        protected: bool,
    }

    impl Host {
        fn new() -> Self {
            let mut disk = vec![0u8; 1_474_560];
            for (i, b) in disk.iter_mut().enumerate() {
                *b = (i / 512) as u8;
            }
            Self {
                disk,
                mem: vec![0; 0x10000],
                dma_addr: 0,
                dma_left: 0,
                protected: false,
            }
        }
        fn lba(c: u8, h: u8, s: u8) -> usize {
            ((c as usize * 2 + h as usize) * 18 + s as usize - 1) * 512
        }
    }

    impl FdcHost for Host {
        fn geometry(&self, drive: u8) -> Option<FloppyGeometry> {
            (drive == 0).then_some(FloppyGeometry {
                cylinders: 80,
                heads: 2,
                sectors: 18,
            })
        }
        fn read_sector(&mut self, _d: u8, c: u8, h: u8, s: u8, buf: &mut [u8]) -> bool {
            let o = Self::lba(c, h, s);
            buf.copy_from_slice(&self.disk[o..o + 512]);
            true
        }
        fn write_sector(&mut self, _d: u8, c: u8, h: u8, s: u8, data: &[u8]) -> bool {
            let o = Self::lba(c, h, s);
            self.disk[o..o + 512].copy_from_slice(data);
            true
        }
        fn write_protected(&self, _d: u8) -> bool {
            self.protected
        }
        fn dma_transfer(&mut self, buf: &mut [u8], to_memory: bool) -> Option<(usize, bool)> {
            if self.dma_left == 0 {
                return None;
            }
            let k = buf.len().min(self.dma_left);
            let a = self.dma_addr;
            if to_memory {
                self.mem[a..a + k].copy_from_slice(&buf[..k]);
            } else {
                buf[..k].copy_from_slice(&self.mem[a..a + k]);
            }
            self.dma_addr += k;
            self.dma_left -= k;
            Some((k, self.dma_left == 0))
        }
    }

    fn cmd(f: &mut Fdc82077, bytes: &[u8]) {
        for &b in bytes {
            assert_ne!(f.read(4) & 0x80, 0, "RQM before each command byte");
            f.write(5, b);
        }
    }

    fn results(f: &mut Fdc82077) -> Vec<u8> {
        let mut r = Vec::new();
        while f.read(4) & 0xC0 == 0xC0 {
            r.push(f.read(5));
        }
        r
    }

    fn run(f: &mut Fdc82077, h: &mut Host) {
        for _ in 0..100 {
            f.advance(1_000_000, h);
        }
    }

    fn ready() -> (Fdc82077, Host) {
        let mut f = Fdc82077::new();
        f.write(2, 0x00);
        f.write(2, 0x1C); // motor A, DMA/IRQ on, out of reset
        assert!(f.irq(), "reset interrupt");
        for d in 0..4 {
            cmd(&mut f, &[0x08]);
            assert_eq!(results(&mut f), vec![0xC0 | d, 0]);
        }
        cmd(&mut f, &[0x03, 0xDF, 0x02]); // SPECIFY, DMA
        (f, Host::new())
    }

    #[test]
    fn version_and_invalid_command() {
        let mut f = Fdc82077::new();
        cmd(&mut f, &[0x10]);
        assert_eq!(results(&mut f), vec![0x90]);
        cmd(&mut f, &[0x1F]);
        assert_eq!(results(&mut f), vec![0x80]);
    }

    #[test]
    fn seek_then_sense_interrupt() {
        let (mut f, mut h) = ready();
        cmd(&mut f, &[0x0F, 0x00, 10]);
        assert!(!f.irq());
        run(&mut f, &mut h);
        assert!(f.irq());
        cmd(&mut f, &[0x08]);
        assert_eq!(results(&mut f), vec![0x20, 10]);
        assert!(!f.irq());
        // Relative seek outward by 3
        cmd(&mut f, &[0x8F, 0x00, 3]);
        run(&mut f, &mut h);
        cmd(&mut f, &[0x08]);
        assert_eq!(results(&mut f), vec![0x20, 7]);
        // Nothing pending now
        cmd(&mut f, &[0x08]);
        assert_eq!(results(&mut f), vec![0x80]);
    }

    #[test]
    fn disk_change_cleared_by_seek() {
        let (mut f, mut h) = ready();
        assert_eq!(f.read(7) & 0x80, 0x80);
        cmd(&mut f, &[0x0F, 0x00, 1]);
        run(&mut f, &mut h);
        assert_eq!(f.read(7) & 0x80, 0);
        f.media_changed(0);
        assert_eq!(f.read(7) & 0x80, 0x80);
    }

    #[test]
    fn dma_read_multi_track_stops_at_terminal_count() {
        let (mut f, mut h) = ready();
        cmd(&mut f, &[0x0F, 0x00, 2]);
        run(&mut f, &mut h);
        cmd(&mut f, &[0x08]);
        results(&mut f);
        // Read 3 sectors from C2 H0 S17 with MT: 17, 18, then H1 S1
        h.dma_left = 3 * 512;
        cmd(&mut f, &[0xE6, 0x00, 2, 0, 17, 2, 18, 0x1B, 0xFF]);
        run(&mut f, &mut h);
        assert!(f.irq());
        let r = results(&mut f);
        assert_eq!(
            r,
            vec![0x00, 0x00, 0x00, 2, 1, 2, 2],
            "next sector: C2 H1 R2"
        );
        assert_eq!(h.mem[0], (Host::lba(2, 0, 17) / 512) as u8);
        assert_eq!(h.mem[1024], (Host::lba(2, 1, 1) / 512) as u8);
    }

    #[test]
    fn read_ending_at_eot_moves_to_next_cylinder() {
        let (mut f, mut h) = ready();
        h.dma_left = 0x10000;
        // MT = 0, sectors 17..18 on head 0: ends at EOT
        cmd(&mut f, &[0x46, 0x00, 0, 0, 17, 2, 18, 0x1B, 0xFF]);
        run(&mut f, &mut h);
        assert_eq!(results(&mut f), vec![0x00, 0x00, 0x00, 1, 0, 1, 2]);
        assert_eq!(h.dma_left, 0x10000 - 1024);
    }

    #[test]
    fn wrong_cylinder_reports_no_data() {
        let (mut f, mut h) = ready();
        h.dma_left = 512;
        cmd(&mut f, &[0x46, 0x00, 5, 0, 1, 2, 18, 0x1B, 0xFF]);
        run(&mut f, &mut h);
        let r = results(&mut f);
        assert_eq!(r[0] & 0xC0, 0x40);
        assert_eq!(r[1], 0x04, "ND");
        assert_eq!(r[2], 0x10, "wrong cylinder");
    }

    #[test]
    fn dma_write_and_write_protect() {
        let (mut f, mut h) = ready();
        h.mem[..512].fill(0xAB);
        h.dma_left = 512;
        cmd(&mut f, &[0xC5, 0x00, 0, 0, 3, 2, 18, 0x1B, 0xFF]);
        run(&mut f, &mut h);
        assert_eq!(results(&mut f), vec![0x00, 0x00, 0x00, 0, 0, 4, 2]);
        assert_eq!(h.disk[Host::lba(0, 0, 3)], 0xAB);
        h.protected = true;
        h.dma_left = 512;
        cmd(&mut f, &[0xC5, 0x00, 0, 0, 3, 2, 18, 0x1B, 0xFF]);
        run(&mut f, &mut h);
        let r = results(&mut f);
        assert_eq!(r[0] & 0xC0, 0x40);
        assert_eq!(r[1], 0x02, "not writable");
    }

    #[test]
    fn empty_drive_reports_missing_address_mark() {
        let (mut f, mut h) = ready();
        h.dma_left = 512;
        cmd(&mut f, &[0x46, 0x01, 0, 0, 1, 2, 18, 0x1B, 0xFF]);
        run(&mut f, &mut h);
        let r = results(&mut f);
        assert_eq!(r[0], 0x41);
        assert_eq!(r[1], 0x01);
    }

    #[test]
    fn non_dma_read_through_fifo() {
        let (mut f, mut h) = ready();
        cmd(&mut f, &[0x03, 0xDF, 0x03]); // ND = 1
        cmd(&mut f, &[0x46, 0x04, 0, 1, 5, 2, 18, 0x1B, 0xFF]);
        run(&mut f, &mut h);
        assert_eq!(f.read(4) & 0xF0, 0xF0, "RQM, DIO, NDMA, busy");
        assert!(f.irq());
        let data: Vec<u8> = (0..512).map(|_| f.read(5)).collect();
        assert_eq!(data[0], (Host::lba(0, 1, 5) / 512) as u8);
        assert_eq!(results(&mut f), vec![0x04, 0, 0, 0, 1, 6, 2]);
    }

    #[test]
    fn read_id_specify_dumpreg_and_lock() {
        let (mut f, mut h) = ready();
        cmd(&mut f, &[0x4A, 0x04]);
        run(&mut f, &mut h);
        assert_eq!(results(&mut f), vec![0x04, 0, 0, 0, 1, 1, 2]);
        cmd(&mut f, &[0x94]);
        assert_eq!(results(&mut f), vec![0x10]);
        cmd(&mut f, &[0x13, 0x00, 0x57, 0x05]);
        cmd(&mut f, &[0x0E]);
        let r = results(&mut f);
        assert_eq!(r.len(), 10);
        assert_eq!(r[4], 0xDF);
        assert_eq!(r[8], 0x57);
        assert_eq!(r[9], 0x05);
        // LOCK keeps CONFIGURE across a reset
        f.write(4, 0x80);
        for _ in 0..4 {
            cmd(&mut f, &[0x08]);
            results(&mut f);
        }
        cmd(&mut f, &[0x0E]);
        assert_eq!(results(&mut f)[8], 0x57);
    }

    #[test]
    fn format_track_fills_sectors() {
        let (mut f, mut h) = ready();
        for s in 0..18u8 {
            h.mem[s as usize * 4..s as usize * 4 + 4].copy_from_slice(&[0, 1, s + 1, 2]);
        }
        h.dma_left = 18 * 4;
        cmd(&mut f, &[0x4D, 0x04, 2, 18, 0x54, 0xF6]);
        run(&mut f, &mut h);
        let r = results(&mut f);
        assert_eq!(r[0] & 0xC0, 0);
        assert_eq!(h.disk[Host::lba(0, 1, 7)], 0xF6);
    }
}

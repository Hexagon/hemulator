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
//! READ TRACK, VERIFY, SCAN EQUAL, SCAN LOW OR EQUAL, SCAN HIGH OR EQUAL,
//! FORMAT TRACK, READ ID, RECALIBRATE, SEEK (absolute and relative), SENSE
//! INTERRUPT STATUS, SENSE DRIVE STATUS, SPECIFY, CONFIGURE, VERSION,
//! DUMPREG, LOCK and PERPENDICULAR MODE. Undefined opcodes return ST0 = 80h
//! (invalid command).
//!
//! Data moves by DMA (channel given to [`FdcHost::dma_transfer`]) or, after
//! SPECIFY with ND = 1, through the FIFO with the IRQ line signalling each
//! byte. Media are reached through [`FdcHost`], so the system keeps one
//! copy of each disk image. Commands finish after a short delay advanced by
//! [`Fdc82077::advance`], then raise the interrupt (when DOR bit 3 is set).
//! In a drive without a disk they never finish.
//!
//! References: Intel 82077AA CHMOS Single-Chip Floppy Disk Controller
//! datasheet (1994), sections 5-8 (registers, command set, result phase
//! sector/head/cylinder rules); OSDev wiki "Floppy Disk Controller".

use crate::floppy::FloppyGeometry;
use std::cmp::Ordering;

/// Sector size code 2 = 512 bytes (the only size the PC media use)
const SECTOR: usize = 512;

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
    /// The sector has the mark of deleted data. A host whose images cannot
    /// store the marks may leave them out: then all data is normal.
    fn deleted_mark(&self, _drive: u8, _c: u8, _h: u8, _s: u8) -> bool {
        false
    }
    /// The controller has written a sector with the mark of normal or deleted
    /// data
    fn set_deleted_mark(&mut self, _drive: u8, _c: u8, _h: u8, _s: u8, _deleted: bool) {}
    /// Move bytes over the floppy DMA channel. `to_memory` true moves
    /// `buf` into memory (device to memory), false fills `buf` from memory.
    /// Returns the bytes moved before terminal count stopped the channel
    /// (and whether TC was reached); `None` if the channel is not ready.
    fn dma_transfer(&mut self, buf: &mut [u8], to_memory: bool) -> Option<(usize, bool)>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Phase {
    Command,
    /// Waiting for the drive/data (timer running)
    Busy,
    /// Non-DMA execution: bytes move through the FIFO
    PioRead,
    PioWrite,
    Result,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Op {
    Read,
    Write,
    Verify,
    ReadTrack,
    Scan(Scan),
    Format,
    ReadId,
}

/// What a sector must be, compared with the data of the system
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Scan {
    Equal,
    LowOrEqual,
    HighOrEqual,
}

/// A command that moves sectors, while it runs
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Transfer {
    op: Op,
    /// READ, WRITE: the command is for deleted data
    deleted: bool,
    multi_track: bool,
    /// Skip sectors with the other data mark
    skip: bool,
    drive: u8,
    /// Cylinder, head and sector ID that the command looks for
    cylinder: u8,
    id_head: u8,
    head: u8,
    sector: u8,
    size: u8,
    end_of_track: u8,
    /// Distance to the next sector (SCAN: 1 or 2)
    step: u8,
    /// Head of the last sector
    last_head: u8,
    st1: u8,
    st2: u8,
}

/// Bits of status register 1
const ST1_MISSING_ADDRESS_MARK: u8 = 0x01;
const ST1_NOT_WRITABLE: u8 = 0x02;
const ST1_NO_DATA: u8 = 0x04;
const ST1_OVERRUN: u8 = 0x10;
const ST1_END_OF_CYLINDER: u8 = 0x80;
/// Bits of status register 2
const ST2_SCAN_NOT_SATISFIED: u8 = 0x04;
const ST2_SCAN_EQUAL: u8 = 0x08;
const ST2_WRONG_CYLINDER: u8 = 0x10;
const ST2_CONTROL_MARK: u8 = 0x40;

/// How a sector left the command
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Next {
    Continue,
    Finish,
}

/// The 82077AA controller
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Fdc82077 {
    dor: u8,
    data_rate: u8,
    /// See [`Fdc82077::set_any_rate`]
    any_rate: bool,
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
    /// The command that `pio` belongs to
    transfer: Option<Transfer>,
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
            any_rate: false,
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
            transfer: None,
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
        self.transfer = None;
        self.pio.clear();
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
                    self.pio_done();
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
                    self.pio_done();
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
            0x11 => self.begin(Op::Scan(Scan::Equal), 100_000),
            0x19 => self.begin(Op::Scan(Scan::LowOrEqual), 100_000),
            0x1D => self.begin(Op::Scan(Scan::HighOrEqual), 100_000),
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
        // The controller counts turns of the disk to know when to give up.
        // Without a disk it waits until the system resets it, which is how the
        // system tells an empty drive from an unformatted disk.
        if host.geometry(self.command[1] & 3).is_none() {
            return;
        }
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
                    Some(geometry) if self.rate_fits(geometry) => {
                        let cyl = self.pcn[drive as usize];
                        self.set_result(&[st0, 0, 0, cyl, head, 1, 2], true);
                    }
                    _ => self.set_result(
                        &[0x40 | st0, ST1_MISSING_ADDRESS_MARK, 0, 0, head, 1, 2],
                        true,
                    ),
                }
            }
            Op::Format => self.format(host),
            _ => self.transfer(op, host),
        }
    }

    /// Data rate (DSR and CCR bits 0-1) that the BIOS chooses for a disk
    pub fn data_rate_for(geometry: FloppyGeometry) -> u8 {
        match geometry.sectors {
            0..=11 => 2,  // 250 kbit/s, or 300 in a drive for 1.2 MB
            12..=23 => 0, // 500 kbit/s
            _ => 3,       // 1 Mbit/s
        }
    }

    /// Read every disk, whatever rate is chosen: a card for the PC and XT has no
    /// register for it, and gets its clock from the drive.
    pub fn set_any_rate(&mut self, any: bool) {
        self.any_rate = any;
    }

    /// The controller can read the disk at the chosen data rate
    fn rate_fits(&self, geometry: FloppyGeometry) -> bool {
        let rate = Self::data_rate_for(geometry);
        self.any_rate || self.data_rate == rate || (self.data_rate, rate) == (1, 2)
    }

    /// Run a command that moves sectors, by DMA or through the FIFO
    fn transfer(&mut self, op: Op, host: &mut dyn FdcHost) {
        if let Some(mut t) = self.transfer.take() {
            // The FIFO has moved a sector
            let mut data = std::mem::take(&mut self.pio);
            let next = match t.op {
                Op::Read | Op::ReadTrack => t.next_sector(host),
                _ => t.sector_from_system(&mut data, false, host),
            };
            return self.run_transfer(t, next, host);
        }
        let c = &self.command;
        let mut t = Transfer {
            op,
            deleted: matches!(c[0] & 0x1F, 0x09 | 0x0C),
            multi_track: c[0] & 0x80 != 0,
            skip: c[0] & 0x20 != 0,
            drive: c[1] & 3,
            cylinder: c[2],
            id_head: c[3],
            head: (c[1] >> 2) & 1,
            sector: if op == Op::ReadTrack { 1 } else { c[4] },
            size: c[5],
            end_of_track: c[6],
            step: match op {
                Op::Scan(_) if c[8] == 2 => 2,
                _ => 1,
            },
            last_head: (c[1] >> 2) & 1,
            st1: 0,
            st2: 0,
        };
        let mut next = Next::Continue;
        match host.geometry(t.drive) {
            // No address mark is found at the wrong data rate
            Some(geometry) if self.rate_fits(geometry) => {
                if op == Op::Write && host.write_protected(t.drive) {
                    t.st1 |= ST1_NOT_WRITABLE;
                    next = Next::Finish;
                }
            }
            _ => {
                t.st1 |= ST1_MISSING_ADDRESS_MARK;
                next = Next::Finish;
            }
        }
        self.run_transfer(t, next, host);
    }

    /// Go on with a command from the sector that it has reached, until it ends
    /// or needs the FIFO
    fn run_transfer(&mut self, mut t: Transfer, mut next: Next, host: &mut dyn FdcHost) {
        let mut buf = vec![0u8; SECTOR];
        while next == Next::Continue {
            let track = self.pcn[t.drive as usize];
            let found = t.size == 2
                && t.cylinder == track
                && host.geometry(t.drive).is_some_and(|g| {
                    (1..=g.sectors).contains(&t.sector) && t.head < g.heads && track < g.cylinders
                });
            if !found {
                t.st1 |= ST1_NO_DATA;
                if t.cylinder != track {
                    t.st2 |= ST2_WRONG_CYLINDER;
                }
                break;
            }
            t.last_head = t.head;
            if t.op != Op::Write && t.op != Op::ReadTrack {
                let mark = host.deleted_mark(t.drive, t.cylinder, t.head, t.sector);
                if mark != t.deleted {
                    if t.skip {
                        next = t.next_sector(host);
                        continue;
                    }
                    t.st2 |= ST2_CONTROL_MARK;
                }
            }
            let to_system = !matches!(t.op, Op::Write | Op::Scan(_));
            if to_system && !host.read_sector(t.drive, t.cylinder, t.head, t.sector, &mut buf) {
                t.st1 |= ST1_NO_DATA;
                break;
            }
            if t.op == Op::Verify {
                next = t.next_sector(host);
                continue;
            }
            if self.non_dma {
                self.phase = if to_system {
                    Phase::PioRead
                } else {
                    Phase::PioWrite
                };
                self.pio = buf;
                self.pio_pos = 0;
                self.transfer = Some(t);
                return;
            }
            let Some((moved, last)) = host.dma_transfer(&mut buf, to_system) else {
                t.st1 |= ST1_OVERRUN;
                break;
            };
            if moved < SECTOR && !last {
                t.st1 |= ST1_OVERRUN;
                break;
            }
            next = if to_system {
                t.next_sector(host)
            } else {
                // Zeros follow the last byte
                buf[moved..].fill(0);
                let compared = if matches!(t.op, Op::Scan(_)) {
                    moved
                } else {
                    SECTOR
                };
                t.sector_from_system(&mut buf[..compared], last, host)
            };
            if last {
                t.st1 &= !ST1_END_OF_CYLINDER;
                next = Next::Finish;
            }
        }
        let failed = t.st1 != 0 || t.st2 & ST2_WRONG_CYLINDER != 0;
        let st0 = (failed as u8) << 6 | t.last_head << 2 | t.drive;
        self.set_result(
            &[st0, t.st1, t.st2, t.cylinder, t.id_head, t.sector, t.size],
            true,
        );
    }

    /// The system has moved a sector through the FIFO
    fn pio_done(&mut self) {
        if let Some(t) = &self.transfer {
            self.begin(t.op, 10_000);
        }
    }

    fn format(&mut self, host: &mut dyn FdcHost) {
        // FORMAT TRACK: HDS/DS, N, SC (sectors), GPL, filler
        let c = self.command.clone();
        let drive = c[1] & 3;
        let head = (c[1] >> 2) & 1;
        let st0_base = drive | head << 2;
        let (n, sc, filler) = (c[2], c[3], c[5]);
        if host.write_protected(drive) {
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
                    host.set_deleted_mark(drive, cyl, id[1], id[2], false);
                }
                _ => break,
            }
        }
        self.set_result(&[st0_base, 0, 0, cyl, head, 1, n], true);
    }
}

impl Transfer {
    /// Data for the current sector has come from the system. `last` is true
    /// if no more will.
    fn sector_from_system(&mut self, data: &mut [u8], last: bool, host: &mut dyn FdcHost) -> Next {
        let (drive, c, h, s) = (self.drive, self.cylinder, self.head, self.sector);
        let Op::Scan(scan) = self.op else {
            if !host.write_sector(drive, c, h, s, data) {
                self.st1 |= ST1_NO_DATA;
                return Next::Finish;
            }
            host.set_deleted_mark(drive, c, h, s, self.deleted);
            return self.next_sector(host);
        };
        let mut sector = [0; SECTOR];
        if !host.read_sector(drive, c, h, s, &mut sector) {
            self.st1 |= ST1_NO_DATA;
            return Next::Finish;
        }
        // FFh on either side fits everything
        let order = sector
            .iter()
            .zip(data.iter())
            .filter(|&(&disk, &system)| disk != 0xFF && system != 0xFF)
            .map(|(disk, system)| disk.cmp(system))
            .find(|order| order.is_ne())
            .unwrap_or(Ordering::Equal);
        let satisfied = match scan {
            Scan::Equal => order.is_eq(),
            Scan::LowOrEqual => order.is_le(),
            Scan::HighOrEqual => order.is_ge(),
        };
        if satisfied {
            if order.is_eq() {
                self.st2 |= ST2_SCAN_EQUAL;
            }
            return Next::Finish;
        }
        let next = self.next_sector(host);
        if next == Next::Finish || last {
            // Nothing found, which is a normal end
            self.st1 &= !ST1_END_OF_CYLINDER;
            self.st2 |= ST2_SCAN_NOT_SATISFIED;
            return Next::Finish;
        }
        next
    }

    /// Step to the next sector, by the rules for the result phase
    fn next_sector(&mut self, host: &dyn FdcHost) -> Next {
        let past_mark = self.st2 & ST2_CONTROL_MARK != 0;
        if self.sector != self.end_of_track {
            self.sector = self.sector.wrapping_add(self.step);
        } else {
            self.sector = 1;
            let sides = host.geometry(self.drive).map_or(1, |g| g.heads);
            if self.multi_track && self.head == 0 && sides > 1 {
                self.head = 1;
                self.id_head ^= 1;
            } else {
                if self.multi_track && self.head == 1 {
                    self.id_head ^= 1;
                }
                self.cylinder = self.cylinder.wrapping_add(1);
                // Only the system can end these commands without an error
                if matches!(self.op, Op::Read | Op::Write) {
                    self.st1 |= ST1_END_OF_CYLINDER;
                }
                return Next::Finish;
            }
        }
        // The other data mark ends the command after its first sector
        if past_mark {
            Next::Finish
        } else {
            Next::Continue
        }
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
        deleted: Vec<usize>,
        sectors: u8,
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
                deleted: Vec::new(),
                sectors: 18,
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
                sectors: self.sectors,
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
        fn deleted_mark(&self, _d: u8, c: u8, h: u8, s: u8) -> bool {
            self.deleted.contains(&Self::lba(c, h, s))
        }
        fn set_deleted_mark(&mut self, _d: u8, c: u8, h: u8, s: u8, deleted: bool) {
            self.deleted.retain(|&x| x != Self::lba(c, h, s));
            if deleted {
                self.deleted.push(Self::lba(c, h, s));
            }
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
            vec![0x04, 0x00, 0x00, 2, 1, 2, 2],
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
        // Without a terminal count that is an error: end of cylinder
        assert_eq!(results(&mut f), vec![0x40, 0x80, 0x00, 1, 0, 1, 2]);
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
    fn commands_wait_for_a_disk_until_reset() {
        let (mut f, mut h) = ready();
        h.dma_left = 512;
        for command in [&[0x46, 1, 0, 0, 1, 2, 18, 0x1B, 0xFF][..], &[0x4A, 1]] {
            cmd(&mut f, command);
            run(&mut f, &mut h);
            assert_eq!(f.read(4), 0x10, "busy, without a result");
            assert!(!f.irq());
            f.write(2, 0x08);
            f.write(2, 0x0C);
            assert_eq!(f.read(4), 0x80, "ready for a command");
            assert!(f.irq());
        }
    }

    #[test]
    fn non_dma_read_through_fifo() {
        let (mut f, mut h) = ready();
        cmd(&mut f, &[0x03, 0xDF, 0x03]); // ND = 1
        cmd(&mut f, &[0x46, 0x04, 0, 1, 5, 2, 6, 0x1B, 0xFF]);
        for sector in [5, 6] {
            run(&mut f, &mut h);
            assert_eq!(f.read(4) & 0xF0, 0xF0, "RQM, DIO, NDMA, busy");
            assert!(f.irq());
            let data: Vec<u8> = (0..512).map(|_| f.read(5)).collect();
            assert_eq!(data[0], (Host::lba(0, 1, sector) / 512) as u8);
        }
        run(&mut f, &mut h);
        // Nothing but the end of the track can stop it
        assert_eq!(results(&mut f), vec![0x44, 0x80, 0, 1, 1, 1, 2]);
    }

    #[test]
    fn non_dma_write_through_fifo() {
        let (mut f, mut h) = ready();
        cmd(&mut f, &[0x03, 0xDF, 0x03]);
        cmd(&mut f, &[0x45, 0x00, 0, 0, 7, 2, 7, 0x1B, 0xFF]);
        run(&mut f, &mut h);
        assert_eq!(f.read(4) & 0xF0, 0xB0, "RQM, NDMA, busy");
        for _ in 0..512 {
            f.write(5, 0xC3);
        }
        run(&mut f, &mut h);
        assert_eq!(results(&mut f), vec![0x40, 0x80, 0, 1, 0, 1, 2]);
        assert_eq!(h.disk[Host::lba(0, 0, 7) + 511], 0xC3);
        assert_eq!(h.disk[Host::lba(0, 0, 8)], 7);
    }

    #[test]
    fn deleted_data_has_its_own_mark() {
        let (mut f, mut h) = ready();
        let mut go = |h: &mut Host, sectors: usize, bytes: &[u8]| {
            h.dma_addr = 0;
            h.dma_left = sectors * 512;
            cmd(&mut f, bytes);
            run(&mut f, h);
            results(&mut f)
        };
        // Write sector 2 as deleted
        let r = go(&mut h, 1, &[0x49, 0, 0, 0, 2, 2, 18, 0x1B, 0xFF]);
        assert_eq!(r, [0, 0, 0, 0, 0, 3, 2]);
        // A normal read stops after it, and says why
        let r = go(&mut h, 3, &[0x46, 0, 0, 0, 1, 2, 18, 0x1B, 0xFF]);
        assert_eq!(r, [0, 0, 0x40, 0, 0, 3, 2]);
        // Or skips it
        h.mem.fill(0xEE);
        let r = go(&mut h, 2, &[0x66, 0, 0, 0, 1, 2, 18, 0x1B, 0xFF]);
        assert_eq!(r, [0, 0, 0, 0, 0, 4, 2]);
        assert_eq!([h.mem[0], h.mem[512]], [0, 2]);
        // READ DELETED DATA wants it
        let r = go(&mut h, 1, &[0x4C, 0, 0, 0, 2, 2, 18, 0x1B, 0xFF]);
        assert_eq!(r, [0, 0, 0, 0, 0, 3, 2]);
        let r = go(&mut h, 1, &[0x45, 0, 0, 0, 2, 2, 18, 0x1B, 0xFF]);
        assert_eq!(r, [0, 0, 0, 0, 0, 3, 2]);
        assert!(h.deleted.is_empty());
    }

    #[test]
    fn scans_compare_sectors_with_memory() {
        let (mut f, mut h) = ready();
        // Sector s holds the number s - 1. Look for 5, 5 or less, 5 or more.
        let mut go = |h: &mut Host, first: u8, code: u8, step: u8, wanted: u8| {
            h.mem.fill(wanted);
            h.mem[3] = 0xFF;
            h.dma_addr = 0;
            h.dma_left = 0x8000;
            cmd(&mut f, &[code, 0, 0, 0, first, 2, 18, 0x1B, step]);
            run(&mut f, h);
            results(&mut f)
        };
        assert_eq!(go(&mut h, 1, 0x51, 1, 5), [0, 0, 0x08, 0, 0, 6, 2]);
        assert_eq!(go(&mut h, 2, 0x51, 2, 5), [0, 0, 0x08, 0, 0, 6, 2]);
        assert_eq!(go(&mut h, 1, 0x59, 1, 5), [0, 0, 0, 0, 0, 1, 2]);
        assert_eq!(go(&mut h, 1, 0x5D, 1, 5), [0, 0, 0x08, 0, 0, 6, 2]);
        assert_eq!(go(&mut h, 8, 0x5D, 1, 5), [0, 0, 0, 0, 0, 8, 2]);
        assert_eq!(go(&mut h, 1, 0x51, 1, 99), [0, 0, 0x04, 1, 0, 1, 2]);
    }

    #[test]
    fn data_rate_must_fit_the_disk() {
        let (mut f, mut h) = ready();
        let mut read_id = |h: &mut Host, rate: u8| {
            f.write(7, rate);
            cmd(&mut f, &[0x4A, 0x00]);
            run(&mut f, h);
            results(&mut f)[..2].to_vec()
        };
        for rate in 0..4 {
            h.sectors = 18;
            let good = read_id(&mut h, rate) == [0, 0];
            assert_eq!(good, rate == 0, "1.44 MB at rate {rate}");
            h.sectors = 9;
            let good = read_id(&mut h, rate) == [0, 0];
            assert_eq!(good, rate == 1 || rate == 2, "720 KB at rate {rate}");
        }
        f.write(7, 1);
        h.sectors = 18;
        h.dma_left = 512;
        cmd(&mut f, &[0x46, 0, 0, 0, 1, 2, 18, 0x1B, 0xFF]);
        run(&mut f, &mut h);
        assert_eq!(results(&mut f)[..3], [0x40, 0x01, 0]);
        // A card without the register
        f.set_any_rate(true);
        cmd(&mut f, &[0x4A, 0x00]);
        run(&mut f, &mut h);
        assert_eq!(results(&mut f)[..2], [0, 0]);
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

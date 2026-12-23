//! CD-ROM controller (CXD1199/CXD2510 behind the HC05 sub-CPU).
//!
//! The disc itself comes from the shared [`emu_core::optical`] module, so the
//! same CUE/BIN/ISO code serves every system with a CD drive. This file only
//! models the PS1 controller: the four index-banked registers, the parameter,
//! response and data FIFOs, the command set with its two-stage responses
//! (INT3 acknowledge, then INT2 complete or INT5 error), and the drive
//! mechanics (seek, read at 75 or 150 sectors/s, CD-DA play with reports).
//!
//! Everything is clocked in CPU cycles through [`CdRom::advance`].
//!
//! References:
//! - psx-spx CD-ROM drive: <https://psx-spx.consoledev.net/cdromdrive/>
//! - psx-spx command execution times (response delays used below)

use std::collections::VecDeque;
use std::sync::Arc;

use crate::xa::{XaCoding, XaDecoder};
use emu_core::optical::msf::{from_bcd, is_bcd, to_bcd};
use emu_core::optical::sector::{RawSector, RAW_SECTOR_SIZE};
use emu_core::optical::{Disc, Msf};

/// CPU clock (the controller timings below are in CPU cycles).
const CPU_CLOCK: i64 = 33_868_800;
/// One sector at single speed (75 sectors/s).
pub const SECTOR_CYCLES_1X: i64 = CPU_CLOCK / 75;
/// One sector at double speed.
pub const SECTOR_CYCLES_2X: i64 = CPU_CLOCK / 150;

/// First-response (INT3) delay with the motor on (psx-spx GetStat average).
const ACK_DELAY: i64 = 0xC4E1;
/// First-response delay with the motor stopped.
const ACK_DELAY_STOPPED: i64 = 0x5CF4;
/// First-response delay of Init (measured on hardware: ~75000).
const ACK_DELAY_INIT: i64 = 75_000;
/// Second response of GetID.
const GETID_DELAY: i64 = 0x4A00;
/// Second response of Init (hardware average ~476000 after the command).
const INIT_DELAY: i64 = 476_000;
/// Second response of Pause/Stop when already paused/stopped.
const IDLE_COMPLETE_DELAY: i64 = 0x1DF2;
/// Second response of Pause while reading, single/double speed
/// (JaCzekanski cdrom/timing on hardware: ~1.01M/1.04M after the command).
const PAUSE_DELAY_1X: i64 = 1_010_000;
const PAUSE_DELAY_2X: i64 = 1_035_000;
/// Second response of Stop while spinning, single/double speed.
const STOP_DELAY_1X: i64 = 0xD38ACA;
const STOP_DELAY_2X: i64 = 0x18A6076;
/// Time the drive needs to read the TOC.
const READ_TOC_DELAY: i64 = CPU_CLOCK / 2;
/// Motor spin-up when a read/seek starts with the motor off.
const SPIN_UP_DELAY: i64 = CPU_CLOCK / 2;
/// Minimum gap between acknowledging one interrupt and the next.
const IRQ_RETRIGGER_DELAY: i64 = 1000;
/// CD audio buffered for the SPU (half a second at 44.1 kHz).
const AUDIO_QUEUE_MAX: usize = 22050;

// Stat byte bits.
const STAT_ERROR: u8 = 0x01;
const STAT_MOTOR: u8 = 0x02;
const STAT_SEEK_ERROR: u8 = 0x04;
const STAT_ID_ERROR: u8 = 0x08;
const STAT_SHELL_OPEN: u8 = 0x10;
const STAT_READING: u8 = 0x20;
const STAT_SEEKING: u8 = 0x40;
const STAT_PLAYING: u8 = 0x80;

// Error codes (second byte of INT5).
const ERR_INVALID_PARAM: u8 = 0x10;
const ERR_PARAM_COUNT: u8 = 0x20;
const ERR_INVALID_COMMAND: u8 = 0x40;
const ERR_NOT_READY: u8 = 0x80;

// Mode bits (Setmode).
const MODE_CDDA: u8 = 0x01;
const MODE_AUTOPAUSE: u8 = 0x02;
const MODE_REPORT: u8 = 0x04;
const MODE_XA_FILTER: u8 = 0x08;
const MODE_SIZE_2340: u8 = 0x20;
const MODE_XA_ADPCM: u8 = 0x40;
const MODE_DOUBLE_SPEED: u8 = 0x80;

// Interrupt types.
const INT1_DATA_READY: u8 = 1;
const INT2_COMPLETE: u8 = 2;
const INT3_ACK: u8 = 3;
const INT4_DATA_END: u8 = 4;
const INT5_ERROR: u8 = 5;

/// One controller response: interrupt type, response bytes and, for INT1
/// of a data read, the sector that goes into the data buffer.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Response {
    irq: u8,
    data: Vec<u8>,
    sector: Option<Vec<u8>>,
}

impl Response {
    fn new(irq: u8, data: &[u8]) -> Self {
        Self {
            irq,
            data: data.to_vec(),
            sector: None,
        }
    }
}

/// What the drive head is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Drive {
    Idle,
    /// Seeking to `target`; what to do on arrival.
    Seeking {
        target: u32,
        then: AfterSeek,
    },
    Reading,
    Playing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum AfterSeek {
    /// SeekL/SeekP/SetSession: INT2 on arrival.
    Complete,
    Read,
    Play,
}

/// PS1 CD-ROM controller.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct CdRom {
    /// Register bank index (0-3), written to 0x1F801800.
    pub(crate) index: u8,
    params: Vec<u8>,
    response: Vec<u8>,
    response_pos: usize,
    data_fifo: Vec<u8>,
    data_pos: usize,
    /// Sector delivered with the last INT1, loaded into the data FIFO by
    /// the request register.
    sector_buffer: Vec<u8>,
    pub(crate) irq_enable: u8,
    pub(crate) irq_flag: u8,
    irq_line: bool,

    #[serde(skip)]
    disc: Option<Arc<Disc>>,
    motor_on: bool,
    /// Latched "shell is/was open" bit, cleared by GetStat with the lid closed.
    shell_open: bool,
    seek_error: bool,
    drive: Drive,
    drive_timer: i64,
    mode: u8,
    filter_file: u8,
    filter_channel: u8,
    muted: bool,
    /// Setloc target not yet used by a seek/read.
    setloc: Option<u32>,
    /// Current head position (LBA, 0 = 00:02:00).
    position: u32,
    /// Header + subheader of the last data sector read (for GetlocL).
    last_header: Option<[u8; 8]>,
    /// CD-DA fast forward (+1) / rewind (-1) while playing.
    scan: i8,
    /// Channel whose peak level the last CD-DA sector was measured on.
    #[serde(default)]
    is_right_peak: bool,

    /// Command being transmitted (BUSYSTS) and its remaining delay.
    command: Option<(u8, Vec<u8>)>,
    command_timer: i64,
    /// Second response scheduled after the first.
    second: Option<Response>,
    second_timer: i64,
    /// Responses waiting for the CPU to acknowledge the current interrupt.
    queue: VecDeque<Response>,
    retrigger_timer: i64,

    /// CD audio volume matrix (L->L, L->R, R->R, R->L), pending and applied.
    volume_pending: [u8; 4],
    pub(crate) volume: [u8; 4],
    adpcm_muted: bool,
    /// XA-ADPCM decoder state.
    xa: XaDecoder,
    /// Decoded CD audio at 44.1 kHz waiting for the SPU: (left, right, is_xa).
    audio: VecDeque<(i16, i16, bool)>,
    /// Number of XA frames in `audio` (ADPBUSY).
    xa_queued: usize,
    /// Region letter reported by GetID when the disc does not say
    /// (b'A', b'E' or b'I'); `None` uses the disc's license text.
    pub region_override: Option<u8>,
}

impl Default for CdRom {
    fn default() -> Self {
        Self::new()
    }
}

/// Sectors in one turn of the disc near its centre
const SECTORS_PER_TURN: u32 = 9;

impl CdRom {
    pub fn new() -> Self {
        Self {
            index: 0,
            params: Vec::with_capacity(16),
            response: Vec::with_capacity(16),
            response_pos: 0,
            data_fifo: Vec::new(),
            data_pos: 0,
            sector_buffer: Vec::new(),
            irq_enable: 0,
            irq_flag: 0,
            irq_line: false,
            disc: None,
            motor_on: false,
            shell_open: true,
            seek_error: false,
            drive: Drive::Idle,
            drive_timer: 0,
            mode: 0,
            filter_file: 0,
            filter_channel: 0,
            muted: false,
            setloc: None,
            position: 0,
            last_header: None,
            scan: 0,
            is_right_peak: false,
            command: None,
            command_timer: 0,
            second: None,
            second_timer: 0,
            queue: VecDeque::new(),
            retrigger_timer: 0,
            volume_pending: [0x80, 0, 0x80, 0],
            volume: [0x80, 0, 0x80, 0],
            adpcm_muted: false,
            xa: XaDecoder::new(),
            audio: VecDeque::new(),
            xa_queued: 0,
            region_override: None,
        }
    }

    /// Power-on reset. The disc stays in the drive.
    pub fn reset(&mut self) {
        let disc = self.disc.take();
        let region = self.region_override;
        *self = Self::new();
        self.region_override = region;
        self.disc = disc;
        self.shell_open = self.disc.is_none();
        self.motor_on = self.disc.is_some();
    }

    /// Insert a disc (closes the lid; the shell-open latch stays set until
    /// the next GetStat, as on hardware).
    /// Move the inserted disc from `other` (used when restoring a save
    /// state, which does not contain the disc image).
    pub(crate) fn adopt_disc(&mut self, other: &mut CdRom) {
        self.disc = other.disc.take();
    }

    pub fn insert_disc(&mut self, disc: Disc) {
        self.disc = Some(Arc::new(disc));
        self.shell_open = true;
        self.drive = Drive::Idle;
        self.position = 0;
        self.setloc = None;
        self.last_header = None;
    }

    /// Open the lid and remove the disc.
    pub fn eject(&mut self) {
        self.disc = None;
        self.shell_open = true;
        self.motor_on = false;
        self.drive = Drive::Idle;
    }

    pub fn disc(&self) -> Option<&Disc> {
        self.disc.as_deref()
    }

    pub fn has_disc(&self) -> bool {
        self.disc.is_some()
    }

    /// One-line description of the controller state, for debugging.
    pub fn debug_summary(&self) -> String {
        format!(
            "drive={:?} pos={} mode={:02X} stat={:02X} irq_flag={} irq_enable={:02X} \
             command={:?} second={:?} queued={:?} data={}/{} params={:?}",
            self.drive,
            self.position,
            self.mode,
            self.stat(),
            self.irq_flag,
            self.irq_enable,
            self.command,
            self.second.as_ref().map(|r| (r.irq, &r.data)),
            self.queue.iter().map(|r| r.irq).collect::<Vec<_>>(),
            self.data_pos,
            self.data_fifo.len(),
            self.params,
        )
    }

    // ------------------------------------------------------------------
    // Registers
    // ------------------------------------------------------------------

    /// Read 0x1F801800 + `reg`.
    pub fn read(&mut self, reg: u32) -> u8 {
        match reg & 3 {
            0 => self.status(),
            1 => {
                if self.response_pos < self.response.len() {
                    self.response_pos += 1;
                    self.response[self.response_pos - 1]
                } else {
                    0
                }
            }
            2 => self.read_data(),
            _ => {
                if self.index & 1 == 0 {
                    0xE0 | self.irq_enable
                } else {
                    0xE0 | self.irq_flag
                }
            }
        }
    }

    /// Write 0x1F801800 + `reg`.
    pub fn write(&mut self, reg: u32, val: u8) {
        match (reg & 3, self.index) {
            (0, _) => self.index = val & 3,
            (1, 0) => self.start_command(val),
            // TODO: Sound map (ADPCM from RAM) data out / coding info.
            (1, 1) | (1, 2) => {}
            (1, 3) => self.volume_pending[2] = val,
            (2, 0) => {
                if self.params.len() < 16 {
                    self.params.push(val);
                }
            }
            (2, 1) => self.irq_enable = val & 0x1F,
            (2, 2) => self.volume_pending[0] = val,
            (2, 3) => self.volume_pending[3] = val,
            (3, 0) => {
                // Request register: bit 7 = want data.
                if val & 0x80 != 0 {
                    if self.data_pos >= self.data_fifo.len() {
                        self.data_fifo.clone_from(&self.sector_buffer);
                        self.data_pos = 0;
                    }
                } else {
                    self.data_fifo.clear();
                    self.data_pos = 0;
                }
            }
            (3, 1) => {
                let before = self.irq_flag;
                self.irq_flag &= !(val & 0x1F);
                if val & 0x40 != 0 {
                    self.params.clear();
                }
                if before != 0 && self.irq_flag == 0 {
                    self.retrigger_timer = IRQ_RETRIGGER_DELAY;
                }
            }
            (3, 2) => self.volume_pending[1] = val,
            (3, 3) => {
                self.adpcm_muted = val & 0x01 != 0;
                if val & 0x20 != 0 {
                    self.volume = self.volume_pending;
                }
            }
            _ => unreachable!(),
        }
    }

    fn push_audio(&mut self, l: i16, r: i16, is_xa: bool) {
        if self.audio.len() >= AUDIO_QUEUE_MAX {
            if let Some((_, _, x)) = self.audio.pop_front() {
                if x {
                    self.xa_queued -= 1;
                }
            }
        }
        self.audio.push_back((l, r, is_xa));
        if is_xa {
            self.xa_queued += 1;
        }
    }

    /// Next 44.1 kHz CD audio frame for the SPU's CD input, after the
    /// Mute/Demute state, ADPCM mute and the CD volume matrix.
    pub fn audio_sample(&mut self) -> (i16, i16) {
        let Some((l, r, is_xa)) = self.audio.pop_front() else {
            return (0, 0);
        };
        if is_xa {
            self.xa_queued -= 1;
        }
        if self.muted || (is_xa && self.adpcm_muted) {
            return (0, 0);
        }
        let [ll, lr, rr, rl] = self.volume.map(|v| v as i32);
        let (l, r) = (l as i32, r as i32);
        let out_l = ((l * ll) >> 7) + ((r * rl) >> 7);
        let out_r = ((r * rr) >> 7) + ((l * lr) >> 7);
        (
            out_l.clamp(-0x8000, 0x7FFF) as i16,
            out_r.clamp(-0x8000, 0x7FFF) as i16,
        )
    }

    fn status(&self) -> u8 {
        let mut s = self.index & 3;
        if self.xa_queued > 0 {
            s |= 0x04;
        }
        if self.params.is_empty() {
            s |= 0x08;
        }
        if self.params.len() < 16 {
            s |= 0x10;
        }
        if self.response_pos < self.response.len() {
            s |= 0x20;
        }
        if self.data_pos < self.data_fifo.len() {
            s |= 0x40;
        }
        if self.command.is_some() {
            s |= 0x80;
        }
        s
    }

    fn read_data(&mut self) -> u8 {
        if self.data_pos < self.data_fifo.len() {
            self.data_pos += 1;
            self.data_fifo[self.data_pos - 1]
        } else {
            0
        }
    }

    /// Data request for DMA channel 3: the data FIFO holds unread bytes.
    pub fn data_ready(&self) -> bool {
        self.data_pos < self.data_fifo.len()
    }

    /// Read a little-endian word from the data FIFO (DMA channel 3).
    pub fn read_data_word(&mut self) -> u32 {
        u32::from_le_bytes([
            self.read_data(),
            self.read_data(),
            self.read_data(),
            self.read_data(),
        ])
    }

    /// Returns true on a rising edge of the controller's interrupt line.
    pub fn update_irq(&mut self) -> bool {
        let line = self.irq_flag & self.irq_enable != 0;
        let edge = line && !self.irq_line;
        self.irq_line = line;
        edge
    }

    // ------------------------------------------------------------------
    // Timing
    // ------------------------------------------------------------------

    /// Advance the controller by `cycles` CPU cycles.
    pub fn advance(&mut self, cycles: u32) {
        let cycles = cycles as i64;

        if self.command.is_some() {
            self.command_timer -= cycles;
            if self.command_timer <= 0 {
                let (cmd, params) = self.command.take().unwrap();
                self.execute(cmd, &params);
            }
        }

        if self.second.is_some() {
            self.second_timer -= cycles;
            if self.second_timer <= 0 {
                let r = self.second.take().unwrap();
                self.queue.push_back(r);
            }
        }

        if self.drive != Drive::Idle {
            self.drive_timer -= cycles;
            // A long tick can cover several sectors.
            while self.drive != Drive::Idle && self.drive_timer <= 0 {
                self.drive_event();
            }
        }

        if self.retrigger_timer > 0 {
            self.retrigger_timer -= cycles;
        }
        if self.irq_flag == 0 && self.retrigger_timer <= 0 {
            if let Some(r) = self.queue.pop_front() {
                self.deliver(r);
            }
        }
    }

    fn deliver(&mut self, r: Response) {
        self.response = r.data;
        self.response_pos = 0;
        self.irq_flag = r.irq;
        if let Some(sector) = r.sector {
            self.sector_buffer = sector;
        }
    }

    fn sector_period(&self) -> i64 {
        if self.mode & MODE_DOUBLE_SPEED != 0 {
            SECTOR_CYCLES_2X
        } else {
            SECTOR_CYCLES_1X
        }
    }

    fn seek_time(&self, target: u32, then: AfterSeek) -> i64 {
        // A paused drive stays on its track. To go on reading there it waits
        // for the sector to come round, half a revolution on average.
        let is_near = target.abs_diff(self.position) <= SECTORS_PER_TURN;
        if self.motor_on && is_near && then == AfterSeek::Read {
            return self.sector_period() * i64::from(SECTORS_PER_TURN) / 2;
        }
        // TODO: Seek time is a linear approximation (about 1 s across the
        // whole disc); real seeks depend on sled/track jumps.
        let diff = (target as i64 - self.position as i64).unsigned_abs() as i64;
        let spin_up = if self.motor_on { 0 } else { SPIN_UP_DELAY };
        // Hardware needs ~0.1 s even for short seeks (cdrom/timing).
        spin_up + CPU_CLOCK / 10 + diff * 100
    }

    fn stat(&self) -> u8 {
        let mut s = 0;
        if self.motor_on {
            s |= STAT_MOTOR;
        }
        if self.seek_error {
            s |= STAT_SEEK_ERROR;
        }
        if self.shell_open {
            s |= STAT_SHELL_OPEN;
        }
        match self.drive {
            Drive::Idle => {}
            Drive::Seeking { .. } => s |= STAT_SEEKING,
            Drive::Reading => s |= STAT_READING,
            Drive::Playing => s |= STAT_PLAYING,
        }
        s
    }

    fn start_command(&mut self, cmd: u8) {
        let params = std::mem::take(&mut self.params);
        self.command_timer = match cmd {
            0x0A => ACK_DELAY_INIT,
            _ if self.motor_on => ACK_DELAY,
            _ => ACK_DELAY_STOPPED,
        };
        self.command = Some((cmd, params));
    }

    /// Stop delivering sectors/reports that were read but not yet raised.
    fn drop_pending_sectors(&mut self) {
        self.queue.retain(|r| r.irq != INT1_DATA_READY);
    }

    fn ack(&mut self) {
        let s = self.stat();
        self.queue.push_back(Response::new(INT3_ACK, &[s]));
    }

    fn error(&mut self, code: u8) {
        let s = self.stat() | STAT_ERROR;
        self.queue.push_back(Response::new(INT5_ERROR, &[s, code]));
    }

    fn schedule_second(&mut self, r: Response, delay: i64) {
        self.second = Some(r);
        self.second_timer = delay;
    }

    fn start_seek(&mut self, then: AfterSeek) {
        let target = self.setloc.take().unwrap_or(self.position);
        self.drive_timer = self.seek_time(target, then);
        self.motor_on = true;
        self.drive = Drive::Seeking { target, then };
        // A seek starts a new stream: drop buffered CD audio and the XA
        // decoder history.
        self.xa.reset();
        self.audio.clear();
        self.xa_queued = 0;
    }

    // ------------------------------------------------------------------
    // Commands
    // ------------------------------------------------------------------

    fn execute(&mut self, cmd: u8, params: &[u8]) {
        let expected: &[usize] = match cmd {
            0x02 => &[3],
            0x03 => &[0, 1],
            0x0D => &[2],
            0x0E => &[1],
            0x12 | 0x14 => &[1],
            0x19 => &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
            0x00 | 0x17 | 0x18 | 0x1D | 0x1F => &[0, 1, 2, 3, 4, 5, 6, 7, 8],
            _ => &[0],
        };
        if !expected.contains(&params.len()) {
            self.error(ERR_PARAM_COUNT);
            return;
        }
        let needs_disc = matches!(
            cmd,
            0x03..=0x06 | 0x10 | 0x11 | 0x12 | 0x13 | 0x14 | 0x15 | 0x16 | 0x1B | 0x1E
        );
        if needs_disc && self.disc.is_none() {
            self.error(ERR_NOT_READY);
            return;
        }

        match cmd {
            0x01 => {
                // GetStat: the response shows the shell latch, then clears it.
                self.ack();
                if self.disc.is_some() {
                    self.shell_open = false;
                }
                self.seek_error = false;
            }
            0x02 => {
                // Setloc(amm, ass, asect) in BCD.
                if !params.iter().all(|&b| is_bcd(b)) || from_bcd(params[1]) >= 60 {
                    self.error(ERR_INVALID_PARAM);
                    return;
                }
                let msf = Msf::from_bcd(params[0], params[1], params[2]);
                if from_bcd(params[2]) >= 75 {
                    self.error(ERR_INVALID_PARAM);
                    return;
                }
                self.setloc = Some(msf.to_lba());
                self.ack();
            }
            0x03 => {
                // Play([track])
                if let Some(&t) = params.first().filter(|&&t| t != 0) {
                    let disc = self.disc.as_ref().unwrap();
                    let start = disc.track(from_bcd(t)).map(|t| t.start);
                    match start {
                        Some(lba) => self.setloc = Some(lba),
                        None => {
                            self.error(ERR_INVALID_PARAM);
                            return;
                        }
                    }
                }
                self.scan = 0;
                self.ack();
                if self.setloc.is_some() {
                    self.start_seek(AfterSeek::Play);
                } else {
                    self.motor_on = true;
                    self.drive = Drive::Playing;
                    self.drive_timer = self.sector_period();
                }
            }
            0x04 | 0x05 => {
                // Forward / Backward (only meaningful while playing).
                if self.drive != Drive::Playing {
                    self.error(ERR_NOT_READY);
                    return;
                }
                self.scan = if cmd == 0x04 { 1 } else { -1 };
                self.ack();
            }
            0x06 | 0x1B => {
                // ReadN / ReadS
                self.ack();
                if self.setloc.is_some() || self.drive != Drive::Reading {
                    self.start_seek(AfterSeek::Read);
                }
            }
            0x07 => {
                // MotorOn
                if self.motor_on {
                    self.error(ERR_INVALID_COMMAND);
                    return;
                }
                self.ack();
                self.motor_on = self.disc.is_some();
                let s = self.stat();
                self.schedule_second(Response::new(INT2_COMPLETE, &[s]), SPIN_UP_DELAY);
            }
            0x08 => {
                // Stop
                let delay = if !self.motor_on {
                    IDLE_COMPLETE_DELAY
                } else if self.mode & MODE_DOUBLE_SPEED != 0 {
                    STOP_DELAY_2X
                } else {
                    STOP_DELAY_1X
                };
                self.drop_pending_sectors();
                self.drive = Drive::Idle;
                self.ack();
                self.motor_on = false;
                let s = self.stat();
                self.schedule_second(Response::new(INT2_COMPLETE, &[s]), delay);
            }
            0x09 => {
                // Pause: the ack still shows the read/play bit.
                let delay = match self.drive {
                    Drive::Idle => IDLE_COMPLETE_DELAY,
                    _ if self.mode & MODE_DOUBLE_SPEED != 0 => PAUSE_DELAY_2X,
                    _ => PAUSE_DELAY_1X,
                };
                self.drop_pending_sectors();
                self.ack();
                if let Drive::Seeking { target, .. } = self.drive {
                    self.position = target;
                }
                self.drive = Drive::Idle;
                let s = self.stat();
                self.schedule_second(Response::new(INT2_COMPLETE, &[s]), delay);
            }
            0x0A => {
                self.drop_pending_sectors();
                // Init: abort everything, mode = 20h, motor on.
                self.ack();
                self.drive = Drive::Idle;
                self.second = None;
                self.mode = MODE_SIZE_2340;
                self.motor_on = self.disc.is_some();
                self.scan = 0;
                self.last_header = None;
                let s = self.stat();
                self.schedule_second(Response::new(INT2_COMPLETE, &[s]), INIT_DELAY);
            }
            0x0B => {
                self.muted = true;
                self.ack();
            }
            0x0C => {
                self.muted = false;
                self.ack();
            }
            0x0D => {
                self.filter_file = params[0];
                self.filter_channel = params[1];
                self.ack();
            }
            0x0E => {
                self.mode = params[0];
                self.ack();
            }
            0x0F => {
                let s = self.stat();
                let r = [s, self.mode, 0, self.filter_file, self.filter_channel];
                self.queue.push_back(Response::new(INT3_ACK, &r));
            }
            0x10 => {
                // GetlocL: header and subheader of the last data sector.
                match self.last_header {
                    Some(h) if self.motor_on && !matches!(self.drive, Drive::Seeking { .. }) => {
                        self.queue.push_back(Response::new(INT3_ACK, &h));
                    }
                    _ => self.error(ERR_NOT_READY),
                }
            }
            0x11 => {
                // GetlocP: subchannel Q of the current position.
                if !self.motor_on {
                    self.error(ERR_NOT_READY);
                    return;
                }
                let q = self.disc.as_ref().unwrap().subq(self.position);
                let rel = q.relative.to_bcd();
                let abs = q.absolute.to_bcd();
                let track = if q.track == 0xAA {
                    0xAA
                } else {
                    to_bcd(q.track)
                };
                let r = [
                    track,
                    to_bcd(q.index),
                    rel[0],
                    rel[1],
                    rel[2],
                    abs[0],
                    abs[1],
                    abs[2],
                ];
                self.queue.push_back(Response::new(INT3_ACK, &r));
            }
            0x12 => {
                // SetSession: single-session images only have session 1.
                match params[0] {
                    0 => self.error(ERR_INVALID_PARAM),
                    1 => {
                        self.ack();
                        self.setloc = Some(0);
                        self.start_seek(AfterSeek::Complete);
                    }
                    _ => {
                        self.ack();
                        let s = self.stat() | STAT_ERROR;
                        self.schedule_second(
                            Response::new(INT5_ERROR, &[s, ERR_INVALID_COMMAND]),
                            SPIN_UP_DELAY,
                        );
                    }
                }
            }
            0x13 => {
                // GetTN
                let disc = self.disc.as_ref().unwrap();
                let r = [
                    self.stat(),
                    to_bcd(disc.first_track()),
                    to_bcd(disc.last_track()),
                ];
                self.queue.push_back(Response::new(INT3_ACK, &r));
            }
            0x14 => {
                // GetTD(track): 0 = lead-out.
                let disc = self.disc.as_ref().unwrap();
                if !is_bcd(params[0]) {
                    self.error(ERR_INVALID_PARAM);
                    return;
                }
                let n = from_bcd(params[0]);
                let lba = if n == 0 {
                    Some(disc.leadout())
                } else {
                    disc.track(n).map(|t| t.start)
                };
                match lba {
                    Some(lba) => {
                        let m = Msf::from_lba(lba).to_bcd();
                        let r = [self.stat(), m[0], m[1]];
                        self.queue.push_back(Response::new(INT3_ACK, &r));
                    }
                    None => self.error(ERR_INVALID_PARAM),
                }
            }
            0x15 | 0x16 => {
                // SeekL / SeekP
                self.ack();
                self.start_seek(AfterSeek::Complete);
            }
            0x19 => self.test(params),
            0x1A => self.get_id(),
            0x1C => {
                // Reset (controller only; the disc stays).
                let disc = self.disc.take();
                let region = self.region_override;
                let enable = self.irq_enable;
                *self = Self::new();
                self.disc = disc;
                self.region_override = region;
                self.irq_enable = enable;
                self.shell_open = self.disc.is_none();
                self.motor_on = self.disc.is_some();
                self.ack();
            }
            0x1E => {
                // ReadTOC
                self.ack();
                self.drive = Drive::Idle;
                self.motor_on = true;
                let s = self.stat();
                self.schedule_second(Response::new(INT2_COMPLETE, &[s]), READ_TOC_DELAY);
            }
            // Sync, SetClock/GetClock (debug only), GetQ, VideoCD and unknown
            // commands are rejected by the retail controller.
            _ => self.error(ERR_INVALID_COMMAND),
        }
    }

    fn test(&mut self, params: &[u8]) {
        match params[0] {
            // Controller version/date: 1994-09-19, vC0 (SCPH-1001 era).
            0x20 => self
                .queue
                .push_back(Response::new(INT3_ACK, &[0x94, 0x09, 0x19, 0xC0])),
            // Region string of the controller.
            0x22 => self.queue.push_back(Response::new(INT3_ACK, b"for U/C")),
            // Start/stop SCEx counters.
            0x04 => self.ack(),
            0x05 => self.queue.push_back(Response::new(INT3_ACK, &[0, 0])),
            _ => {
                self.queue
                    .push_back(Response::new(INT5_ERROR, &[0x11, ERR_INVALID_PARAM]));
            }
        }
    }

    fn get_id(&mut self) {
        let Some(disc) = self.disc.clone() else {
            self.ack();
            self.schedule_second(
                Response::new(INT5_ERROR, &[0x08, 0x40, 0, 0, 0, 0, 0, 0]),
                GETID_DELAY,
            );
            return;
        };
        self.ack();
        let first = disc.track(disc.first_track());
        if !first.is_some_and(|t| t.kind.is_data()) {
            // Audio CD.
            let s = self.stat() | STAT_ID_ERROR;
            self.schedule_second(
                Response::new(INT5_ERROR, &[s, 0x90, 0, 0, 0, 0, 0, 0]),
                GETID_DELAY,
            );
            return;
        }
        // The SCEx region string lives in the disc's wobble groove, which
        // images do not carry. Use the license text in sector 4 instead and
        // fall back to the configured region (as a modchip would).
        let region = self.region_override.unwrap_or_else(|| {
            let data = disc.read_data(4).unwrap_or_default();
            let text = String::from_utf8_lossy(&data);
            if text.contains("Sony Computer Entertainment Euro") {
                b'E'
            } else if text.contains("Sony Computer Entertainment Inc") {
                b'I'
            } else {
                b'A'
            }
        });
        let mode2 = disc.read_sector(0).map(|s| s.mode() == 2).unwrap_or(true);
        let s = self.stat();
        let r = [
            s,
            0x00,
            if mode2 { 0x20 } else { 0x00 },
            0x00,
            b'S',
            b'C',
            b'E',
            region,
        ];
        self.schedule_second(Response::new(INT2_COMPLETE, &r), GETID_DELAY);
    }

    // ------------------------------------------------------------------
    // Drive mechanics
    // ------------------------------------------------------------------

    fn drive_event(&mut self) {
        match self.drive {
            Drive::Idle => {}
            Drive::Seeking { target, then } => {
                self.position = target;
                let leadout = self.disc.as_ref().map_or(0, |d| d.leadout());
                if target >= leadout {
                    // Seeking past the lead-out stops the drive.
                    self.seek_error = true;
                    self.motor_on = false;
                    self.last_header = None;
                    self.drive = Drive::Idle;
                    let s = self.stat() | STAT_ERROR;
                    self.queue
                        .push_back(Response::new(INT5_ERROR, &[s, ERR_INVALID_PARAM]));
                    return;
                }
                match then {
                    AfterSeek::Complete => {
                        // A data seek ends by reading the target's header.
                        if let Some(disc) = &self.disc {
                            if let Ok(raw) = disc.read_sector(target) {
                                if raw.has_sync() {
                                    let mut h = [0u8; 8];
                                    h.copy_from_slice(&raw.0[12..20]);
                                    self.last_header = Some(h);
                                }
                            }
                        }
                        self.drive = Drive::Idle;
                        let s = self.stat();
                        self.queue.push_back(Response::new(INT2_COMPLETE, &[s]));
                    }
                    AfterSeek::Read => {
                        self.drive = Drive::Reading;
                        self.drive_timer += self.sector_period();
                    }
                    AfterSeek::Play => {
                        self.drive = Drive::Playing;
                        self.drive_timer += self.sector_period();
                    }
                }
            }
            Drive::Reading => {
                self.drive_timer += self.sector_period();
                self.read_sector();
            }
            Drive::Playing => {
                self.drive_timer += self.sector_period();
                self.play_sector();
            }
        }
    }

    fn end_of_disc(&mut self) {
        self.drive = Drive::Idle;
        let s = self.stat();
        self.queue.push_back(Response::new(INT4_DATA_END, &[s]));
    }

    fn read_sector(&mut self) {
        let Some(disc) = self.disc.clone() else {
            self.drive = Drive::Idle;
            return;
        };
        let lba = self.position;
        if lba >= disc.leadout() {
            self.end_of_disc();
            return;
        }
        self.position += 1;
        let raw = disc
            .read_sector(lba)
            .unwrap_or(RawSector([0; RAW_SECTOR_SIZE]));
        let track_is_audio = disc.track_at(lba).is_some_and(|t| !t.kind.is_data());
        if track_is_audio && self.mode & MODE_CDDA == 0 {
            // Reading audio without CDDA mode is a read error.
            let s = self.stat() | STAT_ERROR;
            self.queue
                .push_back(Response::new(INT5_ERROR, &[s, ERR_NOT_READY]));
            self.drive = Drive::Idle;
            return;
        }

        if raw.mode() == 2 || raw.mode() == 1 {
            let mut h = [0u8; 8];
            h.copy_from_slice(&raw.0[12..20]);
            self.last_header = Some(h);
        }

        // XA-ADPCM sectors (real-time audio, form 2) go to the decoder and
        // never raise INT1 when ADPCM is enabled.
        if raw.mode() == 2 && self.mode & MODE_XA_ADPCM != 0 {
            let sub = raw.subheader();
            let submode = sub[2];
            if submode & 0x44 == 0x44 {
                let filtered = self.mode & MODE_XA_FILTER != 0
                    && (sub[0] != self.filter_file || sub[1] != self.filter_channel);
                if !filtered {
                    let coding = XaCoding::from_byte(sub[3]);
                    let mut frames = Vec::with_capacity(4704);
                    self.xa
                        .decode_sector(&raw.0[24..24 + 0x900], coding, &mut |l, r| {
                            frames.push((l, r))
                        });
                    for (l, r) in frames {
                        self.push_audio(l, r, true);
                    }
                }
                return;
            }
        }

        let sector = if self.mode & MODE_SIZE_2340 != 0 {
            raw.0[12..RAW_SECTOR_SIZE].to_vec()
        } else {
            let start = if raw.mode() == 2 { 24 } else { 16 };
            raw.0[start..start + 2048].to_vec()
        };
        let s = self.stat();
        let r = Response {
            irq: INT1_DATA_READY,
            data: vec![s],
            sector: Some(sector),
        };
        // The controller only buffers a limited number of sectors; an
        // undelivered INT1 is replaced by the newer sector.
        if let Some(pos) = self.queue.iter().position(|q| q.irq == INT1_DATA_READY) {
            self.queue[pos] = r;
        } else {
            self.queue.push_back(r);
        }
    }

    fn play_sector(&mut self) {
        let Some(disc) = self.disc.clone() else {
            self.drive = Drive::Idle;
            return;
        };
        let lba = self.position;
        if lba >= disc.leadout() {
            self.end_of_disc();
            return;
        }
        let track = disc.track_at(lba).map(|t| (t.number, t.end));
        // The signal processor measures one channel per sector, in turn.
        self.is_right_peak = !self.is_right_peak;
        let mut peak = 0;
        if let Ok(raw) = disc.read_sector(lba) {
            for f in raw.0.as_chunks::<4>().0 {
                let l = i16::from_le_bytes([f[0], f[1]]);
                let r = i16::from_le_bytes([f[2], f[3]]);
                let measured = if self.is_right_peak { r } else { l };
                peak = peak.max(measured.unsigned_abs().min(0x7FFF));
                if self.scan == 0 {
                    self.push_audio(l, r, false);
                }
            }
        }
        let peak = (peak | (self.is_right_peak as u16) << 15).to_le_bytes();
        let step: i64 = match self.scan {
            0 => 1,
            s => s as i64 * 8,
        };
        let next = (lba as i64 + step).max(0) as u32;
        self.position = next;

        if let Some((number, end)) = track {
            if self.mode & MODE_AUTOPAUSE != 0 && next >= end {
                self.drive = Drive::Idle;
                let s = self.stat();
                self.queue.push_back(Response::new(INT4_DATA_END, &[s]));
                return;
            }
            if self.mode & MODE_REPORT != 0 {
                let q = disc.subq(lba);
                let f = q.absolute.frame;
                if f % 10 == 0 {
                    let (msf, sec_flag) = if f % 20 == 0 {
                        (q.absolute, 0)
                    } else {
                        (q.relative, 0x80)
                    };
                    let m = msf.to_bcd();
                    let r = [
                        self.stat(),
                        to_bcd(number),
                        to_bcd(q.index),
                        m[0],
                        m[1] | sec_flag,
                        m[2],
                        peak[0],
                        peak[1],
                    ];
                    if !self.queue.iter().any(|q| q.irq == INT1_DATA_READY) {
                        self.queue.push_back(Response::new(INT1_DATA_READY, &r));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Mode 2 disc whose sector `n` carries `n as u8` in its user data.
    fn test_disc(sectors: u32) -> Disc {
        let mut img = Vec::new();
        for lba in 0..sectors {
            let data = [lba as u8; 2048];
            let s = RawSector::mode2_form1(Msf::from_lba(lba), [0, 0, 8, 0], &data);
            img.extend_from_slice(&s.0);
        }
        Disc::from_image(Box::new(img)).unwrap()
    }

    /// Run until an interrupt is raised, acknowledge it and return
    /// (irq, response bytes).
    fn wait_irq(cd: &mut CdRom) -> (u8, Vec<u8>) {
        for _ in 0..100_000 {
            cd.advance(1000);
            if cd.irq_flag != 0 {
                let irq = cd.irq_flag;
                let mut resp = Vec::new();
                cd.index = 0;
                while cd.status() & 0x20 != 0 {
                    resp.push(cd.read(1));
                }
                cd.index = 1;
                cd.write(3, 0x1F);
                cd.index = 0;
                return (irq, resp);
            }
        }
        panic!("no interrupt");
    }

    fn command(cd: &mut CdRom, cmd: u8, params: &[u8]) {
        cd.index = 0;
        for &p in params {
            cd.write(2, p);
        }
        cd.write(1, cmd);
    }

    fn cd_with_disc(sectors: u32) -> CdRom {
        let mut cd = CdRom::new();
        cd.insert_disc(test_disc(sectors));
        cd.reset();
        cd.irq_enable = 0x1F;
        cd
    }

    #[test]
    fn getstat_clears_shell_latch() {
        let mut cd = CdRom::new();
        cd.insert_disc(test_disc(10));
        cd.irq_enable = 0x1F;
        command(&mut cd, 0x01, &[]);
        assert!(cd.status() & 0x80 != 0, "busy while transmitting");
        let (irq, r) = wait_irq(&mut cd);
        assert_eq!(irq, 3);
        assert_eq!(r[0] & STAT_SHELL_OPEN, STAT_SHELL_OPEN);
        command(&mut cd, 0x01, &[]);
        let (_, r) = wait_irq(&mut cd);
        assert_eq!(r[0] & STAT_SHELL_OPEN, 0);
    }

    #[test]
    fn getid_licensed_and_no_disc() {
        let mut cd = cd_with_disc(10);
        command(&mut cd, 0x1A, &[]);
        assert_eq!(wait_irq(&mut cd).0, 3);
        let (irq, r) = wait_irq(&mut cd);
        assert_eq!(irq, 2);
        assert_eq!(&r[1..], &[0x00, 0x20, 0x00, b'S', b'C', b'E', b'A']);

        let mut cd = CdRom::new();
        cd.irq_enable = 0x1F;
        command(&mut cd, 0x1A, &[]);
        assert_eq!(wait_irq(&mut cd).0, 3);
        let (irq, r) = wait_irq(&mut cd);
        assert_eq!(irq, 5);
        assert_eq!(&r[..2], &[0x08, 0x40]);
    }

    #[test]
    fn setloc_readn_delivers_sectors() {
        let mut cd = cd_with_disc(40);
        command(&mut cd, 0x0E, &[0x80]); // double speed, 2048-byte sectors
        wait_irq(&mut cd);
        command(&mut cd, 0x02, &[0x00, 0x02, 0x16]); // LBA 16
        wait_irq(&mut cd);
        command(&mut cd, 0x06, &[]);
        assert_eq!(wait_irq(&mut cd).0, 3);
        for expected in 16..19u8 {
            let (irq, r) = wait_irq(&mut cd);
            assert_eq!(irq, 1);
            assert_eq!(r[0] & STAT_READING, STAT_READING);
            cd.write(3, 0x80); // want data
            let mut buf = Vec::new();
            while cd.status() & 0x40 != 0 {
                buf.push(cd.read(2));
            }
            assert_eq!(buf.len(), 2048);
            assert!(buf.iter().all(|&b| b == expected));
            cd.write(3, 0x00);
        }
        // GetlocL reports the header of the last sector.
        command(&mut cd, 0x10, &[]);
        let (_, r) = wait_irq(&mut cd);
        assert_eq!(&r[..4], &[0x00, 0x02, 0x18, 0x02]);
        command(&mut cd, 0x09, &[]);
        assert_eq!(wait_irq(&mut cd).0, 3);
        let (irq, r) = wait_irq(&mut cd);
        // A sector INT1 may still be queued ahead of the pause INT2.
        let (irq, r) = if irq == 1 {
            wait_irq(&mut cd)
        } else {
            (irq, r)
        };
        assert_eq!(irq, 2);
        assert_eq!(r[0] & STAT_READING, 0);
    }

    #[test]
    fn whole_sector_mode() {
        let mut cd = cd_with_disc(30);
        command(&mut cd, 0x0E, &[0xA0]);
        wait_irq(&mut cd);
        command(&mut cd, 0x02, &[0x00, 0x02, 0x05]);
        wait_irq(&mut cd);
        command(&mut cd, 0x1B, &[]);
        wait_irq(&mut cd);
        assert_eq!(wait_irq(&mut cd).0, 1);
        cd.write(3, 0x80);
        let mut n = 0;
        let mut first = [0u8; 4];
        while cd.status() & 0x40 != 0 {
            let b = cd.read(2);
            if n < 4 {
                first[n] = b;
            }
            n += 1;
        }
        assert_eq!(n, 2340);
        assert_eq!(first, [0x00, 0x02, 0x05, 0x02]);
    }

    #[test]
    fn sector_timing_single_speed() {
        let mut cd = cd_with_disc(30);
        cd.mode = 0;
        cd.drive = Drive::Reading;
        cd.drive_timer = SECTOR_CYCLES_1X;
        cd.advance((SECTOR_CYCLES_1X - 10) as u32);
        assert!(cd.queue.is_empty());
        cd.advance(20);
        assert_eq!(cd.irq_flag, 1);
    }

    #[test]
    fn errors() {
        let mut cd = cd_with_disc(10);
        command(&mut cd, 0x02, &[0x00]);
        let (irq, r) = wait_irq(&mut cd);
        assert_eq!((irq, r[1]), (5, ERR_PARAM_COUNT));
        command(&mut cd, 0x02, &[0x00, 0x99, 0x00]);
        let (irq, r) = wait_irq(&mut cd);
        assert_eq!((irq, r[1]), (5, ERR_INVALID_PARAM));
        command(&mut cd, 0x00, &[]);
        let (irq, r) = wait_irq(&mut cd);
        assert_eq!((irq, r[1]), (5, ERR_INVALID_COMMAND));
        let mut cd = CdRom::new();
        cd.irq_enable = 0x1F;
        command(&mut cd, 0x06, &[]);
        let (irq, r) = wait_irq(&mut cd);
        assert_eq!((irq, r[1]), (5, ERR_NOT_READY));
    }

    #[test]
    fn toc_commands() {
        let mut cd = cd_with_disc(1000);
        command(&mut cd, 0x13, &[]);
        let (_, r) = wait_irq(&mut cd);
        assert_eq!(&r[1..], &[0x01, 0x01]);
        command(&mut cd, 0x14, &[0x00]);
        let (_, r) = wait_irq(&mut cd);
        // 1000 sectors + 150 = 1150 = 00:15:25
        assert_eq!(&r[1..], &[0x00, 0x15]);
        command(&mut cd, 0x14, &[0x01]);
        let (_, r) = wait_irq(&mut cd);
        assert_eq!(&r[1..], &[0x00, 0x02]);
        command(&mut cd, 0x19, &[0x20]);
        let (_, r) = wait_irq(&mut cd);
        assert_eq!(r, [0x94, 0x09, 0x19, 0xC0]);
    }

    #[test]
    fn irq_edge_and_param_fifo() {
        let mut cd = cd_with_disc(10);
        cd.irq_enable = 0;
        command(&mut cd, 0x01, &[]);
        for _ in 0..100 {
            cd.advance(1000);
        }
        assert_eq!(cd.irq_flag, 3);
        assert!(!cd.update_irq());
        cd.index = 1;
        cd.write(2, 0x1F);
        assert!(cd.update_irq(), "enabling a pending flag is an edge");
        assert!(!cd.update_irq());
        cd.index = 0;
        for i in 0..20 {
            cd.write(2, i);
        }
        assert_eq!(cd.status() & 0x18, 0, "FIFO full, not empty");
        cd.index = 1;
        cd.write(3, 0x40);
        assert_eq!(cd.status() & 0x18, 0x18);
    }

    /// Raw Mode 2 Form 2 XA-ADPCM sector: mono 37.8 kHz 4-bit, every
    /// nibble +4 with shift 0 / filter 0 (a constant 0x4000 level).
    fn xa_sector(lba: u32, file: u8, channel: u8) -> [u8; RAW_SECTOR_SIZE] {
        let mut raw =
            RawSector::mode2_form1(Msf::from_lba(lba), [file, channel, 0x64, 0], &[0; 2048]).0;
        for portion in raw[24..24 + 0x900].as_chunks_mut::<128>().0 {
            portion[..16].fill(0);
            portion[16..].fill(0x44);
        }
        raw
    }

    #[test]
    fn xa_adpcm_sectors_feed_cd_audio_and_skip_int1() {
        let mut img = Vec::new();
        img.extend_from_slice(
            &RawSector::mode2_form1(Msf::from_lba(0), [0, 0, 8, 0], &[0; 2048]).0,
        );
        for lba in 1..20 {
            img.extend_from_slice(&xa_sector(lba, 1, 2));
        }
        let mut cd = CdRom::new();
        cd.insert_disc(Disc::from_image(Box::new(img)).unwrap());
        cd.reset();
        cd.irq_enable = 0x1F;
        command(
            &mut cd,
            0x0E,
            &[MODE_XA_ADPCM | MODE_XA_FILTER | MODE_DOUBLE_SPEED],
        );
        wait_irq(&mut cd);
        command(&mut cd, 0x0D, &[1, 2]); // Setfilter file 1 channel 2
        wait_irq(&mut cd);
        command(&mut cd, 0x02, &[0x00, 0x02, 0x01]); // LBA 1
        wait_irq(&mut cd);
        command(&mut cd, 0x1B, &[]); // ReadS
        assert_eq!(wait_irq(&mut cd).0, 3);
        // Run long enough for several sectors; none should raise INT1.
        for _ in 0..20_000 {
            cd.advance(1000);
            assert_ne!(cd.irq_flag & 7, 1, "XA sector delivered as data");
        }
        assert_ne!(cd.status() & 0x04, 0, "ADPBUSY");
        let mut peak = 0;
        for _ in 0..4704 {
            let (l, r) = cd.audio_sample();
            assert_eq!(l, r);
            peak = peak.max(l);
        }
        let expected = (0x4000 * 0x73EB / 0x8000) as i16;
        assert!((peak - expected).abs() < 0x100, "peak {peak:#x}");

        // ADPCM mute (register 3.3 bit 0) silences XA only.
        cd.index = 3;
        cd.write(3, 0x01);
        assert_eq!(cd.audio_sample(), (0, 0));
    }

    #[test]
    fn cd_da_play_applies_volume_matrix() {
        let cue = "FILE \"d.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 01 00:00:10\n";
        let mut img = Vec::new();
        for lba in 0..10 {
            img.extend_from_slice(
                &RawSector::mode2_form1(Msf::from_lba(lba), [0, 0, 8, 0], &[0; 2048]).0,
            );
        }
        for _ in 0..40 {
            for _ in 0..588 {
                img.extend_from_slice(&1000i16.to_le_bytes());
                img.extend_from_slice(&(-2000i16).to_le_bytes());
            }
        }
        let disc = Disc::from_cue(cue, |_| Ok(Box::new(img.clone()))).unwrap();
        let mut cd = CdRom::new();
        cd.insert_disc(disc);
        cd.reset();
        cd.irq_enable = 0x1F;
        // Index 2: reg 2 = L->L, reg 3 = L->R. Index 3: reg 1 = R->R,
        // reg 2 = R->L, reg 3 bit 5 applies.
        cd.index = 2;
        cd.write(2, 0x80);
        cd.write(3, 0x00);
        cd.index = 3;
        cd.write(1, 0x80);
        cd.write(2, 0x20);
        cd.write(3, 0x20);
        command(&mut cd, 0x0C, &[]); // Demute
        wait_irq(&mut cd);
        command(&mut cd, 0x03, &[0x02]); // Play track 2
        wait_irq(&mut cd);
        for _ in 0..20_000 {
            cd.advance(1000);
        }
        // Skip a few frames, then check the matrix.
        let (l, r) = cd.audio_sample();
        assert_eq!(l, 1000 - 500);
        assert_eq!(r, -2000);
        command(&mut cd, 0x0B, &[]); // Mute
        wait_irq(&mut cd);
        assert_eq!(cd.audio_sample(), (0, 0));
    }

    #[test]
    fn play_reports_carry_position_and_peak_level() {
        let cue = "FILE \"d.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n";
        let mut img = Vec::new();
        for _ in 0..60 * 588 {
            img.extend_from_slice(&1000i16.to_le_bytes());
            img.extend_from_slice(&(-2000i16).to_le_bytes());
        }
        let disc = Disc::from_cue(cue, |_| Ok(Box::new(img.clone()))).unwrap();
        let mut cd = CdRom::new();
        cd.insert_disc(disc);
        cd.reset();
        cd.irq_enable = 0x1F;
        command(&mut cd, 0x0E, &[MODE_CDDA | MODE_REPORT]);
        wait_irq(&mut cd);
        command(&mut cd, 0x03, &[]);
        assert_eq!(wait_irq(&mut cd).0, INT3_ACK);
        let peak = |r: &[u8]| match u16::from_le_bytes([r[6], r[7]]) {
            v if v & 0x8000 != 0 => assert_eq!(v & 0x7FFF, 2000),
            v => assert_eq!(v, 1000),
        };
        // Absolute time at frame 0, time within the track at frame 10.
        let (irq, r) = wait_irq(&mut cd);
        assert_eq!(irq, INT1_DATA_READY);
        assert_eq!(r[1..6], [0x01, 0x01, 0x00, 0x02, 0x00]);
        peak(&r);
        let (_, r) = wait_irq(&mut cd);
        assert_eq!(r[1..6], [0x01, 0x01, 0x00, 0x80, 0x10]);
        peak(&r);
    }

    #[test]
    fn a_paused_drive_reads_on_without_a_full_seek() {
        let mut cd = CdRom::new();
        cd.insert_disc(test_disc(600));
        cd.position = 100;
        cd.motor_on = true;
        let near = cd.seek_time(101, AfterSeek::Read);
        assert!(near < cd.sector_period() * i64::from(SECTORS_PER_TURN));
        assert!(near < cd.seek_time(500, AfterSeek::Read));
        cd.motor_on = false;
        assert!(cd.seek_time(101, AfterSeek::Read) >= SPIN_UP_DELAY);
    }
}

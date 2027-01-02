//! I/O that both CPUs have: interrupts, display status, the IPC registers
//! between the CPUs, DMA, keys, and a small BIOS that only has the
//! exception vectors.

use crate::backup::Backup;
use crate::card::Card;
use crate::gpu::Vram;
use crate::sound::{self, Sound};
use crate::spi::Spi;
use emu_core::arm7_bios;
use emu_core::cpu_arm7tdmi::{Arm7Tdmi, MemoryArm7};
use emu_core::rtc_seiko::{Lines, Model, SeikoRtc};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

/// Index of the ARM9 in per-CPU arrays
pub const ARM9: usize = 0;
/// Index of the ARM7 in per-CPU arrays
pub const ARM7: usize = 1;

/// Interrupt bits of IE and IF
pub mod irq {
    pub const VBLANK: u32 = 1 << 0;
    pub const HBLANK: u32 = 1 << 1;
    pub const VCOUNT: u32 = 1 << 2;
    pub const TIMER0: u32 = 1 << 3;
    pub const DMA0: u32 = 1 << 8;
    pub const IPC_SYNC: u32 = 1 << 16;
    pub const IPC_SEND_EMPTY: u32 = 1 << 17;
    pub const IPC_RECV_NOT_EMPTY: u32 = 1 << 18;
    pub const CARD_DONE: u32 = 1 << 19;
    /// The 3D engine's command FIFO has room
    pub const GXFIFO: u32 = 1 << 21;
    /// A byte on the ARM7's SPI bus is through
    pub const SPI: u32 = 1 << 23;
}

/// Register offsets from $04000000
pub mod reg {
    pub const DISPSTAT: u32 = 0x004;
    pub const VCOUNT: u32 = 0x006;
    pub const KEYINPUT: u32 = 0x130;
    pub const EXTKEYIN: u32 = 0x136;
    /// The lines of the clock on the ARM7: data, clock, select, and their directions
    pub const RTC: u32 = 0x138;
    pub const IPCSYNC: u32 = 0x180;
    pub const IPCFIFOCNT: u32 = 0x184;
    pub const IPCFIFOSEND: u32 = 0x188;
    pub const IME: u32 = 0x208;
    pub const IE: u32 = 0x210;
    pub const IF: u32 = 0x214;
    pub const AUXSPICNT: u32 = 0x1A0;
    pub const ROMCTRL: u32 = 0x1A4;
    pub const SPICNT: u32 = 0x1C0;
    pub const SPIDATA: u32 = 0x1C2;
    /// EXMEMCNT on the ARM9: bit 11 gives the cartridge bus to the ARM7
    pub const EXMEMCNT: u32 = 0x204;
    /// Read from $04100000
    pub const IPCFIFORECV: u32 = 0x10_0000;
    /// Cartridge data, read from $04100010
    pub const CARD_DATA: u32 = 0x10_0010;
}

/// Lines of a frame that are shown
pub const VISIBLE_LINES: u16 = 192;

const FIFO_DEPTH: usize = 16;

/// The registers between the CPUs: IPCSYNC and the two FIFOs
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Ipc {
    /// IPCSYNC output bits (8-11) of each CPU
    sync_out: [u8; 2],
    /// IPCSYNC bit 14: IRQ from the other CPU allowed
    sync_irq_enabled: [bool; 2],
    /// An IPCSYNC IRQ is waiting to go to the CPU
    sync_irq: [bool; 2],
    /// FIFOCNT bits 2 (send empty IRQ), 10 (receive not empty IRQ), 15 (on)
    fifo_control: [u16; 2],
    /// Words sent by each CPU, not received yet. In cells: reading the
    /// receive register takes a word.
    fifo: RefCell<[VecDeque<u32>; 2]>,
    last_received: Cell<[u32; 2]>,
    error: Cell<[bool; 2]>,
    /// The FIFO conditions at the last [`Ipc::take_irqs`], to find their edges
    was_send_empty: [bool; 2],
    was_recv_not_empty: [bool; 2],
}

impl Ipc {
    fn sync(&self, cpu: usize) -> u16 {
        u16::from(self.sync_out[cpu ^ 1])
            | u16::from(self.sync_out[cpu]) << 8
            | u16::from(self.sync_irq_enabled[cpu]) << 14
    }

    fn write_sync_high(&mut self, cpu: usize, val: u8) {
        self.sync_out[cpu] = val & 0xF;
        self.sync_irq_enabled[cpu] = val & 0x40 != 0;
        if val & 0x20 != 0 && self.sync_irq_enabled[cpu ^ 1] {
            self.sync_irq[cpu ^ 1] = true;
        }
    }

    fn fifo_count(&self, cpu: usize) -> u16 {
        let fifo = self.fifo.borrow();
        let (send, recv) = (&fifo[cpu], &fifo[cpu ^ 1]);
        u16::from(send.is_empty())
            | u16::from(send.len() == FIFO_DEPTH) << 1
            | u16::from(recv.is_empty()) << 8
            | u16::from(recv.len() == FIFO_DEPTH) << 9
            | u16::from(self.error.get()[cpu]) << 14
            | self.fifo_control[cpu]
    }

    fn write_fifo_count(&mut self, cpu: usize, byte: usize, val: u8) {
        let mask = if byte == 0 { 0x0004 } else { 0x8400 };
        let val = u16::from(val) << (8 * byte);
        self.fifo_control[cpu] = self.fifo_control[cpu] & !mask | val & mask;
        if val & 0x0008 != 0 {
            self.fifo.get_mut()[cpu].clear();
        }
        if val & 0x4000 != 0 {
            self.error.get_mut()[cpu] = false;
        }
    }

    fn enabled(&self, cpu: usize) -> bool {
        self.fifo_control[cpu] & 0x8000 != 0
    }

    fn send(&mut self, cpu: usize, word: u32) {
        if !self.enabled(cpu) {
            return;
        }
        let fifo = &mut self.fifo.get_mut()[cpu];
        if fifo.len() < FIFO_DEPTH {
            fifo.push_back(word);
        } else {
            self.error.get_mut()[cpu] = true;
        }
    }

    fn receive(&self, cpu: usize) -> u32 {
        let mut last = self.last_received.get();
        if self.enabled(cpu) {
            match self.fifo.borrow_mut()[cpu ^ 1].pop_front() {
                Some(word) => last[cpu] = word,
                None => {
                    let mut error = self.error.get();
                    error[cpu] = true;
                    self.error.set(error);
                }
            }
            self.last_received.set(last);
        }
        last[cpu]
    }

    /// The word that a CPU's next [`Ipc::receive`] gives
    fn peek(&self, cpu: usize) -> u32 {
        let next = self.fifo.borrow()[cpu ^ 1].front().copied();
        next.filter(|_| self.enabled(cpu))
            .unwrap_or(self.last_received.get()[cpu])
    }

    /// Interrupt requests for a CPU since the last call
    pub fn take_irqs(&mut self, cpu: usize) -> u32 {
        let mut irqs = 0;
        if std::mem::take(&mut self.sync_irq[cpu]) {
            irqs |= irq::IPC_SYNC;
        }
        let fifo = self.fifo.get_mut();
        let send_empty = self.fifo_control[cpu] & 0x0004 != 0 && fifo[cpu].is_empty();
        let recv_not_empty = self.fifo_control[cpu] & 0x0400 != 0 && !fifo[cpu ^ 1].is_empty();
        if send_empty && !self.was_send_empty[cpu] {
            irqs |= irq::IPC_SEND_EMPTY;
        }
        if recv_not_empty && !self.was_recv_not_empty[cpu] {
            irqs |= irq::IPC_RECV_NOT_EMPTY;
        }
        self.was_send_empty[cpu] = send_empty;
        self.was_recv_not_empty[cpu] = recv_not_empty;
        irqs
    }
}

/// What both CPUs use. It goes with the CPU that runs: the other one's is
/// empty in the meantime.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Shared {
    /// 4 MB main RAM
    #[serde(with = "emu_core::serde_state::blob")]
    pub main_ram: Vec<u8>,
    /// Line being drawn
    pub vcount: u16,
    /// The line is at its end, which is not seen
    pub hblank: bool,
    pub ipc: Ipc,
    /// Pressed keys, KEYINPUT bits (0 = pressed): A, B, Select, Start,
    /// Right, Left, Up, Down, R, L
    pub keys: u16,
    /// X (bit 0) and Y (bit 1), 0 = pressed
    pub ext_keys: u8,
    /// 32 KB shared work RAM, split between the CPUs by WRAMCNT
    #[serde(with = "emu_core::serde_state::blob")]
    pub wram: Vec<u8>,
    /// WRAMCNT: 0 all the ARM9's, 1 first half the ARM7's, 2 second half the
    /// ARM7's, 3 all the ARM7's
    pub wramcnt: u8,
    pub card: Card,
    /// The nine VRAM banks: the ARM9's, but banks C and D can be the ARM7's
    pub vram: Vram,
    /// The save chip, which stays when the console restarts
    pub backup: Backup,
    /// The ARM7's SPI bus, with the touch screen
    pub spi: Spi,
}

impl Shared {
    pub fn new(main_ram_size: usize) -> Self {
        Self {
            main_ram: vec![0; main_ram_size],
            keys: 0x3FF,
            ext_keys: 3,
            wram: vec![0; SHARED_WRAM_SIZE],
            ..Self::default()
        }
    }

    pub(crate) fn prepare_state(&mut self) -> bool {
        self.main_ram.len() == crate::MAIN_RAM_SIZE
            && self.wram.len() == SHARED_WRAM_SIZE
            && self.vcount < crate::LINES
            && self.wramcnt <= 3
            && self
                .ipc
                .fifo
                .borrow()
                .iter()
                .all(|fifo| fifo.len() <= FIFO_DEPTH)
            && self.vram.prepare_state()
            && self.backup.is_valid()
            && self.spi.is_valid()
    }

    /// The part of shared work RAM that a CPU has: its start and size
    pub fn wram_part(&self, cpu: usize) -> Option<(usize, usize)> {
        let half = SHARED_WRAM_SIZE / 2;
        let arm7 = match self.wramcnt & 3 {
            0 => None,
            1 => Some((0, half)),
            2 => Some((half, half)),
            _ => Some((0, SHARED_WRAM_SIZE)),
        };
        match (cpu, arm7) {
            (ARM7, part) => part,
            (_, None) => Some((0, SHARED_WRAM_SIZE)),
            (_, Some((0, size))) if size == half => Some((half, half)),
            (_, Some((_, size))) if size == half => Some((0, half)),
            _ => None,
        }
    }

    /// Where a CPU's address in shared work RAM is, if it has that part
    pub fn wram_offset(&self, cpu: usize, addr: u32) -> Option<usize> {
        let (start, size) = self.wram_part(cpu)?;
        (!self.wram.is_empty()).then(|| start + (addr as usize & (size - 1)))
    }
}

/// Read from RAM that is mirrored, at an address that is a multiple of N. Its size is a
/// power of two, or 0 while the other CPU has it.
#[inline(always)]
pub fn read_ram<const N: usize>(ram: &[u8], addr: u32) -> [u8; N] {
    let at = addr as usize & ram.len().wrapping_sub(1);
    let bytes = ram.get(at..).and_then(|ram| ram.first_chunk());
    bytes.copied().unwrap_or([0; N])
}

/// Write to RAM as [`read_ram`] reads it.
#[inline(always)]
pub fn write_ram<const N: usize>(ram: &mut [u8], addr: u32, bytes: [u8; N]) {
    let at = addr as usize & ram.len().wrapping_sub(1);
    if let Some(ram) = ram.get_mut(at..).and_then(|ram| ram.first_chunk_mut()) {
        *ram = bytes;
    }
}

/// Size of the shared work RAM
const SHARED_WRAM_SIZE: usize = 32 * 1024;

/// I/O registers of one CPU
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Io {
    cpu: usize,
    /// Written values of the plain registers, from $04000000
    #[serde(with = "emu_core::serde_state::blob")]
    pub regs: Vec<u8>,
    /// IF: interrupts waiting
    pub iflags: u32,
    pub timers: Timers,
    /// The sound, which the ARM7 has
    pub sound: Sound,
    /// The clock, which the ARM7 has
    rtc: SeikoRtc,
    /// DMA channels that are copying, one bit each. A copy to the DMA
    /// registers does not start its own channel again.
    dma_running: u8,
    /// DMA channels whose enable bit has gone on since the last look
    dma_started: u8,
}

/// The four timers of a CPU. They count at 33.51 MHz divided by 1, 64, 256
/// or 1024, or count the overflows of the timer before (count-up), and
/// start again from their reload value when they overflow. The reload
/// values and controls are in the register array.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Timers {
    counter: [u16; 4],
    /// Cycles not yet counted, below one tick of the prescaler
    remainder: [u64; 4],
}

impl Timers {
    /// Counter value of timer `n`
    pub fn counter(&self, n: usize) -> u16 {
        self.counter[n]
    }
}

impl Io {
    pub fn new(cpu: usize, size: usize) -> Self {
        let mut regs = vec![0; size];
        // POSTFLG: past the BIOS's boot
        if let Some(postflg) = regs.get_mut(0x300) {
            *postflg = 1;
        }
        Self {
            cpu,
            regs,
            iflags: 0,
            timers: Timers::default(),
            sound: Sound::default(),
            rtc: SeikoRtc::new(Model::S35180),
            dma_running: 0,
            dma_started: 0,
        }
    }

    pub(crate) fn is_valid(&self, cpu: usize, size: usize) -> bool {
        self.cpu == cpu
            && self.regs.len() == size
            && self.timers.remainder.iter().all(|&r| r < 1024)
            && self.dma_running == 0
            && self.dma_started <= 0xF
            && self.sound.is_valid()
    }

    /// Run the timers for `cycles` of 33.51 MHz
    pub fn run_timers(&mut self, cycles: u64) {
        let mut overflows_before = 0;
        for n in 0..4 {
            let at = 0x100 + 4 * n as u32;
            let control = self.reg16(at + 2);
            if control & 0x80 == 0 {
                overflows_before = 0;
                continue;
            }
            let ticks = if n > 0 && control & 4 != 0 {
                overflows_before
            } else {
                let shift = [0, 6, 8, 10][usize::from(control & 3)];
                let total = self.timers.remainder[n] + cycles;
                self.timers.remainder[n] = total & ((1 << shift) - 1);
                total >> shift
            };
            let reload = u64::from(self.reg16(at));
            let value = u64::from(self.timers.counter[n]) + ticks;
            overflows_before = 0;
            if value > 0xFFFF {
                let period = 0x1_0000 - reload;
                let past = value - 0x1_0000;
                overflows_before = 1 + past / period;
                self.timers.counter[n] = (reload + past % period) as u16;
                if control & 0x40 != 0 {
                    self.iflags |= irq::TIMER0 << n;
                }
            } else {
                self.timers.counter[n] = value as u16;
            }
        }
    }

    pub fn reg16(&self, offset: u32) -> u16 {
        let o = offset as usize;
        u16::from_le_bytes([self.regs[o], self.regs[o + 1]])
    }

    pub fn reg32(&self, offset: u32) -> u32 {
        let o = offset as usize;
        u32::from_le_bytes(self.regs[o..o + 4].try_into().unwrap())
    }

    pub fn set_reg32(&mut self, offset: u32, val: u32) {
        let o = offset as usize;
        self.regs[o..o + 4].copy_from_slice(&val.to_le_bytes());
    }

    fn dispstat(&self, vcount: u16) -> u16 {
        let stored = self.reg16(reg::DISPSTAT);
        let setting = stored >> 8 | (stored & 0x80) << 1;
        stored & 0xFFB8
            | u16::from((VISIBLE_LINES..262).contains(&vcount))
            | u16::from(vcount == setting) << 2
    }

    /// The interrupt of the HBlank, if DISPSTAT allows it
    pub fn hblank_irq(&mut self) {
        if self.reg16(reg::DISPSTAT) & 0x10 != 0 {
            self.iflags |= irq::HBLANK;
        }
    }

    /// Interrupts for a new line: VBlank and VCount match, as DISPSTAT allows them
    pub fn line_irqs(&mut self, vcount: u16) {
        let stored = self.reg16(reg::DISPSTAT);
        let setting = stored >> 8 | (stored & 0x80) << 1;
        if vcount == VISIBLE_LINES && stored & 0x08 != 0 {
            self.iflags |= irq::VBLANK;
        }
        if vcount == setting && stored & 0x20 != 0 {
            self.iflags |= irq::VCOUNT;
        }
    }

    /// IME, IE and IF allow an interrupt
    pub fn irq_pending(&self) -> bool {
        self.reg16(reg::IME) & 1 != 0 && self.halt_irq_pending()
    }

    /// IE and IF have an interrupt in common, whatever IME says
    pub fn halt_irq_pending(&self) -> bool {
        self.reg32(reg::IE) & self.iflags != 0
    }

    /// A byte of the 16-bit register at `offset` that changes by itself, or
    /// `None` for a plain register
    fn live_register(&self, offset: u32, shared: &Shared) -> Option<u16> {
        Some(match offset {
            reg::DISPSTAT => self.dispstat(shared.vcount) | u16::from(shared.hblank) << 1,
            reg::VCOUNT => shared.vcount,
            reg::KEYINPUT => shared.keys,
            // X and Y (0 = pressed), pen (0 = on the screen), hinge open
            reg::EXTKEYIN if self.cpu == ARM7 => {
                0x003C | u16::from(shared.ext_keys & 3) | u16::from(shared.spi.pen.is_none()) << 6
            }
            reg::SPIDATA if self.cpu == ARM7 => u16::from(shared.spi.output),
            reg::RTC if self.cpu == ARM7 => {
                let lines = self.reg16(reg::RTC);
                match lines & 0x10 {
                    0 => lines & !1 | u16::from(self.rtc.output()),
                    _ => lines,
                }
            }
            reg::IPCSYNC => shared.ipc.sync(self.cpu),
            reg::IPCFIFOCNT => shared.ipc.fifo_count(self.cpu),
            reg::IF => self.iflags as u16,
            0x100 | 0x104 | 0x108 | 0x10C => self.timers.counter(((offset - 0x100) / 4) as usize),
            reg::ROMCTRL => shared.card.control() as u16,
            0x1A2 => u16::from(shared.backup.output),
            0x1A6 => (shared.card.control() >> 16) as u16,
            // VRAMSTAT (banks C and D the ARM7's) and WRAMSTAT on the ARM7
            // (WRAMCNT is a byte at $247 on the ARM9)
            0x240 if self.cpu == ARM7 => shared.vram.arm7_banks() | u16::from(shared.wramcnt) << 8,
            0x246 if self.cpu == ARM9 => {
                u16::from(self.regs[0x246]) | u16::from(shared.wramcnt) << 8
            }
            0x216 => (self.iflags >> 16) as u16,
            _ => return None,
        })
    }

    /// Read `N` bytes of I/O at `offset`
    pub fn read<const N: usize>(&self, offset: u32, shared: &Shared) -> [u8; N] {
        if offset == reg::IPCFIFORECV || offset == reg::CARD_DATA {
            let word = if offset == reg::CARD_DATA {
                shared.card.read_data()
            } else {
                shared.ipc.receive(self.cpu)
            };
            let word = word.to_le_bytes();
            return std::array::from_fn(|i| word[i % 4]);
        }
        std::array::from_fn(|i| {
            let at = offset + i as u32;
            match self.live_register(at & !1, shared) {
                Some(val) => val.to_le_bytes()[at as usize & 1],
                None => self.regs.get(at as usize).copied().unwrap_or(0),
            }
        })
    }

    /// A byte of I/O for the debugger: without taking data, as [`Io::read`] does
    /// at the receive register and the cartridge's data port
    pub fn peek(&self, offset: u32, shared: &Shared) -> u8 {
        let word = match offset & !3 {
            reg::IPCFIFORECV => shared.ipc.peek(self.cpu),
            reg::CARD_DATA => shared.card.peek_data(),
            _ => return self.read::<1>(offset, shared)[0],
        };
        word.to_le_bytes()[offset as usize & 3]
    }

    /// Write bytes of I/O at `offset`
    pub fn write(&mut self, offset: u32, bytes: &[u8], shared: &mut Shared) {
        if offset == reg::IPCFIFOSEND && bytes.len() == 4 {
            shared
                .ipc
                .send(self.cpu, u32::from_le_bytes(bytes.try_into().unwrap()));
            return;
        }
        for (i, &byte) in bytes.iter().enumerate() {
            let at = offset + i as u32;
            match at {
                reg::IF..=0x217 => self.iflags &= !(u32::from(byte) << (8 * (at - reg::IF))),
                0x181 => shared.ipc.write_sync_high(self.cpu, byte),
                0x184 | 0x185 => shared
                    .ipc
                    .write_fifo_count(self.cpu, (at - 0x184) as usize, byte),
                0x004 => self.regs[4] = self.regs[4] & 0x47 | byte & 0xB8,
                // Timer control: starting a timer loads its reload value
                0x102 | 0x106 | 0x10A | 0x10E => {
                    let n = ((at - 0x102) / 4) as usize;
                    if self.regs[at as usize] & 0x80 == 0 && byte & 0x80 != 0 {
                        self.timers.counter[n] = self.reg16(at - 2);
                        self.timers.remainder[n] = 0;
                    }
                    self.regs[at as usize] = byte;
                }
                // A DMA channel starts only when its enable bit goes on:
                // changing its other bits while it is on starts nothing
                0xBB | 0xC7 | 0xD3 | 0xDF => {
                    let ch = (at - 0xBB) / 12;
                    if self.regs[at as usize] & 0x80 == 0 && byte & 0x80 != 0 {
                        self.dma_started |= 1 << ch;
                    }
                    self.regs[at as usize] = byte;
                }
                0x247 if self.cpu == ARM9 => shared.wramcnt = byte & 3,
                reg::RTC if self.cpu == ARM7 => {
                    self.regs[at as usize] = byte;
                    self.rtc.set_lines(Lines {
                        select: byte & 4 != 0,
                        clock: byte & 2 != 0,
                        data: byte & 1 != 0,
                    });
                }
                // A byte to the save chip
                0x1A2 => shared.backup.transfer(byte, self.reg16(reg::AUXSPICNT)),
                // SPICNT's busy bit stays 0: a byte is through at once
                reg::SPICNT if self.cpu == ARM7 => self.regs[at as usize] = byte & 3,
                reg::SPIDATA if self.cpu == ARM7 => {
                    if shared.spi.transfer(byte, self.reg16(reg::SPICNT)) {
                        self.iflags |= irq::SPI;
                    }
                }
                // The top byte of ROMCTRL can start a transfer
                0x1A7 => {
                    self.regs[at as usize] = byte;
                    let command = self.regs[0x1A8..0x1B0].try_into().unwrap();
                    shared.card.write_control(self.reg32(reg::ROMCTRL), command);
                }
                // The top byte of SOUNDxCNT starts and stops a channel
                sound::FIRST..0x500 if self.cpu == ARM7 && at & 0xF == 3 => {
                    let ch = (at - sound::FIRST) as usize / 16;
                    let was_on = self.regs[at as usize] & 0x80 != 0;
                    match (was_on, byte & 0x80 != 0) {
                        (false, true) => self.sound.start(ch),
                        (true, false) => self.sound.stop(ch),
                        _ => {}
                    }
                    self.regs[at as usize] = byte;
                }
                0x006 | 0x007 | 0x130..=0x137 | 0x180 | 0x186..=0x18B => {}
                _ => {
                    if let Some(r) = self.regs.get_mut(at as usize) {
                        *r = byte;
                    }
                }
            }
        }
    }

    /// The DMA channels switched on since the last call
    pub fn take_dma_started(&mut self) -> impl Iterator<Item = usize> {
        let started = std::mem::take(&mut self.dma_started);
        (0..4).filter(move |ch| started & (1 << ch) != 0)
    }
}

/// How DMA timing is encoded on a CPU
#[derive(Debug, Clone, Copy)]
pub struct DmaKind {
    /// Bits of the word count
    pub count_mask: u32,
    /// Shift of the start timing in the control word
    pub timing_shift: u32,
    pub timing_mask: u32,
}

pub const DMA_ARM9: DmaKind = DmaKind {
    count_mask: 0x1F_FFFF,
    timing_shift: 27,
    timing_mask: 7,
};

pub const DMA_ARM7: DmaKind = DmaKind {
    count_mask: 0xFFFF,
    timing_shift: 28,
    timing_mask: 3,
};

/// DMA start timings
pub mod timing {
    pub const IMMEDIATE: u32 = 0;
    pub const VBLANK: u32 = 1;
    /// Each line of the picture, on the ARM9
    pub const HBLANK: u32 = 2;
    /// A word from the cartridge is ready, on the ARM9
    pub const CARD_ARM9: u32 = 5;
    /// The same on the ARM7
    pub const CARD_ARM7: u32 = 2;
    /// The 3D engine's command FIFO wants more
    pub const GXFIFO: u32 = 7;
}

/// Run DMA channel `ch` of `bus` if it is on and waits for `when`. `io` finds
/// the I/O registers in the bus, which the copy itself can read and write.
/// Returns whether it ran.
pub fn run_dma<B: MemoryArm7>(
    bus: &mut B,
    io: fn(&mut B) -> &mut Io,
    kind: DmaKind,
    ch: usize,
    when: u32,
) -> bool {
    let regs = io(bus);
    let base = 0xB0 + 12 * ch as u32;
    let control = regs.reg32(base + 8);
    if control & (1 << 31) == 0
        || (control >> kind.timing_shift) & kind.timing_mask != when
        || regs.dma_running & 1 << ch != 0
    {
        return false;
    }
    regs.dma_running |= 1 << ch;
    let (mut src, mut dst) = (regs.reg32(base), regs.reg32(base + 4));
    let mask = if kind.timing_shift == 28 && ch != 3 {
        0x3FFF
    } else {
        kind.count_mask
    };
    let count = match control & mask {
        0 => mask + 1,
        n => n,
    };
    let word = control & (1 << 26) != 0;
    let size: u32 = if word { 4 } else { 2 };
    let step = |ctrl: u32| match ctrl {
        1 => size.wrapping_neg(),
        2 => 0,
        _ => size,
    };
    let (src_step, dst_step) = (step((control >> 23) & 3), step((control >> 21) & 3));
    for _ in 0..count {
        if word {
            let v = bus.read_word(src & !3);
            bus.write_word(dst & !3, v);
        } else {
            let v = bus.read_halfword(src & !1);
            bus.write_halfword(dst & !1, v);
        }
        src = src.wrapping_add(src_step);
        dst = dst.wrapping_add(dst_step);
    }
    let regs = io(bus);
    regs.dma_running &= !(1 << ch);
    let repeat = control & (1 << 25) != 0 && when != timing::IMMEDIATE;
    if !repeat {
        let control = regs.reg32(base + 8);
        regs.set_reg32(base + 8, control & !(1 << 31));
    }
    // A repeating transfer goes on from where it stopped
    if repeat {
        regs.set_reg32(base, src);
        if (control >> 21) & 3 != 3 {
            regs.set_reg32(base + 4, dst);
        }
    }
    if control & (1 << 30) != 0 {
        regs.iflags |= irq::DMA0 << ch;
    }
    true
}

/// Carry out a call of the DS BIOS. Returns false for calls that are not there
/// (they return at once).
pub fn bios_call<M: MemoryArm7>(cpu: &mut Arm7Tdmi<M>, number: u32) -> bool {
    match number {
        // IntrWait, and VBlankIntrWait
        0x04 | 0x05 => {
            if number == 0x05 {
                cpu.gpr[0] = 1;
                cpu.gpr[1] = 1;
            }
            let (discard_old, flags) = (cpu.gpr[0] != 0, cpu.gpr[1] as u16);
            if !cpu.memory.take_awaited_interrupts(flags) || discard_old {
                cpu.memory.write_halfword(0x0400_0000 + reg::IME, 1);
                cpu.wait_for_interrupts(flags);
            }
            true
        }
        // Halt
        0x06 => {
            cpu.halted = true;
            true
        }
        // The same as on the GBA, some with other numbers
        0x09 => arm7_bios::call(cpu, 0x06),
        0x0D => arm7_bios::call(cpu, 0x08),
        0x0B | 0x0C | 0x10..=0x16 | 0x18 => arm7_bios::call(cpu, number),
        // GetCRC16 of the bytes from r1, whose number is in r2
        0x0E => {
            let [start, from, length] = [cpu.gpr[0], cpu.gpr[1], cpu.gpr[2]];
            let halfword = |i: u32| cpu.memory.read_halfword(from.wrapping_add(i * 2));
            // More than the main RAM would only read the same bytes again
            let halfwords = (length / 2).min(MAX_CRC_BYTES / 2);
            let sum = (0..halfwords).fold(start as u16, |crc, i| {
                crc16(crc, &halfword(i).to_le_bytes())
            });
            if halfwords > 0 {
                cpu.gpr[3] = u32::from(halfword(halfwords - 1));
            }
            cpu.gpr[0] = u32::from(sum);
            true
        }
        // IsDebugger: no, this is a console from the shop
        0x0F => {
            cpu.gpr[0] = 0;
            true
        }
        _ => false,
    }
}

/// GetCRC16 reads no more than this
const MAX_CRC_BYTES: u32 = 4 * 1024 * 1024;

/// The checksum of the BIOS (CRC-16 with the polynomial $A001), going on from
/// `start`
pub fn crc16(start: u16, bytes: &[u8]) -> u16 {
    bytes.iter().fold(start, |crc, &byte| {
        (0..8).fold(crc ^ u16::from(byte), |crc, _| {
            crc >> 1 ^ if crc & 1 != 0 { 0xA001 } else { 0 }
        })
    })
}

/// Take the interrupts in `flags` out of those at `addr`, where the game's
/// handler notes them; returns whether there were any
pub fn take_interrupts<M: MemoryArm7>(memory: &mut M, addr: u32, flags: u16) -> bool {
    let occurred = memory.read_word(addr);
    memory.write_word(addr, occurred & !u32::from(flags));
    occurred & u32::from(flags) != 0
}

/// A small BIOS: the exception vectors; WaitByLoop (call 3), the one call
/// that the built-in GBA calls do not stand in for, and that is only about
/// time; and the interrupt handler caller, which calls the game's handler
/// (ARM9: at the end of DTCM, found through CP15; ARM7: at $0380FFFC). Other
/// exceptions return at once.
pub fn bios_stub(arm9: bool) -> Vec<u8> {
    let vectors = [
        0xEAFF_FFFEu32, // reset: b .
        0xE1B0_F00E,    // undefined: movs pc, lr
        0xEA00_0074,    // swi: b $1E0
        0xE25E_F004,    // prefetch abort: subs pc, lr, #4
        0xE25E_F008,    // data abort: subs pc, lr, #8
        0xE1A0_0000,    // reserved
        0xEA00_0038,    // irq: b $100
        0xE25E_F004,    // fiq: subs pc, lr, #4
    ];
    let find_handler: &[u32] = if arm9 {
        &[
            0xEE19_0F11, // mrc p15, 0, r0, c9, c1, 0: DTCM region
            0xE1A0_0620, // mov r0, r0, lsr #12
            0xE1A0_0600, // mov r0, r0, lsl #12
            0xE280_0901, // add r0, r0, #0x4000: end of DTCM
        ]
    } else {
        &[0xE3A0_0301] // mov r0, #0x04000000: $03FFFFFC below
    };
    let mut code = vec![0xE92D_500F]; // stmfd sp!, {r0-r3, r12, lr}
    code.extend_from_slice(find_handler);
    code.extend_from_slice(&[
        0xE28F_E000, // add lr, pc, #0
        0xE510_F004, // ldr pc, [r0, #-4]
        0xE8BD_500F, // ldmfd sp!, {r0-r3, r12, lr}
        0xE25E_F004, // subs pc, lr, #4
    ]);
    let swi = [
        0xE92D_1000, // stmfd sp!, {r12}
        0xE55E_C002, // ldrb r12, [lr, #-2]: the call number, ARM or Thumb
        0xE35C_0003, // cmp r12, #3
        0x1A00_0001, // bne the return
        0xE250_0001, // subs r0, r0, #1: WaitByLoop, 4 cycles a loop
        0xCAFF_FFFD, // bgt the subs
        0xE8BD_1000, // ldmfd sp!, {r12}
        0xE1B0_F00E, // movs pc, lr
    ];
    let mut bios = vec![0u8; 0x200];
    for (at, words) in [(0, &vectors[..]), (0x100, &code[..]), (0x1E0, &swi[..])] {
        for (i, word) in words.iter().enumerate() {
            bios[at + i * 4..at + i * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
    }
    bios
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_sync_and_fifo_between_the_cpus() {
        let mut shared = Shared::new(16);
        let (mut io9, mut io7) = (Io::new(ARM9, 0x400), Io::new(ARM7, 0x400));
        // ARM7 allows the IRQ, ARM9 writes 5 and asks for it
        io7.write(0x181, &[0x40], &mut shared);
        io9.write(0x181, &[0x25], &mut shared);
        assert_eq!(io7.read::<2>(reg::IPCSYNC, &shared), [5, 0x40]);
        assert_eq!(shared.ipc.take_irqs(ARM7), irq::IPC_SYNC);

        // FIFO, on at both ends, receive IRQ on the ARM7
        io9.write(reg::IPCFIFOCNT, &[0, 0x80], &mut shared);
        io7.write(reg::IPCFIFOCNT, &[0, 0x84], &mut shared);
        assert_eq!(shared.ipc.take_irqs(ARM7), 0);
        io9.write(reg::IPCFIFOSEND, &0x1234_5678u32.to_le_bytes(), &mut shared);
        assert_eq!(shared.ipc.take_irqs(ARM7), irq::IPC_RECV_NOT_EMPTY);
        assert_eq!(io7.read::<2>(reg::IPCFIFOCNT, &shared)[1] & 1, 0);
        let word = io7.read::<4>(reg::IPCFIFORECV, &shared);
        assert_eq!(u32::from_le_bytes(word), 0x1234_5678);
        assert_eq!(io7.read::<2>(reg::IPCFIFOCNT, &shared)[1] & 1, 1);
    }

    #[test]
    fn timers_count_overflow_and_cascade() {
        let mut shared = Shared::new(16);
        let mut io = Io::new(ARM7, 0x400);
        // Timer 0: reload $FFF0, divide by 64, IRQ; timer 1 counts its
        // overflows
        io.write(0x100, &0xFFF0u16.to_le_bytes(), &mut shared);
        io.write(0x102, &[0xC1], &mut shared);
        io.write(0x106, &[0x84], &mut shared);
        io.run_timers(64 * 15);
        assert_eq!(io.read::<2>(0x100, &shared), [0xFF, 0xFF]);
        assert_eq!(io.iflags, 0);
        io.run_timers(64 * 17 + 10);
        // 32 ticks from $FFF0: two overflows, then at $FFF0 again
        assert_eq!(u16::from_le_bytes(io.read::<2>(0x100, &shared)), 0xFFF0);
        assert_eq!(u16::from_le_bytes(io.read::<2>(0x104, &shared)), 2);
        assert_eq!(io.iflags, irq::TIMER0);
        // The 10 cycles left over count towards the next tick
        io.run_timers(54);
        assert_eq!(u16::from_le_bytes(io.read::<2>(0x100, &shared)), 0xFFF1);
    }

    #[test]
    fn vblank_interrupt_and_acknowledge() {
        let mut shared = Shared::new(16);
        let mut io = Io::new(ARM9, 0x400);
        io.write(reg::DISPSTAT, &[0x08], &mut shared);
        io.write(reg::IE, &[1], &mut shared);
        io.write(reg::IME, &[1], &mut shared);
        io.line_irqs(100);
        assert!(!io.irq_pending());
        io.line_irqs(VISIBLE_LINES);
        assert!(io.irq_pending());
        shared.vcount = VISIBLE_LINES;
        assert_eq!(io.read::<1>(reg::DISPSTAT, &shared)[0], 0x09);
        io.write(reg::IF, &[1], &mut shared);
        assert!(!io.irq_pending());
    }
}

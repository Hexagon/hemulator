//! Sharp SM5xx 4-bit microcontroller family.
//!
//! The LCD handhelds of the 1980s use a handful of closely related chips.
//! All of them run from a 32.768 kHz watch crystal and combine a small 4-bit
//! core with an LCD driver, a free-running divider and a buzzer output:
//!
//! | Chip  | ROM    | RAM     | LCD                  | Sound                |
//! |-------|--------|---------|----------------------|----------------------|
//! | SM500 | 1.2 KB | 4x10x4  | shift registers, 56  | R1 pin               |
//! | SM5A  | 1.8 KB | 5x13x4  | shift registers, 72  | R1 pin               |
//! | SM510 | 2.7 KB | 128x4   | RAM mapped, 2x64 + 8 | divider gated by R   |
//! | SM511 | 4 KB   | 128x4   | RAM mapped, 2x64 + 8 | melody ROM           |
//! | SM512 | 4 KB   | 128x4   | RAM mapped, 3x64 + 8 | melody ROM           |
//!
//! [`Sm5xx`] holds the state and everything the chips share. The instruction
//! decoders live in [`sm510`], [`sm511`] and [`sm500`].
//!
//! # Program counter
//!
//! The low six bits of the program counter are not a binary counter but a
//! linear feedback shift register, so consecutive instructions are scattered
//! over a 64-byte page. Addresses in this crate are always the raw PC value,
//! which is also the offset in a ROM dump.

mod disasm;
mod melody;
mod sm500;
mod sm510;
mod sm511;

use serde::{Deserialize, Serialize};
use std::cell::Cell;

/// Frequency of the watch crystal that clocks every chip of the family.
pub const CLOCK_HZ: u32 = 32_768;

/// Number of LCD segments that [`Sm5xx::segments`] can describe.
pub const MAX_SEGMENTS: usize = 256;

/// LCD segment states, one bit per segment.
///
/// The numbering is the one used by artwork files:
/// - SM51x: `64 * group + 4 * segment + common`, groups are a, b, bs, c
/// - SM500/SM5A: `8 * group + 2 * segment + common`
pub type SegmentBits = [u64; MAX_SEGMENTS / 64];

/// A member of the SM5xx family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Model {
    Sm500,
    Sm5a,
    Sm510,
    Sm511,
    Sm512,
}

impl Model {
    /// Parse a chip name such as `SM510`, ignoring padding after it.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim_end_matches(['\0', '_', ' ']);
        Some(match name {
            "SM500" => Self::Sm500,
            "SM5A" | "SM5L" | "KB1013VK12" => Self::Sm5a,
            "SM510" => Self::Sm510,
            "SM511" => Self::Sm511,
            "SM512" => Self::Sm512,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Sm500 => "Sharp SM500",
            Self::Sm5a => "Sharp SM5A",
            Self::Sm510 => "Sharp SM510",
            Self::Sm511 => "Sharp SM511",
            Self::Sm512 => "Sharp SM512",
        }
    }

    /// Size of the program address space.
    pub fn program_size(self) -> usize {
        match self {
            Self::Sm500 | Self::Sm5a => 0x800,
            Self::Sm510 | Self::Sm511 | Self::Sm512 => 0x1000,
        }
    }

    /// SM500 and SM5A: LCD fed from shift registers, one stack level.
    pub fn is_sm500_type(self) -> bool {
        matches!(self, Self::Sm500 | Self::Sm5a)
    }

    /// SM511 and SM512 play tunes from a separate melody ROM.
    pub fn has_melody_rom(self) -> bool {
        matches!(self, Self::Sm511 | Self::Sm512)
    }

    fn stack_levels(self) -> usize {
        if self.is_sm500_type() {
            1
        } else {
            2
        }
    }

    /// Number of 4-bit LCD output groups of the shift register chips.
    fn o_groups(self) -> usize {
        match self {
            Self::Sm500 => 7,
            Self::Sm5a => 9,
            _ => 0,
        }
    }

    /// RAM address bits.
    fn data_mask(self) -> u8 {
        match self {
            Self::Sm500 => 0x3F,
            _ => 0x7F,
        }
    }
}

/// How the R outputs of an SM510/SM5A drive the buzzer (a mask option).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BuzzerSource {
    /// R is output as written; the program toggles the pin itself.
    Direct,
    /// R gates the given divider bit, so the chip makes the tone.
    Divider(u8),
}

/// A register as shown in a debugger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Register {
    pub name: &'static str,
    pub value: u16,
    pub bits: u8,
}

/// Input pins of the chip, as wired on the board around it.
pub trait Pins {
    /// Level of K1-K4 (bits 0-3) while the given lines are driven. `select`
    /// is the S output, or the R output on SM500/SM5A.
    fn read_k(&self, select: u8) -> u8;
    /// Level of the BA (alpha) pin. Pulled up when not connected.
    fn read_ba(&self) -> bool;
    /// Level of the B (beta) pin. Pulled up when not connected.
    fn read_b(&self) -> bool;
}

/// A chip of the SM5xx family.
#[derive(Clone, Serialize, Deserialize)]
pub struct Sm5xx {
    pub(crate) model: Model,
    pub(crate) buzzer: BuzzerSource,
    #[serde(skip)]
    pub(crate) rom: Vec<u8>,
    #[serde(skip)]
    pub(crate) melody_rom: Vec<u8>,

    // Core
    pub(crate) pc: u16,
    pub(crate) prev_pc: u16,
    /// Current opcode. Extended opcodes include their second byte.
    pub(crate) op: u16,
    pub(crate) prev_op: u16,
    pub(crate) param: u8,
    pub(crate) stack: [u16; 2],
    pub(crate) acc: u8,
    pub(crate) bl: u8,
    pub(crate) bm: u8,
    /// Extra RAM address bit, valid for one instruction after SBM.
    pub(crate) bm_high: u8,
    pub(crate) carry: bool,
    pub(crate) skip: bool,
    pub(crate) halted: bool,
    pub(crate) ram: Vec<u8>,
    /// Crystal clocks per machine cycle (2 = 16 kHz, 4 = 8 kHz).
    pub(crate) clock_div: u8,
    pub(crate) cycles: u64,

    // Divider
    pub(crate) div: u16,
    /// One second signal, set when the divider overflows.
    pub(crate) gamma: bool,

    // Outputs
    pub(crate) w: u8,
    pub(crate) s_out: u8,
    pub(crate) r: u8,
    pub(crate) r_out: u8,

    // LCD driver
    pub(crate) l: u8,
    pub(crate) x: u8,
    pub(crate) y: u8,
    /// LCD backplate; bit 0 turns the display on. Bit 3 is the SM5A CN flag.
    pub(crate) bp: u8,
    /// LCD bleeder current off.
    pub(crate) bc: bool,

    // Melody generator (SM511/SM512)
    pub(crate) melody_rd: u8,
    pub(crate) melody_address: u8,
    pub(crate) melody_step_count: u8,
    pub(crate) melody_duty_count: u8,
    pub(crate) melody_duty_index: u8,

    // SM500/SM5A
    /// LCD output latch W.
    pub(crate) o: [u8; 9],
    /// LCD shift register W'.
    pub(crate) ox: [u8; 9],
    pub(crate) mx: u8,
    pub(crate) cb: u8,
    pub(crate) rsub: bool,

    /// See [`Sm5xx::take_undefined`].
    #[serde(skip)]
    undefined: Option<(u16, u16)>,
    /// Cells of the RAM that the last instruction has read and written, for
    /// breakpoints
    #[serde(skip)]
    pub(crate) cell_read: Cell<Option<usize>>,
    #[serde(skip)]
    pub(crate) cell_written: Option<usize>,
}

impl Sm5xx {
    /// Create a chip with the given mask ROMs, in its power-on state.
    pub fn new(model: Model, buzzer: BuzzerSource, rom: Vec<u8>, melody_rom: Vec<u8>) -> Self {
        let mut cpu = Self {
            model,
            buzzer,
            rom,
            melody_rom,
            pc: 0,
            prev_pc: 0,
            op: 0,
            prev_op: 0,
            param: 0,
            stack: [0; 2],
            acc: 0,
            bl: 0,
            bm: 0,
            bm_high: 0,
            carry: false,
            skip: false,
            halted: false,
            ram: vec![0; 128],
            clock_div: 2,
            cycles: 0,
            div: 0,
            gamma: false,
            w: 0,
            s_out: 0,
            r: 0,
            r_out: 0,
            l: 0,
            x: 0,
            y: 0,
            bp: 0,
            bc: false,
            melody_rd: 0,
            melody_address: 0,
            melody_step_count: 0,
            melody_duty_count: 0,
            melody_duty_index: 0,
            o: [0; 9],
            ox: [0; 9],
            mx: 0,
            cb: 0,
            rsub: false,
            undefined: None,
            cell_read: Cell::new(None),
            cell_written: None,
        };
        cpu.acl();
        cpu
    }

    /// Take the batteries out and put them back.
    pub fn power_cycle(&mut self) {
        let rom = std::mem::take(&mut self.rom);
        let melody_rom = std::mem::take(&mut self.melody_rom);
        *self = Self::new(self.model, self.buzzer, rom, melody_rom);
    }

    /// Continue from a saved state, which does not include the ROMs.
    pub fn restore(&mut self, state: Self) {
        let rom = std::mem::take(&mut self.rom);
        let melody_rom = std::mem::take(&mut self.melody_rom);
        *self = Self {
            rom,
            melody_rom,
            ..state
        };
    }

    /// Pulse the ACL (all clear) pin. RAM keeps its contents.
    pub fn acl(&mut self) {
        self.skip = false;
        self.halted = false;
        self.bm_high = 0;
        self.op = 0;
        self.prev_op = 0;
        self.bp = 1;
        self.bc = false;
        self.y = 0;
        self.r = 0;
        self.r_out = 0;

        if self.model.is_sm500_type() {
            self.branch(0, 0xF, 0);
            self.push_stack();
            self.op_idiv();
            self.gamma = true;
            self.cb = 0;
            self.rsub = false;
            self.r = 0xF;
        } else {
            self.branch(3, 7, 0);
        }
        self.clock_div = 2;
        if self.model.has_melody_rom() {
            self.melody_rd &= !1;
            self.clock_div = 4;
        }
        self.prev_pc = self.pc;
    }

    /// Execute one instruction and return how many crystal clocks it takes.
    ///
    /// The caller must then call [`tick`](Self::tick) that many times to
    /// advance the divider and sound hardware.
    pub fn step<P: Pins>(&mut self, pins: &P) -> u32 {
        if self.halted {
            // The one second signal or a pressed key wakes the chip
            if !self.gamma && self.read_k(pins) == 0 {
                self.cycles += 1;
                return 1;
            }
            self.halted = false;
            if self.model.is_sm500_type() {
                self.cb = 0;
                self.branch(0, 0, 0);
            } else {
                self.branch(1, 0, 0);
            }
            return self.finish(1);
        }

        self.cell_read.set(None);
        self.cell_written = None;
        self.prev_op = self.op;
        self.prev_pc = self.pc;
        self.op = u16::from(self.fetch());
        let mut machine_cycles = 1;
        if self.has_argument(self.op as u8) {
            self.param = self.fetch();
            machine_cycles += 1;
        }

        if self.skip {
            self.skip = false;
            self.op = 0;
        } else {
            machine_cycles += match self.model {
                Model::Sm500 | Model::Sm5a => self.execute_sm500(pins),
                Model::Sm510 => self.execute_sm510(pins),
                Model::Sm511 | Model::Sm512 => self.execute_sm511(pins),
            };
        }
        self.finish(machine_cycles)
    }

    fn finish(&mut self, machine_cycles: u32) -> u32 {
        let clocks = machine_cycles * u32::from(self.clock_div);
        self.cycles += u64::from(clocks);
        clocks
    }

    /// Advance the divider and the sound hardware by one crystal clock.
    pub fn tick(&mut self) {
        self.div = (self.div + 1) & 0x7FFF;
        if self.div == 0 {
            self.gamma = true;
        }
        self.clock_sound();
    }

    /// Level of the R output pins.
    pub fn r_pins(&self) -> u8 {
        self.r_out
    }

    /// Level of the S output pins.
    pub fn s_pins(&self) -> u8 {
        self.s_out
    }

    pub fn model(&self) -> Model {
        self.model
    }

    /// Program counter: the ROM address of the next instruction.
    pub fn pc(&self) -> u16 {
        self.pc
    }

    /// Crystal clocks since power on.
    pub fn cycles(&self) -> u64 {
        self.cycles
    }

    /// The program ROM as loaded.
    pub fn rom(&self) -> &[u8] {
        &self.rom
    }

    /// The melody ROM as loaded, empty on chips without one.
    pub fn melody_rom(&self) -> &[u8] {
        &self.melody_rom
    }

    /// RAM contents, one nibble per byte.
    pub fn ram(&self) -> &[u8] {
        &self.ram
    }

    /// Whether the chip sleeps until the next second or key press.
    pub fn is_halted(&self) -> bool {
        self.halted
    }

    /// Whether the state fits the chip, for states from outside.
    pub fn is_consistent(&self) -> bool {
        self.ram.len() == 128
            && self.ram.iter().all(|nibble| *nibble < 16)
            && matches!(self.clock_div, 1..=4)
            && self.melody_duty_index < 4
            && self.acc < 16
            && self.bl < 16
            && self.bm < 8
    }

    /// Registers for display in a debugger.
    pub fn registers(&self) -> Vec<Register> {
        let register = |name, value: u16, bits| Register { name, value, bits };
        let mut list = vec![
            register("PC", self.pc, 12),
            register("ACC", self.acc.into(), 4),
            register("BL", self.bl.into(), 4),
            register("BM", self.bm.into(), 3),
            register("SR", self.stack[0], 12),
        ];
        if self.model.stack_levels() == 2 {
            list.push(register("RR", self.stack[1], 12));
        }
        list.push(register("DIV", self.div, 15));
        list.push(register("R", self.r_out.into(), 4));
        if self.model.is_sm500_type() {
            list.push(register("CB", self.cb.into(), 4));
            list.push(register("MX", self.mx.into(), 4));
        } else {
            list.push(register("S", self.s_out.into(), 8));
            list.push(register("X", self.x.into(), 4));
            list.push(register("L", self.l.into(), 4));
            list.push(register("Y", self.y.into(), 4));
        }
        if self.model.has_melody_rom() {
            list.push(register("MEL", self.melody_address.into(), 8));
        }
        list
    }

    /// Flags for display in a debugger.
    pub fn flags(&self) -> [(&'static str, bool); 5] {
        [
            ("C", self.carry),
            ("Skip", self.skip),
            ("Halt", self.halted),
            ("Gamma", self.gamma),
            ("LCD", self.bp & 1 != 0 && !self.bc),
        ]
    }

    /// LCD segments that are driven right now.
    pub fn segments(&self) -> SegmentBits {
        let mut bits = SegmentBits::default();
        if self.bp & 1 == 0 || self.bc {
            return bits;
        }
        if self.model.is_sm500_type() {
            for group in 0..self.model.o_groups() {
                // Common 0 shows the latch and common 1 the shift register
                for (common, value) in [self.o[group], self.ox[group]].into_iter().enumerate() {
                    for segment in 0..4 {
                        if value >> segment & 1 != 0 {
                            let index = 8 * group + 2 * segment + common;
                            bits[index / 64] |= 1 << (index % 64);
                        }
                    }
                }
            }
            return bits;
        }

        let group = |base: usize| {
            self.ram[base..base + 16]
                .iter()
                .enumerate()
                .fold(0u64, |acc, (i, nibble)| {
                    acc | u64::from(nibble & 0xF) << (4 * i)
                })
        };
        bits[0] = group(0x60);
        bits[1] = group(0x70);
        // bs1 blinks at 1 Hz where Y is set, bs2 is static
        let blink = if self.div & 0x4000 != 0 { self.y } else { 0 };
        bits[2] = u64::from(self.l & !blink & 0xF) | u64::from(self.x & 0xF) << 4;
        if self.model == Model::Sm512 {
            bits[3] = group(0x50);
        }
        bits
    }

    /// Whether the opcode is followed by an argument byte.
    pub(crate) fn has_argument(&self, op: u8) -> bool {
        match self.model {
            Model::Sm500 | Model::Sm5a => matches!(op, 0x5E | 0x5F),
            Model::Sm510 => matches!(op, 0x5F | 0x70..=0x7F),
            Model::Sm511 | Model::Sm512 => matches!(op, 0x5F..=0x61 | 0x68..=0x6B | 0x70..=0x7F),
        }
    }

    // --- Buses ---

    /// The address that follows `pc` in execution order.
    pub(crate) fn next_pc(pc: u16) -> u16 {
        let feedback = if (pc >> 1 ^ pc) & 1 == 0 { 0x20 } else { 0 };
        (pc & !0x3F) | feedback | (pc >> 1 & 0x1F)
    }

    /// Read the program ROM as the chip decodes it.
    pub(crate) fn read_rom(&self, address: u16) -> u8 {
        let address = usize::from(address) & (self.model.program_size() - 1);
        let offset = match self.model {
            Model::Sm500 if address >= 0x4C0 => return 0,
            // The last page is one block, mirrored four times
            Model::Sm5a if address >= 0x700 => address & 0x73F,
            // Every 1 KB bank has only eleven 64-byte pages
            Model::Sm510 if address & 0x3FF >= 0x2C0 => return 0,
            _ => address,
        };
        self.rom.get(offset).copied().unwrap_or(0)
    }

    fn fetch(&mut self) -> u8 {
        let value = self.read_rom(self.pc);
        self.pc = Self::next_pc(self.pc);
        value
    }

    /// Map a RAM address to its cell, or `None` where the chip has no RAM.
    fn ram_cell(&self, address: u8) -> Option<usize> {
        let address = address & self.model.data_mask();
        let (row, column) = (address >> 4, address & 0xF);
        match self.model {
            Model::Sm500 => (column < 10).then_some(usize::from(address)),
            Model::Sm5a => Some(usize::from(row.min(4) << 4 | column.min(0xC))),
            _ => Some(usize::from(address)),
        }
    }

    /// Read RAM through the chip's address decoder.
    pub(crate) fn read_ram_at(&self, address: u8) -> u8 {
        self.ram_cell(address).map_or(0, |cell| self.ram[cell])
    }

    fn ram_address(&self) -> u8 {
        self.bm_high | self.bm << 4 | self.bl
    }

    fn read_ram(&self) -> u8 {
        let address = self.ram_address();
        self.cell_read.set(self.ram_cell(address));
        self.read_ram_at(address)
    }

    fn write_ram(&mut self, value: u8) {
        if let Some(cell) = self.ram_cell(self.ram_address()) {
            self.cell_written = Some(cell);
            self.ram[cell] = value & 0xF;
        }
    }

    fn read_k<P: Pins>(&self, pins: &P) -> u8 {
        let select = if self.model.is_sm500_type() {
            self.r_out
        } else {
            self.s_out
        };
        pins.read_k(select) & 0xF
    }

    fn push_stack(&mut self) {
        if self.model.stack_levels() == 2 {
            self.stack[1] = self.stack[0];
        }
        self.stack[0] = self.pc;
    }

    fn pop_stack(&mut self) {
        self.pc = self.stack[0];
        if self.model.stack_levels() == 2 {
            self.stack[0] = self.stack[1];
        }
    }

    /// Jump to bank `pu`, page `pm`, step `pl`.
    fn branch(&mut self, pu: u8, pm: u8, pl: u8) {
        let address = u16::from(pu) << 10 | u16::from(pm & 0xF) << 6 | u16::from(pl & 0x3F);
        self.pc = address & (self.model.program_size() as u16 - 1);
    }

    /// The chip ignores undefined opcodes. Remember them for diagnostics.
    fn note_undefined(&mut self) {
        self.undefined = Some((self.prev_pc, self.op));
    }

    /// Address and opcode of the last undefined instruction since the
    /// previous call.
    pub fn take_undefined(&mut self) -> Option<(u16, u16)> {
        self.undefined.take()
    }

    fn op_bits(&self, mask: u8) -> u8 {
        self.op as u8 & mask
    }

    // --- Instructions shared by all chips ---

    /// LBL xy: load BM and BL.
    fn op_lbl(&mut self) {
        self.bl = self.param & 0xF;
        self.bm = (self.param & self.model.data_mask()) >> 4;
    }

    /// EXBLA: exchange BL and ACC.
    fn op_exbla(&mut self) {
        std::mem::swap(&mut self.bl, &mut self.acc);
    }

    /// INCB: increment BL, skip on overflow. The SM500 counter is one bit
    /// shorter as far as the skip is concerned.
    fn op_incb(&mut self) {
        self.bl = (self.bl + 1) & 0xF;
        let end = if self.model.is_sm500_type() { 8 } else { 0 };
        self.skip = self.bl == end;
    }

    /// DECB: decrement BL, skip on underflow.
    fn op_decb(&mut self) {
        self.bl = self.bl.wrapping_sub(1) & 0xF;
        self.skip = self.bl == 0xF;
    }

    /// EXC x: exchange ACC and RAM, then XOR BM with x.
    fn op_exc(&mut self) {
        let value = self.read_ram();
        self.write_ram(self.acc);
        self.acc = value;
        self.bm ^= self.op_bits(3);
    }

    /// EXCI x: EXC x, INCB.
    fn op_exci(&mut self) {
        self.op_exc();
        self.op_incb();
    }

    /// EXCD x: EXC x, DECB.
    fn op_excd(&mut self) {
        self.op_exc();
        self.op_decb();
    }

    /// LDA x: load ACC from RAM, then XOR BM with x.
    fn op_lda(&mut self) {
        self.acc = self.read_ram();
        self.bm ^= self.op_bits(3);
    }

    /// LAX x: load ACC. Only the first of several LAX in a row counts.
    fn op_lax(&mut self) {
        if self.op & !0xF != self.prev_op & !0xF {
            self.acc = self.op_bits(0xF);
        }
    }

    /// ADD: add RAM to ACC, carry is not affected.
    fn op_add(&mut self) {
        self.acc = (self.acc + self.read_ram()) & 0xF;
    }

    /// ADD11/ADDC: add RAM and carry to ACC, skip on carry.
    fn op_add11(&mut self) {
        let sum = self.acc + self.read_ram() + u8::from(self.carry);
        self.carry = sum > 0xF;
        self.skip = self.carry;
        self.acc = sum & 0xF;
    }

    /// ADX x: add x to ACC, skip on carry. ADX 10 (decimal correction) never
    /// skips.
    fn op_adx(&mut self) {
        let x = self.op_bits(0xF);
        let sum = self.acc + x;
        self.skip = x != 10 && sum > 0xF;
        self.acc = sum & 0xF;
    }

    /// COMA: complement ACC.
    fn op_coma(&mut self) {
        self.acc ^= 0xF;
    }

    /// TAM: skip if ACC equals RAM.
    fn op_tam(&mut self) {
        self.skip = self.acc == self.read_ram();
    }

    /// TMI x: skip if RAM bit x is set.
    fn op_tmi(&mut self) {
        self.skip = self.read_ram() >> self.op_bits(3) & 1 != 0;
    }

    /// TIS: skip if the one second signal is clear, then clear it.
    fn op_tis(&mut self) {
        self.skip = !self.gamma;
        self.gamma = false;
    }

    /// RM x: reset RAM bit x.
    fn op_rm(&mut self) {
        self.write_ram(self.read_ram() & !(1 << self.op_bits(3)));
    }

    /// SM x: set RAM bit x.
    fn op_sm(&mut self) {
        self.write_ram(self.read_ram() | 1 << self.op_bits(3));
    }

    /// IDIV: reset the divider. SM500 and SM5A keep the fast low bits.
    fn op_idiv(&mut self) {
        self.div = if self.model.is_sm500_type() {
            self.div & 0x3F
        } else {
            0
        };
    }

    /// DTA: load ACC from the top of the divider.
    fn op_dta(&mut self) {
        self.acc = (self.div >> 11) as u8 & 0xF;
    }

    /// RTN1/RTNS: return and skip.
    fn op_rtn1(&mut self) {
        self.pop_stack();
        self.rsub = false;
        self.skip = true;
    }
}

#[cfg(test)]
mod tests;

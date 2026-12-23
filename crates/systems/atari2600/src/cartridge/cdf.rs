//! CDF, CDFJ and CDFJ+: 32 data streams for games with ARM code.
//!
//! The driver has no registers for its streams. It keeps their pointers and
//! increments in tables in RAM, where the ARM code sets them up. The 6507
//! reads a stream with `LDA #n` in fast fetch mode; in the same mode, a
//! `JMP $0000` or `JMP $0001` gets its destination from a stream. One stream
//! number stands for the sound: three voices with waveforms, or a sample of 4
//! bit values. The 6507 has four registers, all written at the end of the
//! window: a byte and the pointer of the communication stream, the mode, and
//! the call of ARM code.
//!
//! The versions differ in where the tables are. CDFJ+ is for cartridges with
//! more memory: up to 512 KB of ROM and 32 KB of RAM. Its driver can also be
//! built to look for `LDX #` and `LDY #`, and to add an offset to the stream
//! numbers.
//!
//! # References
//!
//! - Darrell Spice Jr. et al., CDFJ and CDFJ+ driver documentation in the
//!   AtariAge forums
//! - Stella, for the behaviour of the drivers' versions

use super::harmony::{set_word, word, Entry, Microcontroller, RAM_BASE};
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

const LDA_IMMEDIATE: u8 = 0xA9;
const LDX_IMMEDIATE: u8 = 0xA2;
const LDY_IMMEDIATE: u8 = 0xA0;
const JMP: u8 = 0x4C;

const DRIVER_SIZE: usize = 0x800;
/// Offset of the display data in RAM
const DISPLAY: usize = DRIVER_SIZE;

/// ARM clocks of the driver's functions for the ARM code: to set the size of a
/// waveform, and the others
const SET_SIZE_CLOCKS: u32 = 30;
const FUNCTION_CLOCKS: u32 = 15;

/// Streams with a purpose
const COMMUNICATION: u8 = 32;
const FIRST_JUMP: u8 = 33;

/// Registers
const DATA_WRITE: u16 = 0xFF0;
const DATA_POINTER: u16 = 0xFF1;
const SET_MODE: u16 = 0xFF2;
const CALL: u16 = 0xFF3;
const HOTSPOTS: RangeInclusive<u16> = 0xFF4..=0xFFB;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Version {
    Cdf0,
    Cdf1,
    Cdfj,
    CdfjPlus,
}

/// Where a version of the driver keeps its things
struct Layout {
    pointers: usize,
    increments: usize,
    /// Pointers to the waveforms; the first one is also that of a sample
    waveforms: usize,
    /// Number of the stream that stands for the sound
    amplitude: u8,
    /// Destinations that make a JMP a fast one
    last_jump: u8,
    /// Functions for the ARM code. Each has a load and a BX instruction.
    functions: u32,
}

impl Version {
    /// Find out which driver an image has, if any.
    pub fn detect(image: &[u8]) -> Option<Self> {
        let driver = &image[..image.len().min(DRIVER_SIZE)];
        let words = driver.as_chunks::<4>().0;
        if words
            .windows(3)
            .any(|w| w == [*b"PLUS", *b"CDFJ", 1u32.to_le_bytes()])
        {
            return Some(Version::CdfjPlus);
        }
        // "CDF" and the version, three times
        let version = words
            .windows(3)
            .find(|w| w.iter().all(|word| word.starts_with(b"CDF")))?[0][3];
        Some(match version {
            0 => Version::Cdf0,
            b'J' => Version::Cdfj,
            _ => Version::Cdf1,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Version::Cdf0 | Version::Cdf1 => "CDF",
            Version::Cdfj => "CDFJ",
            Version::CdfjPlus => "CDFJ+",
        }
    }

    fn layout(self) -> Layout {
        match self {
            Version::Cdf0 => Layout {
                pointers: 0x6E0,
                increments: 0x768,
                waveforms: 0x7F0,
                amplitude: 34,
                last_jump: 0,
                functions: 0x6E0,
            },
            Version::Cdf1 => Layout {
                pointers: 0x0A0,
                increments: 0x128,
                waveforms: 0x1B0,
                amplitude: 34,
                last_jump: 0,
                functions: 0x750,
            },
            Version::Cdfj | Version::CdfjPlus => Layout {
                pointers: 0x098,
                increments: 0x124,
                waveforms: 0x1B0,
                amplitude: 35,
                last_jump: 1,
                functions: 0x750,
            },
        }
    }

    fn is_plus(self) -> bool {
        self == Version::CdfjPlus
    }

    /// Offset of the 6507's banks in the image. The older versions have 2 KB
    /// of ARM code before them.
    fn banks(self) -> usize {
        if self.is_plus() {
            DRIVER_SIZE
        } else {
            2 * DRIVER_SIZE
        }
    }

    fn start_bank(self) -> usize {
        if self.is_plus() {
            0
        } else {
            6
        }
    }

    fn ram_size(self) -> usize {
        if self.is_plus() {
            0x8000
        } else {
            0x2000
        }
    }

    /// Fraction bits of a stream pointer
    fn fraction_bits(self) -> u32 {
        if self.is_plus() {
            16
        } else {
            20
        }
    }

    fn entry(self, rom: &[u8]) -> Entry {
        if self.is_plus() {
            // At the end of the first bank
            let start = word(rom, 0x17F8) & !1;
            Entry {
                start,
                stack: word(rom, 0x17F4),
                link: start,
            }
        } else {
            Entry {
                start: DRIVER_SIZE as u32 + 8,
                stack: RAM_BASE + 0x1FFC,
                link: DRIVER_SIZE as u32,
            }
        }
    }
}

/// Options that a CDFJ+ driver was built with, found by its instructions
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Options {
    ldx: bool,
    ldy: bool,
    /// Address of the `SUB r2,r2,#n` whose operand is the first stream's
    /// number, in RAM, so that the program can change it
    offset: Option<usize>,
}

impl Options {
    fn detect(rom: &[u8]) -> Self {
        /// TEQ r2,#opcode with condition NE
        const COMPARE_LDX: u32 = 0x1352_00A2;
        const COMPARE_LDY: u32 = 0x1352_00A0;
        const SUBTRACT: u32 = 0xE242_2000;
        let mut options = Self::default();
        for offset in (0..DRIVER_SIZE).step_by(4) {
            match word(rom, offset) {
                COMPARE_LDX => options.ldx = true,
                COMPARE_LDY => options.ldy = true,
                op if op & !0xFF == SUBTRACT => options.offset = Some(offset),
                _ => {}
            }
        }
        options
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Voice {
    counter: u32,
    frequency: u32,
    /// Bits of the counter that are not part of the position in the waveform
    shift: u8,
}

/// A JMP whose operand comes from a stream
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct FastJump {
    stream: u8,
    /// Address of the next operand byte, and bytes left
    addr: u16,
    left: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cdf {
    version: Version,
    options: Options,
    entry: Entry,
    #[serde(with = "emu_core::serde_state::blob")]
    ram: Vec<u8>,
    bank: usize,
    mode: u8,
    /// Address of the operand if the last byte read was an LDA #
    operand: Option<u16>,
    jump: Option<FastJump>,
    voices: [Voice; 3],
    arm: Microcontroller,
}

impl Cdf {
    pub fn new(version: Version, rom: &[u8]) -> Self {
        let mut ram = vec![0; version.ram_size()];
        ram[..DRIVER_SIZE].copy_from_slice(&rom[..DRIVER_SIZE]);
        Self {
            version,
            options: if version.is_plus() {
                Options::detect(rom)
            } else {
                Options::default()
            },
            entry: version.entry(rom),
            ram,
            bank: version.start_bank(),
            mode: 0xFF,
            operand: None,
            jump: None,
            voices: [Voice {
                counter: 0,
                frequency: 0,
                shift: 27,
            }; 3],
            arm: Default::default(),
        }
    }

    pub fn bank(&self) -> usize {
        self.bank
    }

    /// One CPU cycle. During a call of ARM code, returns the volume that the
    /// driver has the 6507 write to AUDV0, if it does.
    #[inline]
    pub fn tick(&mut self, cpu_clock: u32, rom: &[u8]) -> Option<u8> {
        let tick = self.arm.tick(cpu_clock);
        for _ in 0..tick.steps {
            for voice in &mut self.voices {
                voice.counter = voice.counter.wrapping_add(voice.frequency);
            }
        }
        tick.writes_volume.then(|| self.amplitude(rom))
    }

    /// Whether the 6507 waits for ARM code
    pub fn is_busy(&self) -> bool {
        self.arm.is_busy()
    }

    fn fast_fetch(&self) -> bool {
        self.mode & 0x0F == 0
    }

    fn plays_sample(&self) -> bool {
        self.mode & 0xF0 == 0
    }

    pub fn peek(&self, addr: u16, rom: &[u8]) -> u8 {
        let offset = self.version.banks() + self.bank * 0x1000 + (addr as usize & 0xFFF);
        rom.get(offset).copied().unwrap_or(0)
    }

    pub fn read(&mut self, addr: u16, rom: &[u8]) -> u8 {
        let addr = addr & 0xFFF;
        if let Some(jump) = self.jump.filter(|jump| jump.addr == addr) {
            self.jump = (jump.left > 1).then_some(FastJump {
                addr: addr + 1,
                left: jump.left - 1,
                ..jump
            });
            return self.read_stream(jump.stream, 1 << 8);
        }
        self.jump = None;

        let val = self.peek(addr, rom);
        let is_operand = self.operand.take() == Some(addr);
        if self.fast_fetch() {
            if is_operand {
                let first = self.options.offset.map_or(0, |offset| self.ram[offset]);
                let layout = self.version.layout();
                match val.checked_sub(first) {
                    Some(stream) if stream == layout.amplitude => return self.amplitude(rom),
                    Some(stream) if stream < layout.amplitude => {
                        let increment = word(&self.ram, layout.increments + stream as usize * 4);
                        return self.read_stream(stream, increment & 0xFFFF);
                    }
                    _ => {}
                }
            }
            match val {
                JMP => {
                    let low = self.peek(addr + 1, rom);
                    let high = self.peek(addr + 2, rom);
                    if high == 0 && low <= self.version.layout().last_jump {
                        self.jump = Some(FastJump {
                            stream: FIRST_JUMP + low,
                            addr: addr + 1,
                            left: 2,
                        });
                    }
                }
                LDA_IMMEDIATE => self.operand = Some(addr + 1),
                LDX_IMMEDIATE if self.options.ldx => self.operand = Some(addr + 1),
                LDY_IMMEDIATE if self.options.ldy => self.operand = Some(addr + 1),
                _ => {}
            }
        }
        self.switch_bank(addr);
        val
    }

    fn switch_bank(&mut self, addr: u16) {
        if HOTSPOTS.contains(&addr) {
            // Bank 0 is at $FF4 or $FF5, and the first hotspot is the same as
            // the last one
            let hotspot = (addr - HOTSPOTS.start()) as usize;
            let first = !self.version.is_plus() as usize;
            self.bank = (hotspot + 7 - first) % 7;
        }
    }

    fn pointer(&self, stream: u8) -> usize {
        self.version.layout().pointers + stream as usize * 4
    }

    /// Read a stream and move its pointer by 1/256 bytes.
    fn read_stream(&mut self, stream: u8, increment: u32) -> u8 {
        let table = self.pointer(stream);
        let bits = self.version.fraction_bits();
        let pointer = word(&self.ram, table);
        let val = self.display(pointer >> bits);
        set_word(
            &mut self.ram,
            table,
            pointer.wrapping_add(increment << (bits - 8)),
        );
        val
    }

    fn display(&self, offset: u32) -> u8 {
        let offset = DISPLAY.wrapping_add(offset as usize);
        self.ram.get(offset).copied().unwrap_or(0)
    }

    fn amplitude(&self, rom: &[u8]) -> u8 {
        let layout = self.version.layout();
        if self.plays_sample() {
            // Two values per byte, the high one first
            let bits = if self.version.is_plus() { 12 } else { 20 };
            let position = self.voices[0].counter >> bits;
            let start = word(&self.ram, layout.waveforms);
            let addr = start.wrapping_add(position / 2);
            let (memory, base) = if addr >= RAM_BASE {
                (&self.ram[..], RAM_BASE)
            } else {
                (rom, 0)
            };
            let pair = memory.get((addr - base) as usize).copied().unwrap_or(0);
            return if position & 1 == 0 {
                pair >> 4
            } else {
                pair & 0x0F
            };
        }
        let mut sum = 0u8;
        for (i, voice) in self.voices.iter().enumerate() {
            let start = word(&self.ram, layout.waveforms + i * 4);
            let mut offset = start.wrapping_sub(RAM_BASE + DISPLAY as u32);
            if !self.version.is_plus() {
                offset &= 0xFFF;
            }
            let position = voice.counter.checked_shr(voice.shift as u32).unwrap_or(0);
            sum = sum.wrapping_add(self.display(offset.wrapping_add(position)));
        }
        sum
    }

    pub fn write(&mut self, addr: u16, val: u8, rom: &[u8]) {
        let addr = addr & 0xFFF;
        self.operand = None;
        self.jump = None;
        let bits = self.version.fraction_bits();
        let table = self.pointer(COMMUNICATION);
        let pointer = word(&self.ram, table);
        match addr {
            DATA_WRITE => {
                let offset = DISPLAY + (pointer >> bits) as usize;
                if let Some(byte) = self.ram.get_mut(offset) {
                    *byte = val;
                }
                set_word(&mut self.ram, table, pointer.wrapping_add(1 << bits));
            }
            DATA_POINTER => {
                // The high byte is written first
                let high = pointer << 8 & !((0x100u32 << bits) - 1);
                set_word(&mut self.ram, table, high | (val as u32) << bits);
            }
            SET_MODE => self.mode = val,
            // With 254 the music goes on during the call
            CALL if val >= 254 => self.call(rom, val == 254),
            _ => self.switch_bank(addr),
        }
    }

    fn call(&mut self, rom: &[u8], sound: bool) {
        let functions = self.version.layout().functions;
        let voices = &mut self.voices;
        self.arm
            .call(rom, &mut self.ram, self.entry, sound, |pc, r| {
                let voice = voices.get_mut(r[2] as usize)?;
                // Each function is a load at an even word and a BX
                match pc.wrapping_sub(functions) {
                    0x2 => voice.frequency = r[3],
                    0x6 => voice.counter = 0,
                    0xA => r[2] = voice.counter,
                    0xE => {
                        voice.shift = r[3] as u8;
                        return Some(SET_SIZE_CLOCKS);
                    }
                    _ => return None,
                }
                Some(FUNCTION_CLOCKS)
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Version; 4] = [
        Version::Cdf0,
        Version::Cdf1,
        Version::Cdfj,
        Version::CdfjPlus,
    ];

    /// An image with a driver's identification and nothing else
    fn image(version: Version) -> Vec<u8> {
        let mut rom = vec![0; if version.is_plus() { 0x10000 } else { 0x8000 }];
        match version {
            Version::CdfjPlus => rom[0x400..0x409].copy_from_slice(b"PLUSCDFJ\x01"),
            _ => {
                let id = match version {
                    Version::Cdf0 => b"CDF\x00",
                    Version::Cdf1 => b"CDF\x01",
                    _ => b"CDFJ",
                };
                rom[0x400..0x40C].copy_from_slice(&id.repeat(3));
            }
        }
        rom
    }

    fn set_pointer(cdf: &mut Cdf, stream: u8, offset: u32) {
        let table = cdf.pointer(stream);
        set_word(&mut cdf.ram, table, offset << cdf.version.fraction_bits());
    }

    #[test]
    fn versions_are_recognized() {
        for version in ALL {
            assert_eq!(Version::detect(&image(version)), Some(version));
        }
        assert_eq!(Version::detect(&vec![0; 0x8000]), None);
        assert_eq!(Version::detect(&[]), None);
    }

    #[test]
    fn communication_stream() {
        for version in ALL {
            let rom = image(version);
            let mut cdf = Cdf::new(version, &rom);
            for (addr, val) in [
                (DATA_POINTER, 0x01),
                (DATA_POINTER, 0x23),
                (DATA_WRITE, 0xAA),
                (DATA_WRITE, 0xBB),
            ] {
                cdf.write(addr, val, &rom);
            }
            assert_eq!(cdf.ram[DISPLAY + 0x123..][..3], [0xAA, 0xBB, 0]);
        }
    }

    #[test]
    fn streams_move_by_fractions() {
        for version in ALL {
            let mut rom = image(version);
            let code = version.banks() + version.start_bank() * 0x1000 + 0x100;
            rom[code..code + 2].copy_from_slice(&[LDA_IMMEDIATE, 3]);
            let mut cdf = Cdf::new(version, &rom);
            cdf.ram[DISPLAY + 0x10..][..4].copy_from_slice(&[10, 11, 12, 13]);
            set_pointer(&mut cdf, 3, 0x10);
            let increments = version.layout().increments;
            set_word(&mut cdf.ram, increments + 12, 0x180);

            let read = |cdf: &mut Cdf| {
                assert_eq!(cdf.read(0x1100, &rom), LDA_IMMEDIATE);
                cdf.read(0x1101, &rom)
            };
            assert_eq!(read(&mut cdf), 3);
            cdf.write(SET_MODE, 0, &rom);
            let values: Vec<u8> = (0..3).map(|_| read(&mut cdf)).collect();
            assert_eq!(values, [10, 11, 13]);
        }
    }

    #[test]
    fn fast_jumps() {
        for version in ALL {
            let mut rom = image(version);
            let code = version.banks() + version.start_bank() * 0x1000 + 0x100;
            rom[code] = JMP;
            rom[code + 3..code + 6].copy_from_slice(&[JMP, 0, 0x10]);
            let mut cdf = Cdf::new(version, &rom);
            cdf.write(SET_MODE, 0, &rom);
            cdf.ram[DISPLAY..DISPLAY + 2].copy_from_slice(&[0x34, 0x12]);
            set_pointer(&mut cdf, FIRST_JUMP, 0);
            let bytes: Vec<u8> = (0x100..0x106).map(|addr| cdf.read(addr, &rom)).collect();
            assert_eq!(bytes, [JMP, 0x34, 0x12, JMP, 0, 0x10]);
        }
    }

    #[test]
    fn hotspots_select_banks() {
        for version in ALL {
            let rom = image(version);
            let mut cdf = Cdf::new(version, &rom);
            let banks: Vec<usize> = HOTSPOTS
                .map(|addr| {
                    cdf.read(addr, &rom);
                    cdf.bank()
                })
                .collect();
            if version.is_plus() {
                assert_eq!(banks, [0, 1, 2, 3, 4, 5, 6, 0]);
            } else {
                assert_eq!(banks, [6, 0, 1, 2, 3, 4, 5, 6]);
            }
        }
    }

    #[test]
    fn options_of_the_plus_driver() {
        let mut rom = image(Version::CdfjPlus);
        set_word(&mut rom, 0x100, 0x1352_00A2);
        set_word(&mut rom, 0x200, 0xE242_2080);
        rom[DRIVER_SIZE..][..4].copy_from_slice(&[LDX_IMMEDIATE, 0x85, LDY_IMMEDIATE, 0x85]);
        let mut cdf = Cdf::new(Version::CdfjPlus, &rom);
        cdf.write(SET_MODE, 0, &rom);
        cdf.ram[DISPLAY + 7] = 0x99;
        set_pointer(&mut cdf, 5, 7);
        let bytes: Vec<u8> = (0..4).map(|addr| cdf.read(addr, &rom)).collect();
        assert_eq!(bytes, [LDX_IMMEDIATE, 0x99, LDY_IMMEDIATE, 0x85]);
    }

    #[test]
    fn samples_and_voices() {
        for version in ALL {
            let rom = image(version);
            let waveforms = version.layout().waveforms;
            let mut cdf = Cdf::new(version, &rom);
            cdf.ram[DISPLAY + 0x40..][..3].copy_from_slice(&[0x12, 0x34, 0x56]);
            for i in 0..3 {
                let addr = RAM_BASE + (DISPLAY + 0x40 + i) as u32;
                set_word(&mut cdf.ram, waveforms + i * 4, addr);
            }
            assert_eq!(cdf.amplitude(&rom), 0x12 + 0x34 + 0x56);
            cdf.voices[0].counter = 1 << 27;
            assert_eq!(cdf.amplitude(&rom), 0x34 + 0x34 + 0x56);
            cdf.write(SET_MODE, 0, &rom);
            let nibble = if version.is_plus() { 1 << 12 } else { 1 << 20 };
            let values = [0, 1, 2, 3].map(|n| {
                cdf.voices[0].counter = n * nibble;
                cdf.amplitude(&rom)
            });
            assert_eq!(values, [1, 2, 3, 4]);
        }
    }

    #[test]
    fn arm_code_sets_the_notes() {
        let mut rom = image(Version::Cdfj);
        let mut code = |addr: usize, ops: &[u16]| {
            for (i, op) in ops.iter().enumerate() {
                rom[addr + 2 * i..][..2].copy_from_slice(&op.to_le_bytes());
            }
        };
        // MOV r2,#1; MOV r3,#99; MOV r6,lr; BL $750; BX r6
        code(0x808, &[0x2201, 0x2363, 0x4676, 0xF7FF, 0xFF9F, 0x4730]);
        // MOV r4,#$40; BX r4
        code(0x750, &[0x2440, 0x4720]);
        let mut cdf = Cdf::new(Version::Cdfj, &rom);
        cdf.write(CALL, 255, &rom);
        assert_eq!(cdf.voices.map(|v| v.frequency), [0, 99, 0]);
    }
}

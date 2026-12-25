//! SPC700 Audio Processing Unit chip
//!
//! This module implements the SNES Audio Processing Unit: the SPC700 CPU,
//! 64 KB RAM, IPL boot ROM, timers, I/O ports and the S-DSP (see `dsp.rs`).
//!
//! **Architecture:**
//! - SPC700 CPU (all 256 opcodes) at 1.024 MHz
//! - 64 KB RAM, 64-byte IPL boot ROM at $FFC0-$FFFF (can be disabled)
//! - 4 communication ports ($F4-$F7) shared with the main CPU
//! - 3 timers: free-running 8 kHz (T0/T1) and 64 kHz (T2) prescalers,
//!   8-bit target compare (0 = 256) and 4-bit output counters
//! - S-DSP clocked once per SPC700 cycle, producing a 32 kHz stereo sample
//!   every 32 cycles. Its output matches blargg's cycle-accurate SPC_DSP bit
//!   for bit on the test set in `test_roms/snes/apu/`.
//!
//! **Timing:**
//! - `run_cycles` never runs faster than requested: when an instruction
//!   overshoots, the extra cycles are taken off the next call. (The SNES bus
//!   calls it with very small cycle counts, so this is essential.)
//! - The CPU core executes instructions atomically. Since hardware performs an
//!   instruction's I/O access on its last cycle, timers and DSP are advanced
//!   to that point before the instruction runs, so DSP register writes and
//!   timer reads land on the right clock.
//!
//! **Audio output:**
//! `generate_samples(count)` returns `count` stereo frames (interleaved L/R),
//! resampled from the 32 kHz samples produced since the last call.
//!
//! **Communication Protocol:**
//! The IPL ROM implements a boot protocol where it waits for the main CPU
//! to upload code via the communication ports, then executes it.
//!
//! **References:**
//! - [SPC700 Reference](https://wiki.superfamicom.org/spc700-reference)
//! - [Transferring Data to APU](https://wiki.superfamicom.org/transferring-data-from-rom-to-the-snes-apu)
//! - [Fullsnes Documentation](https://problemkaputt.de/fullsnes.htm#snescpuspc700audiosystemapu)
//! - [S-SMP - SNESdev Wiki](https://snes.nesdev.org/wiki/S-SMP)
//! - [SPC-700 Instruction Set - SNESdev Wiki](https://snes.nesdev.org/wiki/SPC-700_instruction_set)
//! - [S-DSP Registers - SNESdev Wiki](https://snes.nesdev.org/wiki/S-DSP_registers)
//! - [DSP Envelopes - SNESdev Wiki](https://snes.nesdev.org/wiki/DSP_envelopes)

use std::cell::Cell;
use std::sync::OnceLock;

use crate::apu::{AudioChip, Dsp, TimingMode};
use crate::cpu_spc700::{CpuSpc700, MemorySpc700};
use crate::logging::{log, LogCategory, LogLevel};

/// SPC700 I/O register addresses
const TEST_REG: u16 = 0x00F0; // Test register
const CONTROL_REG: u16 = 0x00F1; // Control register (timer enables, IPL ROM enable)
const DSP_ADDR: u16 = 0x00F2; // DSP address register
const DSP_DATA: u16 = 0x00F3; // DSP data register
const CPUIO0: u16 = 0x00F4; // Communication port 0
#[allow(dead_code)]
const CPUIO1: u16 = 0x00F5; // Communication port 1
#[allow(dead_code)]
const CPUIO2: u16 = 0x00F6; // Communication port 2
const CPUIO3: u16 = 0x00F7; // Communication port 3
const AUX_IO4: u16 = 0x00F8; // Auxiliary I/O port 4
const AUX_IO5: u16 = 0x00F9; // Auxiliary I/O port 5
const TIMER0: u16 = 0x00FA; // Timer 0 divisor
const TIMER1: u16 = 0x00FB; // Timer 1 divisor
const TIMER2: u16 = 0x00FC; // Timer 2 divisor
const COUNTER0: u16 = 0x00FD; // Timer 0 counter
const COUNTER1: u16 = 0x00FE; // Timer 1 counter
const COUNTER2: u16 = 0x00FF; // Timer 2 counter

/// SPC700 IPL (Initial Program Loader) boot ROM
/// This is the actual SPC700 IPL ROM from hardware
/// The clear loop intentionally clears ports $F4-$F7, then rewrites $F4/$F5 with $AA/$BB
const IPL_ROM: [u8; 64] = [
    // Real SPC700 IPL ROM (verified from hardware dumps and documentation)
    // Source: Anomie's SPC700 documentation, SnesLab, multiple emulators
    0xCD, 0xEF, // $FFC0: MOV X, #$EF       - Set X to $EF
    0xBD, // $FFC2: MOV SP, X         - Set stack pointer to $EF
    0xE8, 0x00, // $FFC3: MOV A, #$00       - A = 0
    0xC6, // $FFC5: MOV (X), A        - Clear memory from $EF down
    0x1D, // $FFC6: DEC X             - Decrement X
    0xD0, 0xFC, // $FFC7: BNE $FFC5         - Loop until X = 0 (clears $00-$EF)
    0x8F, 0xAA, 0xF4, // $FFC9: MOV $F4, #$AA     - Write $AA to port $F4
    0x8F, 0xBB, 0xF5, // $FFCC: MOV $F5, #$BB     - Write $BB to port $F5 (ready signature)
    0x78, 0xCC, 0xF4, // $FFCF: CMP $F4, #$CC     - Wait for $CC in port $F4
    0xD0, 0xFB, // $FFD2: BNE $FFCF         - Loop until $CC received
    0x2F, 0x19, // $FFD4: BRA $FFEF         - Branch to entry point setup
    0xEB, 0xF4, // $FFD6: MOV Y, $F4        - Upload loop: Y = index from port
    0xD0, 0xFC, // $FFD8: BNE $FFD6         - Loop while Y = 0
    0x7E, 0xF4, // $FFDA: CMP Y, $F4        - Compare Y with port (wait for match)
    0xD0, 0x0B, // $FFDC: BNE $FFE9         - If not equal, go to $FFE9
    0xE4, 0xF5, // $FFDE: MOV A, $F5        - Read data byte from port $F5
    0xCB, 0xF4, // $FFE0: MOV $F4, Y        - Echo index to port $F4 (acknowledge)
    0xD7, 0x00, // $FFE2: MOV ($00)+Y, A    - Store byte at (ZP+Y)
    0xFC, // $FFE4: INC Y             - Increment Y
    0xD0, 0xF3, // $FFE5: BNE $FFDA         - Loop if Y != 0
    0xAB, 0x01, // $FFE7: INC $01           - Increment high byte of address
    0x10, 0xEF, // $FFE9: BPL $FFDA         - Continue if bit 7 clear
    0x7E, 0xF4, // $FFEB: CMP Y, $F4        - Final check
    0x10, 0xEB, // $FFED: BPL $FFDA         - Continue if positive
    0xBA, 0xF6, // $FFEF: MOVW YA, $F6      - Read 16-bit entry point from ports $F6/$F7
    0xDA, 0x00, // $FFF1: MOVW $00, YA      - Store entry point at $0000-$0001
    0xBA, 0xF4, // $FFF3: MOVW YA, $F4      - Read 16-bit value from ports $F4/$F5
    0xC4, 0xF4, // $FFF5: MOV $F4, A        - Echo low byte to port $F4
    0xDD, // $FFF7: MOV A, Y          - A = Y (high byte)
    0x5D, // $FFF8: MOV X, A          - X = A
    0xD0, 0xDB, // $FFF9: BNE $FFD6         - If X != 0, go to upload loop
    0x1F, 0x00, 0x00, // $FFFB: JMP [$0000+X]     - Jump indirect to address at $0000+X
    0xC0, 0xFF, // $FFFE: (Reset vector points to $FFC0)
];

/// Value of the test register after a reset: timers run, RAM can be written
const TEST_DEFAULT: u8 = 0x0A;

fn default_test_register() -> u8 {
    TEST_DEFAULT
}

/// SPC700 memory implementation
#[derive(serde::Serialize, serde::Deserialize)]
struct Spc700Memory {
    /// 64KB RAM
    #[serde(with = "crate::serde_state::blob_array")]
    ram: Box<[u8; 0x10000]>,
    /// Control register ($F1)
    /// Reference: https://wiki.superfamicom.org/spc700-reference, fullsnes.htm
    /// Bit 7: IPL ROM enable (1 = enabled, maps $FFC0-$FFFF to IPL ROM)
    /// Bit 5: Clear INPUT ports $F6-$F7 (write-only, auto-clears, clears what SPC700 reads from CPU)
    /// Bit 4: Clear INPUT ports $F4-$F5 (write-only, auto-clears, clears what SPC700 reads from CPU)
    /// Bit 2: Timer 2 enable
    /// Bit 1: Timer 1 enable
    /// Bit 0: Timer 0 enable
    control: u8,
    /// Test register ($F0)
    /// Bit 0: Stops the timers
    /// Bit 1: RAM can be written
    /// Bit 2: Stops the CPU
    /// Bit 3: The timers run
    /// Bits 4-7: Wait states, not emulated
    #[serde(default = "default_test_register")]
    test: u8,
    /// Whether the CPU has set its P flag. The test register is locked then.
    #[serde(skip)]
    is_test_locked: bool,
    /// Communication ports (shared with main CPU)
    /// These are written by main CPU, read by SPC700
    cpuio: [u8; 4],
    /// Ports written by SPC700, read by main CPU
    /// (Separate from cpuio for bidirectional communication)
    apu_out: [u8; 4],
    /// Timer divisors (written to $FA-$FC)
    /// Value 0 means 256
    timer_divisor: [u8; 3],
    /// Timer output counters (read from $FD-$FF, 4-bit, cleared on read)
    /// Uses Cell for interior mutability since reads clear the counter
    timer_counter: [Cell<u8>; 3],
    /// Timer internal prescalers (count cycles before timer tick)
    /// Timer 0 & 1: tick every 128 cycles (8 kHz at 1.024 MHz)
    /// Timer 2: tick every 16 cycles (64 kHz at 1.024 MHz)
    timer_prescaler: [u16; 3],
    /// Timer internal counters (count ticks up to divisor)
    timer_internal: [u8; 3],
    /// DSP (Digital Signal Processor) for audio generation
    dsp: Dsp,
    /// DSP address register
    dsp_addr: u8,
}

impl Spc700Memory {
    fn new() -> Self {
        Self {
            ram: Box::new([0; 0x10000]),
            control: 0x80, // IPL ROM enabled by default
            test: TEST_DEFAULT,
            is_test_locked: false,
            cpuio: [0; 4],
            apu_out: [0; 4], // IPL ROM will write $AA/$BB signature
            timer_divisor: [0; 3],
            timer_counter: [Cell::new(0), Cell::new(0), Cell::new(0)],
            // First prescaler tick one cycle after reset
            timer_prescaler: [127, 127, 15],
            timer_internal: [0; 3],
            dsp: Dsp::new(),
            dsp_addr: 0,
        }
    }

    /// Read memory without side effects (for instruction lookahead).
    fn peek(&self, addr: u16) -> u8 {
        if addr >= 0xFFC0 && self.control & 0x80 != 0 {
            IPL_ROM[(addr - 0xFFC0) as usize]
        } else {
            self.ram[addr as usize]
        }
    }

    fn write_ram(&mut self, addr: u16, val: u8) {
        if self.test & 0x02 != 0 {
            self.ram[addr as usize] = val;
        }
    }

    /// Run the DSP for one clock (it reads samples from and writes the echo
    /// buffer to APU RAM). Returns a stereo sample every 32 clocks.
    fn step_dsp(&mut self) -> Option<(i16, i16)> {
        self.dsp.step(&mut self.ram)
    }

    /// Update timers based on cycles elapsed.
    ///
    /// Each timer has a free-running stage-1 prescaler (128 cycles for timers
    /// 0/1 = 8 kHz, 16 cycles for timer 2 = 64 kHz). Enabled timers count
    /// prescaler ticks in an 8-bit stage-2 counter; when it equals the target
    /// ($FA-$FC, 0 = 256) it resets and the 4-bit output counter increments.
    /// Reference: fullsnes "SNES APU Timers"
    fn tick_timers(&mut self, cycles: u32) {
        let is_running = self.test & 0x09 == 0x08;
        for timer in 0..3 {
            let period: u16 = if timer == 2 { 16 } else { 128 };
            self.timer_prescaler[timer] += cycles as u16;
            while self.timer_prescaler[timer] >= period {
                self.timer_prescaler[timer] -= period;
                if !is_running || self.control & (1 << timer) == 0 {
                    continue;
                }
                self.timer_internal[timer] = self.timer_internal[timer].wrapping_add(1);
                if self.timer_internal[timer] == self.timer_divisor[timer] {
                    self.timer_internal[timer] = 0;
                    let counter = &self.timer_counter[timer];
                    counter.set((counter.get() + 1) & 0x0F);
                }
            }
        }
    }

    /// Write to communication port from main CPU side
    fn write_cpuio(&mut self, port: usize, val: u8) {
        if port < 4 {
            self.cpuio[port] = val;
            log(LogCategory::APU, LogLevel::Debug, || {
                format!("SPC700 Memory: Main CPU wrote ${:02X} to port ${} (CPUIO now: ${:02X} ${:02X} ${:02X} ${:02X})",
                    val, port, self.cpuio[0], self.cpuio[1], self.cpuio[2], self.cpuio[3])
            });
        }
    }

    /// Read from APU output port (main CPU side)
    fn read_apu_out(&self, port: usize) -> u8 {
        if port < 4 {
            self.apu_out[port]
        } else {
            0
        }
    }
}

impl MemorySpc700 for Spc700Memory {
    fn read(&self, addr: u16) -> u8 {
        match addr {
            // IPL ROM region (if enabled)
            0xFFC0..=0xFFFF => {
                if self.control & 0x80 != 0 {
                    IPL_ROM[(addr - 0xFFC0) as usize]
                } else {
                    self.ram[addr as usize]
                }
            }
            // Communication ports (read what main CPU wrote)
            CPUIO0..=CPUIO3 => {
                let port = (addr - CPUIO0) as usize;
                let val = self.cpuio[port];
                // Log port reads for debugging (reduced to Debug level to avoid spam)
                log(LogCategory::APU, LogLevel::Debug, || {
                    format!("SPC700: Read port $F{} (CPUIO) = ${:02X} (all ports: ${:02X} ${:02X} ${:02X} ${:02X})", 
                        4 + port, val, self.cpuio[0], self.cpuio[1], self.cpuio[2], self.cpuio[3])
                });
                val
            }
            // Timer counters - reading clears the counter
            COUNTER0 => {
                let val = self.timer_counter[0].get();
                self.timer_counter[0].set(0);
                val
            }
            COUNTER1 => {
                let val = self.timer_counter[1].get();
                self.timer_counter[1].set(0);
                val
            }
            COUNTER2 => {
                let val = self.timer_counter[2].get();
                self.timer_counter[2].set(0);
                val
            }
            // DSP data register
            DSP_DATA => self.dsp.read_register(self.dsp_addr & 0x7F),
            // Other I/O registers
            // $F0 (TEST) is write-only, returns 0
            TEST_REG => 0,
            // $F1 (CONTROL) is write-only, returns 0
            // Reference: fullsnes "00F1h - CONTROL - Timer, I/O and ROM Control (W)"
            // Reference: bsnes/ares readIO: case 0xf1: return 0x00;
            CONTROL_REG => 0,
            DSP_ADDR => self.dsp_addr,
            // $FA-$FC (timer targets) are write-only, return 0
            // Reference: fullsnes "00FAh - T0TARGET (W)", "00FBh - T1TARGET (W)", "00FCh - T2TARGET (W)"
            // Reference: bsnes/ares readIO: case 0xfa/fb/fc: return 0x00;
            TIMER0 | TIMER1 | TIMER2 => 0,
            AUX_IO4 | AUX_IO5 => 0,
            // RAM
            _ => self.ram[addr as usize],
        }
    }
    fn write(&mut self, addr: u16, val: u8) {
        match addr {
            // IPL ROM region - writes ALWAYS go to RAM regardless of ROM enable
            // Reference: fullsnes "ROM at FFC0h-FFFFh (0=RAM, 1=ROM) (writes do always go to RAM)"
            0xFFC0..=0xFFFF => {
                self.write_ram(addr, val);
            }
            // Communication ports (SPC700 writes, main CPU reads)
            // Reference: fullsnes "I/O Ports (writes are also passed to RAM)"
            CPUIO0..=CPUIO3 => {
                let port = (addr - CPUIO0) as usize;
                self.apu_out[port] = val;
                // Writes also go to RAM (fullsnes: "writes are also passed to RAM")
                self.write_ram(addr, val);
                // Log port writes for debugging (reduced to Debug level to avoid spam)
                log(LogCategory::APU, LogLevel::Debug, || {
                    format!("SPC700: Write port $F{} = ${:02X} (apu_out now: ${:02X} ${:02X} ${:02X} ${:02X})", 
                        4 + port, val, self.apu_out[0], self.apu_out[1], self.apu_out[2], self.apu_out[3])
                });
            }
            // Control register
            // Reference: fullsnes "I/O Ports (writes are also passed to RAM)"
            CONTROL_REG => {
                self.write_ram(addr, val); // Writes also go to RAM
                let old_control = self.control;
                self.control = val;
                // Log IPL ROM enable/disable
                if (old_control & 0x80) != (val & 0x80) {
                    log(LogCategory::APU, LogLevel::Info, || {
                        format!(
                            "SPC700: IPL ROM {} (control=${:02X})",
                            if val & 0x80 != 0 {
                                "ENABLED"
                            } else {
                                "DISABLED"
                            },
                            val
                        )
                    });
                }

                // When a timer is enabled (bit transitions from 0 to 1),
                // reset its stage-2 and output counters (the prescaler keeps running)
                for timer in 0..3 {
                    let mask = 1 << timer;
                    if (old_control & mask) == 0 && (val & mask) != 0 {
                        self.timer_internal[timer] = 0;
                        self.timer_counter[timer].set(0);
                        log(LogCategory::APU, LogLevel::Debug, || {
                            format!("SPC700: Timer {} enabled, counters reset", timer)
                        });
                    }
                }

                if val & 0x10 != 0 {
                    // Bit 4: Reset Port $F4/$F5 Input-Latches (CPU→SPC INPUT side only).
                    // `cpuio` holds what the main CPU wrote; `apu_out` holds what the SPC700 wrote
                    // and is NOT affected by these bits.
                    // Reference: fullsnes "Bit4 - Reset Port 00F4h/00F5h Input-Latches"
                    // Reference: ares/bsnes sfc/smp/io.cpp — clears io.apu0/apu1
                    self.cpuio[0] = 0;
                    self.cpuio[1] = 0;
                }
                if val & 0x20 != 0 {
                    // Bit 5: Reset Port $F6/$F7 Input-Latches (CPU→SPC INPUT side only).
                    // Reference: fullsnes "Bit5 - Reset Port 00F6h/00F7h Input-Latches"
                    self.cpuio[2] = 0;
                    self.cpuio[3] = 0;
                }
            }
            // DSP address register
            DSP_ADDR => {
                self.write_ram(addr, val); // Writes also go to RAM
                                           // Store full 8-bit value; bit 7 is checked on DSP_DATA writes
                                           // Reference: fullsnes "80h..FFh are read-only mirrors"
                self.dsp_addr = val;
            }
            // DSP data register
            DSP_DATA => {
                self.write_ram(addr, val); // Writes also go to RAM
                                           // Block writes when DSP address bit 7 is set (read-only mirror region)
                                           // Reference: bsnes/ares writeIO: case 0xf3: if(io.dspAddr & 0x80) break;
                if self.dsp_addr & 0x80 == 0 {
                    self.dsp.write_register(self.dsp_addr, val);
                }
            }
            // Timer divisors
            TIMER0 => {
                self.write_ram(addr, val); // Writes also go to RAM
                self.timer_divisor[0] = val;
                log(LogCategory::APU, LogLevel::Info, || {
                    format!(
                        "SPC700: Timer 0 divisor set to ${:02X} ({})",
                        val,
                        if val == 0 { 256 } else { val as u16 }
                    )
                });
            }
            TIMER1 => {
                self.write_ram(addr, val); // Writes also go to RAM
                self.timer_divisor[1] = val;
                log(LogCategory::APU, LogLevel::Info, || {
                    format!(
                        "SPC700: Timer 1 divisor set to ${:02X} ({})",
                        val,
                        if val == 0 { 256 } else { val as u16 }
                    )
                });
            }
            TIMER2 => {
                self.write_ram(addr, val); // Writes also go to RAM
                self.timer_divisor[2] = val;
                log(LogCategory::APU, LogLevel::Info, || {
                    format!(
                        "SPC700: Timer 2 divisor set to ${:02X} ({})",
                        val,
                        if val == 0 { 256 } else { val as u16 }
                    )
                });
            }
            // Counters (read-only) and AUX ports
            // All I/O writes pass through to RAM
            TEST_REG => {
                self.write_ram(addr, val); // Writes also go to RAM
                if !self.is_test_locked {
                    self.test = val;
                }
            }
            COUNTER0 | COUNTER1 | COUNTER2 => {
                self.write_ram(addr, val); // Writes also go to RAM
            }
            AUX_IO4 | AUX_IO5 => {
                self.write_ram(addr, val); // Writes also go to RAM
            }
            // RAM
            _ => {
                self.write_ram(addr, val);
            }
        }
    }
}

/// Plain 64 KB memory used to measure instruction timings.
struct ScratchMemory(Box<[u8; 0x10000]>);

impl MemorySpc700 for ScratchMemory {
    fn read(&self, addr: u16) -> u8 {
        self.0[addr as usize]
    }
    fn write(&mut self, addr: u16, val: u8) {
        self.0[addr as usize] = val;
    }
}

/// Cycles each opcode takes when no branch is taken, measured once from the
/// CPU core itself so it can never disagree with it.
fn base_cycles() -> &'static [u8; 256] {
    static TABLE: OnceLock<[u8; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0u8; 256];
        for (opcode, entry) in table.iter_mut().enumerate() {
            let mut best = u8::MAX;
            for psw in [0x00, 0xFF] {
                for fill in [0x00u8, 0x01, 0xFF] {
                    let mut ram = Box::new([fill; 0x10000]);
                    ram[0x1000] = opcode as u8;
                    let mut cpu = CpuSpc700::new(ScratchMemory(ram));
                    cpu.pc = 0x1000;
                    cpu.psw = psw;
                    cpu.a = fill;
                    cpu.x = fill;
                    cpu.y = fill;
                    cpu.sp = 0x80;
                    best = best.min(cpu.step());
                }
            }
            *entry = best;
        }
        table
    })
}

/// Complete SPC700 Audio Processing Unit
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Spc700 {
    /// SPC700 CPU
    cpu: CpuSpc700<Spc700Memory>,
    /// Timing mode (always NTSC for SNES)
    timing: TimingMode,
    /// Cycles already executed beyond what was requested by earlier
    /// `run_cycles` calls (instructions can't be split). Subtracted from the
    /// next request so the APU keeps exactly the requested speed.
    cycle_debt: u32,
    /// Interleaved stereo (L, R) 32 kHz samples produced since the last
    /// `generate_samples` call
    sample_buffer: Vec<i16>,
    /// Last stereo frame handed out, used to keep resampling continuous
    /// across frame boundaries
    last_frame: (i16, i16),
    /// Most recent DSP output, for the per-cycle `AudioChip::clock` interface
    last_sample: (i16, i16),
}

impl Spc700 {
    /// Create a new SPC700 APU
    pub fn new() -> Self {
        let memory = Spc700Memory::new();
        let cpu = CpuSpc700::new(memory);

        Self {
            cpu,
            timing: TimingMode::Ntsc,
            cycle_debt: 0,
            sample_buffer: Vec::with_capacity(2048),
            last_frame: (0, 0),
            last_sample: (0, 0),
        }
    }

    /// Write to a communication port from the main CPU
    pub fn write_port(&mut self, port: u8, val: u8) {
        if port < 4 {
            self.cpu.memory.write_cpuio(port as usize, val);
        }
    }

    /// Read from a communication port (main CPU side)
    pub fn read_port(&self, port: u8) -> u8 {
        if port < 4 {
            let val = self.cpu.memory.read_apu_out(port as usize);
            log(LogCategory::APU, LogLevel::Debug, || {
                format!("SPC700: Main CPU reads port {} = ${:02X}", port, val)
            });
            val
        } else {
            0
        }
    }

    /// Get the current SPC700 CPU program counter (for debugging)
    pub fn cpu_pc(&self) -> u16 {
        self.cpu.pc
    }

    /// Execute the APU for `cycles` SPC700 clock cycles (1.024 MHz).
    ///
    /// Whole instructions are executed; any overshoot is remembered and
    /// taken off the next call so the APU never runs faster than requested.
    pub fn run_cycles(&mut self, cycles: u32) {
        if cycles <= self.cycle_debt {
            self.cycle_debt -= cycles;
            return;
        }
        let mut remaining = cycles - self.cycle_debt;
        self.cycle_debt = 0;

        while remaining > 0 {
            let executed = self.step_instruction();
            if executed >= remaining {
                self.cycle_debt = executed - remaining;
                break;
            }
            remaining -= executed;
        }
    }

    /// Execute one instruction together with timers and DSP, returning the
    /// cycles it took.
    ///
    /// The CPU core executes an instruction atomically, but on hardware its
    /// I/O access (e.g. a DSP register write via $F3 or a timer read) happens
    /// on the instruction's last cycle. Timers and DSP are therefore advanced
    /// to that cycle before the instruction runs, and the rest afterwards.
    fn step_instruction(&mut self) -> u32 {
        if self.cpu.stopped {
            // Timers and DSP go on without the CPU
            let executed = self.cpu.step() as u32;
            self.advance_hardware(executed);
            return executed;
        }
        self.cpu.memory.is_test_locked = self.cpu.psw & 0x20 != 0;
        let opcode = self.cpu.memory.peek(self.cpu.pc);
        let before = base_cycles()[opcode as usize] as u32;
        self.advance_hardware(before);
        let executed = self.cpu.step() as u32;
        self.advance_hardware(executed.saturating_sub(before));
        if self.cpu.memory.test & 0x04 != 0 {
            self.cpu.stopped = true;
        }
        executed
    }

    /// Clock timers and DSP.
    fn advance_hardware(&mut self, cycles: u32) {
        if cycles == 0 {
            return;
        }
        self.cpu.memory.tick_timers(cycles);
        for _ in 0..cycles {
            if let Some((l, r)) = self.cpu.memory.step_dsp() {
                self.last_sample = (l, r);
                self.sample_buffer.push(l);
                self.sample_buffer.push(r);
            }
        }
    }

    /// Read a DSP register (as the SPC700 would via $F2/$F3), for debugging.
    pub fn dsp_register(&self, addr: u8) -> u8 {
        self.cpu.memory.dsp.read_register(addr)
    }

    /// Take the raw 32 kHz interleaved stereo samples produced so far.
    pub fn take_raw_samples(&mut self) -> Vec<i16> {
        std::mem::take(&mut self.sample_buffer)
    }

    /// Load an SPC700 state snapshot in the standard `.spc` file format
    /// (CPU registers, 64 KB RAM, DSP registers and IPL ROM shadow RAM).
    /// I/O registers are restored from their RAM shadow at $F0-$FF.
    pub fn load_spc(&mut self, data: &[u8]) -> Result<(), String> {
        const RAM_OFFSET: usize = 0x100;
        const DSP_OFFSET: usize = 0x10100;
        const EXTRA_OFFSET: usize = 0x101C0;
        if data.len() < DSP_OFFSET + 128 || !data.starts_with(b"SNES-SPC700 Sound File Data") {
            return Err("not an SPC file".to_string());
        }

        self.reset();
        let mem = &mut self.cpu.memory;
        mem.ram
            .copy_from_slice(&data[RAM_OFFSET..RAM_OFFSET + 0x10000]);
        if data.len() >= EXTRA_OFFSET + 64 {
            // RAM hidden under the IPL ROM
            mem.ram[0xFFC0..].copy_from_slice(&data[EXTRA_OFFSET..EXTRA_OFFSET + 64]);
        }
        let mut regs = [0u8; 128];
        regs.copy_from_slice(&data[DSP_OFFSET..DSP_OFFSET + 128]);
        mem.dsp.load_registers(&regs);

        // I/O registers from their RAM shadow
        mem.control = mem.ram[0xF1];
        // $F0 stays at its default: many files have garbage there
        mem.dsp_addr = mem.ram[0xF2];
        for i in 0..4 {
            mem.cpuio[i] = mem.ram[0xF4 + i];
            mem.apu_out[i] = mem.ram[0xF4 + i];
        }
        for t in 0..3 {
            mem.timer_divisor[t] = mem.ram[0xFA + t];
            mem.timer_counter[t].set(mem.ram[0xFD + t] & 0x0F);
        }

        self.cpu.pc = u16::from_le_bytes([data[0x25], data[0x26]]);
        self.cpu.a = data[0x27];
        self.cpu.x = data[0x28];
        self.cpu.y = data[0x29];
        self.cpu.psw = data[0x2A];
        self.cpu.sp = data[0x2B];
        Ok(())
    }
}

impl Default for Spc700 {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioChip for Spc700 {
    fn write_register(&mut self, addr: u16, val: u8) {
        // For SNES, registers are accessed via communication ports
        // This is called from the main CPU bus
        match addr {
            0x2140 => self.write_port(0, val),
            0x2141 => self.write_port(1, val),
            0x2142 => self.write_port(2, val),
            0x2143 => self.write_port(3, val),
            _ => {}
        }
    }

    fn read_register(&self, addr: u16) -> u8 {
        match addr {
            0x2140 => self.read_port(0),
            0x2141 => self.read_port(1),
            0x2142 => self.read_port(2),
            0x2143 => self.read_port(3),
            _ => 0,
        }
    }

    fn clock(&mut self) -> i16 {
        // Advance one SPC700 cycle and return the latest DSP output (mono)
        self.run_cycles(1);
        let (l, r) = self.last_sample;
        ((l as i32 + r as i32) / 2) as i16
    }

    fn timing(&self) -> TimingMode {
        self.timing
    }

    fn reset(&mut self) {
        self.cpu.reset();
        self.cpu.memory = Spc700Memory::new();
        self.cycle_debt = 0;
        self.sample_buffer.clear();
        self.last_frame = (0, 0);
        self.last_sample = (0, 0);
    }

    /// Resample the 32 kHz stereo output produced since the last call to
    /// `count` stereo frames. Returns `count * 2` interleaved samples (L, R).
    ///
    /// The produced block is stretched to exactly `count` frames, which keeps
    /// audio locked to emulation speed. Interpolation starts from the last
    /// frame of the previous block so there is no discontinuity at block
    /// boundaries.
    fn generate_samples(&mut self, count: usize) -> Vec<i16> {
        let mut out = Vec::with_capacity(count * 2);
        let frames = self.sample_buffer.len() / 2;
        if frames == 0 {
            for _ in 0..count {
                out.push(self.last_frame.0);
                out.push(self.last_frame.1);
            }
            return out;
        }

        let buf = &self.sample_buffer;
        // Frame -1 is the last frame of the previous block.
        let frame = |i: isize| -> (f64, f64) {
            if i < 0 {
                (self.last_frame.0 as f64, self.last_frame.1 as f64)
            } else {
                let i = i as usize;
                (buf[i * 2] as f64, buf[i * 2 + 1] as f64)
            }
        };
        let step = frames as f64 / count.max(1) as f64;
        for k in 0..count {
            let pos = (k + 1) as f64 * step - 1.0;
            let i0 = pos.floor();
            let frac = pos - i0;
            let i0 = i0 as isize;
            let i1 = (i0 + 1).min(frames as isize - 1);
            let (l0, r0) = frame(i0);
            let (l1, r1) = frame(i1);
            out.push((l0 + (l1 - l0) * frac).round() as i16);
            out.push((r0 + (r1 - r0) * frac).round() as i16);
        }

        self.last_frame = (buf[(frames - 1) * 2], buf[(frames - 1) * 2 + 1]);
        self.sample_buffer.clear();
        out
    }

    fn sample_rate(&self) -> f64 {
        32000.0 // 32 kHz output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_spc700_creation() {
        let apu = Spc700::new();
        assert_eq!(apu.cpu.pc, 0xFFC0); // Should start at IPL ROM
    }

    fn apu_with(program: &[u8]) -> Spc700 {
        let mut apu = Spc700::new();
        apu.cpu.memory.ram[0x200..0x200 + program.len()].copy_from_slice(program);
        apu.cpu.pc = 0x200;
        apu
    }

    #[test]
    fn timers_and_dsp_go_on_after_sleep() {
        #[rustfmt::skip]
        let mut apu = apu_with(&[
            0x8F, 0x01, 0xFA, // MOV $FA,#1: timer 0 at 8 kHz
            0x8F, 0x01, 0xF1, // MOV $F1,#1: start it
            0xEF,             // SLEEP
            0xAB, 0x10,       // INC $10
        ]);
        apu.run_cycles(1000);
        assert_eq!(apu.cpu.pc, 0x207);
        assert_eq!(apu.cpu.memory.ram[0x10], 0);
        assert_eq!(apu.cpu.memory.timer_counter[0].get(), 7);
        // A stereo sample every 32 cycles
        assert_eq!(apu.take_raw_samples().len(), 2 * 31);
        AudioChip::reset(&mut apu);
        assert!(!apu.cpu.stopped);
    }

    #[test]
    fn test_register_controls_ram_and_timers() {
        #[rustfmt::skip]
        let mut apu = apu_with(&[
            0x8F, 0x01, 0xFA, // MOV $FA,#1: timer 0 at 8 kHz
            0x8F, 0x01, 0xF1, // MOV $F1,#1: start it
            0x8F, 0x00, 0xF0, // MOV $F0,#0: stop timers, RAM read-only
            0x8F, 0x55, 0x10, // MOV $10,#$55
            0x8F, 0x0A, 0xF0, // MOV $F0,#$0A: back to normal
            0x8F, 0x66, 0x11, // MOV $11,#$66
            0x40,             // SETP: locks the register
            0xE8, 0x04,       // MOV A,#4
            0xC5, 0xF0, 0x00, // MOV !$00F0,A: would stop the CPU
            0x20,             // CLRP
            0x2F, 0xFE,       // BRA to itself
        ]);
        apu.run_cycles(100);
        let ram = &apu.cpu.memory.ram;
        assert_eq!((ram[0x10], ram[0x11]), (0, 0x66));
        assert!(!apu.cpu.stopped);
        assert_eq!(apu.cpu.memory.test, 0x0A);

        apu.cpu.memory.test = 0x02;
        let before = apu.cpu.memory.timer_counter[0].get();
        apu.run_cycles(1000);
        assert_eq!(apu.cpu.memory.timer_counter[0].get(), before);
    }

    #[test]
    fn test_communication_ports() {
        let mut apu = Spc700::new();

        // Main CPU writes to port
        apu.write_port(0, 0x42);
        apu.write_port(1, 0x43);

        // Run enough cycles for IPL ROM to complete clear loop and write $BBAA
        // Clear loop: ~2048 cycles, writing $BBAA: ~10 cycles
        apu.run_cycles(3000);

        // Read back (should get $BBAA from IPL ROM)
        let port0 = apu.read_port(0);
        let port1 = apu.read_port(1);

        // With the IPL ROM, it should set ports to $AA, $BB
        assert_eq!(port0, 0xAA, "Port 0 should be $AA from IPL ROM");
        assert_eq!(port1, 0xBB, "Port 1 should be $BB from IPL ROM");
    }

    #[test]
    fn test_audio_chip_interface() {
        let mut apu = Spc700::new();

        // Run enough cycles for IPL ROM to write $BBAA signature
        apu.run_cycles(3000);

        // Test AudioChip trait methods
        apu.write_register(0x2140, 0x12);

        // Run a few cycles to let SPC700 process
        apu.run_cycles(10);

        let val = apu.read_register(0x2140);

        // With correct IPL ROM, after writing signature, SPC700 is waiting for $CC
        // So it won't echo our $12, but we should still see $AA from the signature
        assert!(
            val == 0x12 || val == 0xAA,
            "Got ${:02X}, expected $12 or $AA",
            val
        );
    }

    #[test]
    fn test_spc700_ipl_upload_protocol() {
        let mut apu = Spc700::new();

        // Run until IPL ROM writes $BBAA (about 3000 cycles)
        apu.run_cycles(3000);

        // Verify $BBAA signature
        assert_eq!(apu.read_port(0), 0xAA);
        assert_eq!(apu.read_port(1), 0xBB);

        // Verify SPC700 is waiting for $CC at $FFCF-$FFD2
        assert!(apu.cpu.pc == 0xFFCF || apu.cpu.pc == 0xFFD2);

        // Send $CC to signal ready
        apu.write_port(0, 0xCC);
        apu.run_cycles(100);

        // SPC700 should now be at $FFEF (reading entry point)
        // Let's send entry point address $0200
        apu.write_port(2, 0x00); // Low byte of address
        apu.write_port(3, 0x02); // High byte of address

        apu.run_cycles(100);

        // After RET, SPC700 should jump to $0200
        // But since stack is cleared, it will actually jump to $0000
        // Let's write a simple test program to $0000: write $CC to port $F4
        // We can't upload it through IPL ROM (that path is not implemented)
        // So let's manually put it in RAM for this test
        apu.cpu.memory.ram[0x0000] = 0x8F; // MOV $F4, #imm
        apu.cpu.memory.ram[0x0001] = 0xCC; // Immediate value $CC
        apu.cpu.memory.ram[0x0002] = 0xF4; // Port address $F4
        apu.cpu.memory.ram[0x0003] = 0x2F; // BRA (infinite loop)
        apu.cpu.memory.ram[0x0004] = 0xFD; // Branch to self

        // Run until SPC700 executes the uploaded code
        apu.run_cycles(1000);

        // Verify SPC700 wrote $CC to port $F4
        assert_eq!(
            apu.read_port(0),
            0xCC,
            "SPC700 should have written $CC to port $F4"
        );
    }

    /// Test the complete IPL ROM boot sequence as described in the wiki:
    /// https://snes.nesdev.org/wiki/Booting_the_SPC700
    #[test]
    fn test_ipl_boot_sequence_complete() {
        let mut apu = Spc700::new();

        // Verify initial state
        assert_eq!(
            apu.cpu.pc, 0xFFC0,
            "SPC700 should start at IPL ROM entry point"
        );

        // Step 1: Reset - Stack pointer = $EF, Zero-page from $00-$EF is set to $00
        // Run the clear loop (takes about 2000+ cycles)
        apu.run_cycles(2500);

        // Verify stack pointer was set
        assert_eq!(apu.cpu.sp, 0xEF, "Stack pointer should be set to $EF");

        // Verify zero page was cleared (check a few spots)
        for addr in [0x00, 0x10, 0x50, 0xEF] {
            assert_eq!(
                apu.cpu.memory.ram[addr], 0x00,
                "Zero page ${:02X} should be cleared",
                addr
            );
        }

        // Step 2: Signal ready - Port 0 = $AA, Port 1 = $BB
        assert_eq!(
            apu.read_port(0),
            0xAA,
            "Port 0 should be $AA (ready signal)"
        );
        assert_eq!(
            apu.read_port(1),
            0xBB,
            "Port 1 should be $BB (ready signal)"
        );

        // Step 3: Wait for signal - Loop until $CC is read from port 0
        // SPC700 should be waiting at $FFCF or $FFD2 (the wait loop)
        assert!(
            apu.cpu.pc == 0xFFCF || apu.cpu.pc == 0xFFD2,
            "SPC700 should be in wait loop at $FFCF-$FFD2, got ${:04X}",
            apu.cpu.pc
        );

        // Verify it stays in the loop when we haven't sent $CC
        apu.run_cycles(100);
        assert!(
            apu.cpu.pc == 0xFFCF || apu.cpu.pc == 0xFFD2,
            "SPC700 should still be waiting for $CC"
        );

        // IMPORTANT: Before sending $CC, we must set up ports $F6/$F7 with an entry point
        // Otherwise SPC700 will read garbage and jump to a random address
        // Set entry point to $0200 (typical for SPC700 programs)
        apu.write_port(2, 0x00); // Low byte of entry point
        apu.write_port(3, 0x02); // High byte of entry point

        // Also set port 1 to non-zero to indicate we'll upload data
        apu.write_port(1, 0x01);

        // Now send the $CC signal
        apu.write_port(0, 0xCC);
        apu.run_cycles(100);

        // SPC700 should have progressed to $FFEF area (entry point setup)
        // and then looped back to upload loop at $FFD6 (because port 1 was non-zero)
        assert!(
            apu.cpu.pc >= 0xFFD6,
            "SPC700 should have progressed to upload loop after receiving $CC, PC=${:04X}",
            apu.cpu.pc
        );
    }

    /// Test the full upload protocol simulation as described in the wiki
    #[test]
    fn test_complete_upload_protocol() {
        let mut apu = Spc700::new();

        // Wait for IPL ROM to signal ready ($BBAA)
        apu.run_cycles(3000);
        assert_eq!(apu.read_port(0), 0xAA, "Should see $AA ready signal");
        assert_eq!(apu.read_port(1), 0xBB, "Should see $BB ready signal");

        // Step 1: Set starting address to $0200 (typical for SPC700 programs)
        apu.write_port(2, 0x00); // Low byte
        apu.write_port(3, 0x02); // High byte
        apu.write_port(1, 0x01); // Non-zero value (indicates more data coming)
        apu.write_port(0, 0xCC); // Send $CC to start

        // Step 2: Wait for acknowledgment
        apu.run_cycles(100);
        assert_eq!(
            apu.read_port(0),
            0xCC,
            "SPC700 should echo back $CC as acknowledgment"
        );

        // Step 3: Send data bytes (let's send a simple 4-byte program)
        // Program: MOV $F4, #$42; BRA $-2 (write $42 to port, then loop)
        let test_program = [
            0x8F, 0x42, 0xF4, // MOV $F4, #$42
            0x2F, 0xFD, // BRA $-3 (loop forever)
        ];

        for (i, &byte) in test_program.iter().enumerate() {
            // Write data byte to port 1
            apu.write_port(1, byte);

            // Write index to port 0 (low byte of counter)
            let index = i as u8;
            apu.write_port(0, index);

            // Run cycles to let SPC700 process
            apu.run_cycles(50);

            // Verify acknowledgment (SPC700 echoes index back)
            assert_eq!(
                apu.read_port(0),
                index,
                "SPC700 should echo index ${:02X} for byte {}",
                index,
                i
            );
        }

        // Step 4: Tell SPC700 to execute the uploaded code
        // Write entry point to ports 2-3 again
        apu.write_port(2, 0x00);
        apu.write_port(3, 0x02);
        // Write 0 to port 1 (signals execution)
        apu.write_port(1, 0x00);
        // Increment counter by 2 (from last index + 2)
        let final_index = (test_program.len() as u8).wrapping_add(2);
        apu.write_port(0, final_index);

        // Run more cycles to ensure SPC700 processes the execution command
        // The SPC700 needs to:
        // 1. Read the changed port 0 value (was 4, now 7)
        // 2. Notice it jumped by more than 1
        // 3. Echo it back
        // 4. Jump to uploaded code
        apu.run_cycles(100);

        // Read port 0 - should be either the acknowledgment OR the uploaded code output
        // The IPL ROM echoes the index, but then immediately jumps to uploaded code
        // which writes $42 to port 0. Timing determines which we see.
        let port0_value = apu.read_port(0);
        assert!(
            port0_value == final_index || port0_value == 0x42 || port0_value == 4,
            "Port 0 should be last index $04, ack ${:02X}, or program output $42, got ${:02X}",
            final_index,
            port0_value
        );

        // SPC700 should now be executing the uploaded code
        // NOTE: The IPL ROM may still be enabled - uploaded code must disable it explicitly
        // by writing to control register $F1. The IPL ROM doesn't auto-disable.

        // Our simple test program doesn't disable IPL ROM, so we can't assert it's disabled
        // In real audio drivers, they typically disable IPL ROM early in initialization

        // Run the uploaded program (it writes $42 to port 0)
        apu.run_cycles(100);

        // Verify the program executed - should definitely be $42 now
        assert_eq!(
            apu.read_port(0),
            0x42,
            "Uploaded program should have written $42 to port 0"
        );
    }

    /// Test that simulates the exact sequence from Super Mario World
    /// This is the real-world scenario that was failing
    #[test]
    fn test_super_mario_world_initialization_sequence() {
        let mut apu = Spc700::new();

        // === Phase 1: Wait for IPL ROM ready signal ===
        apu.run_cycles(3000);

        let port0 = apu.read_port(0);
        let port1 = apu.read_port(1);

        // Main CPU performs 16-bit read of $2140-$2141, expecting $BBAA
        assert_eq!(port0, 0xAA, "Port 0 should be $AA");
        assert_eq!(port1, 0xBB, "Port 1 should be $BB");

        // Combine into 16-bit value (little-endian: low byte first)
        let signature = (port1 as u16) << 8 | (port0 as u16);
        assert_eq!(signature, 0xBBAA, "16-bit signature should be $BBAA");

        // === Phase 2: Clear ports (main CPU writes $00 to all ports) ===
        apu.write_port(0, 0x00);
        apu.write_port(1, 0x00);
        apu.write_port(2, 0x00);
        apu.write_port(3, 0x00);
        apu.run_cycles(10);

        // === Phase 3: Send start command ===
        // Set upload address to $0200
        apu.write_port(2, 0x00); // Low byte
        apu.write_port(3, 0x02); // High byte
        apu.write_port(1, 0x01); // Non-zero (more data coming)
        apu.write_port(0, 0xCC); // Start signal

        apu.run_cycles(100);

        // Verify SPC700 acknowledged
        assert_eq!(apu.read_port(0), 0xCC, "SPC700 should acknowledge with $CC");

        // === Phase 4: Upload audio driver (simplified - just a few bytes) ===

        // Real audio driver is typically 1-2KB, but we'll upload a minimal stub
        // that writes $CC back to port 0 to signal completion
        let audio_driver = [
            0x8F, 0xCC, 0xF4, // MOV $F4, #$CC (write $CC to port 0)
            0x2F, 0xFD, // BRA $-3 (loop forever)
        ];

        for (i, &byte) in audio_driver.iter().enumerate() {
            apu.write_port(1, byte);
            apu.write_port(0, i as u8);
            apu.run_cycles(50);

            let echoed = apu.read_port(0);
            assert_eq!(
                echoed, i as u8,
                "Index {} should be echoed, got ${:02X}",
                i, echoed
            );
        }

        // === Phase 5: Execute uploaded code ===
        apu.write_port(2, 0x00); // Entry point low
        apu.write_port(3, 0x02); // Entry point high
        apu.write_port(1, 0x00); // Zero = execute
        let final_index = (audio_driver.len() as u8).wrapping_add(2);
        apu.write_port(0, final_index);

        // Run fewer cycles - uploaded code runs quickly and overwrites acknowledgment
        apu.run_cycles(50);

        // === Phase 6: Wait for audio driver to signal ready ===

        // The audio driver should now be running and will write $CC to port 0
        apu.run_cycles(100);

        let port0_final = apu.read_port(0);

        assert_eq!(
            port0_final, 0xCC,
            "Audio driver should signal ready with $CC"
        );

        // === Phase 7: Verify main CPU can read $BBAA again (NOT expected in real world) ===
        // In the real scenario, the main CPU at PC=$8085 is waiting for ports
        // to return to $BBAA. However, this doesn't match the wiki documentation.
        // The wiki says after upload, the SPC700 executes the uploaded code,
        // which would NOT return to $BBAA.
        //
        // The main CPU should be waiting for the uploaded audio driver to
        // acknowledge a command, not waiting for $BBAA again.
    }

    /// Test atomic 16-bit port reads (simulating the issue at PC=$8085)
    #[test]
    fn test_atomic_16bit_port_read() {
        let mut apu = Spc700::new();

        // Let IPL ROM write $BBAA
        apu.run_cycles(3000);

        // Simulate main CPU doing a 16-bit read of ports $2140-$2141
        // This should read both ports atomically, even if SPC700 is running

        // First read (establishes latch)
        let port0 = apu.read_port(0);

        // Run SPC700 for some cycles (it might update ports)
        apu.run_cycles(10);

        // Second read (should still get same value if latched properly)
        let port1 = apu.read_port(1);

        // Combine into 16-bit value
        let value = (port1 as u16) << 8 | (port0 as u16);

        // Should be $BBAA regardless of SPC700 activity between reads
        assert_eq!(
            value, 0xBBAA,
            "16-bit read should be atomic, got ${:04X}",
            value
        );
    }

    /// Test the control register IPL ROM enable/disable functionality
    #[test]
    fn test_ipl_rom_control() {
        let mut apu = Spc700::new();

        // IPL ROM should be enabled initially
        assert_ne!(
            apu.cpu.memory.control & 0x80,
            0,
            "IPL ROM should be enabled"
        );

        // Read from IPL ROM region
        let ipl_byte = apu.cpu.memory.read(0xFFC0);
        assert_eq!(ipl_byte, 0xCD, "Should read IPL ROM opcode at $FFC0");

        // Disable IPL ROM by clearing bit 7 of control register
        apu.cpu.memory.write(CONTROL_REG, 0x00);
        assert_eq!(
            apu.cpu.memory.control & 0x80,
            0,
            "IPL ROM should be disabled"
        );

        // Now reading same address should get RAM (which is 0)
        let ram_byte = apu.cpu.memory.read(0xFFC0);
        assert_eq!(
            ram_byte, 0x00,
            "Should read RAM (0) at $FFC0 when IPL disabled"
        );

        // Re-enable IPL ROM
        apu.cpu.memory.write(CONTROL_REG, 0x80);
        assert_ne!(
            apu.cpu.memory.control & 0x80,
            0,
            "IPL ROM should be re-enabled"
        );

        // Should read IPL ROM again
        let ipl_byte2 = apu.cpu.memory.read(0xFFC0);
        assert_eq!(ipl_byte2, 0xCD, "Should read IPL ROM again at $FFC0");
    }

    /// Test port clearing functionality via control register
    ///
    /// Per hardware documentation (fullsnes.htm, S-SMP wiki):
    /// - Control register ($F1) bit 4: Reset Port $F4/$F5 Input-Latches (cpuio[0]/[1])
    ///   These are the latches that hold what the MAIN CPU wrote (what SPC700 reads).
    /// - Control register ($F1) bit 5: Reset Port $F6/$F7 Input-Latches (cpuio[2]/[3])
    ///
    /// The OUTPUT ports (apu_out) are NOT cleared by the control register;
    /// only the input side (cpuio) is affected.
    ///
    /// References:
    /// - fullsnes: "Bit4  - Reset Port 00F4h/00F5h Input-Latches"
    /// - https://snes.nesdev.org/wiki/S-SMP (CONTROL register section)
    #[test]
    fn test_port_clear_via_control() {
        let mut apu = Spc700::new();

        // Main CPU writes values to the INPUT ports (what SPC700 will read)
        apu.write_port(0, 0x12); // cpuio[0]
        apu.write_port(1, 0x34); // cpuio[1]
        apu.write_port(2, 0x56); // cpuio[2]
        apu.write_port(3, 0x78); // cpuio[3]

        // Verify values are in input latches
        assert_eq!(apu.cpu.memory.cpuio[0], 0x12);
        assert_eq!(apu.cpu.memory.cpuio[1], 0x34);
        assert_eq!(apu.cpu.memory.cpuio[2], 0x56);
        assert_eq!(apu.cpu.memory.cpuio[3], 0x78);

        // SPC700 also writes to output ports (these should NOT be affected by ctrl bits)
        apu.cpu.memory.write(CPUIO0, 0xAB);
        apu.cpu.memory.write(CPUIO1, 0xCD);
        apu.cpu.memory.write(CPUIO2, 0xEF);
        apu.cpu.memory.write(CPUIO3, 0x99);
        assert_eq!(apu.cpu.memory.apu_out[0], 0xAB);
        assert_eq!(apu.cpu.memory.apu_out[1], 0xCD);
        assert_eq!(apu.cpu.memory.apu_out[2], 0xEF);
        assert_eq!(apu.cpu.memory.apu_out[3], 0x99);

        // Bit 4: Clear INPUT ports $F4/$F5 (cpuio[0] and cpuio[1])
        apu.cpu.memory.write(CONTROL_REG, 0x10);

        // Input latches 0 and 1 should be cleared
        assert_eq!(
            apu.cpu.memory.cpuio[0], 0x00,
            "Input port 0 (cpuio[0]) should be cleared by bit 4"
        );
        assert_eq!(
            apu.cpu.memory.cpuio[1], 0x00,
            "Input port 1 (cpuio[1]) should be cleared by bit 4"
        );
        // Input latches 2 and 3 should be unchanged
        assert_eq!(
            apu.cpu.memory.cpuio[2], 0x56,
            "Input port 2 should not be cleared by bit 4"
        );
        assert_eq!(
            apu.cpu.memory.cpuio[3], 0x78,
            "Input port 3 should not be cleared by bit 4"
        );

        // Output ports should NOT be affected
        assert_eq!(
            apu.cpu.memory.apu_out[0], 0xAB,
            "Output port 0 should not be affected by control register"
        );
        assert_eq!(
            apu.cpu.memory.apu_out[1], 0xCD,
            "Output port 1 should not be affected by control register"
        );

        // Bit 5: Clear INPUT ports $F6/$F7 (cpuio[2] and cpuio[3])
        apu.cpu.memory.write(CONTROL_REG, 0x20);
        assert_eq!(
            apu.cpu.memory.cpuio[2], 0x00,
            "Input port 2 (cpuio[2]) should be cleared by bit 5"
        );
        assert_eq!(
            apu.cpu.memory.cpuio[3], 0x00,
            "Input port 3 (cpuio[3]) should be cleared by bit 5"
        );

        // Output ports should still not be affected
        assert_eq!(
            apu.cpu.memory.apu_out[2], 0xEF,
            "Output port 2 should not be affected by control register"
        );
        assert_eq!(
            apu.cpu.memory.apu_out[3], 0x99,
            "Output port 3 should not be affected by control register"
        );
    }

    /// Test that reproduces the multi-session upload issue from Super Mario World.
    ///
    /// **The Issue:**
    /// After the first upload session completes and the uploaded code executes,
    /// the main CPU expects the SPC700 to write $AA/$BB to signal readiness for
    /// a second upload session. However, the uploaded audio driver code often
    /// waits for a timer before responding, causing the main CPU to be stuck
    /// in a loop waiting for $AA at $2140.
    ///
    /// **Expected Behavior:**
    /// When the uploaded code uses timers, the timers must tick properly so the
    /// code can progress and eventually respond to the main CPU.
    ///
    /// This test simulates:
    /// 1. First upload session (IPL ROM -> uploaded driver)
    /// 2. Uploaded driver uses Timer 0 to wait before responding
    /// 3. Main CPU waits for response (would be stuck if timers don't work)
    #[test]
    fn test_multi_session_upload_with_timer_wait() {
        let mut apu = Spc700::new();

        // === Phase 1: Wait for IPL ROM ready signal ===
        apu.run_cycles(3000);
        assert_eq!(apu.read_port(0), 0xAA, "IPL should signal $AA");
        assert_eq!(apu.read_port(1), 0xBB, "IPL should signal $BB");

        // === Phase 2: Start first upload session ===
        apu.write_port(2, 0x00); // Low byte of address
        apu.write_port(3, 0x02); // High byte: $0200
        apu.write_port(1, 0x01); // Non-zero = more data coming
        apu.write_port(0, 0xCC); // Start signal
        apu.run_cycles(100);
        assert_eq!(apu.read_port(0), 0xCC, "SPC700 should acknowledge with $CC");

        // === Phase 3: Upload a driver that uses Timer 0 to delay response ===
        // This simulates real audio drivers that wait for a timer before responding.
        //
        // Uploaded code at $0200:
        //   MOV $FA, #$FF     ; Set Timer 0 divisor to 255 (slowest)
        //   MOV $F1, #$01     ; Enable Timer 0
        //   wait_loop:
        //     MOV A, $FD      ; Read Timer 0 counter
        //     BEQ wait_loop   ; Loop while counter is 0
        //   MOV $F4, #$AA     ; Write $AA to port 0 (ready for second session)
        //   MOV $F5, #$BB     ; Write $BB to port 1
        //   loop_forever:
        //     BRA loop_forever
        let timer_driver = [
            // MOV $FA, #$FF (Set Timer 0 divisor)
            0x8F, 0xFF, 0xFA, // MOV $F1, #$81 (Enable Timer 0 + keep IPL ROM enabled)
            0x8F, 0x81, 0xF1, // wait_loop: MOV A, $FD (Read Timer 0 counter)
            0xE4, 0xFD, // BEQ wait_loop (Loop while A == 0) - branch offset -4
            0xF0, 0xFC, // MOV $F4, #$AA (Write $AA to port 0)
            0x8F, 0xAA, 0xF4, // MOV $F5, #$BB (Write $BB to port 1)
            0x8F, 0xBB, 0xF5, // BRA loop_forever (infinite loop) - branch offset -2
            0x2F, 0xFE,
        ];

        for (i, &byte) in timer_driver.iter().enumerate() {
            apu.write_port(1, byte);
            apu.write_port(0, i as u8);
            apu.run_cycles(50);
            assert_eq!(apu.read_port(0), i as u8, "Index {} should be echoed", i);
        }

        // === Phase 4: Execute uploaded code ===
        apu.write_port(2, 0x00); // Entry point low
        apu.write_port(3, 0x02); // Entry point high
        apu.write_port(1, 0x00); // Zero = execute
        let final_index = (timer_driver.len() as u8).wrapping_add(2);
        apu.write_port(0, final_index);
        apu.run_cycles(50);

        // Verify SPC700 is now executing at uploaded code location
        // (It may be in the timer wait loop)

        // === Phase 5: This is where the bug manifests ===
        // The uploaded driver is now waiting for Timer 0 to tick.
        // If timers don't work, the SPC700 will be stuck forever.
        //
        // Main CPU would be polling port 0, expecting $AA.
        // Let's run enough cycles for the timer to tick and the driver to respond.

        // Timer 0 ticks at 8 kHz (every 128 SPC700 cycles)
        // With divisor $FF (255), output counter increments every 255 * 128 = 32,640 cycles
        // We need at least one timer tick for the BEQ to fail

        // But the counter just needs to go from 0 to 1, which happens after divisor+1 prescaler ticks
        // Divisor = $FF = 255, so internal counter overflows after 255 * 128 = 32640 cycles

        // Run for ~35,000 cycles to ensure timer ticks
        apu.run_cycles(35000);

        let port0_after = apu.read_port(0);
        let port1_after = apu.read_port(1);

        // The driver should have written $AA/$BB by now
        assert_eq!(
            port0_after, 0xAA,
            "After timer ticks, driver should write $AA to port 0. \
             If this fails, timers are not ticking properly!"
        );
        assert_eq!(
            port1_after, 0xBB,
            "After timer ticks, driver should write $BB to port 1"
        );
    }

    /// Test that Timer 0 actually ticks and increments the counter
    #[test]
    fn test_timer0_ticks() {
        let mut apu = Spc700::new();

        // Disable IPL ROM and set up for direct testing
        apu.cpu.memory.write(CONTROL_REG, 0x00); // Disable IPL ROM

        // Set Timer 0 divisor to 1 (fastest: output increments every 128 cycles)
        apu.cpu.memory.write(TIMER0, 0x01);

        // Enable Timer 0 (bit 0 of control register)
        apu.cpu.memory.write(CONTROL_REG, 0x01);

        // Read initial counter value (should be 0)
        let initial = apu.cpu.memory.timer_counter[0].get();
        assert_eq!(initial, 0, "Timer 0 counter should start at 0");

        // Run for 128 cycles (one prescaler period) - counter should increment once
        apu.run_cycles(128);

        // Read counter (this clears it!)
        let after_128 = apu.cpu.memory.timer_counter[0].get();

        // With divisor=1, after 128 cycles, internal counter overflows and output increments
        assert!(
            after_128 >= 1,
            "Timer 0 counter should be >= 1 after 128 cycles with divisor=1, got {}",
            after_128
        );
    }

    /// Test timer counter clear-on-read behavior
    #[test]
    fn test_timer_counter_clear_on_read() {
        let mut apu = Spc700::new();

        // Disable IPL ROM
        apu.cpu.memory.write(CONTROL_REG, 0x00);

        // Set Timer 0 divisor to 1 and enable
        apu.cpu.memory.write(TIMER0, 0x01);
        apu.cpu.memory.write(CONTROL_REG, 0x01);

        // Run for 256 cycles (should get 2 counter increments)
        apu.run_cycles(256);

        // First read should return count
        let first_read = apu.cpu.memory.read(COUNTER0);
        assert!(first_read >= 1, "Timer should have ticked");

        // Second read should return 0 (counter was cleared)
        let second_read = apu.cpu.memory.read(COUNTER0);
        assert_eq!(second_read, 0, "Counter should be cleared after read");
    }

    /// FNV-1a hash of the raw little-endian sample bytes.
    fn fnv1a(samples: &[i16]) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in samples.iter().flat_map(|s| s.to_le_bytes()) {
            h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }

    /// Render `.spc` test files and compare against hashes of the output of
    /// blargg's cycle-accurate SPC_DSP (driven by the snes_spc SPC700 core).
    /// The files and their generator live in `test_roms/snes/apu/`; they
    /// cover BRR filters/invalid shifts, ADSR and all GAIN modes, echo with
    /// FIR/feedback, noise, pitch modulation, KON/KOFF/ENDX timing and random
    /// register writes. Every sample must match bit for bit.
    #[test]
    fn test_spc_output_matches_reference() {
        const SAMPLES: usize = 128_000; // 4 seconds
        let cases: [(&str, &[u8], u64); 6] = [
            (
                "a_basic",
                include_bytes!("../../../../test_roms/snes/apu/a_basic.spc"),
                0x9fde_49a1_abc3_9f41,
            ),
            (
                "b_envelopes",
                include_bytes!("../../../../test_roms/snes/apu/b_envelopes.spc"),
                0xf20b_944f_8a61_87cf,
            ),
            (
                "c_echo",
                include_bytes!("../../../../test_roms/snes/apu/c_echo.spc"),
                0x5ce9_0506_f8fc_b12c,
            ),
            (
                "d_noise_pmod",
                include_bytes!("../../../../test_roms/snes/apu/d_noise_pmod.spc"),
                0x5eb4_496e_f07f_4834,
            ),
            (
                "e_edges",
                include_bytes!("../../../../test_roms/snes/apu/e_edges.spc"),
                0x229f_be03_e929_695f,
            ),
            (
                "f_random",
                include_bytes!("../../../../test_roms/snes/apu/f_random.spc"),
                0x403f_93de_6533_ada7,
            ),
        ];
        for (name, data, expected) in cases {
            let mut apu = Spc700::new();
            apu.load_spc(data).unwrap();
            let mut out = Vec::with_capacity(SAMPLES * 2);
            while out.len() < SAMPLES * 2 {
                apu.run_cycles(32 * 256);
                out.extend(apu.take_raw_samples());
            }
            out.truncate(SAMPLES * 2);
            assert!(out.iter().any(|&s| s != 0), "{name}: silent output");
            assert_eq!(
                fnv1a(&out),
                expected,
                "{name}: output differs from reference"
            );
        }
    }

    #[test]
    fn test_run_cycles_keeps_exact_speed() {
        // Many tiny requests (as the SNES bus makes them) must add up to the
        // same number of DSP samples as one large request.
        let mut apu = Spc700::new();
        for _ in 0..32_000 {
            apu.run_cycles(1);
        }
        let produced = apu.take_raw_samples().len() / 2;
        assert!((999..=1001).contains(&produced), "produced {produced}");
    }

    #[test]
    fn test_timer_target_zero_is_256() {
        let mut apu = Spc700::new();
        let mem = &mut apu.cpu.memory;
        mem.write(TIMER0, 0x00);
        mem.write(CONTROL_REG, 0x01);
        // 256 ticks of 128 cycles each
        mem.tick_timers(128 * 255);
        assert_eq!(mem.read(COUNTER0), 0);
        mem.tick_timers(128);
        assert_eq!(mem.read(COUNTER0), 1);
    }

    #[test]
    fn test_generate_samples_is_stereo_and_continuous() {
        let mut apu = Spc700::new();
        apu.sample_buffer = vec![100, -100, 200, -200];
        let out = apu.generate_samples(4);
        assert_eq!(out.len(), 8);
        // Ends exactly on the last produced frame
        assert_eq!(&out[6..], &[200, -200]);
        // Next block starts from there
        apu.sample_buffer = vec![200, -200, 200, -200];
        let out = apu.generate_samples(2);
        assert_eq!(out, vec![200, -200, 200, -200]);
    }
}

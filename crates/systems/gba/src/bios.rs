//! The BIOS calls (SWI instructions), carried out by the emulator.
//!
//! What the Nintendo DS has too is in [`emu_core::arm7_bios`]; here is what
//! depends on this machine.

use crate::GbaBus;
use emu_core::arm7_bios;
use emu_core::cpu_arm7tdmi::{Arm7Tdmi, MemoryArm7, ProcessorMode};
use emu_core::logging::{log, LogCategory, LogLevel};

/// The interrupts that have occurred, for `IntrWait`: in IWRAM, set by the
/// interrupt handler
pub(crate) const INTERRUPT_FLAGS: u32 = 0x0300_7FF8;
/// Where `SoftReset` continues: 0 = cartridge, else EWRAM
const RESET_TARGET: u32 = 0x0300_7FFA;
/// The top of IWRAM, which the BIOS uses itself
const BIOS_RAM: u32 = 0x0300_7E00;

pub(crate) const CARTRIDGE: u32 = 0x0800_0000;
const EWRAM: u32 = 0x0200_0000;
const IO: u32 = 0x0400_0000;

/// The instruction that the BIOS has fetched last when it starts a program, and
/// when it returns from a call
pub(crate) const LATCH_AFTER_START: u32 = 0xE129_F000;
const LATCH_AFTER_CALL: u32 = 0xE3A0_2004;

/// What `GetBiosChecksum` answers on a Game Boy Advance
const CHECKSUM: u32 = 0xBAAE_187F;

/// The flags of `RegisterRamReset` for the serial port, sound and all else
pub(crate) const ALL_REGISTERS: u32 = 0xE0;

/// Set the registers as the BIOS leaves them, and continue at `entry`
pub(crate) fn start_program(cpu: &mut Arm7Tdmi<GbaBus>, entry: u32) {
    cpu.gpr = [0; 16];
    cpu.cpsr = ProcessorMode::System.to_bits();
    cpu.gpr[13] = 0x0300_7F00;
    cpu.set_banked_sp(ProcessorMode::Irq, 0x0300_7FA0);
    cpu.set_banked_sp(ProcessorMode::Supervisor, 0x0300_7FE0);
    cpu.halted = false;
    cpu.memory.bios_latch = LATCH_AFTER_START;
    cpu.set_pc(entry);
}

/// Carry out call `number`. Returns false for one that is not implemented.
pub(crate) fn call(cpu: &mut Arm7Tdmi<GbaBus>, number: u32) -> bool {
    log(LogCategory::Stubs, LogLevel::Debug, || {
        format!(
            "SWI 0x{:02X} called at PC=${:08X} R0={:08X} R1={:08X} R2={:08X}",
            number, cpu.gpr[15], cpu.gpr[0], cpu.gpr[1], cpu.gpr[2]
        )
    });
    cpu.memory.bios_latch = LATCH_AFTER_CALL;
    let [r0, r1] = [cpu.gpr[0], cpu.gpr[1]];
    let memory = &mut cpu.memory;
    match number {
        0x00 => soft_reset(cpu),
        0x01 => register_ram_reset(memory, r0),
        // Halt, and Stop which also turns off the clock
        0x02 | 0x03 => cpu.halted = true,
        0x04 => intr_wait(cpu, r0 != 0, r1 as u16),
        0x05 => {
            cpu.gpr[0] = 1;
            cpu.gpr[1] = 1;
            intr_wait(cpu, true, 1);
        }
        // The BIOS does not copy from itself
        0x0B | 0x0C | 0x10..=0x18 if r0 & 0x0E00_0000 == 0 => {}
        0x0D => {
            cpu.gpr[0] = CHECKSUM;
            cpu.gpr[1] = 1;
            cpu.gpr[3] = 0x4000;
        }
        // SoundBias, without the slow change that avoids a click
        0x19 => memory.write_halfword(IO + 0x88, if r0 != 0 { 0x200 } else { 0 }),
        // MultiBoot: no other machine answered
        0x25 => cpu.gpr[0] = 1,
        _ if arm7_bios::call(cpu, number) => {}
        _ => {
            log(LogCategory::Stubs, LogLevel::Warn, || {
                format!(
                    "Unhandled BIOS SWI 0x{number:02X} at PC={:08X}",
                    cpu.gpr[15]
                )
            });
            return false;
        }
    }
    true
}

// ---- Reset and interrupts ----

fn soft_reset(cpu: &mut Arm7Tdmi<GbaBus>) {
    let entry = if cpu.memory.read_byte(RESET_TARGET) == 0 {
        CARTRIDGE
    } else {
        EWRAM
    };
    fill(&mut cpu.memory, BIOS_RAM, 0x200);
    start_program(cpu, entry);
}

/// Clear `len` bytes from `start`
fn fill(memory: &mut GbaBus, start: u32, len: u32) {
    for addr in (start..start + len).step_by(4) {
        memory.write_word(addr, 0);
    }
}

pub(crate) fn register_ram_reset(memory: &mut GbaBus, what: u32) {
    let clear_registers = |memory: &mut GbaBus, from: u32, to: u32| {
        for register in (from..to).step_by(2) {
            memory.write_halfword(IO + register, 0);
        }
    };

    // The screen is blanked in any case
    memory.write_halfword(IO, 0x0080);
    let memories = [
        (0x01, EWRAM, 0x4_0000),
        (0x02, 0x0300_0000, BIOS_RAM - 0x0300_0000),
        (0x04, 0x0500_0000, 0x400),
        (0x08, 0x0600_0000, 0x1_8000),
        (0x10, 0x0700_0000, 0x400),
    ];
    for (flag, start, len) in memories {
        if what & flag != 0 {
            fill(memory, start, len);
        }
    }
    if what & 0x20 != 0 {
        // Serial port
        clear_registers(memory, 0x120, 0x12C);
        memory.write_halfword(IO + 0x134, 0x8000);
        clear_registers(memory, 0x140, 0x142);
        clear_registers(memory, 0x150, 0x15A);
    }
    if what & 0x40 != 0 {
        // Sound: the wave memory, then the channels, and the master switch last
        clear_registers(memory, 0x90, 0xA0);
        clear_registers(memory, 0x60, 0x86);
        memory.write_halfword(IO + 0x88, 0x0200);
    }
    if what & 0x80 != 0 {
        // Picture, DMA, timers and interrupts
        clear_registers(memory, 0x04, 0x56);
        for scale in [0x20, 0x26, 0x30, 0x36] {
            memory.write_halfword(IO + scale, 0x0100);
        }
        clear_registers(memory, 0xB0, 0xE0);
        clear_registers(memory, 0x100, 0x110);
        memory.write_halfword(IO + 0x200, 0);
        memory.write_halfword(IO + 0x202, 0xFFFF);
        memory.write_halfword(IO + 0x204, 0);
        memory.write_halfword(IO + 0x208, 0);
    }
}

fn intr_wait(cpu: &mut Arm7Tdmi<GbaBus>, discard_old: bool, flags: u16) {
    let occurred = cpu.memory.take_awaited_interrupts(flags);
    if occurred && !discard_old {
        return;
    }
    cpu.memory.write_halfword(IO + 0x208, 1);
    cpu.wait_for_interrupts(flags);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: u32 = 0x0200_0000;
    const DST: u32 = 0x0200_4000;

    fn machine() -> Arm7Tdmi<GbaBus> {
        Arm7Tdmi::new(GbaBus::new())
    }

    fn write(cpu: &mut Arm7Tdmi<GbaBus>, addr: u32, bytes: &[u8]) {
        for (addr, &byte) in (addr..).zip(bytes) {
            cpu.memory.write_byte(addr, byte);
        }
    }

    fn read(cpu: &Arm7Tdmi<GbaBus>, addr: u32, len: u32) -> Vec<u8> {
        (addr..addr + len)
            .map(|addr| cpu.memory.read_byte(addr))
            .collect()
    }

    /// Make call `number` with the arguments. Returns R0, R1 and R3.
    fn swi(cpu: &mut Arm7Tdmi<GbaBus>, number: u32, arguments: &[u32]) -> [u32; 3] {
        cpu.gpr[..arguments.len()].copy_from_slice(arguments);
        assert!(call(cpu, number));
        [cpu.gpr[0], cpu.gpr[1], cpu.gpr[3]]
    }

    #[test]
    fn divides_like_the_bios() {
        let cpu = &mut machine();
        let minus = |n: i32| (-n) as u32;
        assert_eq!(swi(cpu, 0x06, &[minus(7), 2]), [minus(3), minus(1), 3]);
        // DivArm takes them the other way round
        assert_eq!(swi(cpu, 0x07, &[2, minus(7)]), [minus(3), minus(1), 3]);
        let lowest = 0x8000_0000;
        assert_eq!(swi(cpu, 0x06, &[lowest, minus(1)]), [lowest, 0, lowest]);
        assert_eq!(swi(cpu, 0x06, &[1, 0]), [1, 1, 1]);
        assert_eq!(swi(cpu, 0x06, &[minus(1), 0]), [minus(1), minus(1), 1]);
    }

    #[test]
    fn affine_calls_scale_and_turn_the_right_way() {
        let cpu = &mut machine();
        // Scale 2 and 0.5, an eighth of a turn; the low byte is not used
        for (addr, value) in (SRC..).step_by(2).zip([0x200, 0x80, 0x20FF]) {
            cpu.memory.write_halfword(addr, value);
        }
        swi(cpu, 0x0F, &[SRC, DST, 1, 8]);
        let matrix = [0, 8, 16, 24].map(|n| cpu.memory.read_halfword(DST + n) as i16);
        // cos 45° = sin 45° = 11585 / 16384
        assert_eq!(matrix, [362, -363, 90, 90]);

        // A quarter turn round (16, 32) in the picture, at (120, 80) on screen
        cpu.memory.write_word(SRC, 16 << 8);
        cpu.memory.write_word(SRC + 4, 32 << 8);
        for (addr, value) in (SRC + 8..).step_by(2).zip([120, 80, 0x100, 0x100, 0x4000]) {
            cpu.memory.write_halfword(addr, value);
        }
        swi(cpu, 0x0E, &[SRC, DST, 1]);
        let matrix = [0, 2, 4, 6].map(|n| cpu.memory.read_halfword(DST + n) as i16);
        assert_eq!(matrix, [0, -256, 256, 0]);
        assert_eq!(cpu.memory.read_word(DST + 8), (16 + 80) << 8);
        assert_eq!(cpu.memory.read_word(DST + 12) as i32, (32 - 120) << 8);
    }

    #[test]
    fn fast_copy_works_in_blocks_of_eight_words() {
        let cpu = &mut machine();
        write(cpu, SRC, &[0x11; 80]);
        swi(cpu, 0x0C, &[SRC, DST, 9]);
        assert_eq!(read(cpu, DST, 68), [vec![0x11; 64], vec![0; 4]].concat());
        // CpuSet copies what it is told to
        swi(cpu, 0x0B, &[SRC, DST + 0x100, 3]);
        assert_eq!(
            read(cpu, DST + 0x100, 8),
            [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0, 0]
        );
    }

    #[test]
    fn checksum_is_that_of_a_game_boy_advance() {
        assert_eq!(swi(&mut machine(), 0x0D, &[]), [0xBAAE_187F, 1, 0x4000]);
    }

    #[test]
    fn unpacks_bits() {
        let cpu = &mut machine();
        write(cpu, SRC, &[0b1000_0001]);
        // One byte, 1 bit to 4, add 2, but not to zeros
        write(cpu, SRC + 0x10, &[1, 0, 1, 4, 2, 0, 0, 0]);
        swi(cpu, 0x10, &[SRC, DST, SRC + 0x10]);
        assert_eq!(cpu.memory.read_word(DST), 0x3000_0003);
        write(cpu, SRC + 0x17, &[0x80]);
        swi(cpu, 0x10, &[SRC, DST, SRC + 0x10]);
        assert_eq!(cpu.memory.read_word(DST), 0x3222_2223);
    }

    #[test]
    fn unpacks_lz77_to_ram_and_video_memory() {
        // "ABC", then 9 bytes from 3 back, then "D"
        let packed = [0x10, 13, 0, 0, 0x10, b'A', b'B', b'C', 0x60, 0x02, b'D'];
        for (number, dst) in [(0x11, DST), (0x12, 0x0600_0000)] {
            let cpu = &mut machine();
            write(cpu, SRC, &packed);
            swi(cpu, number, &[SRC, dst]);
            assert_eq!(read(cpu, dst, 14), b"ABCABCABCABCD\0");
        }
    }

    #[test]
    fn unpacks_run_lengths_and_differences() {
        let cpu = &mut machine();
        write(cpu, SRC, &[0x30, 7, 0, 0, 0x01, 1, 2, 0x82, 9]);
        swi(cpu, 0x14, &[SRC, DST]);
        assert_eq!(read(cpu, DST, 8), [1, 2, 9, 9, 9, 9, 9, 0]);
        swi(cpu, 0x15, &[SRC, 0x0600_0000]);
        assert_eq!(read(cpu, 0x0600_0000, 8), [1, 2, 9, 9, 9, 9, 9, 0]);

        write(cpu, SRC, &[0x81, 4, 0, 0, 5, 1, 0xFF, 2]);
        swi(cpu, 0x16, &[SRC, DST]);
        assert_eq!(read(cpu, DST, 4), [5, 6, 5, 7]);
        swi(cpu, 0x17, &[SRC, 0x0600_0000]);
        assert_eq!(read(cpu, 0x0600_0000, 4), [5, 6, 5, 7]);
        swi(cpu, 0x18, &[SRC, DST]);
        assert_eq!(read(cpu, DST, 4), [5, 1, 4, 4]);
    }

    #[test]
    fn unpacks_huffman() {
        let cpu = &mut machine();
        // A = 0, B = 10, C = 11: "AABC"
        let tree = [0x03, 0x80, b'A', 0xC0, b'B', b'C', 0, 0];
        write(cpu, SRC, &[0x28, 4, 0, 0]);
        write(cpu, SRC + 4, &tree);
        cpu.memory.write_word(SRC + 12, 0b0010_1100 << 24);
        swi(cpu, 0x13, &[SRC, DST]);
        assert_eq!(read(cpu, DST, 4), b"AABC");
    }

    #[test]
    fn soft_reset_starts_the_cartridge_or_the_work_ram() {
        for (target, entry) in [(0, CARTRIDGE), (1, EWRAM)] {
            let cpu = &mut machine();
            cpu.memory.write_byte(RESET_TARGET, target);
            swi(cpu, 0x00, &[]);
            assert_eq!(cpu.gpr[15], entry);
            assert_eq!(cpu.gpr[13], 0x0300_7F00);
            assert_eq!(cpu.memory.read_byte(RESET_TARGET), 0);
        }
    }

    #[test]
    fn ram_reset_clears_only_what_it_is_asked_to() {
        let cpu = &mut machine();
        write(cpu, SRC, &[1]);
        write(cpu, 0x0300_0000, &[2]);
        write(cpu, BIOS_RAM, &[3]);
        cpu.memory.write_halfword(IO + 0x100, 0x1234);
        cpu.memory.write_halfword(IO + 0x200, 0x0001);
        swi(cpu, 0x01, &[0x02]);
        assert_eq!(read(cpu, SRC, 1), [1]);
        assert_eq!(read(cpu, 0x0300_0000, 1), [0]);
        assert_eq!(read(cpu, BIOS_RAM, 1), [3]);
        assert_eq!(cpu.memory.read_halfword(IO + 0x200), 1);
        swi(cpu, 0x01, &[0x80]);
        assert_eq!(cpu.memory.read_halfword(IO + 0x200), 0);
        assert_eq!(cpu.memory.read_halfword(IO), 0x0080);
    }

    /// Every call, with random memory and arguments that point anywhere
    #[test]
    fn no_arguments_crash_or_hang() {
        let mut state = 0x1234_5678_9ABC_DEF1u64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 16) as u32
        };
        let cpu = &mut machine();
        for round in 0..3000 {
            if round % 100 == 0 {
                for addr in (EWRAM..EWRAM + 0x4_0000).step_by(4) {
                    // Short lengths in most headers, to get further in the time
                    let long = random() % 64 == 0;
                    let mask = if long { u32::MAX } else { 0x000F_FFFF };
                    cpu.memory.write_word(addr, random() & mask);
                }
            }
            for register in 0..4 {
                let value = random();
                cpu.gpr[register] = match value >> 29 {
                    0 => value,
                    1 => value & 0xF,
                    2 => 0xFFFF_FFF0 | value,
                    3 => 0x8000_0000,
                    _ => EWRAM | (value & 0x3_FFFF),
                };
            }
            if round % 50 != 0 {
                cpu.gpr[2] &= 0x8500_0FFF;
            }
            call(cpu, random() % 0x30);
        }
    }
}

//! Save states: the whole machine except the BIOS and the cartridge ROM.
//!
//! The components derive their own encoding.

use crate::{ppu::Ppu, GbaBus, GbaSystem, CYCLES_PER_FRAME, CYCLES_PER_SCANLINE, TOTAL_SCANLINES};
use emu_core::cpu_arm7tdmi::CpuState;
use serde::de::Error as _;
use serde::{Deserialize, Serialize};
use serde_json::{Error, Value};

/// Version 1 lacked DMA, timers and sound.
const VERSION: u32 = 2;

#[derive(Serialize, Deserialize)]
struct State {
    system: String,
    version: u32,
    total_cycles: u64,
    #[serde(default)]
    frame_end: u64,
    scanline: u32,
    scanline_cycles: u64,
    hblank_triggered: bool,
    cpu: CpuState,
    bus: Value,
    ppu: Value,
}

pub fn save(gba: &GbaSystem) -> Result<Value, Error> {
    serde_json::to_value(State {
        system: "gba".to_string(),
        version: VERSION,
        total_cycles: gba.total_cycles,
        frame_end: gba.frame_end,
        scanline: gba.scanline,
        scanline_cycles: gba.scanline_cycles,
        hblank_triggered: gba.hblank_triggered,
        cpu: gba.cpu.get_state(),
        bus: serde_json::to_value(&gba.cpu.memory)?,
        ppu: serde_json::to_value(&gba.ppu)?,
    })
}

/// Everything is decoded and checked before the running machine is touched, so
/// a bad state leaves it unchanged.
pub fn load(gba: &mut GbaSystem, state: &Value) -> Result<(), Error> {
    if state["version"] != VERSION || state["system"] != "gba" {
        return Err(Error::custom(format!(
            "not a GBA save state of version {VERSION}"
        )));
    }
    let state = State::deserialize(state)?;
    let bus = GbaBus::deserialize(state.bus)?;
    let ppu = Ppu::deserialize(state.ppu)?;
    if state.scanline >= TOTAL_SCANLINES
        || state.scanline_cycles > CYCLES_PER_SCANLINE * 1000
        || !ppu.is_valid()
    {
        return Err(Error::custom("the state is damaged"));
    }
    gba.cpu.memory.restore(bus).map_err(Error::custom)?;
    gba.cpu.set_state(&state.cpu);
    gba.ppu = ppu;
    gba.total_cycles = state.total_cycles;
    gba.frame_end = state
        .frame_end
        .min(state.total_cycles.saturating_add(CYCLES_PER_FRAME));
    gba.scanline = state.scanline;
    gba.scanline_cycles = state.scanline_cycles;
    gba.hblank_triggered = state.hblank_triggered;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::cpu_arm7tdmi::MemoryArm7;
    use emu_core::state_check::check_save_state;
    use emu_core::System;

    fn machine(rom: &[u8], frames: usize) -> GbaSystem {
        let mut gba = GbaSystem::new();
        gba.mount("Cartridge", rom).unwrap();
        for frame in 0..frames {
            step(&mut gba, frame);
            gba.step_frame().unwrap();
        }
        gba
    }

    /// Some input, so that programs do something
    fn step(gba: &mut GbaSystem, frame: usize) -> Vec<i16> {
        gba.set_controller(if frame % 60 < 5 {
            0x08
        } else {
            frame as u16 & 0x81
        });
        gba.get_audio_samples(735)
    }

    /// Save after `before` frames and compare `after` more.
    fn check(rom: &[u8], before: usize, after: usize) -> Result<(), String> {
        let mut original = machine(rom, before);
        let mut other = machine(rom, before / 3);
        check_save_state(&mut original, &mut other, after, step)
    }

    /// GBA_TESTROMS="a.gba b.gba" cargo test -p hemu_gba --release states_of_roms -- --ignored --nocapture
    #[test]
    #[ignore]
    fn states_of_roms() {
        let mut failed = 0;
        for path in std::env::var("GBA_TESTROMS")
            .unwrap_or_default()
            .split_whitespace()
        {
            let rom = std::fs::read(path).unwrap();
            for frames in [20, 150] {
                if let Err(e) = check(&rom, frames, 60) {
                    println!("{path} at {frames}: {e}");
                    failed += 1;
                }
            }
        }
        assert_eq!(failed, 0);
    }

    /// A ROM with a save type marker that counts in R0 and writes it to the
    /// background colour, so every line differs.
    fn rom(save_type: &str) -> Vec<u8> {
        let mut rom = Vec::new();
        for word in [
            0xE3A0_1405u32, // MOV R1, #0x05000000
            0xE280_0001,    // loop: ADD R0, R0, #1
            0xE1C1_00B0,    // STRH R0, [R1]
            0xEAFF_FFFC,    // B loop
        ] {
            rom.extend(word.to_le_bytes());
        }
        rom.resize(0x200, 0);
        rom.extend(save_type.bytes());
        rom.resize(0x400, 0);
        rom
    }

    /// Timers that feed both sound FIFOs by DMA, a timer in cascade, all PSG
    /// channels, and an HBlank DMA.
    fn start_everything(gba: &mut GbaSystem) {
        let bus = &mut gba.cpu.memory;
        for i in 0..0x400 {
            bus.write_word(0x0200_0000 + i * 4, i.wrapping_mul(0x9E37_79B1));
        }
        bus.write_halfword(0x0400_0084, 0x0080); // sound on
        bus.write_halfword(0x0400_0080, 0xFF77);
        bus.write_halfword(0x0400_0082, 0x770E);
        for (addr, value) in [
            (0x60, 0x0027), // channel 1 with sweep
            (0x62, 0xF380),
            (0x64, 0x8400),
            (0x68, 0xF2C0), // channel 2
            (0x6C, 0x8600),
            (0x90, 0x1234), // channel 3
            (0x70, 0x0080),
            (0x72, 0x2000),
            (0x74, 0x8500),
            (0x78, 0xF100), // channel 4
            (0x7C, 0x8021),
        ] {
            bus.write_halfword(0x0400_0000 + addr, value);
        }
        for (dma, target, control) in [
            (0xBC, 0x0400_00A0, 0xB600), // DMA1 -> FIFO A
            (0xC8, 0x0400_00A4, 0xB600), // DMA2 -> FIFO B
            (0xD4, 0x0600_0000, 0xA200), // DMA3 at every HBlank
        ] {
            bus.write_word(0x0400_0000 + dma, 0x0200_0000);
            bus.write_word(0x0400_0004 + dma, target);
            bus.write_halfword(0x0400_0008 + dma, 4);
            bus.write_halfword(0x0400_000A + dma, control);
        }
        for (timer, reload, control) in [
            (0x100, 0xFA00, 0x80),
            (0x104, 0xF900, 0x80),
            (0x108, 0, 0x84),
        ] {
            bus.write_halfword(0x0400_0000 + timer, reload);
            bus.write_halfword(0x0400_0002 + timer, control);
        }
    }

    #[test]
    fn continues_exactly() {
        let rom = rom("");
        for frames in [1, 4] {
            let mut original = machine(&rom, 0);
            start_everything(&mut original);
            let mut heard = false;
            for frame in 0..frames {
                original.step_frame().unwrap();
                heard |= step(&mut original, frame).iter().any(|&s| s != 0);
            }
            assert!(heard, "the test makes no sound");
            check_save_state(&mut original, &mut machine(&rom, 2), 8, step).unwrap();
        }
    }

    #[test]
    fn save_chips_are_saved_in_the_middle_of_a_command() {
        let flash = rom("FLASH1M_V102");
        let mut original = machine(&flash, 1);
        for (addr, value) in [(0x5555, 0xAA), (0x2AAA, 0x55), (0x5555, 0xA0)] {
            original.cpu.memory.write_byte(0x0E00_0000 + addr, value);
        }
        let mut other = machine(&flash, 0);
        check_save_state(&mut original, &mut other, 2, step).unwrap();
        other.cpu.memory.write_byte(0x0E00_0123, 0x42);
        assert_eq!(other.cpu.memory.read_byte(0x0E00_0123), 0x42);

        let eeprom = rom("EEPROM_V122");
        let mut original = machine(&eeprom, 1);
        for bit in [1, 1, 0] {
            original.cpu.memory.write_halfword(0x0D00_0000, bit);
        }
        check_save_state(&mut original, &mut machine(&eeprom, 0), 2, step).unwrap();
    }

    #[test]
    fn wrong_states_change_nothing() {
        let mut gba = machine(&rom("SRAM_V113"), 2);
        let before = gba.save_state();
        let mut old = before.clone();
        old["version"] = 1.into();
        let mut broken = before.clone();
        broken["bus"]["vram"] = "z:AwA=".into();
        let other_cartridge = machine(&rom("FLASH1M_V102"), 2).save_state();
        for state in [Value::Null, old, broken, other_cartridge] {
            assert!(gba.load_state(&state).is_err());
            assert_eq!(gba.save_state(), before);
        }
    }
}

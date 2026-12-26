//! Save states: the whole machine except the cartridge ROM.
//!
//! The components derive their own encoding; the cartridge stays in the machine
//! and only takes over its RAM and the state of its chip.

use crate::bus::SnesBus;
use crate::cartridge::CartridgeState;
use crate::{FrameProgress, SnesSystem};
use emu_core::cpu_65c816::Registers65c816;
use serde::de::Error as _;
use serde::{Deserialize, Serialize};
use serde_json::{Error, Value};

/// Version 1 held only the CPU registers, so it cannot be loaded.
const VERSION: u32 = 2;

#[derive(Serialize, Deserialize)]
struct State {
    system: String,
    version: u32,
    cpu: Registers65c816,
    total_cycles: u64,
    #[serde(default)]
    stopped_frame: Option<FrameProgress>,
    bus: Value,
    cartridge: Option<CartridgeState>,
}

pub fn save(snes: &SnesSystem) -> Result<Value, Error> {
    let bus = snes.cpu.bus();
    serde_json::to_value(State {
        system: "snes".to_string(),
        version: VERSION,
        cpu: snes.cpu.cpu.registers(),
        total_cycles: snes.total_cycles,
        stopped_frame: snes.stopped_frame,
        bus: serde_json::to_value(bus)?,
        cartridge: bus.save_cartridge()?,
    })
}

/// Everything is decoded and checked before the running machine is touched, so
/// a bad state leaves it unchanged.
pub fn load(snes: &mut SnesSystem, state: &Value) -> Result<(), Error> {
    if state["version"] != VERSION || state["system"] != "snes" {
        return Err(Error::custom(format!(
            "not a SNES save state of version {VERSION}"
        )));
    }
    let state = State::deserialize(state)?;
    let bus = SnesBus::deserialize(state.bus)?;
    snes.cpu
        .bus_mut()
        .restore(bus, state.cartridge)
        .map_err(Error::custom)?;
    snes.cpu.cpu.set_registers(state.cpu);
    snes.total_cycles = state.total_cycles;
    snes.stopped_frame = state.stopped_frame;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::cpu_65c816::Memory65c816;
    use emu_core::state_check::{check_reset, check_save_state};
    use emu_core::System;

    fn machine(rom: &[u8], frames: usize) -> SnesSystem {
        let mut snes = SnesSystem::new();
        snes.mount("Cartridge", rom).unwrap();
        for frame in 0..frames {
            step(&mut snes, frame);
            snes.step_frame().unwrap();
        }
        snes
    }

    /// Some input, so that programs do something
    fn step(snes: &mut SnesSystem, frame: usize) -> Vec<i16> {
        snes.set_controller(
            0,
            if frame % 60 < 5 {
                0x1000
            } else {
                frame as u16 & 0x8180
            },
        );
        snes.get_audio_samples(735)
    }

    /// Save after `before` frames and compare `after` more.
    fn check(rom: &[u8], before: usize, after: usize) -> Result<(), String> {
        let mut original = machine(rom, before);
        let mut other = machine(rom, before / 3);
        check_save_state(&mut original, &mut other, after, step)
    }

    #[test]
    fn continues_exactly() {
        for rom in [
            &include_bytes!("../../../../test_roms/snes/test_enhanced.sfc")[..],
            &include_bytes!("../../../../test_roms/snes/test_apu_upload.sfc")[..],
            &include_bytes!("../../../../test_roms/snes/cputest-full.sfc")[..],
        ] {
            check(rom, 9, 15).unwrap();
        }
    }

    #[test]
    fn reset_is_like_power_on() {
        for rom in [
            &include_bytes!("../../../../test_roms/snes/test_enhanced.sfc")[..],
            &include_bytes!("../../../../test_roms/snes/test_apu_upload.sfc")[..],
        ] {
            check_reset(|| machine(rom, 0), 9, 15, step).unwrap();
        }
        // The battery keeps its RAM, and without one the RAM is lost
        for (kind, value) in [(0x02, 0x5A), (0x01, 0x00)] {
            let mut snes = machine(&with_chip(kind), 1);
            snes.cpu.bus_mut().write(0x70_0000, 0x5A);
            snes.reset();
            assert_eq!(snes.cpu.bus().read(0x70_0000), value);
        }
    }

    /// SNES_TESTROMS="a.sfc b.sfc" cargo test -p emu_snes --release states_of_roms -- --ignored --nocapture
    #[test]
    #[ignore]
    fn states_of_roms() {
        let mut failed = 0;
        for path in std::env::var("SNES_TESTROMS")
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

    /// The test ROM on a board with a chip: `kind` goes in the ROM header.
    fn with_chip(kind: u8) -> Vec<u8> {
        let mut rom = include_bytes!("../../../../test_roms/snes/test.sfc").to_vec();
        rom[0x7FD6] = kind;
        rom[0x7FD8] = 3; // 8 KB RAM
        rom
    }

    #[test]
    fn chips_and_ram_are_saved() {
        // DSP-1 in the middle of a command, Super FX, and battery RAM
        for (kind, addr) in [(0x03, 0x00_6000), (0x15, 0x70_0000), (0x02, 0x70_0000)] {
            let rom = with_chip(kind);
            let mut original = machine(&rom, 2);
            let untouched = original.save_state();
            original.cpu.bus_mut().write(addr, 0x04);
            assert_ne!(
                original.save_state()["cartridge"],
                untouched["cartridge"],
                "kind {kind:02X}"
            );
            check_save_state(&mut original, &mut machine(&rom, 1), 3, step)
                .unwrap_or_else(|e| panic!("kind {kind:02X}: {e}"));
        }
    }

    /// The SA-1 adds one to the battery RAM when it starts, gives the message
    /// from the SNES CPU back, and then counts in its own RAM.
    fn sa1_rom() -> Vec<u8> {
        let mut rom = vec![0; 0x8000];
        let snes = [
            0xA9, 0x80, 0x8D, 0x26, 0x22, // LDA #$80, STA $2226: open the battery RAM
            0xA9, 0x81, 0x8D, 0x04, 0x22, // LDA #$81, STA $2204: the SA-1 starts at $8100
            0xA9, 0x05, 0x8D, 0x00, 0x22, // LDA #$05, STA $2200: go, with a message
            0xAD, 0x00, 0x30, 0xF0, 0xFB, // Wait for a value in $3000
            0x85, 0x10, 0x80, 0xFE, // STA $10, BRA *
        ];
        let sa1 = [
            0xA9, 0xFF, 0x8D, 0x2A, 0x22, // LDA #$FF, STA $222A: open the internal RAM
            0xEE, 0x00, 0x60, // INC $6000
            0xAD, 0x01, 0x23, 0x8D, 0x00, 0x30, // LDA $2301, STA $3000
            0xEE, 0x01, 0x30, 0x80, 0xFB, // INC $3001 for ever
        ];
        rom[..snes.len()].copy_from_slice(&snes);
        rom[0x100..0x100 + sa1.len()].copy_from_slice(&sa1);
        rom[0x7FD5..0x7FD9].copy_from_slice(&[0x23, 0x35, 5, 3]);
        rom[0x7FFC..0x7FFE].copy_from_slice(&[0x00, 0x80]);
        rom
    }

    #[test]
    fn sa1_programs_run_and_save() {
        let rom = sa1_rom();
        let mut save = vec![0; 0x2000];
        for start in 1..=2 {
            let mut snes = SnesSystem::new();
            snes.mount("Cartridge", &rom).unwrap();
            snes.mount(crate::SAVE_RAM, &save).unwrap();
            snes.step_frame().unwrap();
            assert_eq!(snes.cpu.bus().read(0x7E_0010), 0x05);
            save = snes.modified_media(crate::SAVE_RAM).unwrap().into_owned();
            assert_eq!(save[..2], [start, 0]);
        }
        check(&rom, 3, 3).unwrap();
        // Without a battery, since the count goes on after a reset with one
        let mut rom = rom;
        rom[0x7FD6] = 0x34;
        check_reset(|| machine(&rom, 0), 3, 3, step).unwrap();
    }

    #[test]
    fn wrong_states_change_nothing() {
        let mut snes = machine(&with_chip(0x02), 2);
        let before = snes.save_state();
        let mut old = before.clone();
        old["version"] = 1.into();
        let mut broken = before.clone();
        broken["bus"]["ppu"]["vram"] = "z:AwA=".into();
        let wrong = [
            Value::Null,
            old,
            broken,
            machine(&with_chip(0x03), 2).save_state(),
            SnesSystem::new().save_state(),
        ];
        for state in wrong {
            assert!(snes.load_state(&state).is_err());
            assert_eq!(snes.save_state(), before);
        }
    }
}

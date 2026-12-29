//! Save states: the whole machine except the cartridge ROM.
//!
//! The components derive their own encoding. What is left out (`#[serde(skip)]`)
//! is moved over from the running machine when a state is loaded: the ROM, the
//! CHR ROM banks shown to the PPU, and user settings.

use crate::bus::NesBus;
use crate::mappers::Mapper;
use crate::NesSystem;
use emu_core::cpu_6502::Registers6502;
use emu_core::serde_state::Blob;
use serde::de::Error as _;
use serde::{Deserialize, Serialize};
use serde_json::{Error, Value};

/// Version 1 held only the accumulator, and version 2 the mappers of before the
/// boards shared their parts.
const VERSION: u32 = 3;

#[derive(Serialize, Deserialize)]
struct Header {
    system: String,
    version: u32,
}

#[derive(Serialize, Deserialize)]
struct State {
    #[serde(flatten)]
    header: Header,
    cpu: Registers6502,
    cpu_cycles: u64,
    total_cycles: u64,
    frame_index: u64,
    bus: Value,
    mapper: Value,
    chr_ram: Option<Blob<u8>>,
    /// The second computer of an arcade machine
    #[serde(default, skip_serializing_if = "Option::is_none")]
    second: Option<Value>,
}

pub fn save(nes: &NesSystem) -> Result<Value, Error> {
    let bus = nes
        .cpu
        .bus()
        .ok_or_else(|| Error::custom("no cartridge is loaded"))?;
    serde_json::to_value(State {
        header: Header {
            system: "nes".to_string(),
            version: VERSION,
        },
        cpu: nes.cpu.registers(),
        cpu_cycles: nes.cpu.cycles(),
        total_cycles: nes.total_cycles,
        frame_index: nes.frame_index,
        bus: serde_json::to_value(bus)?,
        mapper: bus.save_mapper()?,
        chr_ram: bus.ppu.chr_is_ram().then(|| Blob(bus.ppu.chr.clone())),
        second: nes.second.as_deref().map(save).transpose()?,
    })
}

/// Everything is decoded and checked before the running machine is touched, so
/// a bad state leaves it unchanged.
pub fn load(nes: &mut NesSystem, state: &Value) -> Result<(), Error> {
    let header = Header::deserialize(state)?;
    if header.system != "nes" {
        return Err(Error::custom("not a NES save state"));
    }
    if header.version != VERSION {
        return Err(Error::custom(format!(
            "unsupported NES save state version {} (expected {VERSION})",
            header.version
        )));
    }
    let state = State::deserialize(state)?;
    let bus = NesBus::deserialize(state.bus)?;
    let mapper = Mapper::deserialize(state.mapper)?;
    if nes.second.is_some() != state.second.is_some() {
        return Err(Error::custom("the state has another number of computers"));
    }
    let before = nes.second.as_deref().map(save).transpose()?;
    if let (Some(second), Some(state)) = (&mut nes.second, &state.second) {
        load(second, state)?;
    }
    let first = nes
        .cpu
        .bus_mut()
        .ok_or_else(|| Error::custom("no cartridge is loaded"))?;
    if let Err(error) = first.restore(bus, mapper, state.chr_ram.map(|chr| chr.0)) {
        if let (Some(second), Some(before)) = (&mut nes.second, &before) {
            load(second, before)?;
        }
        return Err(Error::custom(error));
    }
    nes.cpu.restore(state.cpu, state.cpu_cycles);
    nes.total_cycles = state.total_cycles;
    nes.frame_index = state.frame_index;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::{Cartridge, Mirroring};
    use emu_core::apu::TimingMode;
    use emu_core::state_check::check_save_state;
    use emu_core::System;

    fn machine(rom: &[u8], frames: usize) -> NesSystem {
        let mut nes = NesSystem::default();
        nes.load_rom(rom).unwrap();
        for frame in 0..frames {
            step(&mut nes, frame);
            nes.step_frame().unwrap();
        }
        nes
    }

    /// Some input, so that games get past their title
    fn step(nes: &mut NesSystem, frame: usize) -> Vec<i16> {
        nes.set_controller(
            0,
            if frame % 60 < 5 {
                0x08
            } else {
                frame as u8 & 0x81
            },
        );
        nes.get_audio_samples(735)
    }

    /// Save after `before` frames and compare `after` more.
    fn check(rom: &[u8], before: usize, after: usize) -> Result<(), String> {
        let mut original = machine(rom, before);
        let mut other = machine(rom, before / 3);
        check_save_state(&mut original, &mut other, after, step)
    }

    #[test]
    fn continues_exactly() {
        let rom = include_bytes!("../../../../test_roms/nes/test.nes");
        check(rom, 30, 30).unwrap();
    }

    /// NES_TESTROMS="a.nes b.nes" cargo test -p emu_nes --release states_of_roms -- --ignored --nocapture
    #[test]
    #[ignore]
    fn states_of_roms() {
        let mut failed = 0;
        for path in std::env::var("NES_TESTROMS")
            .unwrap_or_default()
            .split_whitespace()
        {
            let rom = std::fs::read(path).unwrap();
            if NesSystem::default().load_rom(&rom).is_err() {
                println!("{path}: not loaded");
                continue;
            }
            for frames in [7, 100, 400] {
                if let Err(e) = check(&rom, frames, 120) {
                    println!("{path} at {frames}: {e}");
                    failed += 1;
                }
            }
        }
        assert_eq!(failed, 0);
    }

    /// An iNES image whose program keeps writing to all of the mapper's
    /// registers, with recognisable banks.
    fn mapper_rom(mapper: u8, prg_banks: u8, chr_banks: u8) -> Vec<u8> {
        // Enable rendering, then: X counts up, and is written over $8000-$FFFF
        // and $5100-$51FF; $6000 and PPU memory get it too.
        let program: &[u8] = &[
            0xA9, 0x98, 0x8D, 0x00, 0x20, // LDA #$98, STA $2000
            0xA9, 0x1E, 0x8D, 0x01, 0x20, // LDA #$1E, STA $2001
            0xE8, 0x8A, // loop: INX, TXA
            0x8D, 0x00, 0x60, // STA $6000
            0x8D, 0x07, 0x20, // STA $2007
            0x9D, 0x00, 0x51, // STA $5100,X
            0x9D, 0x00, 0x80, 0x9D, 0x01, 0xA0, // STA $8000,X, STA $A001,X
            0x9D, 0x00, 0xC0, 0x9D, 0x01, 0xE0, // STA $C000,X, STA $E001,X
            0x4C, 0x0A, 0xFF, // JMP loop
        ];
        let mut rom = b"NES\x1A".to_vec();
        rom.extend([prg_banks, chr_banks, mapper << 4, mapper & 0xF0]);
        rom.resize(16, 0);
        for bank in 0..prg_banks as usize * 2 {
            let mut data = vec![bank as u8; 0x2000];
            data[0x1F00..0x1F00 + program.len()].copy_from_slice(program);
            data[0x1FF0] = 0x40; // RTI
            data[0x1FFA..].copy_from_slice(&[0xF0, 0xFF, 0x00, 0xFF, 0xF0, 0xFF]);
            rom.extend(data);
        }
        rom.extend((0..chr_banks as usize * 0x2000).map(|i| (i / 0x400 * 37 + i) as u8));
        rom
    }

    #[test]
    fn every_mapper_continues_exactly() {
        // In four threads, as it takes long
        std::thread::scope(|scope| {
            for start in 0..4 {
                scope.spawn(move || {
                    let is_known = |mapper: &u8| crate::mappers::name(*mapper as u16) != "Unknown";
                    for mapper in (start..=255).step_by(4).filter(is_known) {
                        for chr_banks in [0, 4] {
                            let rom = mapper_rom(mapper, 8, chr_banks);
                            check(&rom, 6, 6).unwrap_or_else(|e| {
                                panic!("mapper {mapper}, CHR {chr_banks}: {e}")
                            });
                        }
                    }
                });
            }
        });
    }

    /// States hold no ROM, and only fit the kind of cartridge they are from.
    #[test]
    fn wrong_states_change_nothing() {
        let mut nes = machine(&mapper_rom(1, 8, 4), 5);
        let before = nes.save_state();
        let mut old = before.clone();
        old["version"] = 1.into();
        let mut broken = before.clone();
        broken["bus"]["ram"] = "z:".into();
        let wrong = [
            serde_json::json!({"system": "gb", "version": 1}),
            Value::Null,
            old,
            broken,
            machine(&mapper_rom(4, 8, 4), 5).save_state(),
            machine(&mapper_rom(1, 8, 0), 5).save_state(),
        ];
        for state in wrong {
            assert!(nes.load_state(&state).is_err());
            assert_eq!(nes.save_state(), before);
        }
        nes.step_frame().unwrap();
        assert!(NesSystem::default().load_state(&before).is_err());
    }

    /// A state from before the region of the game was known goes on at the
    /// speed of the cartridge.
    #[test]
    fn state_of_another_region_takes_that_of_the_cartridge() {
        let rom = mapper_rom(1, 8, 4);
        let mut pal = NesSystem::default();
        pal.mount_european_cartridge(&rom).unwrap();
        for _ in 0..5 {
            pal.step_frame().unwrap();
        }
        let pal_state = pal.save_state();
        let mut ntsc = machine(&rom, 5);
        let ntsc_state = ntsc.save_state();
        for (nes, state, cycles) in [
            (&mut pal, ntsc_state, 312 * 341 * 5 / 16),
            (&mut ntsc, pal_state, 262 * 341 / 3),
        ] {
            nes.load_state(&state).unwrap();
            for _ in 0..3 {
                let before = nes.get_total_cycles();
                nes.step_frame().unwrap();
                let frame = nes.get_total_cycles() - before;
                assert!(frame.abs_diff(cycles) < 20, "{frame} cycles, not {cycles}");
            }
        }
    }

    /// Loading must leave the machine wired up: MMC3 counts scanlines through
    /// a connection between the PPU and the mapper.
    #[test]
    fn mapper_stays_connected() {
        let cart = Cartridge::new_test(
            vec![0; 0x8000],
            vec![0; 0x2000],
            4,
            Mirroring::Vertical,
            TimingMode::Ntsc,
        );
        let mut nes = NesSystem::default();
        nes.setup_cartridge(cart).unwrap();
        let state = nes.save_state();
        nes.load_state(&state).unwrap();
        assert_eq!(nes.get_debug_info().mapper_number, 4);
        assert_eq!(nes.get_debug_info().prg_banks, 2);
    }
}

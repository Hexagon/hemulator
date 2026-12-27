use super::*;
use crate::vic::{FRAME_WIDTH, PALETTE};
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::state_check::check_save_state;

const TEST_CRT: &[u8] = include_bytes!("../../../../test_roms/c64/test.crt");
/// The test ROM's result byte when everything works
const ALL_CHECKS: u8 = 0x1F;

fn with_test_cartridge(model: Model) -> C64System {
    let mut system = C64System::with_model(model);
    system.mount("Cartridge", TEST_CRT).unwrap();
    for _ in 0..10 {
        system.step_frame().unwrap();
    }
    system
}

fn ram(system: &C64System) -> Vec<u8> {
    system.cpu.memory.hardware().ram.clone()
}

/// Column of the first yellow pixel in the line below the text
fn sprite_column(system: &mut C64System) -> usize {
    let frame = system.step_frame().unwrap();
    let line = &frame.pixels[60 * FRAME_WIDTH..][..FRAME_WIDTH];
    line.iter().position(|&p| p == PALETTE[7]).unwrap()
}

#[test]
fn smoke_graphics() {
    for model in Model::ALL {
        let mut system = with_test_cartridge(model);
        assert_eq!(ram(&system)[2], ALL_CHECKS, "{}", model.name());
        let frame = system.step_frame().unwrap();
        assert_eq!(frame.pixels[0], PALETTE[6], "border");
        assert!(frame.pixels.contains(&PALETTE[1]), "text");
        // The bars start in raster line 100, each with a new color
        let (first, _) = system.cpu.memory.hardware().parts().vic.visible_lines();
        for bar in 0..16 {
            let y = 100 + bar * 8 + 4 - first as usize;
            assert_eq!(
                frame.pixels[y * FRAME_WIDTH + 100],
                PALETTE[bar],
                "bar {bar}, {}",
                model.name()
            );
        }
    }
}

#[test]
fn smoke_controls() {
    let mut system = with_test_cartridge(Model::default());
    let start = sprite_column(&mut system);
    system.set_controller(0, 1 << 3); // the first controller is in port 2
    for _ in 0..10 {
        system.step_frame().unwrap();
    }
    system.set_controller(0, 0);
    let moved = sprite_column(&mut system);
    assert!((8..=12).contains(&(moved - start)), "{start} to {moved}");

    let border = |system: &mut C64System| {
        system.step_frame().unwrap();
        system.step_frame().unwrap().pixels[0]
    };
    assert_eq!(border(&mut system), PALETTE[6]);
    system.key_event(0x04, true); // A
    assert_eq!(border(&mut system), PALETTE[1]);
    system.key_event(0x04, false);
    assert_eq!(border(&mut system), PALETTE[6]);
}

#[test]
fn smoke_sound() {
    let mut system = with_test_cartridge(Model::default());
    system.get_audio_samples(100_000);
    for _ in 0..25 {
        system.step_frame().unwrap();
    }
    let samples = system.get_audio_samples(100_000);
    let rising = samples.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
    // $1D45 * clock / 2^24 = 440 Hz
    let frequency = rising * 44_100 / samples.len();
    assert!((435..=445).contains(&frequency), "{frequency} Hz");
}

#[test]
fn save_state_continues_exactly() {
    let mut system = with_test_cartridge(Model::default());
    let state = system.save_state();
    let mut other = C64System::new();
    other.mount("Cartridge", TEST_CRT).unwrap();
    other.load_state(&state).unwrap();
    system.set_controller(0, 1);
    other.set_controller(0, 1);
    for _ in 0..5 {
        let (a, b) = (system.step_frame().unwrap(), other.step_frame().unwrap());
        assert!(a.pixels == b.pixels);
    }
    assert_eq!(system.describe_cpu(), other.describe_cpu());
    assert!(ram(&system) == ram(&other));
    assert!(other.load_state(&serde_json::json!({})).is_err());
}

/// Make the memory look as if BASIC has printed READY., run a frame and
/// return what was typed.
fn typed_when_ready(system: &mut C64System) -> Vec<u8> {
    let memory = &mut system.hardware_mut().ram;
    memory[0x0400..0x0406].copy_from_slice(&[18, 5, 1, 4, 25, 46]);
    // Row 1, column 0, cursor on and no keys waiting
    for (addr, value) in [(0xD6, 1), (0xD3, 0), (0xCC, 0), (0xC6, 0)] {
        memory[addr] = value;
    }
    system.run_frame();
    let ram = ram(system);
    ram[0x0277..][..ram[0xC6] as usize].to_vec()
}

/// A machine whose KERNAL does nothing: JMP $E000
fn with_idle_kernal() -> C64System {
    let mut kernal = vec![0; 0x2000];
    kernal[..3].copy_from_slice(&[0x4C, 0x00, 0xE0]);
    kernal[0x1FFC..0x1FFE].copy_from_slice(&[0x00, 0xE0]);
    let mut system = C64System::new();
    system.mount("KERNAL", &kernal).unwrap();
    system
}

#[test]
fn save_state_keeps_the_automatic_start() {
    let mut tape = b"C64-TAPE-RAW\x01\0\0\0".to_vec();
    tape.extend(100u32.to_le_bytes());
    tape.extend([0x30; 100]);
    let mut system = with_idle_kernal();
    system.mount("Tape", &tape).unwrap();
    assert_eq!(typed_when_ready(&mut system), b"LOAD\r");
    let mut state = system.save_state();

    // Its own automatic start is replaced by that of the state.
    let mut other = with_idle_kernal();
    other.mount("Tape", &tape).unwrap();
    other.load_state(&state).unwrap();
    assert_eq!(typed_when_ready(&mut other), b"RUN\r");
    assert_eq!(typed_when_ready(&mut other), b"");

    // Older states do not have it.
    state.as_object_mut().unwrap().remove("autostart");
    other.load_state(&state).unwrap();
    assert_eq!(typed_when_ready(&mut other), b"");

    // A program that has not been put into memory yet
    let program = [0x01, 0x08, 0x0B, 0x08, 0x0A, 0x00];
    system.run_program(&program).unwrap();
    other.load_state(&system.save_state()).unwrap();
    assert_eq!(typed_when_ready(&mut other), b"RUN\r");
    assert_eq!(ram(&other)[0x0801..0x0805], program[2..]);
}

#[test]
fn frame_has_the_cycles_of_the_model() {
    for (model, cycles) in [(Model::ALL[0], 312 * 63), (Model::ALL[1], 263 * 65)] {
        let mut system = with_test_cartridge(model);
        let start = system.get_total_cycles();
        for _ in 0..10 {
            system.step_frame().unwrap();
        }
        let used = system.get_total_cycles() - start;
        assert!(used.abs_diff(cycles * 10) < 10, "{used}");
    }
}

#[test]
fn wrong_files_are_rejected() {
    let mut system = C64System::new();
    assert!(system.mount("KERNAL", &[0; 100]).is_err());
    assert!(system.mount("Disk", &[0; 100]).is_err());
    assert!(system.mount("Cartridge", b"C64 CARTRIDGE   ").is_err());
    assert!(system.mount("Program", &[1]).is_err());
    assert!(system.mount("?", &[]).is_err());
    assert!(!system.is_mounted("Disk"));
}

#[test]
fn p00_files_are_programs() {
    let mut file = b"C64File\0".to_vec();
    file.resize(26, 0);
    // Long enough to be taken for a T64
    let program = [&[0x01, 0x08][..], &[0x55; 100]].concat();
    file.extend(&program);
    assert_eq!(extract_program(&file).unwrap(), program);
    assert!(extract_program(&file[..26]).is_err());
}

/// Programs with their own loader often leave the motor on.
#[test]
fn disk_is_saved_while_the_motor_runs() {
    #[rustfmt::skip]
    let code = [
        0xA9, 0x04, 0x8D, 0x02, 0x1C, // motor line is an output
        0x8D, 0x00, 0x1C,             // motor on
        0xA9, 0xFF, 0x8D, 0x03, 0x1C, // data to the head
        0xA9, 0xCE, 0x8D, 0x0C, 0x1C, // write
        0x4C, 0x12, 0xC0,             // JMP here
    ];
    let mut rom = vec![0xEA; 0x4000];
    rom[..code.len()].copy_from_slice(&code);
    rom[0x3FFC..0x3FFE].copy_from_slice(&[0x00, 0xC0]);
    let mut system = C64System::new();
    system.mount("Drive", &rom).unwrap();
    let disk = Disk::formatted("TEST", *b"01").to_bytes();
    system.mount("Disk", &disk).unwrap();
    assert!(system.modified_media("Disk").is_none());
    for _ in 0..50 {
        system.step_frame().unwrap();
    }
    assert!(system.drive().unwrap().is_motor_on());
    let saved = system.modified_media("Disk").map(|file| file.len());
    assert_eq!(saved, Some(disk.len()));
    system.mark_media_saved("Disk");
    assert!(system.modified_media("Disk").is_none());
}

#[test]
fn games_save_on_the_cartridge() {
    let new = || {
        let mut file = b"C64 CARTRIDGE   \0\0\0\x40\x01\x00\x00\x3C\x00\x01".to_vec();
        file.resize(0x40, 0);
        file.extend(b"CHIP\0\0\x20\x10\0\x02\0\0\x80\0\x20\0");
        file.resize(0x40 + 0x2010, 0);
        let mut system = C64System::new();
        system.mount("Cartridge", &file).unwrap();
        system
    };
    let write = |system: &mut C64System, val: u8| {
        let cartridge = system.hardware_mut().cartridge.as_mut().unwrap();
        // Allow writes, then write a word to address 5
        for (bits, count) in [
            (0b10011 << 8, 13),
            ((0b101 << 10 | 5) << 16 | val as u32, 29),
        ] {
            for n in (0..count).rev() {
                let data = 0x40 | ((bits >> n & 1) as u8 * 0x10);
                cartridge.io_write(0xDE00, data, 0);
                cartridge.io_write(0xDE00, data | 0x20, 0);
            }
            cartridge.io_write(0xDE00, 0, 0);
        }
    };
    emu_core::state_check::check_save_file(new, write).unwrap();
    assert!(C64System::new().save_ram_mount().is_none());
}

#[test]
fn stops_at_breakpoints() {
    // Without ROMs, an Ultimax cartridge with INX, INC $02, JMP $E000 at $E000
    let mut rom = vec![0; 0x2000];
    rom[..6].copy_from_slice(&[0xE8, 0xE6, 0x02, 0x4C, 0x00, 0xE0]);
    rom[0x1FFC..0x1FFE].copy_from_slice(&[0x00, 0xE0]);
    let mut file = b"C64 CARTRIDGE   \0\0\0\x40\x01\x00\x00\x00\x01\x00".to_vec();
    file.resize(0x40, 0);
    file.extend(b"CHIP\0\0\x20\x10\0\0\0\0\xE0\0\x20\0");
    file.extend(rom);
    let new = || {
        let mut system = C64System::new();
        system.mount("Cartridge", &file).unwrap();
        system
    };
    let stop = C64System::breakpoint_manager_mut;
    check_breakpoint(new, stop, 0xE001, 5).unwrap();
    check_data_breakpoint(new, stop, Breakpoint::new_read(2), 5).unwrap();
    check_data_breakpoint(new, stop, Breakpoint::new_write(2), 5).unwrap();
}

#[test]
fn sound_goes_on_after_loading_a_state() {
    let listen = |system: &mut C64System, _| system.get_audio_samples(882);
    let mut system = with_test_cartridge(Model::default());
    // Some samples are left for the next frame
    system.get_audio_samples(8000);
    let mut other = with_test_cartridge(Model::default());
    check_save_state(&mut system, &mut other, 10, listen).unwrap();

    // A state from before they were saved
    let mut state = system.save_state();
    let sid = state["hardware"]["sid"].as_object_mut().unwrap();
    assert!(sid.remove("history").is_some() && sid.remove("samples").is_some());
    other.load_state(&state).unwrap();
}

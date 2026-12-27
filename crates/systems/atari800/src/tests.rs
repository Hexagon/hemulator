//! Tests of the whole computer with the test program in `test_roms/atari800`

use crate::{Atari800System, Model};
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::debug::Debugger;
use emu_core::sound_check::assert_tone;
use emu_core::state_check::check_save_state;
use emu_core::System;

const PROGRAM: &[u8] = include_bytes!("../../../../test_roms/atari800/test.xex");
const DISK: &[u8] = include_bytes!("../../../../test_roms/atari800/test.atr");
const TAPE: &[u8] = include_bytes!("../../../../test_roms/atari800/test.cas");

/// Results of the test program: 0 not possible, 1 OK, 2 failed
const RESULTS: u32 = 0x0600;

fn run(system: &mut Atari800System, frames: u32) -> Vec<u32> {
    let mut pixels = Vec::new();
    for _ in 0..frames {
        pixels = system.step_frame().unwrap().pixels;
        system.get_audio_samples(735);
    }
    pixels
}

fn system(model: &str) -> Atari800System {
    let mut system = Atari800System::new();
    system.set_machine_option("model", model).unwrap();
    system
}

fn results(system: &Atari800System) -> Vec<u8> {
    system.read_memory(RESULTS, 9).unwrap()
}

/// Text screen of the OS
fn screen(system: &Atari800System) -> String {
    let at = system.read_memory(0x58, 2).unwrap();
    let at = u16::from_le_bytes([at[0], at[1]]) as u32;
    let codes = system.read_memory(at, 960).unwrap();
    codes
        .into_iter()
        .map(|code| match code & 0x7F {
            code @ ..=0x3F => (code + 0x20) as char,
            code => code as char,
        })
        .collect()
}

fn type_keys(system: &mut Atari800System, keys: &[u32]) {
    for &key in keys {
        system.key_event(key, true);
        run(system, 4);
        system.key_event(key, false);
        run(system, 4);
    }
}

#[test]
fn smoke_graphics() {
    let mut system = system("Atari800");
    system.mount("Program", PROGRAM).unwrap();
    let pixels = run(&mut system, 160);
    assert_eq!(results(&system), [1, 1, 1, 1, 1, 0, 0, 0, 0]);
    // There is text
    let line = &pixels[27 * 336 + 8..][..320];
    let back = line[0];
    assert!(line.iter().any(|&p| p != back));
    // 16 shades of one color in the ninth graphics mode
    let mut shades = pixels[120 * 336 + 8..][..320].to_vec();
    shades.sort_unstable();
    shades.dedup();
    assert!(shades.len() >= 16);
}

/// Avery Lee's accuracy tests for the CPU, ANTIC, GTIA, POKEY, PIA and MMU
#[test]
fn acid800_passes() {
    let mut system = system("Atari800Xl");
    let disk = include_bytes!("../../../../test_roms/atari800/acid800.atr");
    system.mount("Disk1", disk).unwrap();
    let mut text = String::new();
    for _ in 0..150 {
        run(&mut system, 60);
        text = screen(&system);
        assert!(!text.contains("FAIL"), "{text}");
        if text.contains("All tests complete.") {
            break;
        }
    }
    // The 65C816 is not there
    let result = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        result.contains("Passed: 57 Failed: 0 Skipped: 1"),
        "{result}"
    );
}

#[test]
fn memory_of_the_xl() {
    let mut system = system("Atari800Xl");
    system.mount("Program", PROGRAM).unwrap();
    run(&mut system, 160);
    assert_eq!(results(&system), [1, 1, 1, 1, 1, 1, 0, 0, 0]);
}

#[test]
fn disk() {
    let mut system = system("Atari130Xe");
    system.mount("Disk1", DISK).unwrap();
    run(&mut system, 180);
    assert_eq!(results(&system), [1; 9]);
    // The program has written a sector
    let image = system.modified_media("Disk1").unwrap().into_owned();
    assert_eq!(image, DISK);
    system.mark_media_saved("Disk1");
    assert!(system.modified_media("Disk1").is_none());
}

#[test]
fn disk_on_the_serial_bus_and_save_state() {
    let mut a = system("Xe320");
    a.set_machine_option("region", "Pal").unwrap();
    a.set_machine_option("fastdisk", "Off").unwrap();
    a.mount("Disk1", DISK).unwrap();
    // Something is on the line in the middle of loading
    run(&mut a, 170);
    assert_eq!(results(&a), [0; 9]);
    let state = a.save_state();
    let mut b = Atari800System::new();
    b.set_machine_option("fastdisk", "Off").unwrap();
    b.mount("Disk1", DISK).unwrap();
    b.load_state(&state).unwrap();
    assert_eq!(b.model(), Model::Xe320);
    assert!(run(&mut a, 550) == run(&mut b, 550));
    assert_eq!(results(&a), [1; 9]);
    assert!(a.save_state() == b.save_state());
    assert!(b.load_state(&serde_json::json!({})).is_err());
}

#[test]
fn tape_starts_by_itself() {
    let mut system = system("Atari800Xl");
    system.mount("Cassette", TAPE).unwrap();
    // The OS waits ten seconds, and has read some records after another ten
    run(&mut system, 1500);
    let code = &PROGRAM[6..];
    assert_eq!(system.read_memory(0x3000, 256).unwrap(), code[..256]);
}

#[test]
fn save_state_keeps_the_automatic_start() {
    let new = || {
        let mut system = system("Atari800Xl");
        system.mount("Cassette", TAPE).unwrap();
        system
    };
    // Before the OS looks at the keys, and when it waits for one
    for frames in [2, 60] {
        let mut a = new();
        run(&mut a, frames);
        let mut state = a.save_state();
        let mut b = new();
        b.load_state(&state).unwrap();
        run(&mut b, 1500 - frames);
        let code = &PROGRAM[6..];
        assert_eq!(b.read_memory(0x3000, 256).unwrap(), code[..256], "{frames}");

        // Older states do not have it.
        state.as_object_mut().unwrap().remove("autostart");
        b.load_state(&state).unwrap();
        run(&mut b, 1500 - frames);
        assert_ne!(b.read_memory(0x3000, 256).unwrap(), code[..256], "{frames}");
    }
}

#[test]
fn basic() {
    for model in ["Atari800", "Atari800Xl"] {
        let mut system = system(model);
        run(&mut system, 200);
        assert!(screen(&system).contains("Ready"), "{model}");
        // PRINT 7*6
        type_keys(&mut system, &[19, 21, 12, 17, 23, 44, 36, 49, 35, 40]);
        assert!(screen(&system).contains("  42 "), "{}", screen(&system));
        // The Reset key does not clear the memory
        system.key_event(crate::keyboard::RESET, true);
        run(&mut system, 120);
        assert!(screen(&system).contains("Ready"));
        system.set_machine_option("basic", "Off").unwrap();
        run(&mut system, 200);
        assert!(!screen(&system).contains("Ready"));
    }
}

/// An 8 KB cartridge that sets the background color and stops
fn cartridge() -> Vec<u8> {
    let mut rom = vec![0; 0x2000];
    // LDA #$0E; STA COLBK; STA $D01A; JMP *
    let code = [
        0xA9, 0x0E, 0x8D, 0xC8, 0x02, 0x8D, 0x1A, 0xD0, 0x4C, 0x08, 0xA0,
    ];
    rom[..code.len()].copy_from_slice(&code);
    // Start, no old cartridge, options, initialization (an RTS)
    rom[0x100] = 0x60;
    rom[0x1FFA..].copy_from_slice(&[0x00, 0xA0, 0x00, 0x04, 0x00, 0xA1]);
    rom
}

#[test]
fn cartridge_starts() {
    for model in ["Atari800", "Atari800Xl"] {
        let mut system = system(model);
        system.mount("Cartridge", &cartridge()).unwrap();
        run(&mut system, 120);
        assert_eq!(system.get_cpu_state().pc, 0xA008, "{model}");
        // It stays when the model changes, and BASIC comes back without it
        system.set_machine_option("model", "Atari800").unwrap();
        run(&mut system, 120);
        assert_eq!(system.get_cpu_state().pc, 0xA008);
        system.unmount("Cartridge").unwrap();
        assert!(!system.is_mounted("Cartridge"));
        run(&mut system, 120);
        assert!(screen(&system).contains("Ready"));
    }
}

#[test]
fn smoke_controls() {
    let mut system = system("Atari800Xl");
    system.mount("Program", PROGRAM).unwrap();
    run(&mut system, 160);
    let before = run(&mut system, 1);
    assert!(before == run(&mut system, 1));
    system.set_controller(0, 1 << 7);
    assert!(before != run(&mut system, 10));
}

#[test]
fn smoke_sound() {
    let mut system = system("Atari800Xl");
    system.mount("Program", PROGRAM).unwrap();
    run(&mut system, 160);
    let mut samples = Vec::new();
    for _ in 0..20 {
        system.step_frame().unwrap();
        samples.extend(system.get_audio_samples(735));
    }
    // 1789773 / 28 / 2 / ($48 + 1)
    assert_tone(&samples, 1, 44_100, 437.8);
}

#[test]
fn paddles_turn_with_the_mouse_and_the_pad() {
    let mut system = system("Atari800Xl");
    run(&mut system, 200);
    let count = |system: &Atari800System| system.read_memory(0x270, 1).unwrap()[0];
    assert!(count(&system) >= 227);
    system.set_machine_option("controllers", "Paddles").unwrap();
    assert!(system.uses_mouse());
    system.turn_paddle(0, 14);
    run(&mut system, 4);
    assert_eq!(count(&system), 100);
    system.set_controller(0, 1 << 6);
    run(&mut system, 5);
    assert!(count(&system) > 105);
}

#[test]
fn artifact_colors_are_only_in_fine_patterns() {
    let mut system = system("Atari800Xl");
    let plain = run(&mut system, 200);
    system
        .set_machine_option("artifacts", "BlueOrange")
        .unwrap();
    let colored = run(&mut system, 1);
    let changed = plain.iter().zip(&colored).filter(|(a, b)| a != b).count();
    assert!((20..5000).contains(&changed), "{changed}");
}

#[test]
fn files_are_checked() {
    let mut system = Atari800System::new();
    assert!(system.mount("Program", &[0; 100]).is_err());
    assert!(system.mount("Disk1", &[0; 100]).is_err());
    assert!(system.mount("Cassette", &[0; 100]).is_err());
    assert!(system.mount("BIOS", &[0; 100]).is_err());
    assert!(system.mount("BASIC", &[0; 100]).is_err());
    assert!(system.mount("Cartridge", &[0; 100]).is_err());
    assert!(system.mount("Other", &[]).is_err());
    system
        .mount("Disk4", &Atari800System::blank_disk())
        .unwrap();
    assert!(system.is_mounted("Disk4"));
    assert!(system.machine_options().len() >= 6);
}

#[test]
fn trace() {
    let mut system = Atari800System::new();
    system.instruction_tracer.set_enabled(true);
    run(&mut system, 1);
    assert!(!system.instruction_tracer.get_history().is_empty());
    assert_eq!(system.get_memory_regions().len(), 7);
}

#[test]
fn stops_at_breakpoints() {
    let new = || {
        let mut system = system("Atari800Xl");
        system.mount("Program", PROGRAM).unwrap();
        system
    };
    let stop = Atari800System::breakpoint_manager_mut;
    // cmp RTCLOK+2 in the main loop
    check_breakpoint(new, stop, 0x3058, 50).unwrap();
    // RTCLOK+2, which the interrupt of the OS counts up
    check_data_breakpoint(new, stop, Breakpoint::new_read(0x14), 50).unwrap();
    check_data_breakpoint(new, stop, Breakpoint::new_write(0x14), 50).unwrap();

    // The program loader jumps to the first instruction
    let mut system = new();
    system.add_breakpoint(0x3006);
    for _ in 0..160 {
        system.step_frame().unwrap();
        if system.check_breakpoint().is_some() {
            break;
        }
    }
    assert_eq!(system.get_cpu_state().pc, 0x3006);
}

#[test]
fn sound_goes_on_after_loading_a_state() {
    let listen = |system: &mut Atari800System, _| system.get_audio_samples(735);
    let mut a = system("Atari800Xl");
    a.mount("Program", PROGRAM).unwrap();
    run(&mut a, 160);
    // Some samples are left for the next frame
    a.get_audio_samples(11_000);
    let mut b = system("Atari800Xl");
    b.mount("Program", PROGRAM).unwrap();
    check_save_state(&mut a, &mut b, 10, listen).unwrap();

    // A state from before they were saved
    let mut state = a.save_state();
    let pokey = state["hardware"]["pokey"].as_object_mut().unwrap();
    assert!(pokey.remove("samples").is_some() && pokey.remove("last_sample").is_some());
    b.load_state(&state).unwrap();
}

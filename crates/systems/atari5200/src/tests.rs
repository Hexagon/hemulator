use super::*;
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::debug::Debugger;
use emu_core::state_check::check_save_state;

/// 16 KB cartridge with `code` at $8000. The last bytes are what the BIOS
/// looks at: $BFFD = $FF skips the title screen and $BFFE is the start.
fn cartridge(code: &[u8]) -> Vec<u8> {
    let mut rom = vec![0xEA; 0x4000];
    rom[..code.len()].copy_from_slice(code);
    rom[0x3FFC..].copy_from_slice(&[0x00, 0xFF, 0x00, 0x80]);
    rom
}

fn boot(code: &[u8]) -> Atari5200System {
    let mut sys = Atari5200System::new();
    sys.mount("Cartridge", &cartridge(code)).unwrap();
    sys
}

const LOOP: [u8; 3] = [0x4C, 0x00, 0x80];

#[test]
fn built_in_bios_starts_the_cartridge() {
    // LDA #$96: STA COLBK: JMP *
    let mut sys = boot(&[0xA9, 0x96, 0x8D, 0x1A, 0xC0, 0x4C, 0x05, 0x80]);
    let mut frame = sys.step_frame().unwrap();
    for _ in 0..20 {
        frame = sys.step_frame().unwrap();
    }
    assert_eq!((frame.width, frame.height), (336, 240));
    assert_eq!(frame.pixels.len(), DISPLAY_WIDTH * DISPLAY_HEIGHT);
    assert_eq!(sys.debug_info().colors[8], 0x96);
}

#[test]
fn frame_takes_262_lines() {
    let mut sys = boot(&LOOP);
    sys.step_frame().unwrap();
    let start = sys.get_total_cycles();
    for _ in 0..10 {
        sys.step_frame().unwrap();
    }
    let cycles = sys.get_total_cycles() - start;
    assert!(cycles.abs_diff(10 * 262 * 114) < 8, "{cycles}");
    assert_eq!(sys.get_audio_samples(735).len(), 735);
}

#[test]
fn save_state_continues_identically() {
    let mut sys = boot(&LOOP);
    for _ in 0..5 {
        sys.step_frame().unwrap();
    }
    let state = sys.save_state();
    let run = |sys: &mut Atari5200System| {
        for _ in 0..3 {
            sys.step_frame().unwrap();
        }
        (sys.step_frame().unwrap().pixels, sys.save_state())
    };
    let expected = run(&mut sys);

    let text = serde_json::to_string(&state).unwrap();
    let mut other = boot(&LOOP);
    other
        .load_state(&serde_json::from_str(&text).unwrap())
        .unwrap();
    let actual = run(&mut other);
    assert_eq!(actual.0, expected.0);
    assert_eq!(actual.1["cpu"], expected.1["cpu"]);
    assert_eq!(
        actual.1["hardware"]["antic"],
        expected.1["hardware"]["antic"]
    );
    assert!(sys.load_state(&serde_json::json!({"version": 1})).is_err());
}

#[test]
fn mount_and_unmount() {
    let mut sys = Atari5200System::new();
    let ids: Vec<_> = sys.mount_points().into_iter().map(|m| m.id).collect();
    assert_eq!(ids, ["BIOS", "Cartridge"]);
    assert!(sys.mount("Cartridge", &[0; 100]).is_err());
    assert!(sys.mount("BIOS", &[0; 100]).is_err());
    assert!(sys.mount("Other", &[]).is_err());
    assert!(!sys.is_mounted("Cartridge"));
    sys.mount("Cartridge", &cartridge(&LOOP)).unwrap();
    sys.mount("BIOS", &[0xEA; 0x800]).unwrap();
    assert!(sys.is_mounted("Cartridge") && sys.is_mounted("BIOS"));
    sys.unmount("Cartridge").unwrap();
    sys.unmount("BIOS").unwrap();
    assert!(!sys.is_mounted("Cartridge") && !sys.is_mounted("BIOS"));
}

#[test]
fn debugger_does_not_disturb_the_machine() {
    let mut sys = boot(&LOOP);
    sys.step_frame().unwrap();
    let cycles = sys.get_total_cycles();
    assert_eq!(sys.read_memory(0x8000, 3).unwrap(), LOOP);
    assert_eq!(sys.read_memory(0xFFFE, 8).unwrap().len(), 2);
    assert!(sys.read_memory(0x10000, 1).is_none());
    assert_eq!(sys.get_memory_regions().len(), 6);
    let text = sys.disassemble_instruction(0x8000).unwrap();
    assert!(text.mnemonic.contains("JMP"), "{}", text.mnemonic);
    assert_eq!(sys.get_total_cycles(), cycles);
}

/// Text on the screen of Acid5200 (display memory at $0300-$07FF)
fn acid5200_screen(sys: &Atari5200System) -> String {
    let screen = sys.read_memory(0x0300, 0x500).unwrap();
    let text: String = screen
        .iter()
        .map(|c| match c & 0x7F {
            c @ 0x00..=0x3F => (c + 0x20) as char,
            c @ 0x40..=0x5F => (c - 0x40) as char,
            c => c as char,
        })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Avery Lee's accuracy tests for the CPU, ANTIC, GTIA and POKEY
#[test]
fn acid5200_passes() {
    let rom = include_bytes!("../../../../test_roms/atari5200/acid5200.rom");
    let mut sys = Atari5200System::new();
    sys.mount("Cartridge", rom).unwrap();
    let mut screen = String::new();
    for _ in 0..40 {
        for _ in 0..60 {
            sys.step_frame().unwrap();
        }
        screen = acid5200_screen(&sys);
        assert!(!screen.contains("FAIL"), "{screen}");
        if screen.contains("All tests complete.") {
            break;
        }
    }
    assert!(screen.contains("Passed: 47 Failed: 0"), "{screen}");
}

/// The test ROM after 11 frames, with the last of them
fn boot_test_rom() -> (Atari5200System, Frame) {
    let rom = include_bytes!("../../../../test_roms/atari5200/test.a52");
    let mut sys = Atari5200System::new();
    sys.mount("Cartridge", rom).unwrap();
    for _ in 0..10 {
        sys.step_frame().unwrap();
    }
    let frame = sys.step_frame().unwrap();
    (sys, frame)
}

#[test]
fn smoke_graphics() {
    let (sys, frame) = boot_test_rom();
    assert_eq!(sys.read_memory(0x3FFF, 1).unwrap(), [0xA5]);
    let pixel = |x: usize, y: usize| frame.pixels[y * DISPLAY_WIDTH + x];
    let palette = gtia::palette();
    assert_eq!(pixel(0, 0), palette[0x00]);
    assert_eq!(pixel(8, 24), palette[0x94]); // text line
    assert_eq!(pixel(168, 0), palette[0x1A]); // player 0 at the center
    for bar in 0..16 {
        let y = 8 * bar + 50;
        assert_eq!(pixel(0, y), palette[bar * 16 + 6], "color bar {bar}");
    }
}

/// The stick moves the player.
#[test]
fn smoke_controls() {
    let (mut sys, mut frame) = boot_test_rom();
    let player = gtia::palette()[0x1A];
    assert_eq!(frame.pixels[168], player);
    let mut controller = Controller::default();
    controller.set_stick(-1.0, 0.0);
    sys.set_controller(0, controller);
    for _ in 0..4 {
        frame = sys.step_frame().unwrap();
    }
    assert_ne!(frame.pixels[168], player);
}

#[test]
fn smoke_sound() {
    let (mut sys, _) = boot_test_rom();
    sys.get_audio_samples(735);
    for _ in 0..4 {
        sys.step_frame().unwrap();
    }
    let samples = sys.get_audio_samples(735);
    let (min, max) = (samples.iter().min().unwrap(), samples.iter().max().unwrap());
    assert!(max - min > 1000, "{min}..{max}");
}

/// Keypad games read KBCODE with debouncing off.
#[test]
fn keypad_reaches_pokey() {
    // LDA #$02: STA SKCTL: LDA KBCODE: STA $80: JMP *-5
    let mut sys = boot(&[
        0xA9, 0x02, 0x8D, 0x0F, 0xE8, 0xAD, 0x09, 0xE8, 0x85, 0x80, 0x4C, 0x05, 0x80,
    ]);
    for (key, code) in [(Key::Num1, 15), (Key::Star, 3), (Key::Start, 12)] {
        let mut controller = Controller::default();
        controller.set_key(key, true);
        sys.set_controller(0, controller.clone());
        for _ in 0..3 {
            sys.step_frame().unwrap();
        }
        let kbcode = sys.read_memory(0x80, 1).unwrap()[0];
        assert_eq!(kbcode >> 1 & 15, code, "{key:?}");
        assert_eq!(kbcode & 0xC0, 0);
        controller.top_fire = true;
        sys.set_controller(0, controller);
        for _ in 0..3 {
            sys.step_frame().unwrap();
        }
        assert_eq!(sys.read_memory(0x80, 1).unwrap()[0] & 0xC0, 0xC0);
    }
}

#[test]
fn stops_at_breakpoints() {
    // INC $80, JMP $8000
    let new = || boot(&[0xE6, 0x80, 0x4C, 0x00, 0x80]);
    let stop = Atari5200System::breakpoint_manager_mut;
    check_breakpoint(new, stop, 0x8002, 20).unwrap();
    check_data_breakpoint(new, stop, Breakpoint::new_read(0x80), 20).unwrap();
    check_data_breakpoint(new, stop, Breakpoint::new_write(0x80), 20).unwrap();
}

#[test]
fn sound_goes_on_after_loading_a_state() {
    let listen = |sys: &mut Atari5200System, _| sys.get_audio_samples(735);
    let (mut sys, _) = boot_test_rom();
    // Some samples are left for the next frame
    sys.get_audio_samples(8000);
    check_save_state(&mut sys, &mut boot_test_rom().0, 10, listen).unwrap();
}

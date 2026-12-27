use super::*;
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::debug::Debugger;
use emu_core::state_check::check_save_state;

/// 32 KB cartridge with `code` at $8000, and an RTI for interrupts
fn cartridge(code: &[u8]) -> Vec<u8> {
    let mut rom = vec![0xEA; 0x8000];
    rom[..code.len()].copy_from_slice(code);
    rom[0x7000] = 0x40;
    rom[0x7FFA..].copy_from_slice(&[0x00, 0xF0, 0x00, 0x80, 0x00, 0xF0]);
    rom
}

fn boot(code: &[u8]) -> Atari7800System {
    let mut sys = Atari7800System::new();
    sys.mount("Cartridge", &cartridge(code)).unwrap();
    sys
}

const LOOP: [u8; 3] = [0x4C, 0x00, 0x80];

const TEST_ROM: &[u8] = include_bytes!("../../../../test_roms/atari7800/test.a78");

fn boot_test_rom() -> Atari7800System {
    let mut sys = Atari7800System::new();
    sys.mount("Cartridge", TEST_ROM).unwrap();
    sys
}

fn run(sys: &mut Atari7800System, frames: usize) -> Frame {
    for _ in 1..frames {
        sys.step_frame().unwrap();
    }
    sys.step_frame().unwrap()
}

#[test]
fn frame_takes_263_lines() {
    let mut sys = boot(&LOOP);
    let frame = run(&mut sys, 1);
    assert_eq!((frame.width, frame.height), (320, 240));
    assert_eq!(frame.pixels.len(), 320 * 240);
    let start = sys.get_total_cycles();
    run(&mut sys, 10);
    let cycles = sys.get_total_cycles() - start;
    assert!(cycles.abs_diff(10 * 263 * 227 / 2) < 8, "{cycles}");
    sys.get_audio_samples(10_000);
    run(&mut sys, 1);
    assert_eq!(sys.get_audio_samples(735).len(), 735);
}

#[test]
fn pal_cartridge() {
    let mut image = TEST_ROM.to_vec();
    image[57] = 1;
    let mut sys = Atari7800System::new();
    sys.mount("Cartridge", &image).unwrap();
    let frame = run(&mut sys, 3);
    assert_eq!((frame.width, frame.height), (320, 288));
    assert_eq!(sys.display_size(), (320, 288));
    let start = sys.get_total_cycles();
    run(&mut sys, 2);
    let cycles = sys.get_total_cycles() - start;
    assert!(cycles.abs_diff(313 * 227) < 8, "{cycles}");
}

#[test]
fn save_state_continues_identically() {
    let mut sys = boot_test_rom();
    run(&mut sys, 5);
    let text = serde_json::to_string(&sys.save_state()).unwrap();
    let finish = |sys: &mut Atari7800System| (run(sys, 4).pixels, sys.save_state());
    let expected = finish(&mut sys);

    let mut other = boot_test_rom();
    other
        .load_state(&serde_json::from_str(&text).unwrap())
        .unwrap();
    let actual = finish(&mut other);
    assert!(actual.0 == expected.0);
    assert!(actual.1 == expected.1);
    // Not for another cartridge or version
    let state = serde_json::from_str(&text).unwrap();
    assert!(Atari7800System::new().load_state(&state).is_err());
    assert!(sys.load_state(&serde_json::json!({"version": 9})).is_err());
}

#[test]
fn mount_and_unmount() {
    let mut sys = Atari7800System::new();
    let ids: Vec<_> = sys.mount_points().into_iter().map(|m| m.id).collect();
    assert_eq!(
        ids,
        [
            "BIOS",
            "Cartridge",
            "SaveRam",
            "HighScoreCart",
            "HighScoreRam"
        ]
    );
    assert!(sys.mount("Cartridge", &[0; 100]).is_err());
    assert!(sys.mount("BIOS", &[0; 100]).is_err());
    assert!(sys.mount("Other", &[]).is_err());
    sys.mount("Cartridge", &cartridge(&LOOP)).unwrap();
    sys.mount("BIOS", &[0xEA; 0x1000]).unwrap();
    assert!(sys.is_mounted("Cartridge") && sys.is_mounted("BIOS"));
    run(&mut sys, 1);
    sys.unmount("Cartridge").unwrap();
    sys.unmount("BIOS").unwrap();
    assert!(!sys.is_mounted("Cartridge") && !sys.is_mounted("BIOS"));
    run(&mut sys, 1);
}

/// The ROM of the High Score Cart is seen and called at $3000, and its RAM kept.
#[test]
fn high_score_cart_keeps_scores() {
    let code = [
        0x20, 0x00, 0x30, // JSR $3000
        0x4C, 0x03, 0x80, // JMP *
    ];
    let mut rom = vec![0; 0x1000];
    let count = [0xEE, 0x00, 0x10, 0x60]; // INC $1000; RTS
    rom[..count.len()].copy_from_slice(&count);
    let new = || {
        let mut sys = boot(&code);
        assert!(!sys.is_mounted(HIGH_SCORE_RAM) && sys.mount(HIGH_SCORE_RAM, &[]).is_err());
        assert!(sys.mount(HIGH_SCORE_ROM, &[0; 100]).is_err());
        sys.mount(HIGH_SCORE_ROM, &rom).unwrap();
        assert!(sys.is_mounted(HIGH_SCORE_RAM));
        sys
    };
    let mut sys = new();
    let early = sys.save_state();
    run(&mut sys, 2);
    let saved = sys.modified_media(HIGH_SCORE_RAM).unwrap().into_owned();
    assert_eq!((saved.len(), saved[0]), (high_score::RAM_SIZE, 1));
    sys.mark_media_saved(HIGH_SCORE_RAM);
    assert!(sys.modified_media(HIGH_SCORE_RAM).is_none());
    // Neither a reset nor an old state takes them away
    sys.reset();
    run(&mut sys, 2);
    sys.load_state(&early).unwrap();
    assert_eq!(sys.modified_media(HIGH_SCORE_RAM).unwrap()[0], 2);

    let mut sys = new();
    sys.mount(HIGH_SCORE_RAM, &saved).unwrap();
    sys.mount(HIGH_SCORE_ROM, &rom).unwrap();
    run(&mut sys, 2);
    assert_eq!(sys.modified_media(HIGH_SCORE_RAM).unwrap()[0], 2);
}

/// Send a byte to the SaveKey, and see it in the save file. The chip has tests of
/// its own.
#[test]
fn save_key_keeps_scores() {
    use emu_core::cpu_6502::Memory6502;
    let new = || boot(&LOOP);
    emu_core::state_check::check_save_file(new, |sys, value| {
        let bus = &mut sys.cpu.memory;
        let mut port = |clock: bool, data: bool| {
            // The outputs are low, and a line that is let go is an input
            bus.write(0x280, 0);
            bus.write(0x281, (!clock as u8) << 3 | (!data as u8) << 2);
        };
        port(true, true);
        port(true, false);
        port(false, false);
        for byte in [0xA0, 0x01, 0x23, value] {
            for bit in (0..8).rev() {
                let data = byte >> bit & 1 != 0;
                port(false, data);
                port(true, data);
                port(false, data);
            }
            port(false, true);
            port(true, true);
            port(false, true);
        }
        port(false, false);
        port(true, false);
        port(true, true);
    })
    .unwrap();
}

#[test]
fn debugger_does_not_disturb_the_machine() {
    let mut sys = boot(&LOOP);
    run(&mut sys, 1);
    let cycles = sys.get_total_cycles();
    assert_eq!(sys.read_memory(0x8000, 3).unwrap(), LOOP);
    assert_eq!(sys.read_memory(0xFFFE, 8).unwrap().len(), 2);
    assert!(sys.read_memory(0x10000, 1).is_none());
    let text = sys.disassemble_instruction(0x8000).unwrap();
    assert!(text.mnemonic.contains("JMP"), "{}", text.mnemonic);
    assert_eq!(sys.get_total_cycles(), cycles);
}

/// See `test_roms/atari7800/test.s` for the picture.
#[test]
fn smoke_graphics() {
    let mut sys = boot_test_rom();
    let frame = run(&mut sys, 10);
    let palette = maria::palette(Standard::Ntsc);
    let at = |frame: &Frame, x: usize, y: usize| frame.pixels[y * DISPLAY_WIDTH + x];
    // Line 0 of the active 192 lines
    const TOP: usize = 24;
    // Color bars from display list interrupts, one per zone of 16 lines
    for bar in 0..12 {
        let color = palette[bar * 16 + 0x14];
        for y in [2, 14] {
            assert_eq!(at(&frame, 0, TOP + bar * 16 + y), color, "bar {bar}");
        }
    }
    assert_eq!(at(&frame, 0, TOP - 8), palette[0]);
    assert_eq!(at(&frame, 0, TOP + 194), palette[0]);
    // The box: 16 x 16 cells at x = 72 in the sixth zone, white with a border
    assert_eq!(at(&frame, 2 * 72, TOP + 5 * 16), palette[0x46]);
    assert_eq!(at(&frame, 2 * 80, TOP + 5 * 16 + 8), palette[0x0F]);
    // Characters in the second zone
    let text = |x: usize| (0..8).any(|y| at(&frame, x, TOP + 16 + y) == palette[0x0F]);
    assert!((64..80).any(text));
}

/// The joystick moves the box.
#[test]
fn smoke_controls() {
    let mut sys = boot_test_rom();
    let border = maria::palette(Standard::Ntsc)[0x46];
    // The left edge of the box, see above
    let edge = |frame: &Frame| frame.pixels[(24 + 5 * 16) * DISPLAY_WIDTH + 2 * 72];
    assert_eq!(edge(&run(&mut sys, 10)), border);
    let right = Controller {
        right: true,
        ..Default::default()
    };
    sys.set_controller(0, right);
    assert_ne!(edge(&run(&mut sys, 9)), border);
}

#[test]
fn smoke_sound() {
    let mut sys = boot_test_rom();
    run(&mut sys, 10);
    sys.get_audio_samples(10_000);
    run(&mut sys, 9);
    let samples = sys.get_audio_samples(735);
    let (min, max) = (samples.iter().min().unwrap(), samples.iter().max().unwrap());
    assert!(max - min > 1000, "{min}..{max}");
}

#[test]
fn stops_at_breakpoints() {
    // INC $80, JMP $8000
    let new = || boot(&[0xE6, 0x80, 0x4C, 0x00, 0x80]);
    let stop = Atari7800System::breakpoint_manager_mut;
    check_breakpoint(new, stop, 0x8002, 5).unwrap();
    check_data_breakpoint(new, stop, Breakpoint::new_read(0x80), 5).unwrap();
    check_data_breakpoint(new, stop, Breakpoint::new_write(0x80), 5).unwrap();
}

#[test]
fn sound_goes_on_after_loading_a_state() {
    let listen = |sys: &mut Atari7800System, _| sys.get_audio_samples(735);
    let mut sys = boot_test_rom();
    run(&mut sys, 10);
    // Some samples are left for the next frame
    sys.get_audio_samples(7000);
    check_save_state(&mut sys, &mut boot_test_rom(), 10, listen).unwrap();
}

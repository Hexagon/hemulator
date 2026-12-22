use super::*;
use emu_core::debug::Debugger;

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
    sys.add_breakpoint(sys.get_cpu_state().pc);
    assert!(sys.check_breakpoint().is_some());
}

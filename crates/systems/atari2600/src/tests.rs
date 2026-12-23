use super::*;
use controller::KEY_LAYOUT;

/// Assembled from `test_roms/atari2600`
macro_rules! test_rom {
    ($name:literal) => {
        include_bytes!(concat!("../../../../test_roms/atari2600/", $name, ".bin"))
    };
}

fn system(rom: &[u8]) -> Atari2600System {
    let mut system = Atari2600System::new();
    system.mount("Cartridge", rom).unwrap();
    system
}

fn run(system: &mut Atari2600System, frames: usize) -> Frame {
    for _ in 1..frames {
        system.step_frame().unwrap();
    }
    system.step_frame().unwrap()
}

/// A 4 KB program at $F000
fn program(code: &[u8]) -> Vec<u8> {
    let mut rom = vec![0xEA; 0x1000];
    rom[..code.len()].copy_from_slice(code);
    rom[0xFFC..].copy_from_slice(&[0, 0xF0, 0, 0xF0]);
    rom
}

/// Draws `lines` lines per frame, black but for the background color $0E
/// after the first 40
fn frame_program(lines: u16) -> Vec<u8> {
    let rest = lines - 4 - 40;
    program(&[
        0x78,
        0xD8,
        0xA9,
        0x00,
        0x85,
        0x01, // SEI, CLD, VBLANK off
        // $F006: vertical sync for three lines
        0xA9,
        0x02,
        0x85,
        0x02,
        0x85,
        0x00, // LDA #2, STA WSYNC, STA VSYNC
        0x85,
        0x02,
        0x85,
        0x02,
        0x85,
        0x02, // STA WSYNC
        0xA9,
        0x00,
        0x85,
        0x00,
        0x85,
        0x09, // LDA #0, STA VSYNC, STA COLUBK
        0xA2,
        40,
        0x85,
        0x02,
        0xCA,
        0xD0,
        0xFB, // 40 lines
        0xA9,
        0x0E,
        0x85,
        0x09, // LDA #$0E, STA COLUBK
        0xA0,
        (rest / 128) as u8 + 1,
        0xA2,
        (rest % 128) as u8, // LDY, LDX
        // $F027
        0x85,
        0x02,
        0xCA,
        0xD0,
        0xFB, // STA WSYNC, DEX, BNE
        0xA2,
        128,
        0x88,
        0xD0,
        0xF6, // LDX #128, DEY, BNE
        0x4C,
        0x06,
        0xF0, // JMP $F006
    ])
}

#[test]
fn mounting() {
    let mut s = Atari2600System::new();
    assert!(!s.is_mounted("Cartridge"));
    assert!(s.mount_points()[0].required);
    assert!(s.mount("Disk", &[0; 4096]).is_err());
    assert!(s.mount("Cartridge", &[]).is_err());
    s.mount("Cartridge", test_rom!("test")).unwrap();
    assert!(s.is_mounted("Cartridge"));
    assert_eq!(s.debug_info().cartridge.unwrap().size, 4096);
    s.unmount("Cartridge").unwrap();
    assert!(!s.is_mounted("Cartridge"));
}

#[test]
fn runs_without_a_cartridge() {
    let mut s = Atari2600System::new();
    assert_eq!(run(&mut s, 3).pixels.len(), 320 * 228);
}

/// The CPU stops at such an opcode, but the TIA goes on.
#[test]
fn frames_go_on_when_the_cpu_is_jammed() {
    let mut s = system(&program(&[0x02]));
    let frame = run(&mut s, 3);
    assert!(frame.pixels.iter().all(|&p| p == frame.pixels[0]));
}

#[test]
fn playfield_test_rom() {
    let frame = run(&mut system(test_rom!("test")), 10);
    assert_eq!((frame.width, frame.height), (320, 228));
    // Playfield $AA in every register: every pixel is four columns, doubled
    let line = &frame.pixels[100 * 320..101 * 320];
    let changes: Vec<usize> = (1..320).filter(|&x| line[x] != line[x - 1]).collect();
    assert!(changes.len() > 30);
    assert!(changes.iter().all(|x| x % 8 == 0));
    assert_eq!(line, &frame.pixels[110 * 320..111 * 320]);
}

#[test]
fn other_test_roms_draw() {
    for rom in [
        &test_rom!("checkerboard")[..],
        test_rom!("game_test"),
        test_rom!("ball_test"),
        test_rom!("test_timer"),
    ] {
        let frame = run(&mut system(rom), 10);
        let mut colors = frame.pixels.clone();
        colors.sort_unstable();
        colors.dedup();
        assert!(colors.len() >= 2);
    }
}

#[test]
fn standard_follows_the_game() {
    let mut s = system(&frame_program(262));
    let frame = run(&mut s, 20);
    assert_eq!((s.standard(), frame.height), (Standard::Ntsc, 228));
    assert_eq!(s.debug_info().scanlines, 262);
    // The picture starts 21 lines after the sync
    let white = |frame: &Frame| {
        let first = frame.pixels[0];
        frame.pixels.iter().position(|&p| p != first).unwrap() / 320
    };
    assert_eq!(white(&frame), 40 - 21);

    let mut s = system(&frame_program(312));
    let frame = run(&mut s, 20);
    assert_eq!((s.standard(), frame.height), (Standard::Pal, 274));
    assert_eq!(white(&frame), 40 - 24);
    assert_eq!(s.display_size(), (320, 274));

    s.set_standard(Some(Standard::Ntsc));
    assert_eq!(run(&mut s, 20).height, 228);
}

#[test]
fn sound() {
    // AUDC0 = 4 (square wave), AUDF0 = 15, AUDV0 = 15, then loop
    let mut code = vec![0xA9, 0x04, 0x85, 0x15, 0xA9, 0x0F, 0x85, 0x17, 0x85, 0x19];
    code.extend([0x4C, 0x0A, 0xF0]);
    let mut s = system(&program(&code));
    run(&mut s, 5);
    let samples = s.get_audio_samples(4410);
    let rises = samples.windows(2).filter(|w| w[0] <= 0 && w[1] > 0).count();
    // 31440 Hz / 2 / 16 = 982 Hz, here for a tenth of a second
    assert!((95..=101).contains(&rises), "{rises}");
}

#[test]
fn controllers_and_switches_reach_the_program() {
    // LDA SWCHA, STA $80, LDA SWCHB, STA $81, LDA INPT4, STA $82, JMP
    let mut s = system(&program(&[
        0xAD, 0x80, 0x02, 0x85, 0x80, 0xAD, 0x82, 0x02, 0x85, 0x81, 0xA5, 0x0C, 0x85, 0x82, 0x4C,
        0x00, 0xF0,
    ]));
    s.set_controller(
        0,
        Controller {
            up: true,
            fire: true,
            ..Default::default()
        },
    );
    s.set_controller(
        1,
        Controller {
            right: true,
            ..Default::default()
        },
    );
    s.set_switches(Switches {
        select: true,
        difficulty_a: [true, false],
        ..Default::default()
    });
    run(&mut s, 2);
    let ram = s.debugger().unwrap().read_memory(0x80, 3).unwrap();
    assert_eq!(ram[..2], [0b1110_0111, 0b0111_1101]);
    assert_eq!(ram[2] & 0x80, 0);
}

#[test]
fn paddle_program_gets_paddles() {
    // Discharge, then count in $80 how often INPT0 reads low
    let mut s = system(&program(&[
        0xA9, 0x82, 0x85, 0x01, // LDA #$82, STA VBLANK
        0xA2, 0x00, 0xA0, 0x00, // LDX #0, LDY #0
        0x85, 0x02, 0x88, 0xD0, 0xFB, // 256 lines
        0x86, 0x01, // STX VBLANK
        0x85, 0x02, 0xE8, 0xF0, 0x04, 0xA5, 0x08, 0x10, 0xF7, // until charged
        0x86, 0x80, // STX $80
        0x4C, 0x00, 0xF0,
    ]));
    run(&mut s, 60);
    assert_eq!(s.controller_kind(0), ControllerKind::Paddles);
    assert_eq!(s.controller_kind(1), ControllerKind::Joystick);
    let mut position = |x: f32| {
        s.set_controller(
            0,
            Controller {
                paddles: [x, 0.0],
                ..Default::default()
            },
        );
        run(&mut s, 10);
        s.debugger().unwrap().read_memory(0x80, 1).unwrap()[0]
    };
    let positions = [0.0, 0.3, 0.6].map(&mut position);
    assert!(positions.is_sorted() && positions[0] < 10 && positions[2] > 80);
}

#[test]
fn keypad_can_be_chosen() {
    // Port A lower half drives row 1 of the right keypad; read INPT5 = column 3
    let mut s = system(&program(&[
        0xA9, 0x0F, 0x8D, 0x81, 0x02, 0xA9, 0x0E, 0x8D, 0x80, 0x02, // SWACNT, SWCHA
        0xA5, 0x0D, 0x85, 0x80, 0x4C, 0x0A, 0xF0,
    ]));
    s.choose_controller(1, Some(ControllerKind::Keypad));
    let key = KEY_LAYOUT.iter().position(|&k| k == '3').unwrap();
    s.set_controller(
        1,
        Controller {
            keys: 1 << key,
            ..Default::default()
        },
    );
    run(&mut s, 2);
    let ram = |s: &Atari2600System| s.debugger().unwrap().read_memory(0x80, 1).unwrap()[0];
    assert_eq!(ram(&s) & 0x80, 0);
    s.set_controller(1, Controller::default());
    run(&mut s, 1);
    assert_eq!(ram(&s) & 0x80, 0x80);
}

#[test]
fn save_states_continue_identically() {
    let mut a = system(test_rom!("game_test"));
    run(&mut a, 7);
    // In the middle of a frame
    for _ in 0..1000 {
        a.cpu.step();
    }
    let state = a.save_state();
    let mut b = system(test_rom!("game_test"));
    b.load_state(&state).unwrap();
    for _ in 0..5 {
        assert!(a.step_frame().unwrap().pixels == b.step_frame().unwrap().pixels);
    }
    assert_eq!(a.get_total_cycles(), b.get_total_cycles());
    assert_eq!(a.save_state(), b.save_state());

    assert!(Atari2600System::new().load_state(&state).is_err());
    assert!(a.load_state(&serde_json::json!({"version": 1})).is_err());
}

#[test]
fn debugger_disassembles_the_program() {
    let s = system(&frame_program(262));
    let debugger = s.debugger().unwrap();
    assert_eq!(debugger.get_cpu_state().pc, 0xF000);
    let instruction = debugger.disassemble_instruction(0xF002).unwrap();
    assert!(instruction.mnemonic.contains("LDA"));
    let data = s.get_inspector_data();
    assert_eq!(data.palette.len(), 128);
}

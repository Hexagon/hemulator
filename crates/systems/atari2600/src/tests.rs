use super::*;
use controller::KEY_LAYOUT;
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::state_check::check_save_state;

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
fn smoke_graphics() {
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
fn smoke_sound() {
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

/// Takes the sound as the GUI does, and returns the samples too many or too few
fn sound_offset(system: &mut Atari2600System, frames: usize) -> f64 {
    let made = |s: &Atari2600System| s.cpu.memory.hardware().tia.audio.buffered() as f64;
    let mut wanted = 0.0;
    let mut worst = 0.0_f64;
    for _ in 0..frames {
        system.step_frame().unwrap();
        wanted += 44_100.0 * system.last_frame_seconds();
        let offset = made(system) - wanted;
        if offset.abs() > worst.abs() {
            worst = offset;
        }
        system.get_audio_samples(wanted as usize);
        wanted = wanted.fract();
    }
    worst
}

#[test]
fn sound_keeps_up_with_frames_of_any_length() {
    // No vertical sync (350 lines), short, normal, and one that turns into PAL
    let jammed = program(&[0x02]);
    for rom in [
        jammed,
        frame_program(200),
        frame_program(262),
        frame_program(312),
    ] {
        let offset = sound_offset(&mut system(&rom), 60);
        assert!(offset.abs() < 3.0, "{offset}");
    }
}

#[test]
fn frame_time_follows_the_number_of_lines() {
    for (lines, clock) in [(240, 3_579_545.0), (262, 3_579_545.0), (312, 3_546_894.0)] {
        let mut s = system(&frame_program(lines));
        run(&mut s, 20);
        let expected = lines as f64 * 228.0 / clock;
        let difference = s.last_frame_seconds() - expected;
        // A frame ends with the instruction
        assert!(difference.abs() < 5e-6, "{lines} lines: {difference}");
    }
}

#[test]
fn smoke_controls() {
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

/// Bytes of RAM from $80
fn ram<const N: usize>(s: &Atari2600System) -> [u8; N] {
    let ram = s.debugger().unwrap().read_memory(0x80, N).unwrap();
    ram.try_into().unwrap()
}

#[test]
fn light_gun_is_recognized_and_sees_its_target() {
    // Count in $80 how often the light comes
    let mut code = frame_program(262);
    let gun = [
        0xA2, 0x0E, 0x86, 0x09, // LDX #$0E, STX COLUBK
        0x24, 0x0C, 0x10, 0x08, 0x24, 0x0C, 0x10, 0x04, // BIT INPT4, BPL seen
        0x24, 0x0C, 0x10, 0x00, 0x24, 0x0C, 0x10, 0x00, //
        0xA5, 0x0C, 0x30, 0xFC, // LDA INPT4, BMI
        0xE6, 0x80, // INC $80
        0x4C, 0x02, 0xF1,
    ];
    code[0x100..][..gun.len()].copy_from_slice(&gun);
    code[0xFFC..0xFFE].copy_from_slice(&[0x00, 0xF1]);
    let mut s = system(&code);
    assert_eq!(s.controller_kind(0), ControllerKind::LightGun);
    assert_eq!(s.controller_kind(1), ControllerKind::Joystick);
    run(&mut s, 5);
    assert_eq!(ram(&s), [0]);
    let aim = Some([0.5, 0.5]);
    s.set_controller(
        0,
        Controller {
            aim,
            ..Default::default()
        },
    );
    run(&mut s, 5);
    assert_ne!(ram(&s), [0]);

    // A black picture gives no light
    code[0x101] = 0;
    let mut dark = system(&code);
    dark.set_controller(0, s.controller(0));
    run(&mut dark, 5);
    assert_eq!(dark.controller_kind(0), ControllerKind::LightGun);
    assert_eq!(ram(&dark), [0]);
}

#[test]
fn trackball_steps_reach_the_program() {
    // Count in $80 how often the horizontal line changes, keep the port in $81
    let mut s = system(&program(&[
        0xAD, 0x80, 0x02, 0x85, 0x82, // LDA SWCHA, STA $82
        0x45, 0x81, 0x29, 0x20, 0xF0, 0xF5, // EOR $81, AND #$20, BEQ
        0xE6, 0x80, 0xA5, 0x82, 0x85, 0x81, // INC $80, LDA $82, STA $81
        0x4C, 0x00, 0xF0,
    ]));
    s.choose_controller(0, Some(ControllerKind::TrakBall));
    run(&mut s, 2);
    let [before] = ram(&s);
    let mut c = Controller::default();
    for (steps, direction) in [(30.0, 0x10), (-12.0, 0x00)] {
        c.roll([steps, 0.0]);
        s.set_controller(0, c);
        run(&mut s, 3);
        let [_, port] = ram(&s);
        assert_eq!(port & 0x10, direction);
    }
    assert_eq!(ram(&s), [before + 42]);
}

/// A DPC+ image that plays a square wave of 100 Hz and counts its edges in
/// $80, one look per line
fn dpc_plus_music() -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[0x100..0x108].copy_from_slice(b"DPC+DPC+");
    let bank = &mut rom[0x5C00..0x6C00];
    let code = [
        0xA9, 0x01, 0x8D, 0x5D, 0xF0, 0x8D, 0x75, 0xF0, // waveform 1, note 1
        0x85, 0x02, 0xAD, 0x05, 0xF0, // STA WSYNC, LDA amplitude
        0xC5, 0x81, 0xF0, 0xF7, 0x85, 0x81, 0xE6, 0x80, // CMP, BEQ, STA $81, INC $80
        0x4C, 0x88, 0xF0,
    ];
    bank[0x80..][..code.len()].copy_from_slice(&code);
    bank[0xFFC..].copy_from_slice(&[0x80, 0xF0, 0x80, 0xF0]);
    rom[0x6C00 + 48..][..16].fill(5);
    rom[0x7C00 + 4..][..4].copy_from_slice(&(u32::MAX / 200).to_le_bytes());
    rom
}

#[test]
fn cartridge_oscillator_runs_while_wsync_stops_the_cpu() {
    let mut s = system(&dpc_plus_music());
    assert_eq!(s.debug_info().cartridge.unwrap().scheme, "DPC+");
    while s.get_total_cycles() < 1_193_182 {
        s.cpu.step();
    }
    let [edges] = ram(&s);
    assert!((198..=202).contains(&edges), "{edges}");
}

#[test]
fn save_states_hold_the_cartridge_hardware() {
    let mut a = system(&dpc_plus_music());
    run(&mut a, 7);
    let mut b = system(&dpc_plus_music());
    b.load_state(&a.save_state()).unwrap();
    run(&mut a, 20);
    run(&mut b, 20);
    assert_eq!(a.save_state(), b.save_state());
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

#[test]
fn stops_at_breakpoints() {
    // INC $80, JMP $F000
    let rom = program(&[0xE6, 0x80, 0x4C, 0x00, 0xF0]);
    let stop = Atari2600System::breakpoint_manager_mut;
    check_breakpoint(|| system(&rom), stop, 0xF002, 3).unwrap();
    check_data_breakpoint(|| system(&rom), stop, Breakpoint::new_read(0x80), 3).unwrap();
    check_data_breakpoint(|| system(&rom), stop, Breakpoint::new_write(0x80), 3).unwrap();
}

#[test]
fn sound_goes_on_after_loading_a_state() {
    let listen = |system: &mut Atari2600System, _| system.get_audio_samples(735);
    // AUDC0 = 4 (square wave), AUDF0 = 15, AUDV0 = 15, then loop
    let mut code = vec![0xA9, 0x04, 0x85, 0x15, 0xA9, 0x0F, 0x85, 0x17, 0x85, 0x19];
    code.extend([0x4C, 0x0A, 0xF0]);
    let rom = program(&code);
    let mut a = system(&rom);
    run(&mut a, 5);
    // Some samples are left for the next frame
    a.get_audio_samples(3400);
    let mut b = system(&rom);
    check_save_state(&mut a, &mut b, 10, listen).unwrap();

    // A state from before they were saved
    let mut state = a.save_state();
    let audio = state["hardware"]["tia"]["audio"].as_object_mut().unwrap();
    assert!(audio.remove("samples").is_some() && audio.remove("last_sample").is_some());
    b.load_state(&state).unwrap();
}

/// FA2 cartridge with 28 KB that loads its scores, adds one to the first and
/// stores them. $80 counts the waits for the flash memory, and $81 is 1 at
/// the end.
fn score_program() -> Vec<u8> {
    let start = [
        0xA9, 0x01, // LDA #1 (load)
        0x20, 0x20, 0xF2, // JSR flash
        0xAE, 0x00, 0xF1, // LDX $F100
        0xE8, // INX
        0x8E, 0x00, 0xF0, // STX $F000
        0xA9, 0x02, // LDA #2 (store)
        0x20, 0x20, 0xF2, // JSR flash
        0xE6, 0x81, // INC $81
        0x4C, 0x13, 0xF2, // JMP *
    ];
    let flash = [
        0x8D, 0xFF, 0xF0, // STA $F0FF
        0xAD, 0xF4, 0xFF, // LDA $FFF4 (start)
        0xE6, 0x80, // wait: INC $80
        0x2C, 0xF4, 0xFF, // BIT $FFF4
        0x70, 0xF9, // BVS wait
        0x60, // RTS
    ];
    // Behind the RAM, which is at $F000-$F1FF
    let mut rom = program(&[]);
    rom[0x200..][..start.len()].copy_from_slice(&start);
    rom[0x220..][..flash.len()].copy_from_slice(&flash);
    rom[0xFFC..].copy_from_slice(&[0, 0xF2, 0, 0xF2]);
    rom.repeat(7)
}

#[test]
fn scores_in_flash_memory_are_saved() {
    let mut s = system(&score_program());
    assert_eq!(s.save_ram_mount(), Some(SAVE_RAM));
    assert!(!s.is_mounted(SAVE_RAM));
    s.mount(SAVE_RAM, &[]).unwrap();
    assert!(s.is_mounted(SAVE_RAM) && s.modified_media(SAVE_RAM).is_none());
    let early = s.save_state();
    run(&mut s, 10);
    assert_eq!(s.modified_media(SAVE_RAM).unwrap()[..2], [1, 0]);
    let saved = s.modified_media(SAVE_RAM).unwrap().into_owned();
    s.mark_media_saved(SAVE_RAM);
    assert!(s.modified_media(SAVE_RAM).is_none());

    // The next start goes on from the file
    let mut s = system(&score_program());
    s.mount(SAVE_RAM, &saved).unwrap();
    run(&mut s, 10);
    assert_eq!(s.modified_media(SAVE_RAM).unwrap()[0], 2);
    // So does turning the power off and on
    s.reset();
    run(&mut s, 10);
    assert_eq!(s.modified_media(SAVE_RAM).unwrap()[0], 3);
    // An older save state does not take the scores away
    s.load_state(&early).unwrap();
    assert!(s.is_mounted(SAVE_RAM));
    assert_eq!(s.modified_media(SAVE_RAM).unwrap()[0], 3);
}

#[test]
fn flash_memory_takes_its_time() {
    let mut s = system(&score_program());
    // Storing takes 101 ms
    run(&mut s, 2);
    let mut resumed = system(&score_program());
    resumed.load_state(&s.save_state()).unwrap();
    for s in [&mut s, &mut resumed] {
        let [_, done] = ram(s);
        assert_eq!(done, 0);
        run(s, 8);
        let [_, done] = ram(s);
        assert_eq!(done, 1);
    }
}

#[test]
fn only_fa2_with_28_kb_has_flash_memory() {
    for size in [0x1000, 0x6000, 0x8000] {
        let s = system(&vec![0xEA; size]);
        assert!(s.score_flash(|_| ()).is_none());
    }
    let mut empty = Atari2600System::new();
    assert!(empty.save_ram_mount().is_none());
    assert!(empty.mount(SAVE_RAM, &[]).is_err());
}

/// Reads a byte from the SaveKey, adds one and writes it back. $81 is 1 at the
/// end, and $80 has what was read.
fn save_key_program() -> Vec<u8> {
    let start = [
        0x20, 0x00, 0xF1, // JSR start
        0xA9, 0xA0, 0x20, 0x20, 0xF1, // control byte: write
        0xA9, 0x12, 0x20, 0x20, 0xF1, // address
        0xA9, 0x40, 0x20, 0x20, 0xF1, //
        0x20, 0x00, 0xF1, // JSR start
        0xA9, 0xA1, 0x20, 0x20, 0xF1, // control byte: read
        0x20, 0x60, 0xF1, // JSR read
        0x20, 0x00, 0xF1, // JSR start
        0xA9, 0xA0, 0x20, 0x20, 0xF1, // the same address again
        0xA9, 0x12, 0x20, 0x20, 0xF1, //
        0xA9, 0x40, 0x20, 0x20, 0xF1, //
        0xA6, 0x80, 0xE8, 0x8A, // LDX $80; INX; TXA
        0x20, 0x20, 0xF1, // JSR send
        0x20, 0x10, 0xF1, // JSR stop
        0xE6, 0x81, // INC $81
        0x4C, 0x40, 0xF0, // JMP *
    ];
    // SWCHA is $280 and SWACNT $281. The clock is bit 3 and the data bit 2.
    let begin = [
        0xA9, 0x08, 0x8D, 0x80, 0x02, // LDA #8; STA SWCHA
        0xA9, 0x0C, 0x8D, 0x81, 0x02, // both lines are outputs: data falls
        0xA9, 0x00, 0x8D, 0x80, 0x02, // clock falls
        0x60, // RTS
    ];
    let stop = [
        0xA9, 0x0C, 0x8D, 0x81, 0x02, // data is low
        0xA9, 0x08, 0x8D, 0x80, 0x02, // clock rises
        0x8D, 0x81, 0x02, // the data line is let go
        0x60, // RTS
    ];
    let send = [
        0x85, 0x82, // STA $82
        0xA0, 0x08, // LDY #8
        0xA9, 0x00, 0x8D, 0x80, 0x02, // bit: clock low
        0xA9, 0x08, 0x06, 0x82, // LDA #8; ASL $82
        0xB0, 0x02, 0xA9, 0x0C, // a 1 lets go of the data line
        0x8D, 0x81, 0x02, // STA SWACNT
        0xA9, 0x08, 0x8D, 0x80, 0x02, // clock high
        0x88, 0xD0, 0xE8, // DEY; BNE bit
        0xA9, 0x00, 0x8D, 0x80, 0x02, // clock low
        0xA9, 0x08, 0x8D, 0x81, 0x02, // let go for the confirmation
        0xA9, 0x08, 0x8D, 0x80, 0x02, // clock high
        0xAD, 0x80, 0x02, 0x29, 0x04, // LDA SWCHA; AND #4
        0xD0, 0xFE, // stop here if there is none
        0xA9, 0x00, 0x8D, 0x80, 0x02, // clock low
        0x60, // RTS
    ];
    let read = [
        0xA0, 0x08, // LDY #8
        0xA9, 0x08, 0x8D, 0x80, 0x02, // bit: clock high
        0xAD, 0x80, 0x02, // LDA SWCHA
        0x4A, 0x4A, 0x4A, // the data goes to the carry
        0x26, 0x80, // ROL $80
        0xA9, 0x00, 0x8D, 0x80, 0x02, // clock low
        0x88, 0xD0, 0xEB, // DEY; BNE bit
        0xA9, 0x08, 0x8D, 0x80, 0x02, // no confirmation
        0xA9, 0x00, 0x8D, 0x80, 0x02, // clock low
        0x60, // RTS
    ];
    let mut rom = program(&start);
    rom[0x40..0x43].copy_from_slice(&[0x4C, 0x40, 0xF0]);
    rom[0x100..][..begin.len()].copy_from_slice(&begin);
    rom[0x110..][..stop.len()].copy_from_slice(&stop);
    rom[0x120..][..send.len()].copy_from_slice(&send);
    rom[0x160..][..read.len()].copy_from_slice(&read);
    rom
}

#[test]
fn save_key_keeps_scores() {
    const PLACE: usize = 0x1240;
    let new = || {
        let mut s = system(&save_key_program());
        // The joystick is pushed, but the transfer goes on
        let push = Controller {
            left: true,
            right: true,
            ..Default::default()
        };
        s.set_controller(1, push);
        s
    };
    let mut s = new();
    s.mount(SAVE_RAM, &[]).unwrap();
    run(&mut s, 3);
    assert_eq!(ram(&s), [0xFF, 1]);
    let saved = s.modified_media(SAVE_RAM).unwrap().into_owned();
    assert_eq!((saved.len(), saved[PLACE]), (0x8000, 0));
    s.mark_media_saved(SAVE_RAM);
    assert!(s.modified_media(SAVE_RAM).is_none());

    let mut s = new();
    s.mount(SAVE_RAM, &saved).unwrap();
    let early = s.save_state();
    run(&mut s, 3);
    assert_eq!(s.modified_media(SAVE_RAM).unwrap()[PLACE], 1);
    // An older save state does not take the scores away, also one without a key
    s.load_state(&early).unwrap();
    assert_eq!(s.modified_media(SAVE_RAM).unwrap()[PLACE], 1);
    let mut old = early.clone();
    old["hardware"].as_object_mut().unwrap().remove("save_key");
    s.load_state(&old).unwrap();
    run(&mut s, 3);
    assert_eq!(s.modified_media(SAVE_RAM).unwrap()[PLACE], 2);
    // Paddles leave no room for it
    s.choose_controller(1, Some(ControllerKind::Paddles));
    s.reset();
    run(&mut s, 3);
    assert_eq!(ram::<2>(&s)[1], 0);
}

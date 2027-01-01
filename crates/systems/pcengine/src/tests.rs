//! Tests of the whole console

use super::*;
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::cpu_huc6280::{BusHuc6280, Timer};
use emu_core::debug::Debugger;
use emu_core::sound_check::assert_tone;
use emu_core::state_check::{check_reset, check_save_file, check_save_state};
use emu_core::types::Frame;
use emu_core::System;

const TEST_ROM: &[u8] = include_bytes!("../../../../test_roms/pcengine/test.pce");

const BLACK: u32 = 0xFF00_0000;
const WHITE: u32 = 0xFFFF_FFFF;
const RED: u32 = 0xFFFF_0000;
const DARK_BLUE: u32 = 0xFF00_006D;
const ORANGE: u32 = 0xFFFF_9100;
const GREEN: u32 = 0xFF24_B624;

fn with_card(card: &[u8]) -> PcEngineSystem {
    let mut system = PcEngineSystem::new();
    system.mount("Cartridge", card).unwrap();
    system
}

fn test_rom() -> PcEngineSystem {
    with_card(TEST_ROM)
}

fn run(system: &mut PcEngineSystem, frames: usize) -> Frame {
    for _ in 1..frames {
        system.step_frame().unwrap();
    }
    system.step_frame().unwrap()
}

/// A card with a program at $E000, and an endless loop as the interrupt handler of the
/// vectors that it does not set
fn card(program: &[u8]) -> Vec<u8> {
    let mut card = vec![0xFF; 0x2000];
    card[..program.len()].copy_from_slice(program);
    card[0x1FF6..].copy_from_slice(&[0, 0xF0, 0, 0xF0, 0, 0xF0, 0, 0xF0, 0, 0xE0]);
    card[0x1000..0x1003].copy_from_slice(&[0x4C, 0x00, 0xF0]); // JMP $F000
    card
}

/// Pages for the chips at $0000 and RAM at $2000, and the fast clock
const START: [u8; 11] = [
    0x78, // SEI
    0xD4, // CSH
    0xD8, // CLD
    0xA9, 0xFF, // LDA #$FF
    0x53, 0x01, // TAM #1
    0xA9, 0xF8, // LDA #$F8
    0x53, 0x02, // TAM #2
];

fn pixel(frame: &Frame, x: u32, y: u32) -> u32 {
    frame.pixels[(y * frame.width + x) as usize]
}

/// Left edge and top of the box of the test ROM
fn find_box(frame: &Frame) -> (u32, u32) {
    let at = frame.pixels.iter().position(|&pixel| pixel == ORANGE);
    let at = at.unwrap() as u32;
    (at % frame.width, at / frame.width)
}

#[test]
fn smoke_graphics() {
    let frame = run(&mut test_rom(), 8);
    assert_eq!((frame.width, frame.height), (256, 224));
    let gray = 0xFF6D_6D6D;
    let bars = [
        WHITE,
        0xFFFF_FF00,
        0xFF00_FFFF,
        0xFF00_FF00,
        0xFFFF_00FF,
        RED,
        0xFF00_00FF,
        gray,
    ];
    for (n, color) in bars.into_iter().enumerate() {
        let left = n as u32 * 32;
        for (x, y) in [(0, 0), (31, 0), (0, 127), (31, 127)] {
            assert_eq!(pixel(&frame, left + x, y), color, "bar {n}");
        }
    }
    // The color changes in an interrupt.
    assert_eq!(pixel(&frame, 255, 128), BLACK);
    assert_eq!(pixel(&frame, 0, 159), BLACK);
    assert_eq!(pixel(&frame, 0, 160), DARK_BLUE);
    assert_eq!(pixel(&frame, 255, 223), DARK_BLUE);
    // Tiles with two colors, and the sprite behind them
    for (x, color) in [(32, WHITE), (35, WHITE), (36, RED), (39, RED), (40, GREEN)] {
        assert_eq!(pixel(&frame, x, 176), color, "{x}");
        assert_eq!(pixel(&frame, x, 183), color, "{x}");
    }
    for (x, y, color) in [
        (32, 152, GREEN),
        (63, 215, GREEN),
        (31, 160, DARK_BLUE),
        (64, 160, DARK_BLUE),
        (32, 151, BLACK),
        (32, 216, DARK_BLUE),
    ] {
        assert_eq!(pixel(&frame, x, y), color, "({x}, {y})");
    }
    // The box: 16x16
    let count = frame.pixels.iter().filter(|&&pixel| pixel == ORANGE);
    assert_eq!((find_box(&frame), count.count()), ((120, 136), 256));
}

#[test]
fn smoke_sound() {
    let mut system = test_rom();
    run(&mut system, 6);
    system.get_audio_samples(10_000);
    let mut samples = Vec::new();
    for _ in 0..12 {
        system.step_frame().unwrap();
        samples.extend(system.get_audio_samples(735));
    }
    assert_eq!(samples.len(), 12 * 735 * 2);
    assert!(samples.chunks(2).all(|sides| sides[0] == sides[1]));
    assert_tone(&samples, 2, 44_100, 440.4);
}

#[test]
fn smoke_controls() {
    let mut system = test_rom();
    let mut last = find_box(&run(&mut system, 6));
    for (pressed, x, y) in [
        (buttons::RIGHT, 5, 0),
        (buttons::UP | buttons::LEFT, -5, -5),
        (buttons::DOWN, 0, 5),
        (
            buttons::I | buttons::II | buttons::SELECT | buttons::RUN,
            0,
            0,
        ),
    ] {
        system.set_buttons(0, pressed);
        // The last move is seen two frames later.
        run(&mut system, 5);
        system.set_buttons(0, 0);
        let now = find_box(&run(&mut system, 3));
        let wanted = (last.0 as i32 + x, last.1 as i32 + y);
        assert_eq!((now.0 as i32, now.1 as i32), wanted, "{pressed:#x}");
        last = now;
    }
    // The other pads do not count.
    system.set_buttons(1, buttons::RIGHT);
    assert_eq!(find_box(&run(&mut system, 5)), last);
}

/// Buttons and sound of one frame
fn play(system: &mut PcEngineSystem, frame: usize) -> Vec<i16> {
    let pressed = [buttons::RIGHT, buttons::DOWN, 0][frame / 2 % 3];
    system.set_buttons(0, pressed);
    system.get_audio_samples(735)
}

#[test]
fn save_states() {
    let mut original = test_rom();
    run(&mut original, 7);
    original.get_audio_samples(4410);
    let mut other = test_rom();
    check_save_state(&mut original, &mut other, 5, play).unwrap();

    // Not a state of this game or console
    let state = original.save_state();
    let mut bad = state.clone();
    bad["version"] = 99.into();
    assert!(other.load_state(&bad).is_err());
    let mut populous = card(&START);
    populous[0x1F26..0x1F2E].copy_from_slice(b"POPULOUS");
    assert!(with_card(&populous).load_state(&state).is_err());
}

#[test]
fn reset_turns_the_console_off_and_on() {
    check_reset(test_rom, 6, 4, play).unwrap();
}

#[test]
fn stops_at_breakpoints() {
    // STZ vblank, once for each picture. The variable is at $2003.
    let stop = PcEngineSystem::breakpoint_manager_mut;
    check_breakpoint(test_rom, stop, 0xE117, 8).unwrap();
    check_data_breakpoint(test_rom, stop, Breakpoint::new_read(0x2003), 8).unwrap();
    check_data_breakpoint(test_rom, stop, Breakpoint::new_write(0x2003), 8).unwrap();
}

#[test]
fn supergrafx() {
    let new = || {
        let mut system = PcEngineSystem::new();
        system.set_machine_option("model", "SuperGrafx").unwrap();
        system.mount("Cartridge", TEST_ROM).unwrap();
        system
    };
    // Games for the PC Engine look the same on it.
    let mut system = new();
    let frame = run(&mut system, 8);
    assert_eq!(frame.pixels, run(&mut test_rom(), 8).pixels);
    check_save_state(&mut system, &mut new(), 2, play).unwrap();
    // A state brings its console with it.
    let mut other = test_rom();
    other.load_state(&system.save_state()).unwrap();
    assert_eq!(other.model(), Model::SuperGrafx);

    // The card can ask for it, but the user decides.
    let mut system = PcEngineSystem::new();
    system.mount_supergrafx_card(TEST_ROM).unwrap();
    assert_eq!(system.model(), Model::SuperGrafx);
    system.set_model(Some(Model::PcEngine));
    assert_eq!(system.model(), Model::PcEngine);
    system.set_model(None);
    assert_eq!(system.model(), Model::SuperGrafx);
    system.mount("Cartridge", TEST_ROM).unwrap();
    assert_eq!(system.model(), Model::PcEngine);

    // 32 KB of RAM instead of 8, and two video controllers
    for (system, ram, video) in [(&mut test_rom(), 2, 2), (&mut new(), 1, 1)] {
        let bus = &mut system.cpu.bus;
        bus.write(0x1F_0000, 1);
        bus.write(0x1F_2000, 2);
        assert_eq!(bus.read(0x1F_0000), ram);
        for (chip, val) in [(0x00, 1), (0x10, 2)] {
            bus.write(0x1F_E000 + chip, 7);
            bus.write(0x1F_E002 + chip, val);
        }
        assert_eq!(bus.vdcs[0].registers()[7], video);
    }
    // ST1 writes to the one that the program has chosen.
    let mut system = new();
    let bus = &mut system.cpu.bus;
    bus.write(0x1F_E00E, 1);
    bus.write_video(0, 7);
    bus.write_video(2, 9);
    let scroll: Vec<u16> = bus.vdcs.iter().map(|vdc| vdc.registers()[7]).collect();
    assert_eq!(scroll, [0, 9]);
}

#[test]
fn save_files() {
    let unlock_and_write = |system: &mut PcEngineSystem, val| {
        let bus = &mut system.cpu.bus;
        bus.write(0x1F_F807, 0x80);
        bus.write(0x1E_E010, val);
        bus.read(0x1F_F803);
    };
    check_save_file(test_rom, unlock_and_write).unwrap();
    // Without the memory there is nothing to save.
    let mut system = test_rom();
    system.set_machine_option("backup", "off").unwrap();
    assert_eq!(system.save_ram_mount(), None);
    unlock_and_write(&mut system, 1);
    assert_eq!(system.cpu.bus.read(0x1E_E010), 0xFF);

    // A card with its own memory
    let mut populous = card(&START);
    populous[0x1F26..0x1F2E].copy_from_slice(b"POPULOUS");
    let new = || with_card(&populous);
    check_save_file(new, |system, val| system.cpu.bus.write(0x08_0123, val)).unwrap();
}

#[test]
fn options() {
    let mut system = test_rom();
    for (id, value) in [
        ("model", "SuperGrafx"),
        ("region", "Japan"),
        ("pads", "SixButtons"),
        ("multitap", "off"),
        ("backup", "off"),
        ("cd_memory", "CdRom"),
        ("pads", "ThreeButtonsRun"),
        ("mouse", "Second"),
        ("memory_base", "on"),
        ("colors", "Composite"),
    ] {
        system.set_machine_option(id, value).unwrap();
        let options = system.machine_options();
        let option = options.iter().find(|option| option.id == id).unwrap();
        assert_eq!(option.value, value);
    }
    assert!(system.set_machine_option("model", "x").is_err());
    assert!(system.set_machine_option("x", "off").is_err());
    // The region is a bit of the pad port.
    assert_eq!(system.cpu.bus.peek(0x1F_F000) & 0xF0, 0xF0);
    system.set_region(Region::America);
    assert_eq!(system.cpu.bus.peek(0x1F_F000) & 0xF0, 0xB0);
}

/// Set the lines of the port like a program, and read it.
fn set_lines(system: &mut PcEngineSystem, lines: u8) -> u8 {
    system.cpu.bus.write(0x1F_F000, lines);
    system.cpu.bus.read(0x1F_F000) & 0xF
}

#[test]
fn mouse() {
    let mut system = test_rom();
    assert!(!system.uses_mouse());
    system.set_mouse(MousePort::First);
    system.move_mouse(-0x12, 0x34);
    system.set_mouse_buttons(false, true);
    run(&mut system, 1);
    let mut state = system.save_state();
    let read = |system: &mut PcEngineSystem| {
        [0; 4].map(|_| {
            set_lines(system, 1);
            set_lines(system, 3);
            [set_lines(system, 1), set_lines(system, 0)]
        })
    };
    // The test ROM has read the first part, and it goes on from there after a while.
    system.move_mouse(-0x12, 0x34);
    run(&mut system, 1);
    system.cpu.bus.clock += 100_000;
    let _ = read(&mut system);
    system.move_mouse(-0x12, 0x34);
    system.cpu.bus.clock += 100_000;
    let right_button = 0xE;
    let parts = read(&mut system);
    assert_eq!(parts, [1, 2, 0xC, 0xC].map(|part| [part, right_button]));
    // A state from before there was a mouse
    let port = &mut state["hardware"]["port"];
    port.as_object_mut().unwrap().remove("mouse").unwrap();
    let removed = port.as_object_mut().unwrap().remove("memory_base");
    assert!(removed.is_some());
    system.load_state(&state).unwrap();
    assert!(system.uses_mouse());
}

#[test]
fn memory_base() {
    const ID: &str = "memory_base";
    let mut system = test_rom();
    assert!(!system.is_mounted(ID) && system.modified_media(ID).is_none());
    assert!(system.mount(ID, &[0; 2048]).is_err());
    system.set_machine_option(ID, "on").unwrap();
    assert!(system.is_mounted(ID) && system.modified_media(ID).is_none());
    let state = system.save_state();
    let send = |system: &mut PcEngineSystem, val: u64, bits: u32| {
        for n in 0..bits {
            let bit = (val >> n & 1) as u8;
            for lines in [bit, bit | 2, bit] {
                set_lines(system, lines);
            }
        }
    };
    // Write 8 bits at $0480.
    send(&mut system, 0xA8, 8);
    send(&mut system, 0b10, 2);
    send(&mut system, 8 << 11 | 9 << 1, 31);
    send(&mut system, 0x5A, 8 + 5);
    let image = system.modified_media(ID).unwrap().into_owned();
    assert_eq!((image.len(), image[0x480]), (0x2_0000, 0x5A));
    // Other games save there too, so neither a state nor a reset changes it.
    system.load_state(&state).unwrap();
    system.reset();
    assert_eq!(system.modified_media(ID).unwrap(), image);
    system.mark_media_saved(ID);
    assert!(system.modified_media(ID).is_none());

    let mut other = test_rom();
    other.mount(ID, &image).unwrap();
    assert!(other.is_mounted(ID) && other.modified_media(ID).is_none());
    let options = other.machine_options();
    let option = options.iter().find(|option| option.id == ID).unwrap();
    assert_eq!(option.value, "on");
    other.unmount(ID).unwrap();
    assert!(!other.is_mounted(ID));
}

#[test]
fn composite_picture() {
    let mut system = test_rom();
    let has = |frame: &Frame, color| frame.pixels.contains(&color);
    let frame = run(&mut system, 6);
    assert!(has(&frame, WHITE) && has(&frame, ORANGE) && system.colors().contains(&ORANGE));
    system.set_colors(Colors::Composite);
    let frame = run(&mut system, 1);
    assert!(has(&frame, WHITE) && !has(&frame, ORANGE) && !system.colors().contains(&ORANGE));
    system.set_model(Some(Model::SuperGrafx));
    let options = system.machine_options();
    let option = options.iter().find(|option| option.id == "colors").unwrap();
    assert_eq!(option.value, "Composite");
}

#[test]
fn cards() {
    let mut system = PcEngineSystem::new();
    assert!(system.mount("Cartridge", &[0; 100]).is_err());
    assert!(system.mount("Cassette", TEST_ROM).is_err());
    // Without a card the picture is black.
    let frame = run(&mut system, 2);
    assert!(frame.pixels.iter().all(|&pixel| pixel == BLACK));
    system.mount("Cartridge", TEST_ROM).unwrap();
    assert!(system.is_mounted("Cartridge"));
    assert_eq!(pixel(&run(&mut system, 8), 0, 0), WHITE);
    system.unmount("Cartridge").unwrap();
    assert!(!system.is_mounted("Cartridge"));
}

#[test]
fn speed() {
    let mut system = test_rom();
    assert!((system.frame_rate_hz() - 60.054).abs() < 0.001);
    run(&mut system, 2);
    let start = system.cpu.bus.clock;
    run(&mut system, 10);
    let clocks = system.cpu.bus.clock - start;
    assert!(clocks.abs_diff(10 * 262 * 1365) < 60, "{clocks}");
    // One line more
    system.cpu.bus.write(0x1F_E400, 4);
    assert!((system.frame_rate_hz() - 59.826).abs() < 0.001);
    run(&mut system, 1);
    let start = system.cpu.bus.clock;
    run(&mut system, 10);
    let clocks = system.cpu.bus.clock - start;
    assert!(clocks.abs_diff(10 * 263 * 1365) < 60, "{clocks}");
}

#[test]
fn pixels_have_the_shape_of_the_television() {
    let system = test_rom();
    for (width, wanted) in [(256, 8.0 / 7.0), (336, 6.0 / 7.0), (512, 4.0 / 7.0)] {
        let aspect = system.pixel_aspect(&Frame::new(width, 224));
        assert!((aspect - wanted).abs() < 0.001, "{width}: {aspect}");
    }
}

#[test]
fn timer_interrupt() {
    // The handler counts in $2000. The timer runs for 4 steps of 1024 cycles.
    #[rustfmt::skip]
    let mut program = card(&[&START[..], &[
        0x64, 0x00,       // STZ $00
        0xA9, 0x03,       // LDA #3
        0x8D, 0x02, 0x14, // STA $1402
        0x8D, 0x00, 0x0C, // STA $0C00
        0x8D, 0x01, 0x0C, // STA $0C01
        0x58,             // CLI
        0x80, 0xFE,       // BRA *
    ]].concat());
    #[rustfmt::skip]
    let handler = [
        0x9C, 0x03, 0x14, // STZ $1403
        0xE6, 0x00,       // INC $00
        0x40,             // RTI
    ];
    program[0x1100..0x1106].copy_from_slice(&handler);
    program[0x1FFA..0x1FFC].copy_from_slice(&[0x00, 0xF1]);
    let mut system = with_card(&program);
    run(&mut system, 2);
    let start = system.cpu.bus.ram[0];
    run(&mut system, 6);
    // 6 frames of 262 lines of 455 cycles
    let count = system.cpu.bus.ram[0] - start;
    assert!((174..=175).contains(&count), "{count}");
}

#[test]
fn timer_shows_7f_before_it_is_loaded() {
    // Battle Royale waits for another value than 0 with 0 as the reload value.
    let mut timer = Timer::default();
    timer.write(0, 0);
    timer.write(1, 1);
    for _ in 0..3 {
        let values: Vec<_> = (0..1024).map(|_| (timer.read(), timer.run(1))).collect();
        assert!(values[..1019].iter().all(|&value| value == (0, false)));
        assert!(values[1019..1023]
            .iter()
            .all(|&value| value == (0x7F, false)));
        assert_eq!(values[1023], (0x7F, true));
    }
    // A timer that stands still keeps its value.
    timer.run(1020);
    timer.write(1, 0);
    assert_eq!(timer.read(), 0);

    #[rustfmt::skip]
    let program = card(&[&START[..], &[
        0x64, 0x00,       // STZ $00
        0x9C, 0x00, 0x0C, // STZ $0C00
        0xA9, 0x01,       // LDA #1
        0x8D, 0x01, 0x0C, // STA $0C01
        0xAD, 0x00, 0x0C, // LDA $0C00
        0xF0, 0xFB,       // BEQ *-3
        0x85, 0x00,       // STA $00
        0x80, 0xFE,       // BRA *
    ]].concat());
    let mut system = with_card(&program);
    run(&mut system, 2);
    assert_eq!(system.cpu.bus.ram[0], 0x7F);
}

#[test]
fn chips_of_the_processor_share_a_buffer() {
    let mut system = test_rom();
    let bus = &mut system.cpu.bus;
    // The timer drives seven bits and the interrupt controller three.
    bus.write(0x1F_EC00, 0xFF);
    assert_eq!(bus.read(0x1F_EC00), 0x80);
    bus.write(0x1F_E800, 0xA5);
    assert_eq!(bus.read(0x1F_F400), 0xA5);
    assert_eq!(bus.read(0x1F_F402), 0xA0);
    // Nothing is connected here.
    assert_eq!([bus.read(0x1F_FC00), bus.read(0x10_0000)], [0xFF; 2]);
}

#[test]
fn accesses_to_the_video_chips_take_longer() {
    let mut system = test_rom();
    let bus = &mut system.cpu.bus;
    bus.set_high_speed(true);
    let mut time = |address| {
        let start = bus.clock;
        bus.read(address);
        (bus.clock - start) / 3
    };
    assert_eq!(time(0x00_0000), 1);
    assert_eq!(time(0x1F_E000), 2);
    assert_eq!(time(0x1F_E404), 2);
    assert_eq!(time(0x1F_F000), 1);
}

#[test]
fn debugger() {
    let mut system = test_rom();
    run(&mut system, 6);
    let state = system.get_cpu_state();
    assert!((0xE000..=0xFFFF).contains(&state.pc));
    let instruction = system.disassemble_instruction(0xE000).unwrap();
    assert!(instruction.mnemonic.contains("SEI"), "{instruction:?}");
    assert_eq!(system.read_memory(0xFFFE, 9).unwrap(), [0x00, 0xE0]);
    assert_eq!(system.read_memory(0x1_0000, 1), None);
    assert_eq!(system.get_memory_regions().len(), 8);
    let info = system.debug_info();
    assert_eq!(info.card_size, Some(0x2000));
    assert_eq!(info.vdcs[0].registers[6], 160 + 64);

    system.set_instruction_tracing(true);
    run(&mut system, 1);
    assert!(!system.get_instruction_tracer().get_history().is_empty());
}

// --- CD-ROM² ---

const CD_CARD: &[u8] = include_bytes!("../../../../test_roms/pcengine/cd/card.pce");
const FULL_GREEN: u32 = 0xFF00_FF00;
const FULL_BLUE: u32 = 0xFF00_00FF;
const YELLOW: u32 = 0xFFFF_FF00;

/// The program on the test disc has started.
fn cd_system() -> PcEngineSystem {
    let mut system = PcEngineSystem::new();
    system.insert_disc(crate::cd::tests::disc());
    system.mount("bios", CD_CARD).unwrap();
    system
}

fn color(system: &mut PcEngineSystem, frames: usize) -> u32 {
    let frame = run(system, frames);
    let first = frame.pixels[0];
    assert!(frame.pixels.iter().all(|&pixel| pixel == first));
    first
}

/// The sound of a quarter of a second on both sides
fn listen(system: &mut PcEngineSystem) -> [Vec<i16>; 2] {
    system.get_audio_samples(10_000);
    let mut samples = Vec::new();
    for _ in 0..15 {
        system.step_frame().unwrap();
        samples.extend(system.get_audio_samples(735));
    }
    [0, 1].map(|side| samples.iter().skip(side).step_by(2).copied().collect())
}

#[test]
fn starts_from_a_disc() {
    use crate::cd::tests::{ADPCM_TONE, CD_TONE};
    let mut system = cd_system();
    assert_eq!(color(&mut system, 20), BLACK);
    assert_eq!(color(&mut system, 100), FULL_GREEN);

    // Sampled sound, and the interrupt at its end
    system.set_buttons(0, buttons::II);
    assert_eq!(color(&mut system, 3), YELLOW);
    system.set_buttons(0, 0);
    let [left, right] = listen(&mut system);
    assert_eq!(left, right);
    assert_tone(&left, 1, 44_100, ADPCM_TONE);
    assert_eq!(color(&mut system, 20), FULL_GREEN);

    // The CD
    system.set_buttons(0, buttons::I);
    run(&mut system, 20);
    system.set_buttons(0, 0);
    assert_eq!(color(&mut system, 10), FULL_BLUE);
    let [left, right] = listen(&mut system);
    assert_tone(&left, 1, 44_100, CD_TONE);
    assert_tone(&right, 1, 44_100, CD_TONE * 2.0);
    system.set_buttons(0, buttons::RUN);
    assert_eq!(color(&mut system, 30), FULL_GREEN);
    let [left, _] = listen(&mut system);
    assert!(left.iter().all(|val| val.abs() < 10));
}

#[test]
fn save_states_with_a_disc() {
    // While the disc is read, and while the CD plays
    for frames in [40, 160] {
        let mut original = cd_system();
        run(&mut original, 100.min(frames));
        original.set_buttons(0, buttons::I);
        if frames > 100 {
            run(&mut original, frames - 100);
        }
        original.set_buttons(0, 0);
        original.get_audio_samples(4410);
        let mut other = cd_system();
        run(&mut other, 7);
        check_save_state(&mut original, &mut other, 8, play).unwrap();
        // A console without the unit, or with less memory
        let state = original.save_state();
        assert!(test_rom().load_state(&state).is_err());
        other.set_cd_memory(CdMemory::SuperCdRom);
        assert!(other.load_state(&state).is_err());
        assert!(other.load_state(&test_rom().save_state()).is_err());
    }
}

#[test]
fn reset_with_a_disc() {
    check_reset(cd_system, 60, 4, play).unwrap();
}

#[test]
fn a_disc_is_changed_while_the_console_is_on() {
    let mut system = cd_system();
    assert_eq!(color(&mut system, 120), FULL_GREEN);
    system.cpu.bus.write(0x68 << 13, 0x5A);
    let cycles = system.get_total_cycles();
    system.unmount("disc").unwrap();
    assert!(!system.is_mounted("disc"));
    assert!(system.mount_points().iter().all(|mount| !mount.required));
    assert_eq!(color(&mut system, 10), FULL_GREEN);
    system.insert_disc(crate::cd::tests::disc());
    assert_eq!(system.cpu.bus.read(0x68 << 13), 0x5A);
    assert!(system.get_total_cycles() > cycles);

    // The new one plays
    system.set_buttons(0, buttons::I);
    run(&mut system, 20);
    system.set_buttons(0, 0);
    assert_eq!(color(&mut system, 10), FULL_BLUE);

    // Another disc in its place is another game
    system.insert_disc(crate::cd::tests::disc());
    assert_ne!(system.cpu.bus.read(0x68 << 13), 0x5A);
}

#[test]
fn save_files_of_discs() {
    check_save_file(cd_system, |system, val| {
        let bus = &mut system.cpu.bus;
        bus.write(0x1F_F807, 0x80);
        bus.write(0x1E_E010, val);
        bus.read(0x1F_F803);
    })
    .unwrap();
}

#[test]
fn what_is_in_the_slot() {
    let required = |system: &PcEngineSystem| {
        let mounts = system.mount_points();
        let required = mounts.into_iter().filter(|mount| mount.required);
        required.map(|mount| mount.id).collect::<Vec<_>>()
    };
    let mut system = PcEngineSystem::new();
    let has_unit = |system: &PcEngineSystem| system.cpu.bus.peek(0x1F_F000) & 0x80 == 0;
    assert_eq!(required(&system), ["Cartridge"]);
    assert!(!has_unit(&system));
    system.insert_disc(crate::cd::tests::disc());
    assert_eq!(required(&system), ["disc", "bios"]);
    assert!(has_unit(&system) && !system.is_mounted("bios"));
    system.mount("bios", CD_CARD).unwrap();
    let bus = &mut system.cpu.bus;
    for page in [0x68, 0x7F, 0x80, 0x87] {
        bus.write(page << 13, page as u8);
        assert_eq!(bus.read(page << 13), page as u8);
    }
    assert_eq!(bus.read(0x1F_F8C1), 0xAA);
    assert_eq!(system.debug_info().card_size, Some(0x2000));

    // A game on a card goes before the system card, and has all pages for itself.
    system.mount("Cartridge", TEST_ROM).unwrap();
    assert_eq!(required(&system), ["Cartridge"]);
    assert_eq!(system.cpu.bus.read(0x68 << 13), TEST_ROM[0]);
    assert!(has_unit(&system));
    system.unmount("Cartridge").unwrap();
    assert!(system.is_mounted("bios") && !system.is_mounted("Cartridge"));
    assert_eq!(system.cpu.bus.read(0), CD_CARD[0]);
    system.unmount("disc").unwrap();
    system.unmount("bios").unwrap();
    assert!(!has_unit(&system) && !system.is_mounted("disc"));

    // An image without a CUE sheet
    system.mount("disc", &[0; 2048 * 20]).unwrap();
    assert!(system.is_mounted("disc"));
}

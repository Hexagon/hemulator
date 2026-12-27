use crate::{buttons, MegaDriveSystem, Region, SAVE_RAM};
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::debug::Debugger;
use emu_core::state_check::check_save_state;
use emu_core::types::Frame;
use emu_core::System;

const TEST_ROM: &[u8] = include_bytes!("../../../../test_roms/megadrive/test.md");
/// The result of the test ROM when everything works
const ALL_CHECKS: u16 = 0xFF;
/// Colours of the test ROM
const YELLOW: u32 = 0xFFFF_FF90;
const DARK_RED: u32 = 0xFF90_0000;

fn run(system: &mut MegaDriveSystem, frames: usize) -> Frame {
    let frame = system.step_frame().unwrap();
    (1..frames).fold(frame, |_, _| system.step_frame().unwrap())
}

fn with_test_rom() -> MegaDriveSystem {
    let mut system = MegaDriveSystem::new();
    system.mount("cartridge", TEST_ROM).unwrap();
    run(&mut system, 10);
    system
}

fn results(system: &MegaDriveSystem) -> u16 {
    let bytes = system.read_memory(0xFF_0000, 2).unwrap();
    u16::from_be_bytes([bytes[0], bytes[1]])
}

/// First pixel of the upper sprite
fn sprite_position(frame: &Frame) -> (usize, usize) {
    let width = frame.width as usize;
    // The colour bars above have the same colour.
    let start = 90 * width;
    let found = frame.pixels[start..].iter().position(|&p| p == YELLOW);
    let index = start + found.expect("sprite");
    (index % width, index / width)
}

#[test]
fn smoke_graphics() {
    for region in [Region::Japan, Region::Americas, Region::Europe] {
        let mut system = with_test_rom();
        system.set_region(Some(region));
        let frame = run(&mut system, 10);
        assert_eq!(results(&system), ALL_CHECKS, "{region:?}");
        assert_eq!((frame.width, frame.height), (320, 224));
        assert_eq!(frame.pixels[320 * 40 + 200], 0xFF00_9090, "a bar");
    }
}

#[test]
fn smoke_controls() {
    let mut system = with_test_rom();
    let (x, y) = sprite_position(&run(&mut system, 1));
    system.set_buttons(0, buttons::RIGHT | buttons::UP);
    run(&mut system, 10);
    system.set_buttons(0, 0);
    let frame = run(&mut system, 2);
    assert_eq!(sprite_position(&frame), (x + 10, y - 10));

    system.set_buttons(0, buttons::START);
    let frame = run(&mut system, 2);
    assert_eq!(*frame.pixels.last().unwrap(), DARK_RED);
}

#[test]
fn smoke_sound() {
    let mut system = with_test_rom();
    let mut samples = Vec::new();
    for _ in 0..30 {
        system.step_frame().unwrap();
        samples.extend(system.get_audio_samples(735));
    }
    let left: Vec<f64> = samples.iter().step_by(2).map(|&val| val as f64).collect();
    // Strength of a tone, by comparison with a sine and a cosine
    let level = |hz: f64| {
        let step = hz * std::f64::consts::TAU / 44_100.0;
        let (sine, cosine) = left.iter().enumerate().fold((0.0, 0.0), |sum, (n, val)| {
            let (sine, cosine) = (n as f64 * step).sin_cos();
            (sum.0 + sine * val, sum.1 + cosine * val)
        });
        f64::hypot(sine, cosine) / left.len() as f64
    };
    // The PSG divides 3.58 MHz by 32 and by $FE.
    assert!(level(440.4) > 5.0 * level(600.0));
    assert!(level(440.4) > 100.0);
}

#[test]
fn save_state_continues_exactly() {
    let mut system = with_test_rom();
    let state = system.save_state();
    let expected = run(&mut system, 5);
    let expected_state = system.save_state();

    let mut other = MegaDriveSystem::new();
    other.mount("cartridge", TEST_ROM).unwrap();
    other.load_state(&state).unwrap();
    assert_eq!(run(&mut other, 5).pixels, expected.pixels);
    assert!(other.save_state() == expected_state);

    assert!(other.load_state(&serde_json::json!({})).is_err());
}

#[test]
fn save_ram_is_kept() {
    let mut system = with_test_rom();
    assert!(system.has_save_ram());
    let save = system.modified_media(SAVE_RAM).unwrap().to_vec();
    system.mark_media_saved(SAVE_RAM);
    assert!(system.modified_media(SAVE_RAM).is_none());

    // The ROM counts its starts in the first byte.
    let mut next = MegaDriveSystem::new();
    assert!(next.mount(SAVE_RAM, &save).is_err());
    next.mount("cartridge", TEST_ROM).unwrap();
    next.mount(SAVE_RAM, &save).unwrap();
    run(&mut next, 10);
    let next_save = next.modified_media(SAVE_RAM).unwrap();
    assert_eq!(next_save.len(), save.len());
    let changed: Vec<_> = (0..save.len())
        .filter(|&n| save[n] != next_save[n])
        .collect();
    assert_eq!(changed.len(), 1);
    assert_eq!(next_save[changed[0]], save[changed[0]] + 1);
}

#[test]
fn reset_starts_again_and_keeps_the_memory() {
    let mut system = with_test_rom();
    system.reset();
    run(&mut system, 10);
    assert_eq!(results(&system), ALL_CHECKS);
}

#[test]
fn stops_at_breakpoints() {
    let stop = MegaDriveSystem::breakpoint_manager_mut;
    // The instruction after STOP, which waits for the picture
    check_breakpoint(with_test_rom, stop, 0x4D2, 3).unwrap();
    // The lower half of the counter for frames
    check_data_breakpoint(with_test_rom, stop, Breakpoint::new_write(0xFF0003), 3).unwrap();
    check_data_breakpoint(with_test_rom, stop, Breakpoint::new_read(0xFFFF_0003), 3).unwrap();
}

#[test]
fn without_a_cartridge() {
    let mut system = MegaDriveSystem::new();
    let frame = run(&mut system, 2);
    assert_eq!(frame.pixels.len(), (frame.width * frame.height) as usize);
    assert!(!system.is_mounted("cartridge"));
    assert!(system.modified_media(SAVE_RAM).is_none());
    assert!(system.mount("cartridge", &[0; 4]).is_err());
}

#[test]
fn sound_goes_on_after_loading_a_state() {
    let listen = |system: &mut MegaDriveSystem, _| system.get_audio_samples(735);
    let mut system = with_test_rom();
    listen(&mut system, 0);
    let mut other = with_test_rom();
    check_save_state(&mut system, &mut other, 10, listen).unwrap();

    // A state from before the filters were saved
    let mut state = system.save_state();
    let audio = state["hardware"]["audio"].as_object_mut().unwrap();
    assert!(audio.remove("low").is_some() && audio.remove("constant").is_some());
    other.load_state(&state).unwrap();
}

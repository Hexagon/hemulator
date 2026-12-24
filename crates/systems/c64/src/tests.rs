use super::*;
use crate::vic::{FRAME_WIDTH, PALETTE};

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
fn test_rom_passes_on_every_model() {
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
fn joystick_and_keyboard() {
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
fn sound_has_the_frequency_of_the_tone() {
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
fn breakpoints_stop_inside_a_frame() {
    // Without ROMs, an Ultimax cartridge with INX, NOP, JMP $E000 at $E000
    let mut rom = vec![0; 0x2000];
    rom[..5].copy_from_slice(&[0xE8, 0xEA, 0x4C, 0x00, 0xE0]);
    rom[0x1FFC..0x1FFE].copy_from_slice(&[0x00, 0xE0]);
    let mut file = b"C64 CARTRIDGE   \0\0\0\x40\x01\x00\x00\x00\x01\x00".to_vec();
    file.resize(0x40, 0);
    file.extend(b"CHIP\0\0\x20\x10\0\0\0\0\xE0\0\x20\0");
    file.extend(rom);
    let mut system = C64System::new();
    system.mount("Cartridge", &file).unwrap();
    system.add_breakpoint(0xE001);
    system.step_frame().unwrap();
    let first = system.cpu.x;
    for n in 1..5 {
        assert_eq!(system.check_breakpoint(), Some(0xE001));
        system.step_frame().unwrap();
        assert_eq!(system.cpu.x, first.wrapping_add(n));
    }
    system.remove_breakpoint(0xE001);
    let frames = system.hardware_mut().vic.frames();
    system.step_frame().unwrap();
    assert_eq!(system.hardware_mut().vic.frames(), frames + 1);
}

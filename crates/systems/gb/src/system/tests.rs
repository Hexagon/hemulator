use super::*;
use crate::buttons;
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::state_check::check_save_state;

const RED: u32 = 0xFFFF_0000;
const BLUE: u32 = 0xFF00_00FF;
const WHITE: u32 = 0xFFFF_FFFF;

/// Builds the machine code of small test programs.
struct Program {
    rom: Vec<u8>,
    end: usize,
}

impl Program {
    /// A program for a cartridge with this type and RAM size
    fn new(is_color: bool, cartridge_type: u8, ram_size: u8) -> Self {
        let mut rom = vec![0; 0x8000];
        rom[0x100..0x104].copy_from_slice(&[0x00, 0xC3, 0x50, 0x01]); // jp $150
        rom[0x143] = if is_color { 0x80 } else { 0 };
        rom[0x147] = cartridge_type;
        rom[0x149] = ram_size;
        let mut program = Self { rom, end: 0x150 };
        program.code(&[0xF3]); // di
        program
    }

    fn code(&mut self, bytes: &[u8]) {
        self.rom[self.end..][..bytes.len()].copy_from_slice(bytes);
        self.end += bytes.len();
    }

    /// Write to a register at $FF00 and up.
    fn set(&mut self, register: u8, val: u8) {
        self.code(&[0x3E, val, 0xE0, register]);
    }

    fn turn_display_off(&mut self) {
        self.code(&[0xF0, 0x44, 0xFE, 0x91, 0x20, 0xFA]); // wait for line 145
        self.set(0x40, 0);
    }

    /// Write a byte to memory many times.
    fn fill(&mut self, address: u16, count: u8, val: u8) {
        let [low, high] = address.to_le_bytes();
        self.code(&[0x21, low, high, 0x06, count, 0x3E, val]);
        self.code(&[0x22, 0x05, 0x20, 0xFC]); // ld (hl+),a; dec b; jr nz
    }

    fn color(&mut self, register: u8, val: u16) {
        for byte in val.to_le_bytes() {
            self.set(register, byte);
        }
    }

    /// Stop here and let the interrupts work.
    fn finish(mut self) -> Vec<u8> {
        self.code(&[0xFB, 0x76, 0x00, 0x18, 0xFC]); // ei; halt; nop; jr
        self.rom
    }
}

fn run(rom: &[u8], frames: usize) -> (GbSystem, Frame) {
    let mut system = GbSystem::new();
    system.mount(CARTRIDGE, rom).unwrap();
    let frame = run_more(&mut system, frames);
    (system, frame)
}

fn run_more(system: &mut GbSystem, frames: usize) -> Frame {
    for _ in 1..frames {
        system.step_frame().unwrap();
    }
    system.step_frame().unwrap()
}

fn pixel(frame: &Frame, x: usize, y: usize) -> u32 {
    frame.pixels[y * ppu::WIDTH + x]
}

/// The pattern of the test ROMs, which write 18 rows of 20 tiles without a gap
fn is_dark(x: usize, y: usize) -> bool {
    let tile = y / 8 * 32 + x / 8;
    tile < 18 * 20 && (tile / 20 + tile % 20) % 2 == 1
}

#[test]
fn smoke_graphics() {
    let rom = include_bytes!("../../../../../test_roms/gb/test.gb");
    let (system, frame) = run(rom, 10);
    assert_eq!(system.model(), Model::Dmg);
    for y in 0..ppu::HEIGHT {
        for x in 0..ppu::WIDTH {
            let expected = if is_dark(x, y) { 0xFF55_5555 } else { WHITE };
            assert_eq!(pixel(&frame, x, y), expected, "{x}, {y}");
        }
    }
}

#[test]
fn test_rom_for_the_color_model_runs() {
    let rom = include_bytes!("../../../../../test_roms/gbc/test.gbc");
    let (mut system, frame) = run(rom, 10);
    assert_eq!(system.model(), Model::Cgb);
    for y in 0..ppu::HEIGHT {
        for x in 0..ppu::WIDTH {
            let expected = if is_dark(x, y) { BLUE } else { WHITE };
            assert_eq!(pixel(&frame, x, y), expected, "{x}, {y}");
        }
    }
    system.set_model(Some(Model::Dmg));
    assert_eq!(system.model(), Model::Dmg);
    let frame = run_more(&mut system, 10);
    assert_eq!(pixel(&frame, 8, 0), 0xFF00_0000);
}

/// As the boot ROM leaves it; the values for old games are from the test
/// boot_hwio-C of Mooneye.
#[test]
fn palette_address_counts_up_from_the_start() {
    for (is_color, background, objects) in [(true, 0xC0, 0x40), (false, 0xC8, 0xD0)] {
        let mut system = GbSystem::new();
        system.set_model(Some(Model::Cgb));
        let rom = Program::new(is_color, 0, 0).finish();
        system.mount(CARTRIDGE, &rom).unwrap();
        let read = |address| system.cpu.memory.ppu.read_register(address);
        assert_eq!((read(0x68), read(0x6A)), (background, objects));
    }

    let mut program = Program::new(true, 0, 0);
    program.turn_display_off();
    program.color(0x69, 0x001F);
    program.set(0x40, 0x91);
    let (_, frame) = run(&program.finish(), 10);
    assert_eq!(pixel(&frame, 0, 0), RED);
}

/// Double speed, DMA to VRAM, colours and an interrupt in the middle of the
/// picture
fn split_screen() -> Vec<u8> {
    let mut program = Program::new(true, 0, 0);
    // STAT interrupt: the background becomes blue.
    let mut handler = Program::new(true, 0, 0);
    handler.end = 0x48;
    handler.code(&[0xC3, 0x00, 0x10]);
    handler.end = 0x1000;
    handler.set(0x68, 0x82);
    handler.color(0x69, 0x7C00);
    handler.code(&[0xD9]); // reti
                           // Vertical blanking: it is red again.
    handler.end = 0x40;
    handler.code(&[0xC3, 0x00, 0x11]);
    handler.end = 0x1100;
    handler.set(0x68, 0x82);
    handler.color(0x69, 0x001F);
    handler.code(&[0xD9]);
    program.rom[..0x100].copy_from_slice(&handler.rom[..0x100]);
    program.rom[0x1000..0x1200].copy_from_slice(&handler.rom[0x1000..0x1200]);
    // A tile with the first colour
    for row in program.rom[0x4000..0x4010].chunks_mut(2) {
        row[0] = 0xFF;
    }

    program.turn_display_off();
    program.set(0x4D, 1);
    program.code(&[0x10, 0x00]); // stop
    for (register, val) in [(0x51, 0x40), (0x52, 0), (0x53, 0), (0x54, 0), (0x55, 0)] {
        program.set(register, val);
    }
    for block in 0..4 {
        program.fill(0x9800 + block * 0x100, 0, 0);
    }
    program.set(0x45, 72);
    program.set(0x41, 0x40);
    program.set(0x0F, 0);
    program.set(0xFF, 0x03);
    program.set(0x40, 0x91);
    program.finish()
}

#[test]
fn color_model_splits_the_screen_at_double_speed() {
    let (mut system, frame) = run(&split_screen(), 10);
    assert_eq!(pixel(&frame, 0, 0), RED);
    assert_eq!(pixel(&frame, 159, 71), RED);
    assert_eq!(pixel(&frame, 159, 73), BLUE);
    assert_eq!(pixel(&frame, 0, 143), BLUE);

    // The timer runs twice as fast as the picture.
    let before = system.cpu.memory.timer.counter;
    let clock = system.cpu.memory.clock;
    system.step_frame().unwrap();
    let dots = (system.cpu.memory.clock - clock) as u16;
    let passed = system.cpu.memory.timer.counter.wrapping_sub(before);
    assert_eq!(passed, dots.wrapping_mul(2));
    assert!(system.cpu.memory.clock - clock > ppu::FRAME_DOTS - 100);
}

#[test]
fn window_and_objects_cover_the_background() {
    let mut program = Program::new(false, 0, 0);
    program.turn_display_off();
    program.fill(0x8000, 16, 0x00);
    program.fill(0x8010, 16, 0xFF);
    for block in 0..8 {
        program.fill(0x9800 + block * 0x100, 0, (block >= 4) as u8);
    }
    program.fill(0xFE00, 160, 0);
    for (n, val) in [16 + 20, 8 + 30, 1, 0].into_iter().enumerate() {
        program.fill(0xFE00 + n as u16, 1, val);
    }
    program.set(0x47, 0b0100_0000); // the window is light grey
    program.set(0x48, 0b1100_0000); // the object is black
    program.set(0x4A, 100);
    program.set(0x4B, 7 + 80);
    program.set(0x40, 0xF3);
    let (_, frame) = run(&program.finish(), 10);
    for y in 0..ppu::HEIGHT {
        for x in 0..ppu::WIDTH {
            let expected = if (30..38).contains(&x) && (20..28).contains(&y) {
                0xFF00_0000
            } else if x >= 80 && y >= 100 {
                0xFFAA_AAAA
            } else {
                WHITE
            };
            assert_eq!(pixel(&frame, x, y), expected, "{x}, {y}");
        }
    }
}

#[test]
fn state_continues_at_the_same_place() {
    let rom = split_screen();
    let (mut system, _) = run(&rom, 5);
    let (mut other, _) = run(&rom, 1);
    check_save_state(&mut system, &mut other, 3, |_, _| ()).unwrap();

    // A state from before the pictures were saved
    let mut state = system.save_state();
    let ppu = state["bus"]["ppu"].as_object_mut().unwrap();
    assert!(ppu.remove("drawn").is_some() && ppu.remove("picture").is_some());
    other.load_state(&state).unwrap();
    assert!(run_more(&mut other, 3).pixels == run_more(&mut system, 3).pixels);

    let rom = Program::new(false, 0x13, 3).finish();
    assert!(run(&rom, 1).0.load_state(&state).is_err());
    assert!(other.load_state(&serde_json::json!({})).is_err());
}

/// Adds one to the first byte of the save RAM.
fn counter_cartridge() -> Vec<u8> {
    let mut program = Program::new(false, 0x03, 2); // MBC1 with RAM and battery
    program.code(&[0x3E, 0x0A, 0xEA, 0x00, 0x00]); // turn the RAM on
    program.code(&[0x21, 0x00, 0xA0, 0x34]); // inc ($A000)
    program.finish()
}

#[test]
fn save_ram_survives() {
    let rom = counter_cartridge();
    let (mut system, _) = run(&rom, 2);
    assert!(system.can_save());
    let save = system.modified_media(SAVE_RAM).unwrap().to_vec();
    assert_eq!(save.len(), 0x2000);
    system.mark_media_saved(SAVE_RAM);
    assert!(system.modified_media(SAVE_RAM).is_none());

    let mut next = GbSystem::new();
    next.mount(CARTRIDGE, &rom).unwrap();
    next.mount(SAVE_RAM, &save).unwrap();
    run_more(&mut next, 2);
    let count = next.modified_media(SAVE_RAM).unwrap()[0];
    assert_eq!(count, save[0].wrapping_add(1));
    // The battery keeps it when the console is turned off.
    next.reset();
    run_more(&mut next, 2);
    assert_eq!(
        next.modified_media(SAVE_RAM).unwrap()[0],
        count.wrapping_add(1)
    );
}

#[test]
fn smoke_controls() {
    let mut program = Program::new(false, 0, 0);
    let start = program.end as u16;
    for (select, address) in [(0x20, 0x00), (0x10, 0x01)] {
        program.set(0x00, select);
        program.code(&[0xF0, 0x00, 0xEA, address, 0xC0]); // to $C000 or $C001
    }
    let [low, high] = start.to_le_bytes();
    program.code(&[0xC3, low, high]);
    let (mut system, _) = run(&program.finish(), 2);
    let read = |system: &GbSystem| {
        let bytes = system.read_memory(0xC000, 2).unwrap();
        (!bytes[0] & 15, !bytes[1] & 15)
    };
    assert_eq!(read(&system), (0, 0));
    system.set_buttons(buttons::RIGHT | buttons::DOWN | buttons::B | buttons::START);
    system.step_frame().unwrap();
    assert_eq!(read(&system), (0b1001, 0b1010));
}

/// A steady tone on both sides
fn tone() -> Vec<u8> {
    let mut program = Program::new(false, 0, 0);
    // 131072 / (2048 - 1792) = 512 Hz on both sides
    for (register, val) in [
        (0x26, 0x80),
        (0x24, 0x77),
        (0x25, 0x22),
        (0x16, 0x80),
        (0x17, 0xF0),
        (0x18, 0x00),
        (0x19, 0x87),
    ] {
        program.set(register, val);
    }
    program.finish()
}

#[test]
fn smoke_sound() {
    let (mut system, _) = run(&tone(), 10);
    system.get_audio_samples(7383);
    run_more(&mut system, 10);
    let samples = system.get_audio_samples(7383);
    assert_eq!(samples.len(), 14_766);
    let left: Vec<i16> = samples.iter().copied().step_by(2).collect();
    let rises = left.windows(2).filter(|w| w[0] <= 0 && w[1] > 0).count();
    let hertz = rises as f64 * 44_100.0 / left.len() as f64;
    assert!((hertz - 512.0).abs() < 15.0, "{hertz}");

    system.set_audio_channel_mask([true, false, true, true]);
    run_more(&mut system, 20);
    system.get_audio_samples(14_000);
    run_more(&mut system, 5);
    let samples = system.get_audio_samples(3000);
    assert!(samples.iter().all(|val| val.abs() < 300));
}

#[test]
fn sound_goes_on_after_loading_a_state() {
    let listen = |system: &mut GbSystem, _| system.get_audio_samples(738);
    let (mut system, _) = run(&tone(), 10);
    listen(&mut system, 0);
    let (mut other, _) = run(&tone(), 1);
    check_save_state(&mut system, &mut other, 10, listen).unwrap();

    // A state from before the capacitors were saved
    let mut state = system.save_state();
    let apu = state["bus"]["apu"].as_object_mut().unwrap();
    assert!(apu.remove("charge").is_some());
    other.load_state(&state).unwrap();
}

#[test]
fn boot_rom_runs_first() {
    let mut system = GbSystem::new();
    assert!(system.mount(BOOT_ROM_DMG, &[0; 100]).is_err());
    // It turns itself off at its end.
    let mut boot_rom = [0; 0x100];
    boot_rom[..4].copy_from_slice(&[0x31, 0x34, 0x12, 0xC3]); // ld sp,$1234; jp $FC
    boot_rom[4] = 0xFC;
    boot_rom[0xFC..].copy_from_slice(&[0x3E, 0x01, 0xE0, 0x50]);
    system.mount(BOOT_ROM_DMG, &boot_rom).unwrap();
    let rom = Program::new(false, 0, 0).finish();
    system.mount(CARTRIDGE, &rom).unwrap();
    assert_eq!(system.debug_info().pc, 0);
    system.step_frame().unwrap();
    assert_eq!(system.debug_info().sp, 0x1234);
    assert!(system.debug_info().pc >= 0x150);
    assert!(!system.cpu.memory.is_boot_rom_mapped);
}

#[test]
fn stops_at_breakpoints() {
    // loop: ldh a,[$FF00]; ld [$C000],a; jp loop
    let mut program = Program::new(false, 0, 0);
    let start = program.end as u16;
    let [low, high] = start.to_le_bytes();
    program.code(&[0xF0, 0x00, 0xEA, 0x00, 0xC0, 0xC3, low, high]);
    let rom = program.finish();
    let stop = GbSystem::breakpoint_manager_mut;
    check_breakpoint(|| run(&rom, 2).0, stop, start as u32 + 2, 5).unwrap();
    check_data_breakpoint(|| run(&rom, 2).0, stop, Breakpoint::new_read(0xFF00), 5).unwrap();
    check_data_breakpoint(|| run(&rom, 2).0, stop, Breakpoint::new_write(0xC000), 5).unwrap();
}

/// HALT with interrupts off goes on with the next instruction when there is one.
#[test]
fn stops_after_halt() {
    // loop: halt; inc b; xor a; ldh [$FF0F],a; jp loop
    let mut program = Program::new(false, 0, 0);
    program.set(0xFF, 1); // vertical blanking
    program.set(0x40, 0x80); // display on
    let start = program.end as u16;
    let [low, high] = start.to_le_bytes();
    program.code(&[0x76, 0x04, 0xAF, 0xE0, 0x0F, 0xC3, low, high]);
    let rom = program.finish();
    let stop = GbSystem::breakpoint_manager_mut;
    check_breakpoint(|| run(&rom, 2).0, stop, start as u32 + 1, 5).unwrap();

    let (mut system, _) = run(&rom, 2);
    system.add_breakpoint(start as u32 + 1);
    let mut stops = 0;
    for _ in 0..20 {
        system.step_frame().unwrap();
        stops += system.check_breakpoint().is_some() as usize;
    }
    assert_eq!(stops, 10, "one in each picture");
}

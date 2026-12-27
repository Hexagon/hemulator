use super::*;
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;

/// Start a program with a certain interpreter
fn machine(mode: Chip8Mode, program: &[u16]) -> Chip8System {
    let mut system = Chip8System::new_with_mode(mode);
    system.mount("Program", &bytes(program)).unwrap();
    system
}

fn bytes(program: &[u16]) -> Vec<u8> {
    program.iter().flat_map(|op| op.to_be_bytes()).collect()
}

fn run(mode: Chip8Mode, program: &[u16]) -> Chip8System {
    let mut system = machine(mode, program);
    for _ in program {
        system.execute_instruction();
    }
    system
}

fn lit(system: &Chip8System, plane: usize) -> Vec<(usize, usize)> {
    let width = system.display.size().0;
    let pixels = system.display.plane(plane).iter().enumerate();
    pixels
        .filter(|(_, &lit)| lit)
        .map(|(i, _)| (i % width, i / width))
        .collect()
}

#[test]
fn programs_are_checked() {
    let mut system = Chip8System::new();
    assert!(matches!(system.step_frame(), Err(Chip8Error::NoProgram)));
    assert!(system.mount("Other", &[0, 0xE0]).is_err());
    assert!(matches!(
        system.mount("Program", &[0; 0x10000]),
        Err(Chip8Error::ProgramTooLarge { max: 0xFE00, .. })
    ));
    assert!(matches!(
        system.mount("Program", &[0x00, 0x11]),
        Err(Chip8Error::MegaChip)
    ));
    assert!(!system.is_mounted("Program"));
    system.mount("Program", &[0; 0xFE00]).unwrap();
    assert_eq!(system.mode(), Chip8Mode::XoChip);
    // Too large for the choice: nothing changes
    assert!(system.set_mode(Some(Chip8Mode::Chip8)).is_err());
    system.reset();
    assert_eq!(system.mode(), Chip8Mode::XoChip);
    system.unmount("Program").unwrap();
    assert!(!system.is_mounted("Program"));
}

#[test]
fn arithmetic_and_flags() {
    use Chip8Mode::{Chip8, ModernChip8, SuperChip};
    let v = |mode, program: &[u16]| run(mode, program).v;
    assert_eq!(v(Chip8, &[0x61FE, 0x7105])[1], 3);
    let vf_untouched = v(Chip8, &[0x6F07, 0x61FE, 0x7105])[0xF];
    assert_eq!(vf_untouched, 7);
    // Sum, difference, reversed difference
    let results = |op| {
        let v = v(Chip8, &[0x61F0, 0x6220, op]);
        (v[1], v[0xF])
    };
    assert_eq!(results(0x8124), (0x10, 1));
    assert_eq!(results(0x8125), (0xD0, 1));
    assert_eq!(results(0x8127), (0x30, 0));
    // Equal values do not borrow
    assert_eq!(v(Chip8, &[0x6105, 0x6205, 0x8125])[0xF], 1);
    // The flag wins when the result goes to VF
    assert_eq!(v(Chip8, &[0x6FF0, 0x6220, 0x8F24])[0xF], 1);
    assert_eq!(v(Chip8, &[0x6203, 0x8F26])[0xF], 1);
    // Shifts take VY, or VX on the calculators
    assert_eq!(v(Chip8, &[0x6181, 0x6204, 0x8126])[1], 2);
    assert_eq!(v(SuperChip, &[0x6181, 0x6204, 0x8126])[1], 0x40);
    assert_eq!(v(SuperChip, &[0x6181, 0x6204, 0x812E])[0xF], 1);
    // Logic clears VF on the COSMAC VIP
    assert_eq!(v(Chip8, &[0x6F07, 0x8121])[0xF], 0);
    assert_eq!(v(ModernChip8, &[0x6F07, 0x8121])[0xF], 7);
}

#[test]
fn memory_instructions_move_the_index() {
    let i = |mode, op| run(mode, &[0xA300, op]).i;
    for op in [0xF355, 0xF365] {
        assert_eq!(i(Chip8Mode::Chip8, op), 0x304);
        assert_eq!(i(Chip8Mode::Chip48, op), 0x303);
        assert_eq!(i(Chip8Mode::SuperChip, op), 0x300);
    }
    let system = run(Chip8Mode::Chip8, &[0x60FE, 0xA300, 0xF033]);
    assert_eq!(system.memory[0x300..0x303], [2, 5, 4]);
}

#[test]
fn jumps_with_an_offset() {
    let pc = |mode| run(mode, &[0x6010, 0x6320, 0xB300]).pc;
    assert_eq!(pc(Chip8Mode::Chip8), 0x310);
    assert_eq!(pc(Chip8Mode::SuperChip), 0x320);
}

#[test]
fn drawing_waits_for_the_next_frame() {
    let program = [0xD005, 0x7101, 0x1200];
    let rounds = |mode| {
        let mut system = machine(mode, &program);
        for _ in 0..10 {
            system.step_frame().unwrap();
        }
        system.v[1]
    };
    assert_eq!(rounds(Chip8Mode::Chip8), 9);
    assert_eq!(rounds(Chip8Mode::ModernChip8), 40);
}

#[test]
fn xo_chip_instructions() {
    // Registers in both directions; I stays
    let store = [0x6101, 0x6202, 0x6303, 0xA300];
    let system = run(Chip8Mode::XoChip, &[&store[..], &[0x5132, 0x5673]].concat());
    assert_eq!((system.v[6], system.v[7]), (1, 2));
    assert_eq!(system.i, 0x300);
    let system = run(Chip8Mode::XoChip, &[&store[..], &[0x5312]].concat());
    assert_eq!(system.memory[0x300..0x303], [3, 2, 1]);

    // A long address, and skips over it
    let system = run(Chip8Mode::XoChip, &[0x3000, 0xF000, 0x1234, 0x6105]);
    assert_eq!((system.i, system.v[1]), (0, 5));
    let mut system = machine(Chip8Mode::XoChip, &[0xF000, 0x1234]);
    system.execute_instruction();
    assert_eq!((system.i, system.pc), (0x1234, 0x204));
}

#[test]
fn planes_are_changed_one_by_one() {
    // Digit 1 from two different sprites: the second plane gets what follows
    let mut system = machine(
        Chip8Mode::XoChip,
        &[0xF301, 0xA20C, 0xD011, 0xF201, 0x00D1, 0x00E0, 0x8040],
    );
    for _ in 0..3 {
        system.execute_instruction();
    }
    assert_eq!(lit(&system, 0), [(0, 0)]);
    assert_eq!(lit(&system, 1), [(1, 0)]);
    let picture = system.picture();
    assert_eq!(picture.pixels[..3], [COLORS[1], COLORS[2], COLORS[0]]);
    // Scrolling and clearing the second plane only
    system.execute_instruction();
    system.execute_instruction();
    assert_eq!(lit(&system, 0), [(0, 0)]);
    assert!(lit(&system, 1).is_empty());
}

#[test]
fn big_sprites_and_digits() {
    let count = |mode, program: &[u16]| lit(&run(mode, program), 0).len();
    let solid = [0x60FF, 0x61FF, 0x62FF, 0x63FF, 0xA300, 0xF355];
    let drawing = |high_res: &[u16]| [&solid[..], &[0xA300], high_res, &[0xD450]].concat();
    // Four bytes are two rows of 16 pixels, or four of 8
    assert_eq!(count(Chip8Mode::SuperChip, &drawing(&[0x00FF])), 32);
    assert_eq!(count(Chip8Mode::SuperChip, &drawing(&[])), 32);
    assert_eq!(count(Chip8Mode::Chip8, &drawing(&[])), 0);
    // All big digits exist and differ
    let digit = |n: u16| {
        lit(
            &run(Chip8Mode::XoChip, &[0x6000 + n, 0xF030, 0x6000, 0xD11A]),
            0,
        )
    };
    for n in 0..16 {
        assert!(!digit(n).is_empty());
        assert!((0..n).all(|other| digit(other) != digit(n)), "{n:X}");
    }
}

#[test]
fn collisions() {
    let twice = [0xA200, 0xD001, 0xD001];
    assert_eq!(run(Chip8Mode::Chip8, &twice).v[0xF], 1);
    // SUPER-CHIP 1.1 counts rows, and those below the screen
    let rows = [0x00FF, 0x613E, 0xA000, 0xD015, 0xD015];
    assert_eq!(run(Chip8Mode::SuperChip11, &rows).v[0xF], 5);
    assert_eq!(run(Chip8Mode::SuperChip, &rows).v[0xF], 1);
}

#[test]
fn super_chip_11_scrolls_by_half_pixels() {
    // The top of a 0 in the low resolution, moved down by a pixel and a half and right by two
    let code = [0xA000, 0xD001, 0x00C3, 0x00FB];
    let system = run(Chip8Mode::SuperChip11, &code);
    assert!(!system.is_high_res());
    assert_eq!(system.display.size(), HIGH_RES);
    let pixels = lit(&system, 0);
    let rows = pixels.iter().map(|&(_, y)| y);
    assert_eq!((rows.clone().min(), rows.max()), (Some(3), Some(4)));
    assert_eq!(pixels.iter().map(|&(x, _)| x).min(), Some(4));

    // The picture stays when the resolution changes, unlike in the usual version
    let shown = |mode| lit(&run(mode, &[0xA000, 0xD001, 0x00FF]), 0).len();
    assert!(shown(Chip8Mode::SuperChip11) > 0);
    assert_eq!(shown(Chip8Mode::SuperChip), 0);

    // The state of an older version has the small picture
    let mut state = run(Chip8Mode::SuperChip, &[0xA000, 0xD001]).save_state();
    state["machine"]["mode"] = "SuperChip11".into();
    let display = state["machine"]["display"].as_object_mut().unwrap();
    display.remove("pixel_size").unwrap();
    let mut system = machine(Chip8Mode::SuperChip11, &[0x1200]);
    system.load_state(&state).unwrap();
    assert_eq!(system.display.size(), HIGH_RES);
    assert!(!system.is_high_res());
}

#[test]
fn smoke_controls() {
    let mut system = machine(Chip8Mode::Chip8, &[0xF30A, 0x6401, 0x1204]);
    let mut frame = |down| {
        system.set_key(0xB, down);
        system.step_frame().unwrap();
        (system.v[3], system.v[4])
    };
    assert_eq!(frame(false), (0, 0));
    assert_eq!(frame(false), (0, 0));
    assert_eq!(frame(true), (0, 0), "until the key is released");
    assert_eq!(frame(true), (0, 0));
    assert_eq!(frame(false), (0xB, 1));
}

#[test]
fn smoke_sound() {
    let mut system = machine(Chip8Mode::Chip8, &[0x6003, 0xF018, 0x1204]);
    let heard = (0..6).map(|_| {
        system.step_frame().unwrap();
        system.get_audio_samples(735).iter().any(|&s| s != 0)
    });
    assert!(heard.eq([true, true, true, false, false, false]));
}

#[test]
fn random_numbers_differ() {
    let mut program = vec![0xC0FF; 256];
    program.push(0x1200);
    let mut system = machine(Chip8Mode::Chip8, &program);
    let mut seen = [false; 256];
    for _ in 0..4096 {
        system.execute_instruction();
        seen[system.v[0] as usize] = true;
    }
    assert!(seen.iter().filter(|&&seen| seen).count() > 250);
}

#[test]
fn programs_end() {
    let mut system = machine(Chip8Mode::SuperChip, &[0x00FD, 0x6001]);
    for _ in 0..3 {
        system.step_frame().unwrap();
    }
    assert_eq!(system.v[0], 0);
}

#[test]
fn an_interpreter_is_found() {
    let started = |program: &[u16]| {
        let mut system = Chip8System::new();
        system.mount("Program", &bytes(program)).unwrap();
        system
    };
    assert_eq!(started(&[0x00E0, 0x1202]).mode(), Chip8Mode::Chip8);
    let system = started(&[0x00FF, 0x1202]);
    assert_eq!(system.mode(), Chip8Mode::SuperChip);
    assert_eq!(
        system.display.size(),
        LOW_RES,
        "until the program changes it"
    );

    // An extension that could not be seen: V0 decides where to go
    let mut system = started(&[0x6004, 0xB202, 0x0000, 0xF000, 0x1234, 0x120A]);
    assert_eq!(system.mode(), Chip8Mode::Chip8);
    system.step_frame().unwrap();
    assert_eq!((system.mode(), system.i), (Chip8Mode::XoChip, 0x1234));
    assert_eq!(system.speed(), Chip8Mode::XoChip.default_speed());

    // Not if the user chose the interpreter
    let mut system = run(Chip8Mode::Chip8, &[0x00FF]);
    assert_eq!(system.display.size(), LOW_RES);
    system.set_mode(None).unwrap();
    assert_eq!(system.mode(), Chip8Mode::SuperChip);
}

#[test]
fn two_pages_on_the_cosmac_vip() {
    let mut program = vec![0u16; 0x100];
    program[0] = 0x1260;
    program[0x30] = 0x6101; // At $260
    program[0x60] = 0x6202; // At $2C0
    let entered = |program: &[u16]| {
        let mut system = Chip8System::new();
        system.mount("Program", &bytes(program)).unwrap();
        assert_eq!(system.display.size(), (64, 64));
        system.execute_instruction();
        system.pc
    };
    assert_eq!(entered(&program), 0x260);
    program[0x30] = 0x02AC;
    assert_eq!(entered(&program), 0x2C0);
}

#[test]
fn speed_can_be_chosen() {
    let mut system = machine(Chip8Mode::ModernChip8, &[0x7001, 0x1200]);
    assert_eq!(system.speed(), 12);
    system.set_speed(Some(100));
    system.step_frame().unwrap();
    assert_eq!(system.v[0], 50);
    system.reset();
    assert_eq!((system.speed(), system.v[0]), (100, 0));
    system.set_speed(None);
    assert_eq!(system.speed(), 12);
}

/// Random sprites in random places, a timer, and a wait for a key: V0-V2
/// random, I = a digit, draw, count in V3, store registers at $400, sound,
/// and every 256 rounds a key press.
const PROGRAM: [u8; 24] = [
    0xC0, 0x3F, 0xC1, 0x1F, 0xC2, 0x0F, // V0, V1, V2 = random
    0xF2, 0x29, 0xD0, 0x15, // I = digit V2, draw at V0, V1
    0x73, 0x01, 0xA4, 0x00, 0xF3, 0x55, // V3 += 1, store V0-V3
    0xF3, 0x18, 0x43, 0x00, 0xF4, 0x0A, // sound = V3, if V3 == 0 wait for a key
    0x12, 0x00, // start again
];

fn press_and_listen(system: &mut Chip8System, frame: usize) -> Vec<i16> {
    system.set_key(5, frame % 7 == 3);
    system.get_audio_samples(735)
}

#[test]
fn save_state_continues_exactly() {
    use emu_core::state_check::check_save_state;

    for mode in Chip8Mode::ALL {
        let machine = |frames| {
            let mut system = Chip8System::new_with_mode(mode);
            system.mount("Program", &PROGRAM).unwrap();
            for frame in 0..frames {
                press_and_listen(&mut system, frame);
                system.step_frame().unwrap();
            }
            system
        };
        for frames in [5, 270] {
            let mut original = machine(frames);
            assert!(!lit(&original, 0).is_empty());
            check_save_state(&mut original, &mut machine(3), 300, press_and_listen)
                .unwrap_or_else(|e| panic!("{mode:?} at {frames}: {e}"));
            // Also into a system that is in another mode
            check_save_state(&mut original, &mut Chip8System::new(), 20, press_and_listen)
                .unwrap_or_else(|e| panic!("{mode:?} at {frames}: {e}"));
        }
    }
}

#[test]
fn reset_is_like_power_on() {
    use emu_core::state_check::check_reset;
    let new = || {
        let mut system = Chip8System::new();
        system.mount("Program", &PROGRAM).unwrap();
        system
    };
    check_reset(new, 50, 50, press_and_listen).unwrap();
}

#[test]
fn wrong_save_states_change_nothing() {
    let mut system = Chip8System::new();
    system.mount("Program", &PROGRAM).unwrap();
    system.step_frame().unwrap();
    let before = system.save_state();
    let mut broken = before.clone();
    broken["machine"]["display"]["width"] = 65.into();
    let mut random = before.clone();
    random["machine"]["random"] = 0.into();
    // The format without a version number
    let old = serde_json::json!({"v": [0], "pc": 0x200, "mode": 0});
    for state in [Value::Null, old, broken, random] {
        assert!(system.load_state(&state).is_err());
        assert_eq!(system.save_state(), before);
    }
}

/// Whatever a program does, the emulator must go on
#[test]
fn random_programs_never_panic() {
    let mut seed = 0x2545_F491_u32;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed >> 8) as u8
    };
    let modes = Chip8Mode::ALL.into_iter().map(Some).chain([None]);
    for mode in modes {
        for _ in 0..200 {
            let mut system = Chip8System::new();
            system.set_mode(mode).unwrap();
            let program: Vec<u8> = (0..3584).map(|_| random()).collect();
            if system.mount("Program", &program).is_err() {
                continue; // Looks like Mega-CHIP
            }
            system.i = u16::from_be_bytes([random(), random()]);
            system.pc = u16::from_be_bytes([random(), random()]);
            for frame in 0..30 {
                system.set_key(random() & 15, frame & 1 == 0);
                system.step_frame().unwrap();
                system.get_audio_samples(100);
            }
        }
    }
}

#[test]
fn memory_and_stack_wrap_around() {
    let mut system = machine(Chip8Mode::Chip8, &[0x1FFF]);
    system.memory[0xFFF] = 0x60; // LD V0, with the value from $000
    system.execute_instruction();
    system.execute_instruction();
    assert_eq!((system.v[0], system.pc), (FONT_DATA[0], 0x001));

    // Endless recursion
    let mut system = machine(Chip8Mode::Chip8, &[0x2200]);
    for _ in 0..STACK_SIZE + 1 {
        system.execute_instruction();
    }
    assert_eq!(system.sp, 1);

    // A return without a call
    let system = run(Chip8Mode::Chip8, &[0x00EE]);
    assert_eq!(system.sp as usize, STACK_SIZE - 1);
}

#[test]
fn smoke_graphics() {
    let test_rom_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../test_roms/chip8/test.ch8"
    );
    let rom_data = std::fs::read(test_rom_path).expect("Failed to read test ROM");
    let mut system = Chip8System::new();
    system.mount("Program", &rom_data).unwrap();

    // The program ends in a loop, so it can run for any time
    let mut frame = system.step_frame().unwrap();
    for _ in 1..1000 {
        frame = system.step_frame().unwrap();
        assert_eq!((frame.width, frame.height), (64, 32));
    }
    // The digits 0 at (10, 10) and 8 at (20, 10)
    let digits = [
        (10, [0xF0, 0x90, 0x90, 0x90, 0xF0]),
        (20, [0xF0, 0x90, 0xF0, 0x90, 0xF0]),
    ];
    for y in 0..32 {
        for x in 0..64 {
            let expected = digits.iter().any(|(left, rows)| {
                (*left..left + 8).contains(&x)
                    && (10..15).contains(&y)
                    && rows[y - 10] & 0x80 >> (x - left) != 0
            });
            let is_lit = frame.pixels[y * 64 + x] != frame.pixels[0];
            assert_eq!(is_lit, expected, "{x}, {y}");
        }
    }
    assert_eq!(system.pc, 0x212);
}

#[test]
fn stops_at_breakpoints() {
    let new = || machine(Chip8Mode::Chip8, &[0x7001, 0x7101, 0x1200]);
    let stop = Chip8System::breakpoint_manager_mut;
    check_breakpoint(new, stop, 0x202, 5).unwrap();
    let program = [0xA300, 0xF155, 0xA300, 0xF165, 0x1200];
    let new = || machine(Chip8Mode::Chip8, &program);
    // ld i, $300: ld [i], v1: ld i, $300: ld v1, [i]: jp $200
    check_data_breakpoint(new, stop, Breakpoint::new_write(0x301), 5).unwrap();
    check_data_breakpoint(new, stop, Breakpoint::new_read(0x301), 5).unwrap();
}

/// The wait for a key does not reach the next instruction before it ends.
#[test]
fn does_not_stop_after_a_waiting_instruction() {
    let mut system = machine(Chip8Mode::Chip8, &[0xF30A, 0x6401, 0x1204]);
    system.add_breakpoint(0x202);
    for down in [false, true, true] {
        system.set_key(0xB, down);
        system.step_frame().unwrap();
        assert_eq!(system.check_breakpoint(), None);
    }
    system.set_key(0xB, false);
    system.step_frame().unwrap();
    assert_eq!(system.check_breakpoint(), Some(0x202));
    assert_eq!((system.v[3], system.v[4]), (0xB, 0));
}

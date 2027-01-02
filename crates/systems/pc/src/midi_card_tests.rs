//! The MIDI card in the whole computer, with programs that use it as games do

use crate::bus::PcBus;
use crate::{BootPriority, CpuModel, MachineType, MidiCardType, PcSystem};
use emu_core::cpu_8086::Memory8086;
use emu_core::options::OptionError;
use emu_core::sound_check::assert_tone;
use emu_core::state_check::check_save_state;
use emu_core::System;

/// Plays a track in the intelligent mode. The interrupt handler, for IRQ 2 as on a
/// PC/XT, answers each request with the next event. At 600h it counts the
/// messages that all tracks have ended. Assembled (NASM) from:
///
/// ```text
/// org 7C00h
///         cli
///         xor ax, ax
///         mov ds, ax
///         mov ss, ax
///         mov sp, 7C00h
///         cld
///         mov word [0Ah*4], irq
///         mov [0Ah*4+2], ax
///         mov si, setup
/// send:   lodsw
///         test al, al
///         jz done
///         mov dh, 3
///         mov dl, al
///         mov al, ah
///         out dx, al
///         cmp dl, 31h
///         jne send
/// ack:    in al, dx
///         test al, 80h
///         jnz ack
///         dec dx
///         in al, dx
///         jmp send
/// done:   in al, 21h
///         and al, 0FBh
///         out 21h, al
///         sti
///         jmp $
/// irq:    push ax
///         push dx
///         push si
///         mov dx, 330h
///         in al, dx
///         cmp al, 0F0h
///         jne other
///         mov si, [next]
///         lodsb
///         mov ah, al
/// event:  lodsb
///         out dx, al
///         dec ah
///         jnz event
///         mov [next], si
///         jmp eoi
/// other:  cmp al, 0FCh
///         jne eoi
///         inc byte [600h]
/// eoi:    mov al, 20h
///         out 20h, al
///         pop si
///         pop dx
///         pop ax
///         iret
/// next:   dw 7D00h
/// setup:
/// ```
///
/// Behind it are the bytes for the ports 330h and 331h before the start, and at
/// 7D00h the events, each after its length.
#[rustfmt::skip]
const PLAY: [u8; 106] = [
    0xFA, 0x31, 0xC0, 0x8E, 0xD8, 0x8E, 0xD0, 0xBC, 0x00, 0x7C, 0xFC, 0xC7, 0x06, 0x28,
    0x00, 0x3A, 0x7C, 0xA3, 0x2A, 0x00, 0xBE, 0x6A, 0x7C, 0xAD, 0x84, 0xC0, 0x74, 0x15,
    0xB6, 0x03, 0x88, 0xC2, 0x88, 0xE0, 0xEE, 0x80, 0xFA, 0x31, 0x75, 0xEF, 0xEC, 0xA8,
    0x80, 0x75, 0xFB, 0x4A, 0xEC, 0xEB, 0xE6, 0xE4, 0x21, 0x24, 0xFB, 0xE6, 0x21, 0xFB,
    0xEB, 0xFE, 0x50, 0x52, 0x56, 0xBA, 0x30, 0x03, 0xEC, 0x3C, 0xF0, 0x75, 0x13, 0x8B,
    0x36, 0x68, 0x7C, 0xAC, 0x88, 0xC4, 0xAC, 0xEE, 0xFE, 0xCC, 0x75, 0xFA, 0x89, 0x36,
    0x68, 0x7C, 0xEB, 0x08, 0x3C, 0xFC, 0x75, 0x04, 0xFE, 0x06, 0x00, 0x06, 0xB0, 0x20,
    0xE6, 0x20, 0x5E, 0x5A, 0x58, 0xCF, 0x00, 0x7D,
];

/// Looks for the card with the commands that programs use for that: reset, version,
/// revision, tempo and the UART mode, each with a limit for the time. The
/// answers are at 600h, or 0 for none. Assembled (NASM) from:
///
/// ```text
/// org 7C00h
///         cli
///         xor ax, ax
///         mov ds, ax
///         mov es, ax
///         cld
///         mov si, commands
///         mov di, 600h
///         mov dx, 331h
/// next:   lodsb
///         test al, al
///         jz done
///         mov ah, al
///         xor cx, cx
/// ready:  in al, dx
///         test al, 40h
///         loopnz ready
///         mov al, ah
///         out dx, al
///         call read
///         cmp ah, 0ACh
///         jb next
///         cmp ah, 0AFh
///         ja next
///         call read
///         jmp next
/// done:   stosb
///         jmp $
/// read:   xor cx, cx
/// wait_:  in al, dx
///         test al, 80h
///         loopnz wait_
///         mov al, 0
///         jnz none
///         dec dx
///         in al, dx
///         inc dx
/// none:   stosb
///         ret
/// commands: db 0FFh, 0ACh, 0ADh, 0AFh, 3Fh, 0
/// ```
#[rustfmt::skip]
const FIND: [u8; 77] = [
    0xFA, 0x31, 0xC0, 0x8E, 0xD8, 0x8E, 0xC0, 0xFC, 0xBE, 0x47, 0x7C, 0xBF, 0x00, 0x06,
    0xBA, 0x31, 0x03, 0xAC, 0x84, 0xC0, 0x74, 0x1E, 0x88, 0xC4, 0x31, 0xC9, 0xEC, 0xA8,
    0x40, 0xE0, 0xFB, 0x88, 0xE0, 0xEE, 0xE8, 0x12, 0x00, 0x80, 0xFC, 0xAC, 0x72, 0xE7,
    0x80, 0xFC, 0xAF, 0x77, 0xE2, 0xE8, 0x05, 0x00, 0xEB, 0xDD, 0xAA, 0xEB, 0xFE, 0x31,
    0xC9, 0xEC, 0xA8, 0x80, 0xE0, 0xFB, 0xB0, 0x00, 0x75, 0x03, 0x4A, 0xEC, 0x42, 0xAA,
    0xC3, 0xFF, 0xAC, 0xAD, 0xAF, 0x3F, 0x00,
];

/// 120 beats per minute with 96 clocks each, the first track, and the start
const SETUP: [(u8, u8); 9] = [
    (0x31, 0xFF),
    (0x31, 0xC4),
    (0x31, 0xE0),
    (0x30, 120),
    (0x31, 0xEC),
    (0x30, 0x01),
    (0x31, 0xB8),
    (0x31, 0x0A),
    (0, 0),
];

/// Clocks since the event before, and what to do. 192 clocks are a second.
const TRACK: [(u8, &[u8]); 11] = [
    // Ocarina, without reverb
    (0, &[0xC0, 79]),
    (0, &[0xB0, 91, 0]),
    // The A of 440 Hz for a quarter of a second, three times
    (0, &[0x90, 69, 127]),
    (48, &[0x80, 69, 0]),
    (48, &[0x90, 69, 127]),
    (48, &[0x80, 69, 0]),
    (96, &[0x90, 69, 127]),
    (48, &[0x80, 69, 0]),
    // And for a second
    (48, &[0x90, 69, 127]),
    (192, &[0x80, 69, 0]),
    (0, &[0xFC]),
];

fn play_disk() -> Vec<u8> {
    let mut disk = disk(&PLAY);
    let setup = SETUP.iter().flat_map(|(port, v)| [*port, *v]);
    let events = TRACK.iter().flat_map(|(time, event)| {
        let length = event.len() as u8 + 1;
        [length, *time].into_iter().chain(event.iter().copied())
    });
    let mut put = |at: usize, bytes: Vec<u8>| disk[at..][..bytes.len()].copy_from_slice(&bytes);
    put(PLAY.len(), setup.collect());
    put(0x100, events.collect());
    disk
}

fn disk(program: &[u8]) -> Vec<u8> {
    let mut disk = vec![0; 1_474_560];
    disk[..program.len()].copy_from_slice(program);
    disk[510..512].copy_from_slice(&[0x55, 0xAA]);
    disk
}

fn pc(options: &[(&str, &str)], disk: &[u8]) -> PcSystem {
    let mut pc = PcSystem::new();
    for (id, value) in options {
        pc.set_machine_option(id, value).unwrap();
    }
    pc.mount("FloppyA", disk).unwrap();
    pc.set_boot_priority(BootPriority::FloppyFirst);
    pc.boot_delay_frames = 0;
    pc
}

const RATE: usize = 44_100;
const FRAME: usize = RATE / 60;

fn plays_in_time(machine: &str) {
    let options = [("machine_type", machine), ("midi_card", "Mpu401")];
    let mut pc = pc(&options, &play_disk());
    let mut sound: Vec<i16> = Vec::new();
    for _ in 0..230 {
        pc.step_frame().unwrap();
        sound.extend(pc.get_audio_samples(FRAME));
    }
    assert_eq!(pc.cpu.bus().read(0x600), 1, "the end of all tracks");
    // Where a note begins: loud, after 50 ms of silence
    let mut starts = Vec::new();
    let mut last_loud = None;
    for (at, v) in sound.iter().step_by(2).enumerate() {
        if v.unsigned_abs() > 500 {
            if last_loud.is_none_or(|last| at - last > RATE / 20) {
                starts.push(at);
            }
            last_loud = Some(at);
        }
    }
    let after: Vec<_> = starts.iter().map(|at| at - starts[0]).collect();
    assert_eq!(after.len(), 4, "{after:?}");
    for (at, seconds) in after.into_iter().zip([0.0, 0.5, 1.25, 1.75]) {
        let wrong = at as f64 / RATE as f64 - seconds;
        assert!(wrong.abs() < 0.01, "{wrong} s from {seconds} s");
    }
    let last = &sound[2 * starts[3]..];
    assert_tone(
        &last[2 * RATE / 5..2 * RATE * 9 / 10],
        2,
        RATE as u32,
        440.0,
    );
}

/// On IRQ 2
#[test]
fn a_track_plays_in_time_on_an_xt() {
    plays_in_time("Xt");
}

/// On IRQ 9, which the BIOS hands on
#[test]
fn a_track_plays_in_time_on_an_at() {
    plays_in_time("At");
}

#[test]
fn a_track_plays_in_time_on_a_pentium() {
    plays_in_time("PciPentium");
}

#[test]
fn a_track_goes_on_after_loading_a_state() {
    let options = [("machine_type", "Xt"), ("midi_card", "Mpu401")];
    let new = || pc(&options, &play_disk());
    let mut pc = new();
    for _ in 0..50 {
        pc.step_frame().unwrap();
        pc.get_audio_samples(FRAME);
    }
    let sound = |pc: &mut PcSystem, _| pc.get_audio_samples(FRAME);
    check_save_state(&mut pc, &mut new(), 60, sound).unwrap();
}

/// What the program finds out
fn find(pc: &mut PcSystem) -> Vec<u8> {
    for _ in 0..40 {
        pc.step_frame().unwrap();
    }
    (0x600..0x609).map(|at| pc.cpu.bus().read(at)).collect()
}

/// The answers of the card, and the end
const FOUND: [u8; 9] = [0xFE, 0xFE, 0x15, 0xFE, 0x01, 0xFE, 100, 0xFE, 0];

/// The Sound Blaster 16 acknowledges everything, but has no version to tell.
const UART_ONLY: [u8; 9] = [0xFE, 0xFE, 0, 0xFE, 0, 0xFE, 0, 0xFE, 0];

#[test]
fn programs_find_the_card() {
    for (machine, cpu) in [
        ("Xt", CpuModel::Intel8088),
        ("Unrestricted", CpuModel::Intel80386),
        ("Intel420", CpuModel::Intel80486DX2),
        ("PciPentium", CpuModel::IntelPentiumMMX),
        ("Pentium440Fx", CpuModel::IntelPentiumII),
    ] {
        let cpu = format!("{cpu:?}");
        let options = [
            ("machine_type", machine),
            ("cpu_model", &cpu),
            ("midi_card", "Mpu401"),
        ];
        assert_eq!(find(&mut pc(&options, &disk(&FIND))), FOUND, "{cpu}");
    }
}

/// The Sound Blaster 16 gives up the port, and has it back when the card is gone.
#[test]
fn the_sound_blaster_beside_the_card() {
    let mut pc = pc(
        &[
            ("cpu_model", "Intel80386"),
            ("sound_card", "SoundBlaster16"),
        ],
        &disk(&FIND),
    );
    assert_eq!(find(&mut pc), UART_ONLY);
    pc.set_machine_option("midi_card", "Mpu401").unwrap();
    pc.boot_delay_frames = 0;
    assert_eq!(find(&mut pc), FOUND);
    // The Sound Blaster is still at its own ports, and is not asked for more.
    let bus = pc.cpu.bus_mut();
    bus.io_write(0x22C, 0xE1);
    assert_eq!([bus.io_read(0x22A), bus.io_read(0x22A)], [4, 5]);
    pc.set_machine_option("midi_card", "None").unwrap();
    pc.boot_delay_frames = 0;
    assert_eq!(find(&mut pc)[2], 0);
}

#[test]
fn the_interrupt_is_where_the_slot_has_it() {
    let requests = |bus: &mut PcBus, port: u16| {
        bus.io_write(port, 0x0A);
        bus.io_read(port)
    };
    for (machine, port, line) in [("Xt", 0x20, 2), ("At", 0xA0, 1)] {
        let mut pc = pc(
            &[("machine_type", machine), ("midi_card", "Mpu401")],
            &[0; 512],
        );
        let bus = pc.cpu.bus_mut();
        assert_eq!(requests(bus, port) >> line & 1, 0);
        bus.io_write(0x331, 0xFF);
        assert_eq!(requests(bus, port) >> line & 1, 1);
        assert_eq!(bus.io_read(0x330), 0xFE);
        assert_eq!(requests(bus, port) >> line & 1, 0);
    }
}

fn value(pc: &PcSystem, id: &str) -> String {
    let options = pc.machine_options();
    let option = options.into_iter().find(|option| option.id == id);
    option.unwrap().value
}

#[test]
fn the_card_fits_where_its_interrupt_is_free() {
    let mut pc = PcSystem::new();
    assert_eq!(pc.midi_card(), MidiCardType::None);
    assert_eq!(pc.cpu.bus_mut().io_read(0x331), 0xFF);
    for machine in [
        "Xt",
        "At",
        "Isa386",
        "Intel420",
        "PciPentium",
        "Pentium440Fx",
    ] {
        pc.set_machine_option("machine_type", machine).unwrap();
        pc.set_machine_option("midi_card", "Mpu401").unwrap();
        pc.reset();
        assert_eq!(value(&pc, "midi_card"), "Mpu401", "{machine}");
        assert_eq!(pc.cpu.bus_mut().io_read(0x331), 0xBF);
    }
    // IRQ 9 is not for PCI devices, and the BIOS says so.
    assert_eq!(pc.cpu.bus().pci_irqs(), 0x0C00);
    let with = pc.cpu.bus().rom().to_vec();
    // With ACPI, the motherboard has it.
    pc.set_machine_option("machine_type", "AcpiPentium")
        .unwrap();
    assert_eq!(value(&pc, "midi_card"), "None");
    let error = pc.set_machine_option("midi_card", "Mpu401");
    assert!(matches!(error, Err(OptionError::DoesNotFit { .. })));
    // Without the card the BIOS is the one that it always was.
    pc.set_machine_option("machine_type", "Pentium440Fx")
        .unwrap();
    let without = pc.cpu.bus().rom().to_vec();
    assert!(without != with);
    pc.set_machine_option("midi_card", "Mpu401").unwrap();
    assert!(pc.cpu.bus().rom() == with);
    pc.set_machine_option("midi_card", "None").unwrap();
    assert!(pc.cpu.bus().rom() == without);
}

/// Three cards on the ISA bus have the three interrupts that PCI devices can have.
#[test]
fn one_interrupt_is_left_for_pci() {
    let cards = [
        ("network_card", "Ne2000"),
        ("ultrasound", "on"),
        ("midi_card", "Mpu401"),
    ];
    for last in 0..3 {
        let mut pc = PcSystem::new();
        pc.set_machine_option("machine_type", "PciPentium").unwrap();
        pc.set_machine_option("video_mode", "Voodoo3").unwrap();
        for i in [1, 2] {
            let (id, card) = cards[(last + i) % 3];
            pc.set_machine_option(id, card).unwrap();
        }
        let (id, card) = cards[last];
        let error = pc.set_machine_option(id, card);
        assert!(matches!(error, Err(OptionError::DoesNotFit { .. })), "{id}");
    }
    // All fit without PCI. With another motherboard, the MIDI card stays behind.
    let mut pc = PcSystem::new();
    pc.set_machine_option("machine_type", "Isa386").unwrap();
    for (id, card) in cards {
        pc.set_machine_option(id, card).unwrap();
    }
    pc.set_machine_option("machine_type", "PciPentium").unwrap();
    let values = ["network_card", "ultrasound", "midi_card"].map(|id| value(&pc, id));
    assert_eq!(values, ["Ne2000", "on", "None"]);
    assert_eq!(pc.machine_type(), MachineType::PciPentium);
}

/// States from before there was the card, with the MPU-401 inside the Sound Blaster
#[test]
fn states_from_before_the_card_load() {
    // Fast enough for the time limits of the program to pass
    let options = [
        ("cpu_model", "Intel80386"),
        ("sound_card", "SoundBlaster16"),
    ];
    let new = || pc(&options, &disk(&FIND));
    let mut older = new();
    let before = find(&mut older);
    assert_eq!(before, UART_ONLY);
    let mut state = older.save_state();
    assert!(state["settings"].get("midi_card").is_none());
    let bus = state["machine"]["bus"].as_object_mut().unwrap();
    assert!(bus.remove("midi_card").is_some());
    let mpu = bus["sound"]
        .as_object_mut()
        .unwrap()
        .get_mut("mpu")
        .unwrap();
    assert_eq!(mpu["uart"], true);
    *mpu = serde_json::json!({ "uart": true, "input": [0xFE], "irq": true });

    let mut pc = new();
    pc.load_state(&state).unwrap();
    assert_eq!(
        (0x600..0x609)
            .map(|at| pc.cpu.bus().read(at))
            .collect::<Vec<_>>(),
        before
    );
    let bus = pc.cpu.bus_mut();
    assert_eq!(
        [0x331, 0x330, 0x331].map(|port| bus.io_read(port)),
        [0x3F, 0xFE, 0xBF]
    );

    // It is not for a machine with the card.
    pc.set_machine_option("midi_card", "Mpu401").unwrap();
    let error = pc.load_state(&state).unwrap_err().to_string();
    assert!(error.contains("no MIDI card"), "{error}");
}

//! What each type of machine has and does not have. Something that is added for
//! new machines must not show up in the old ones.

use super::*;
use crate::freedos_regression::{boot_to_prompt_with, screen_text, type_text};
use emu_core::options::OptionError;
use emu_core::sound_check::assert_tone;
use emu_core::state_check::check_save_state;

/// Each type with a processor that belongs in it
const MACHINES: [(MachineType, CpuModel, u32); 14] = [
    (MachineType::Xt, CpuModel::Intel8088, 640),
    (MachineType::At, CpuModel::Intel80286, 1024),
    // Not offered any more, but kept
    (MachineType::At, CpuModel::Intel80386, 8192),
    (MachineType::Isa386, CpuModel::Intel80386, 8192),
    (MachineType::Intel420, CpuModel::Intel80486DX2, 8192),
    (MachineType::Pci486, CpuModel::Intel80486DX2, 8192),
    (MachineType::PciPentium, CpuModel::IntelPentiumMMX, 16384),
    (MachineType::AcpiPentium, CpuModel::IntelPentiumMMX, 32768),
    (MachineType::AcpiPentium, CpuModel::AmdK62, 32768),
    (MachineType::Pentium440Fx, CpuModel::IntelPentiumMMX, 32768),
    (MachineType::Pentium440Fx, CpuModel::IntelPentiumII, 32768),
    (MachineType::Pentium440Bx, CpuModel::IntelPentiumII, 32768),
    (MachineType::Pentium440Bx, CpuModel::IntelPentiumIII, 65536),
    (MachineType::Unrestricted, CpuModel::Intel8088, 640),
];

fn machine((machine, cpu, memory_kb): (MachineType, CpuModel, u32)) -> PcSystem {
    PcSystem::with_machine(machine, cpu, memory_kb, VideoAdapterType::Vga)
}

/// Run `INT n` with AX and BX. Returns AX and whether the carry flag was set,
/// which it is before the call if `carry`.
fn bios_call(sys: &mut PcSystem, n: u8, ax: u16, bx: u16, carry: bool) -> (u16, bool) {
    sys.cpu.bios_post();
    let [al, ah] = ax.to_le_bytes();
    let [bl, bh] = bx.to_le_bytes();
    let program = [
        if carry { 0xF9 } else { 0xF8 }, // STC or CLC
        0xB8,
        al,
        ah, // MOV AX,ax
        0xBB,
        bl,
        bh, // MOV BX,bx
        0xBA,
        0x80,
        0x00, // MOV DX,80h
        0xCD,
        n, // INT n
        0x90,
    ];
    let end = 0x7C00 + program.len() as u32 - 1;
    start(sys, &program);
    for _ in 0..1000 {
        if sys.debug_info().cs == 0 && sys.debug_info().ip == end {
            let regs = sys.cpu.get_registers();
            return (regs.ax as u16, regs.flags & 1 != 0);
        }
        sys.cpu.step();
    }
    panic!("INT {n:02X}h AX={ax:04X} does not return");
}

fn start(sys: &mut PcSystem, program: &[u8]) {
    for (address, byte) in (0x7C00..).zip(program) {
        sys.cpu.bus_mut().write(address, *byte);
    }
    let mut regs = sys.cpu.get_registers();
    (regs.cs, regs.ip) = (0, 0x7C00);
    (regs.ds, regs.es, regs.ss, regs.sp) = (0, 0, 0, 0x7000);
    sys.cpu.set_registers(&regs);
    sys.cpu.unhalt();
}

#[test]
fn chips_answer_only_where_they_exist() {
    for config in MACHINES {
        let kind = config.0;
        let mut sys = machine(config);
        sys.cpu.bios_post();
        let bus = sys.cpu.bus_mut();
        let has_at_chips = kind != MachineType::Xt;

        // CMOS memory, which keeps a byte
        bus.io_write(0x70, 0x40);
        bus.io_write(0x71, 0x5A);
        bus.io_write(0x70, 0x40);
        assert_eq!(bus.io_read(0x71) == 0x5A, has_at_chips, "{kind:?}: CMOS");
        // Mask of the second interrupt controller
        assert_eq!(bus.io_read(0xA1) == 0x9E, has_at_chips, "{kind:?}: PIC");
        // Page and count registers of channel 5
        bus.io_write(0xD8, 0);
        bus.io_write(0xC6, 0x34);
        bus.io_write(0xC6, 0x12);
        bus.io_write(0xD8, 0);
        assert_eq!(bus.io_read(0xC6) == 0x34, has_at_chips, "{kind:?}: DMA");
        assert_eq!(bus.io_read(0x64) != 0xFF, has_at_chips, "{kind:?}: 8042");
        // Port 92h came with the PS/2.
        let has_port_92 = !matches!(
            kind,
            MachineType::Xt | MachineType::At | MachineType::Isa386
        );
        assert_eq!(bus.io_read(0x92) != 0xFF, has_port_92, "{kind:?}: 92h");

        bus.io_write_dword(0xCF8, 0x8000_0000);
        let has_pci = kind.hardware(CpuModel::IntelPentium).modern_bios;
        let host_bridge = bus.io_read_dword(0xCFC);
        let expected = match kind {
            MachineType::AcpiPentium => 0x7100_8086,
            MachineType::Pentium440Fx => 0x1237_8086,
            MachineType::Pentium440Bx => 0x7190_8086,
            MachineType::Intel420 => 0x0483_8086,
            _ if has_pci => 0x7030_8086,
            _ => !0,
        };
        assert_eq!(host_bridge, expected, "{kind:?}: PCI");
    }
}

#[test]
fn the_xt_has_switches() {
    let mut sys = machine(MACHINES[0]);
    let bus = sys.cpu.bus_mut();
    bus.io_write(0x61, 0x00);
    assert_eq!(bus.io_read(0x62) & 0x0F, 0b1101);
    // Two floppy drives, and an adapter with a BIOS of its own
    bus.io_write(0x61, 0x08);
    assert_eq!(bus.io_read(0x62) & 0x0F, 0b0100);
    // All bits of port B are read back, without the refresh of the AT.
    bus.io_write(0x61, 0xB0);
    assert_eq!(bus.io_read(0x61), 0xB0);
}

/// KEYB jumps to the BIOS for Ctrl+Alt+Delete while it has the keyboard off. Scan codes
/// that were left got mixed up with the answers to the next KEYB.
#[test]
fn a_restart_empties_the_keyboard_controller() {
    let mut sys = PcSystem::new();
    sys.cpu.bios_post();
    let kbc = &mut sys.cpu.bus_mut().kbc;
    kbc.host_key(0x53);
    kbc.write_command(0xAD); // Keyboard off
    for byte in [0xE0, 0xD3, 0xB8, 0x9D] {
        kbc.host_key(byte);
    }

    sys.cpu.bios_post();
    let kbc = &mut sys.cpu.bus_mut().kbc;
    assert!(!kbc.output_full());
    assert!(!kbc.keyboard.has_data());
    // The keyboard is on again: the next key gets through.
    kbc.host_key(0x1E);
    assert!(kbc.irq1());
    assert_eq!(kbc.read_data(), 0x1E);
}

/// What the self-test of a BIOS for the XT looks at
#[test]
fn the_xt_refreshes_memory_and_resets_the_keyboard() {
    let mut sys = machine(MACHINES[0]);
    let bus = sys.cpu.bus_mut();
    for (port, value) in [(0x0B, 0x58), (0x01, 0xFF), (0x01, 0xFF), (0x0A, 0x00)] {
        bus.io_write(port, value);
    }
    let count = |bus: &mut PcBus| {
        bus.io_write(0x0C, 0);
        u16::from_le_bytes([bus.io_read(0x01), bus.io_read(0x01)])
    };
    let before = count(bus);
    let tick = |bus: &mut PcBus| bus.tick(47_727, 4_772_727);
    tick(bus);
    // 10 ms with 66 refreshes a millisecond
    assert!((660..=666).contains(&before.wrapping_sub(count(bus))));

    bus.io_write(0x61, 0xC8);
    bus.io_write(0x61, 0x48);
    assert_eq!(bus.io_read(0x60), 0);
    bus.io_write(0x61, 0x08);
    tick(bus);
    tick(bus);
    bus.io_write(0x61, 0x48);
    tick(bus);
    assert_eq!(bus.io_read(0x60), 0xAA);
    bus.io_write(0x61, 0xC8);
    assert_eq!(bus.io_read(0x60), 0);
}

#[test]
fn the_bios_has_the_functions_of_the_machine() {
    use MachineType::*;
    /// Not supported, as the BIOS of the machine says it
    const NONE: (u8, bool) = (0x86, true);
    for config in MACHINES {
        let kind = config.0;
        let mut sys = machine(config);
        sys.mount("HardDrive", &vec![0; 10 << 20]).unwrap();
        let mut call = |n, ax, bx| {
            let (ax, carry) = bios_call(&mut sys, n, ax, bx, false);
            ((ax >> 8) as u8, carry)
        };

        // System configuration
        let expected = if kind == Xt { NONE } else { (0, false) };
        assert_eq!(call(0x15, 0xC000, 0), expected, "{kind:?}");
        // Extended memory
        let (_, carry) = call(0x15, 0x8800, 0);
        assert_eq!(carry, kind == Xt, "{kind:?}");
        let has_extensions = !matches!(kind, Xt | At | Isa386);
        let (ah, carry) = call(0x15, 0xE801, 0);
        assert_eq!((ah, carry) != NONE, has_extensions, "{kind:?}: E801h");
        let is_modern = kind.hardware(CpuModel::IntelPentium).modern_bios;
        let expected = match kind {
            Xt | At | Isa386 => (1, true),
            Unrestricted => (0x30, false),
            _ => (0x21, false),
        };
        assert_eq!(call(0x13, 0x4100, 0x55AA), expected, "{kind:?}");

        // Power management, and the data area of the BIOS below 640 KB
        assert_eq!(call(0x15, 0x5300, 0) == (1, false), is_modern, "{kind:?}");
        assert_eq!(call(0x15, 0xC100, 0) == (0, false), is_modern, "{kind:?}");
        let (kb, _) = bios_call(&mut sys, 0x12, 0, 0, false);
        assert_eq!(kb, if is_modern { 639 } else { 640 }, "{kind:?}");

        // The clock: the XT leaves the registers and the flags alone.
        for carry in [false, true] {
            let result = bios_call(&mut sys, 0x1A, 0x0212, 0, carry);
            if kind == Xt {
                assert_eq!(result, (0x0212, carry));
            } else {
                assert!(!result.1, "{kind:?}");
            }
        }
        // The PCI BIOS
        let (_, carry) = bios_call(&mut sys, 0x1A, 0xB101, 0, true);
        assert_eq!(!carry, is_modern, "{kind:?}");
        // The number of functions for the 101-key keyboard
        let (ax, _) = bios_call(&mut sys, 0x16, 0x0900, 0, false);
        assert_eq!(ax == 0x0930, kind != Xt, "{kind:?}");
        let keyboard = sys.cpu.bus().read(crate::bios_keyboard::BDA_FLAGS3);
        assert_eq!(keyboard & 0x10 != 0, kind != Xt, "{kind:?}");

        let model = sys.cpu.bus().read(0xFFFFE);
        let expected = match kind {
            Xt | Unrestricted => 0xFE,
            _ => 0xFC,
        };
        assert_eq!(model, expected, "{kind:?}");
        assert_eq!(sys.cpu.bus().read(0xFE002), expected, "{kind:?}");
    }
}

/// Run by the processor of an XT, the ROM can only have instructions of the 8086.
#[test]
fn the_rom_runs_on_an_8088() {
    let is_8086 = |opcode: u8| !matches!(opcode, 0x0F | 0x60..=0x6F | 0xC0 | 0xC1 | 0xC8 | 0xC9);
    let run = |sys: &mut PcSystem, name: String| {
        for _ in 0..2000 {
            let regs = sys.debug_info();
            if regs.cs < 0xC000 {
                return;
            }
            let opcode = sys.cpu.bus().read(sys.cpu.linear_pc());
            assert!(is_8086(opcode), "{name}: {opcode:02X} at {:04X}", regs.ip);
            sys.cpu.step();
        }
        panic!("{name} does not return");
    };
    // Power on, until the boot sector of a disk
    let mut sys = machine(MACHINES[0]);
    let mut disk = vec![0; 1_474_560];
    (disk[0], disk[510], disk[511]) = (0xFB, 0x55, 0xAA);
    sys.mount("FloppyA", &disk).unwrap();
    run(&mut sys, "power on".into());
    assert_eq!(sys.debug_info().ip, 0x7C00);

    // Interrupts of devices, and services with functions that return
    let calls = [
        (0x08, 0),
        (0x09, 0),
        (0x0E, 0),
        (0x10, 0x0003),
        (0x10, 0x0E41),
        (0x11, 0),
        (0x12, 0),
        (0x13, 0x0100),
        (0x14, 0x0300),
        (0x15, 0x4F00),
        (0x16, 0x0100),
        (0x17, 0x0200),
        (0x1A, 0),
        (0x70, 0),
    ];
    for (n, ax) in calls {
        let [al, ah] = u16::to_le_bytes(ax);
        start(&mut sys, &[0xB8, al, ah, 0xCD, n]);
        sys.cpu.step();
        sys.cpu.step();
        // The video services are in the ROM of the adapter.
        let rom = if n == 0x10 { 0xC000 } else { 0xF000 };
        assert_eq!(sys.debug_info().cs, rom, "INT {n:02X}h");
        run(&mut sys, format!("INT {n:02X}h"));
        assert_eq!(sys.debug_info().ip, 0x7C05, "INT {n:02X}h");
    }
}

/// DOS uses the clock, the keyboard and the disks.
#[test]
fn dos_starts_on_every_type() {
    std::thread::scope(|scope| {
        for config in &MACHINES[..6] {
            scope.spawn(move || {
                let (mut sys, _) = boot_to_prompt_with(machine(*config)).unwrap();
                type_text(&mut sys, "echo hi\r");
                for _ in 0..60 {
                    let _ = sys.step_frame();
                }
                let text = screen_text(&sys);
                assert!(text.contains("\nhi"), "{config:?}:\n{text}");
            });
        }
    });
}

#[test]
fn a_cd_starts_only_where_the_bios_can() {
    for config in MACHINES {
        let mut sys = machine(config);
        sys.mount("CDROM", &crate::cd_boot::test_cd(0, 8, &[0xFB]))
            .unwrap();
        sys.set_boot_priority(BootPriority::CdOnly);
        let starts = sys.cpu.bus().boot_disk().is_some();
        let old = matches!(
            config.0,
            MachineType::Xt | MachineType::At | MachineType::Isa386
        );
        assert_eq!(starts, !old, "{config:?}");
    }
}

fn values(sys: &PcSystem, ids: [&str; 6]) -> [String; 6] {
    let options = sys.machine_options();
    ids.map(|id| options.iter().find(|o| o.id == id).unwrap().value.clone())
}

#[test]
fn parts_follow_the_type() {
    const IDS: [&str; 6] = [
        "machine_type",
        "cpu_model",
        "memory_kb",
        "video_mode",
        "accelerator",
        "sound_card",
    ];
    let mut sys = PcSystem::new();
    let options = [
        "Unrestricted",
        "IntelPentiumMMX",
        "262144",
        "SVGA",
        "Voodoo2",
        "SoundBlaster16",
    ];
    for (id, value) in IDS.into_iter().zip(options) {
        sys.set_machine_option(id, value).unwrap();
    }
    let steps = [
        (
            "PciPentium",
            [
                "IntelPentiumMMX",
                "131072",
                "SVGA",
                "Voodoo2",
                "SoundBlaster16",
            ],
        ),
        (
            "Intel420",
            ["Intel80486DX4", "131072", "SVGA", "None", "SoundBlaster16"],
        ),
        (
            "At",
            ["Intel80286", "16384", "VGA", "None", "SoundBlaster16"],
        ),
        ("Xt", ["Intel8088", "640", "VGA", "None", "None"]),
        ("Intel420", ["Intel80486", "2048", "VGA", "None", "None"]),
        // Nothing is changed that does not have to be.
        (
            "Unrestricted",
            ["Intel80486", "2048", "VGA", "None", "None"],
        ),
    ];
    for (machine, [cpu, memory, video, card, sound]) in steps {
        sys.set_machine_option("machine_type", machine).unwrap();
        let expected = [machine, cpu, memory, video, card, sound];
        assert_eq!(values(&sys, IDS), expected);
    }

    sys.set_machine_option("machine_type", "Xt").unwrap();
    let before = values(&sys, IDS);
    let error = sys.set_machine_option("cpu_model", "IntelPentium");
    assert!(matches!(error, Err(OptionError::DoesNotFit { .. })));
    assert!(sys.set_machine_option("machine_type", "Mac").is_err());
    assert_eq!(values(&sys, IDS), before);
    // The type stays when something else changes.
    sys.set_machine_option("memory_kb", "512").unwrap();
    sys.reset();
    assert_eq!(sys.machine_type(), MachineType::Xt);
    sys.unmount("BIOS").unwrap();
    assert_eq!(sys.cpu.bus().read(0xFFFFE), 0xFE);
}

/// Tables that systems look for by their name, and which must add up to zero
#[test]
fn the_rom_has_the_tables_of_the_machine() {
    let sum = |bytes: &[u8]| bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    for config in MACHINES {
        let sys = machine(config);
        let bus = sys.cpu.bus();
        let rom: Vec<u8> = (0xF_0000..=0xF_FFFF).map(|at| bus.read(at)).collect();
        let find = |name: &[u8]| rom.chunks(16).position(|chunk| chunk.starts_with(name));
        // The AGP slot is one more.
        let slots = 4 + (config.0 == MachineType::Pentium440Bx) as usize;
        let names: [(&[u8], usize); 3] = [(b"$PIR", 32 + slots * 16), (b"_32_", 16), (b"_SM_", 31)];
        for (name, size) in names {
            let at = find(name).map(|paragraph| paragraph * 16);
            let is_modern = config.0.hardware(config.1).modern_bios;
            // SMBIOS came with the Pentium.
            let expected = is_modern && (name != b"_SM_" || config.0 != MachineType::Intel420);
            assert_eq!(at.is_some(), expected, "{config:?}");
            assert!(at.is_none_or(|at| sum(&rom[at..at + size]) == 0));
        }
        // The descriptions are as many and as long as the entry says.
        if let Some(entry) = find(b"_SM_").map(|paragraph| &rom[paragraph * 16..]) {
            assert_eq!(sum(&entry[16..31]), 0);
            let word = |at| u16::from_le_bytes([entry[at], entry[at + 1]]) as usize;
            let mut at = word(24);
            let end = at + word(22);
            let mut count = 0;
            while at < end {
                at += rom[at + 1] as usize;
                at += rom[at..].windows(2).position(|two| two == [0, 0]).unwrap() + 2;
                count += 1;
            }
            assert_eq!((at, count), (end, word(28)));
        }
    }
}

/// A program in protected mode finds the PCI BIOS and calls it, and asks the power
/// management for the battery.
#[test]
fn the_bios_has_entries_for_protected_mode() {
    // Assembled for 1000h: a flat code and data segment, then
    //   EAX = "$PCI", EBX = 0, CALL FAR 8:F9000h, results at 2000h
    //   EAX = B101h, CALL FAR 8:(EBX + EDX), EDX and flags at 2010h
    //   EAX = 530Ah, EBX = 1, CALL FAR 8:F9020h, EAX and flags at 2018h
    const PROGRAM: [u8; 181] = [
        0xFA, 0x0F, 0x01, 0x16, 0x97, 0x10, 0x0F, 0x20, 0xC0, 0x0C, 0x01, 0x0F, 0x22, 0xC0, 0x66,
        0xEA, 0x16, 0x10, 0x00, 0x00, 0x08, 0x00, 0x66, 0xB8, 0x10, 0x00, 0x8E, 0xD8, 0x8E, 0xD0,
        0xBC, 0x00, 0x30, 0x00, 0x00, 0xB8, 0x24, 0x50, 0x43, 0x49, 0x31, 0xDB, 0xFF, 0x1D, 0x85,
        0x10, 0x00, 0x00, 0xA3, 0x00, 0x20, 0x00, 0x00, 0x89, 0x1D, 0x04, 0x20, 0x00, 0x00, 0x89,
        0x0D, 0x08, 0x20, 0x00, 0x00, 0x89, 0x15, 0x0C, 0x20, 0x00, 0x00, 0x8D, 0x04, 0x13, 0xA3,
        0x8B, 0x10, 0x00, 0x00, 0xB8, 0x01, 0xB1, 0x00, 0x00, 0xFF, 0x1D, 0x8B, 0x10, 0x00, 0x00,
        0x89, 0x15, 0x10, 0x20, 0x00, 0x00, 0x9C, 0x8F, 0x05, 0x14, 0x20, 0x00, 0x00, 0xB8, 0x0A,
        0x53, 0x00, 0x00, 0xBB, 0x01, 0x00, 0x00, 0x00, 0xFF, 0x1D, 0x91, 0x10, 0x00, 0x00, 0xA3,
        0x18, 0x20, 0x00, 0x00, 0x9C, 0x8F, 0x05, 0x1C, 0x20, 0x00, 0x00, 0xEB, 0xFE, 0x00, 0x90,
        0x0F, 0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x08, 0x00, 0x20, 0x90, 0x0F, 0x00, 0x08,
        0x00, 0x17, 0x00, 0x9D, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0xFF, 0xFF, 0x00, 0x00, 0x00, 0x9A, 0xCF, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x92, 0xCF,
        0x00,
    ];
    let mut sys = machine((MachineType::PciPentium, CpuModel::IntelPentium, 16384));
    sys.cpu.bios_post();
    for (address, byte) in (0x1000..).zip(PROGRAM) {
        sys.cpu.bus_mut().write(address, byte);
    }
    start(&mut sys, &[0xEA, 0x00, 0x10, 0x00, 0x00]);
    for _ in 0..100 {
        sys.cpu.step();
    }
    let read = |at| u32::from_le_bytes(std::array::from_fn(|i| sys.cpu.bus().read(at + i as u32)));
    assert_eq!(
        [0x2000, 0x2004, 0x2008].map(read),
        [0x4943_5000, 0xF_0000, 0x1_0000]
    );
    assert_eq!((read(0x2010), read(0x2014) & 1), (0x2049_4350, 0));
    // Not connected
    assert_eq!((read(0x2018), read(0x201C) & 1), (0x030A, 1));
}

#[test]
fn power_management_turns_the_machine_off() {
    let mut sys = machine((MachineType::Intel420, CpuModel::Intel80486, 8192));
    sys.cpu.bios_post();
    #[rustfmt::skip]
    start(&mut sys, &[
        0xB8, 0x01, 0x53, // MOV AX,5301h: connect
        0x31, 0xDB, // XOR BX,BX
        0xCD, 0x15, // INT 15h
        0xB8, 0x07, 0x53, // MOV AX,5307h: set the state
        0xBB, 0x01, 0x00, // of all devices
        0xB9, 0x03, 0x00, // to off
        0xCD, 0x15, // INT 15h
        0xEB, 0xFE,
    ]);
    for _ in 0..50 {
        sys.cpu.step();
    }
    assert!(sys.is_off());
    let cycles = sys.cycles;
    let frame = sys.step_frame().unwrap();
    assert!(frame.pixels.iter().all(|pixel| pixel & 0xFF_FFFF == 0));
    assert_eq!(sys.cycles, cycles);
    sys.reset();
    assert!(!sys.is_off());
}

/// Programs get the real size of the disk, also beyond 1,024 cylinders.
#[test]
fn a_large_disk_has_its_real_size() {
    let mut sys = machine((MachineType::Pci486, CpuModel::Intel80486, 8192));
    sys.mount("HardDrive", &vec![0; 3 << 30]).unwrap();
    // DS:SI = 0:0 has 1Eh, the size of the buffer.
    let (ax, carry) = {
        sys.cpu.bios_post();
        #[rustfmt::skip]
        start(&mut sys, &[
            0xBE, 0x00, 0x20, // MOV SI,2000h
            0xC7, 0x04, 0x1E, 0x00, // MOV WORD [SI],1Eh
            0xB4, 0x48, // MOV AH,48h
            0xB2, 0x80, // MOV DL,80h
            0xCD, 0x13, // INT 13h
            0xEB, 0xFE,
        ]);
        for _ in 0..30 {
            sys.cpu.step();
        }
        let regs = sys.cpu.get_registers();
        (regs.ax >> 8 & 0xFF, regs.flags & 1)
    };
    assert_eq!((ax, carry), (0, 0));
    let bus = sys.cpu.bus();
    let dword = |at| u32::from_le_bytes(std::array::from_fn(|i| bus.read(at + i as u32)));
    assert_eq!(dword(0x2010), 6 << 20);
    // The table of the drive: the first port, and a sum of zero
    let pointer = dword(0x201A);
    let table = (pointer >> 16 << 4) + (pointer & 0xFFFF);
    assert_eq!(dword(table), 0x03F6_01F0);
    let sum = (0..16).fold(0u8, |sum, i| sum.wrapping_add(bus.read(table + i)));
    assert_eq!(sum, 0);
}

/// Linux takes its time from the counter of the Pentium, and waits with HLT.
#[test]
fn the_time_stamp_counter_runs_during_hlt() {
    let mut sys = machine((MachineType::PciPentium, CpuModel::IntelPentium, 8192));
    sys.boot_delay_frames = 0;
    sys.step_frame().unwrap();
    #[rustfmt::skip]
    start(&mut sys, &[
        0x0F, 0x31, // RDTSC
        0x66, 0x89, 0xC3, // MOV EBX,EAX
        0xFB, // STI
        0xF4, // HLT until the timer
        0xF4,
        0x0F, 0x31, // RDTSC
        0x66, 0x29, 0xD8, // SUB EAX,EBX
        0xFA, // CLI
        0xEB, 0xFE,
    ]);
    for _ in 0..10 {
        sys.step_frame().unwrap();
    }
    let ticks = sys.cpu.get_registers().ax as f64 / (sys.cpu_speed_mhz() * 1e6) * 18.2;
    assert!((1.0..2.1).contains(&ticks), "{ticks} timer ticks");
}

/// X servers that use the VESA BIOS only accept INT 10h in the ROM of the adapter.
#[test]
fn the_video_adapter_has_its_rom() {
    const VIDEO_ROM: u32 = 0xC_0000;
    let adapters = [
        VideoAdapterType::Cga,
        VideoAdapterType::Svga,
        VideoAdapterType::GeForce3,
        VideoAdapterType::Voodoo3,
    ];
    let all = MACHINES.iter().flat_map(|m| adapters.map(|a| (*m, a)));
    for setup in all {
        let ((kind, cpu, memory_kb), adapter) = setup;
        let mut sys = PcSystem::with_machine(kind, cpu, memory_kb, adapter);
        sys.cpu.bios_post();
        let has_rom = adapter != VideoAdapterType::Cga || kind.hardware(cpu).modern_bios;
        let bus = sys.cpu.bus();
        let segment = u16::from_le_bytes([bus.read(0x42), bus.read(0x43)]);
        assert_eq!(segment, if has_rom { 0xC000 } else { 0xF000 }, "{setup:?}");
        let signature = [bus.read(VIDEO_ROM), bus.read(VIDEO_ROM + 1)];
        assert_eq!(signature == [0x55, 0xAA], has_rom, "{setup:?}");
        if has_rom {
            let size = bus.read(VIDEO_ROM + 2) as u32 * 512;
            let sum = (0..size).fold(0u8, |sum, i| sum.wrapping_add(bus.read(VIDEO_ROM + i)));
            assert_eq!(sum, 0);
            // Get the mode, through the ROM
            assert_eq!(bios_call(&mut sys, 0x10, 0x0F00, 0, false).0, 0x5003);
        }
    }
}

/// A RAM disk that starts a floppy image takes its memory from the top, and says so
/// in the BIOS data area.
#[test]
fn the_memory_size_is_that_of_the_bios_data_area() {
    let mut sys = machine((MachineType::PciPentium, CpuModel::IntelPentium, 8192));
    sys.cpu.bios_post();
    #[rustfmt::skip]
    start(&mut sys, &[
        0xCD, 0x12, // INT 12h
        0x89, 0xC3, // MOV BX,AX
        0x83, 0x2E, 0x13, 0x04, 0x03, // SUB WORD [413h],3
        0xCD, 0x12, // INT 12h
        0xEB, 0xFE,
    ]);
    for _ in 0..30 {
        sys.cpu.step();
    }
    let regs = sys.cpu.get_registers();
    assert_eq!((regs.bx as u16, regs.ax as u16), (639, 636));
}

/// The IDE controller of the machine types with PCI moves data by itself, where the
/// BIOS or the operating system has put its registers. The others have none, as
/// installed systems expect.
#[test]
fn the_ide_controller_has_dma_on_new_machines() {
    const IDE_CONFIG: u32 = 0x8000_3900;
    for (setup, has_dma) in [
        ((MachineType::Pci486, CpuModel::Intel80486, 8192), true),
        (
            (MachineType::Unrestricted, CpuModel::Intel80486, 8192),
            false,
        ),
    ] {
        let mut sys = machine(setup);
        let mut image = vec![0; 1 << 20];
        image[3 * 512..4 * 512].fill(0xA5);
        sys.mount("HardDrive", &image).unwrap();
        let bus = sys.cpu.bus_mut();
        let config = |bus: &mut PcBus, register: u32| {
            bus.io_write_dword(0xCF8, IDE_CONFIG | register);
            bus.io_read_dword(0xCFC)
        };
        assert_eq!(
            config(bus, 0x08) >> 8,
            if has_dma { 0x01_0180 } else { 0x01_0100 }
        );
        let port = config(bus, 0x20);
        assert_eq!(port, if has_dma { 0xF001 } else { 0 });
        if !has_dma {
            assert_eq!(bus.io_read(0xF002), 0xFF);
            continue;
        }
        // The table at 1000h: 512 bytes to 2000h
        for (address, byte) in (0x1000..).zip([0x00, 0x20, 0, 0, 0x00, 0x02, 0, 0x80]) {
            bus.write(address, byte);
        }
        #[rustfmt::skip]
        let writes = [
            (0xF005, 0x10), (0xF000, 0x08),
            (0x1F6, 0xE0), (0x1F2, 1), (0x1F3, 3), (0x1F4, 0), (0x1F5, 0), (0x1F7, 0xC8),
            (0xF000, 0x09),
        ];
        for (port, v) in writes {
            bus.io_write(port, v);
        }
        for _ in 0..100 {
            bus.tick(1000, 50_000_000);
        }
        assert_eq!(bus.io_read(0xF002), 0x64);
        assert_eq!(bus.io_read(0x1F7), 0x50);
        assert!((0x2000..0x2200).all(|address| bus.read(address) == 0xA5));
        assert_eq!(bus.read(0x2200), 0);
    }
}

/// A driver gets the packets of a PS/2 mouse from the BIOS.
#[test]
fn a_ps2_mouse_reaches_its_driver() {
    let mut sys = machine((MachineType::PciPentium, CpuModel::IntelPentium, 8192));
    sys.set_mouse_type(MouseType::Ps2);
    sys.cpu.bios_post();
    #[rustfmt::skip]
    let driver = [
        0x55, // PUSH BP
        0x89, 0xE5, // MOV BP,SP
        0x8B, 0x46, 0x0C, 0x2E, 0xA3, 0x00, 0x05, // MOV AX,[BP+12]; MOV CS:[500h],AX
        0x8B, 0x46, 0x0A, 0x2E, 0xA3, 0x02, 0x05, // the same for X
        0x8B, 0x46, 0x08, 0x2E, 0xA3, 0x04, 0x05, // and Y
        0x2E, 0xFF, 0x06, 0x06, 0x05, // INC WORD CS:[506h]
        0x5D, // POP BP
        0xCB, // RETF
    ];
    for (address, byte) in (0x600..).zip(driver) {
        sys.cpu.bus_mut().write(address, byte);
    }
    #[rustfmt::skip]
    start(&mut sys, &[
        0xCD, 0x11, 0x89, 0xC6, // INT 11h; MOV SI,AX
        0xB8, 0x05, 0xC2, 0xB7, 0x03, 0xCD, 0x15, // C205h: packets of 3 bytes
        0x89, 0xDF, // MOV DI,BX
        0x31, 0xC0, 0x8E, 0xC0, // ES = 0
        0xBB, 0x00, 0x06, 0xB8, 0x07, 0xC2, 0xCD, 0x15, // C207h: the driver
        0xB7, 0x01, 0xB8, 0x00, 0xC2, 0xCD, 0x15, // C200h: on
        0x72, 0xFE, // JC here
        0xFB, 0xEB, 0xFE, // STI, and wait
    ]);
    let run = |sys: &mut PcSystem| {
        for _ in 0..20_000 {
            let cycles = sys.cpu.step();
            sys.cpu.bus_mut().tick(cycles, 1_000_000);
            sys.cpu.service_interrupts();
        }
    };
    run(&mut sys);
    let regs = sys.cpu.get_registers();
    assert_eq!((regs.si & 4, regs.di & 0xFFFF), (4, 0x00AA));
    sys.mouse_motion(7, 2);
    run(&mut sys);
    let word = |sys: &PcSystem, at| {
        u16::from_le_bytes([sys.cpu.bus().read(at), sys.cpu.bus().read(at + 1)])
    };
    let seen = [0x500, 0x502, 0x504, 0x506].map(|at| word(&sys, at));
    assert_eq!(seen, [0x28, 7, 0xFE, 1]);
    sys.mouse_buttons(true, false, false);
    run(&mut sys);
    assert_eq!([0x500, 0x506].map(|at| word(&sys, at)), [0x09, 2]);

    // Also when DOS has moved the data of the BIOS and uses the memory
    let bus = sys.cpu.bus_mut();
    for i in 0..0x400 {
        let byte = bus.read(0x9FC00 + i);
        bus.write(0x800 + i, byte);
        bus.write(0x9FC00 + i, 0x5A);
    }
    bus.write(0x40E, 0x80);
    bus.write(0x40F, 0x00);
    sys.mouse_buttons(false, false, false);
    run(&mut sys);
    assert_eq!([0x500, 0x506].map(|at| word(&sys, at)), [0x08, 3]);
}

/// DOS 7 moves the extended BIOS data area down. Windows 98 looks for it again
/// when it starts for the second time without a reset, and stopped with a
/// protection error when it got the old place.
#[test]
fn the_bios_finds_its_data_after_a_move() {
    let mut sys = machine((MachineType::PciPentium, CpuModel::IntelPentium, 8192));
    sys.cpu.bios_post();
    let segment = |sys: &mut PcSystem| {
        start(sys, &[0xB4, 0xC1, 0xCD, 0x15, 0xEB, 0xFE]); // MOV AH,C1h; INT 15h
        for _ in 0..100 {
            sys.cpu.step();
        }
        sys.cpu.get_registers().es
    };
    assert_eq!(segment(&mut sys), 0x9FC0);
    sys.cpu.bus_mut().write(0x40E, 0x0B);
    sys.cpu.bus_mut().write(0x40F, 0x02);
    assert_eq!(segment(&mut sys), 0x020B);
}

#[test]
fn a_ps2_mouse_belongs_to_the_newer_machines() {
    let mut sys = machine((MachineType::PciPentium, CpuModel::IntelPentium, 8192));
    assert_eq!(sys.mouse_type(), MouseType::Serial);
    sys.set_machine_option("mouse", "Ps2").unwrap();
    assert_eq!(sys.mouse_type(), MouseType::Ps2);
    assert!(sys.cpu.bus_mut().serial[0].mouse_mut().is_none());
    // An older type takes the serial mouse.
    sys.set_machine_option("machine_type", "At").unwrap();
    assert_eq!(sys.mouse_type(), MouseType::Serial);
    assert!(sys.set_machine_option("mouse", "Ps2").is_err());
}

/// The button does nothing until an operating system has asked for it, or a PC with DOS would
/// seem to be broken.
#[test]
fn the_power_button_is_for_systems_with_acpi() {
    use crate::acpi::{ENABLE, POWER_PORT};
    for (machine, has_acpi) in [
        (MachineType::Pentium440Bx, true),
        (MachineType::Unrestricted, false),
    ] {
        let mut sys = PcSystem::new();
        sys.set_machine_option("machine_type", &machine.value())
            .unwrap();
        assert!(!sys.press_power_button());
        let bus = sys.cpu.bus_mut();
        bus.io_write(0xB2, ENABLE);
        bus.acpi_command();
        bus.io_write(POWER_PORT + 3, 1);
        assert_eq!(sys.press_power_button(), has_acpi, "{machine:?}");
        let status = sys.cpu.bus_mut().io_read(POWER_PORT + 1);
        assert_eq!(status == 1, has_acpi, "{machine:?}");
        assert!(!sys.is_off());
    }
}

/// An operating system finds the tables through the ROM, turns ACPI on, and turns the
/// machine off with the registers that the tables tell about.
#[test]
fn acpi_turns_the_machine_off() {
    for config in [
        (MachineType::AcpiPentium, CpuModel::IntelPentium, 32768),
        (MachineType::Pentium440Bx, CpuModel::IntelPentiumII, 32768),
        (
            MachineType::Pentium440Bx,
            CpuModel::IntelPentiumIII,
            1 << 20,
        ),
    ] {
        turn_off_with_acpi(machine(config));
    }
}

fn turn_off_with_acpi(mut sys: PcSystem) {
    sys.cpu.bios_post();
    sys.cpu.bus_mut().io_write(0x92, 0x02);
    let bus = sys.cpu.bus();
    let dword = |at| u32::from_le_bytes(std::array::from_fn(|i| bus.read(at + i as u32)));
    let name = |at| dword(at).to_le_bytes();
    let pointer = (0xE_0000..0x10_0000)
        .step_by(16)
        .find(|at| (name(*at), name(*at + 4)) == (*b"RSD ", *b"PTR "));
    let root = dword(pointer.unwrap() + 16);
    // After the memory that the BIOS reports
    assert_eq!(root, 0x10_0000 + bus.free_extended_kb() * 1024);
    assert_eq!(name(root), *b"RSDT");
    let fixed = dword(root + 36);
    assert_eq!(name(fixed), *b"FACP");
    let (firmware, dsdt) = (dword(fixed + 36), dword(fixed + 40));
    assert_eq!((name(firmware), name(dsdt)), (*b"FACS", *b"DSDT"));
    let (command, enable) = (dword(fixed + 48) as u16, bus.read(fixed + 52));
    let (events, control) = (dword(fixed + 56) as u16, dword(fixed + 64) as u16);

    // MOV AL,enable; OUT command,AL from protected mode
    #[rustfmt::skip]
    start(&mut sys, &[
        0xFA, // CLI
        0x0F, 0x20, 0xC0, // MOV EAX,CR0
        0x0C, 0x01, // OR AL,1
        0x0F, 0x22, 0xC0, // MOV CR0,EAX
        0xB0, enable, // MOV AL,enable
        0xE6, command as u8, // OUT command,AL
        0xEB, 0xFE,
    ]);
    for _ in 0..10 {
        sys.cpu.step();
    }
    let bus = sys.cpu.bus_mut();
    assert_eq!(bus.io_read(control), 1);
    // The timer interrupts after 2.3 seconds.
    bus.io_write(events + 2, 1);
    for _ in 0..24 {
        assert_eq!(bus.io_read(events), 0);
        bus.tick(100_000_000, 1_000_000_000);
    }
    assert_eq!(bus.io_read(events), 1);
    assert!(bus.power.irq());
    // Sleep state 5 is type 0.
    bus.io_write(control + 1, 0x20);
    assert!(sys.is_off());
    sys.reset();
    assert!(!sys.is_off());
    assert_eq!(sys.cpu.bus_mut().io_read(control), 0);
}

/// The switches of the motherboard, the CMOS memory, the BIOS data area and
/// INT 11h say the same
#[test]
fn a_monochrome_adapter_is_in_the_equipment() {
    for adapter in [VideoAdapterType::Mda, VideoAdapterType::Hercules] {
        let new = |machine, cpu| {
            let mut pc = PcSystem::with_machine(machine, cpu, 640, adapter);
            let mut floppy = vec![0; 1_474_560];
            floppy[..2].copy_from_slice(&[0xEB, 0xFE]); // JMP $
            floppy[510..512].copy_from_slice(&[0x55, 0xAA]);
            pc.mount("FloppyA", &floppy).unwrap();
            pc.boot_delay_frames = 0;
            for _ in 0..30 {
                pc.step_frame().unwrap();
            }
            pc
        };
        let mut xt = new(MachineType::Xt, CpuModel::Intel8088);
        assert_eq!(xt.cpu.bus().read(0x410) & 0x30, 0x30);
        let bus = xt.cpu.bus_mut();
        bus.io_write(0x61, 0x08);
        assert_eq!(bus.io_read(0x62) & 0x03, 0x03);
        let at = new(MachineType::At, CpuModel::Intel80286);
        assert_eq!(at.cpu.bus().read(0x410) & 0x30, 0x30);
        assert_eq!(at.cpu.bus().rtc.peek(0x14) & 0x30, 0x30);
    }
    for (machine, fits) in [
        (MachineType::Unrestricted, true),
        (MachineType::Xt, true),
        (MachineType::At, true),
        (MachineType::Isa386, true),
        (MachineType::Intel420, false),
        (MachineType::Pci486, false),
        (MachineType::PciPentium, false),
        (MachineType::AcpiPentium, false),
    ] {
        assert_eq!(machine.fits_video(VideoAdapterType::Mda), fits);
        assert_eq!(machine.fits_video(VideoAdapterType::Hercules), fits);
    }
}

/// Parts that version 0.0.47 offered stay in the machines that have them, until
/// they are taken out.
#[test]
fn parts_that_are_not_offered_any_more_stay() {
    for (machine, id, kept, instead) in [
        ("Xt", "cpu_model", "Intel80186", "Intel8088"),
        ("At", "cpu_model", "Intel80386", "Intel80286"),
        ("Pci486", "accelerator", "Voodoo2", "None"),
    ] {
        let mut sys = PcSystem::new();
        let offers = |sys: &PcSystem, value: &str| {
            let options = sys.machine_options();
            let option = options.iter().find(|o| o.id == id).unwrap();
            let choice = option.choices.iter().find(|c| c.value == value).unwrap();
            (option.value.clone(), choice.fits(Some(machine)))
        };
        sys.set_machine_option("machine_type", machine).unwrap();
        assert!(!offers(&sys, kept).1, "{machine}");
        // As a project does it when it opens
        sys.set_machine_option(id, kept).unwrap();
        sys.set_machine_option("machine_type", machine).unwrap();
        sys.set_machine_option("memory_kb", "640").ok();
        sys.reset();
        assert_eq!(offers(&sys, kept), (kept.into(), true));
        sys.set_machine_option(id, instead).unwrap();
        assert_eq!(offers(&sys, kept), (instead.into(), false));
    }

    // A 386 in an AT goes along to its own motherboard.
    let mut sys = PcSystem::new();
    sys.set_machine_option("machine_type", "At").unwrap();
    sys.set_machine_option("cpu_model", "Intel80386").unwrap();
    sys.set_machine_option("machine_type", "Isa386").unwrap();
    assert_eq!(sys.cpu_model(), CpuModel::Intel80386);
}

/// The motherboard with the chipset of the 486 has its disks on the ISA bus, so
/// nothing on the PCI bus tells of them.
#[test]
fn the_486_has_its_own_chipset() {
    let mut sys = machine((MachineType::Intel420, CpuModel::Intel80486, 8192));
    let mut image = vec![0; 1 << 20];
    image[512..1024].fill(0xA5);
    sys.mount("HardDrive", &image).unwrap();
    sys.set_machine_option("network_card", "Rtl8029").unwrap();
    sys.set_machine_option("video_mode", "SVGA").unwrap();
    sys.cpu.bios_post();
    let bus = sys.cpu.bus_mut();
    let mut devices = Vec::new();
    for function in 0..=0xFF_u32 {
        let mut config = |register: u32| {
            bus.io_write_dword(0xCF8, 0x8000_0000 | function << 8 | register);
            bus.io_read_dword(0xCFC)
        };
        let (id, class) = (config(0x00), config(0x08));
        if id != !0 {
            devices.push((function >> 3, function & 7, id, class));
        }
    }
    let expected = [
        (0, 0, 0x0483_8086, 0x0600_0001),
        (2, 0, 0x0484_8086, 0),
        (4, 0, 0x8029_10EC, 0x0200_0000),
        (6, 0, 0x00B8_1013, 0x0300_0000),
    ];
    assert_eq!(devices, expected);
    // The interrupt of the network card, in slot 3
    bus.io_write_dword(0xCF8, 0x8000_1060);
    assert_eq!(bus.io_read_dword(0xCFC), 0x800B_8080);

    // Sector 1, read by the processor
    for (port, value) in [
        (0x1F6, 0xE0),
        (0x1F2, 1),
        (0x1F3, 1),
        (0x1F4, 0),
        (0x1F5, 0),
    ] {
        bus.io_write(port, value);
    }
    bus.io_write(0x1F7, 0x20);
    // One sector takes the disk less than this.
    sys.cpu.bus_mut().tick(50_000_000, 50_000_000);
    assert_eq!(sys.cpu.bus_mut().io_read(0x1F7) & 0x88, 0x08);
    assert_eq!(sys.cpu.bus_mut().io_read_word(0x1F0), 0xA5A5);
}

/// What an operating system sees of the 440BX. It is a promise to installed systems.
#[test]
fn the_440bx_has_its_own_chipset() {
    let mut sys = machine((MachineType::Pentium440Bx, CpuModel::IntelPentiumIII, 98304));
    sys.set_machine_option("video_mode", "SVGA").unwrap();
    sys.set_machine_option("network_card", "Rtl8029").unwrap();
    sys.cpu.bios_post();
    let bus = sys.cpu.bus_mut();
    let mut config = |function: u32, register: u32| {
        bus.io_write_dword(0xCF8, 0x8000_0000 | function << 8 | register);
        bus.io_read_dword(0xCFC)
    };
    let devices: Vec<_> = (0..0x200)
        .map(|f| (f >> 3, f & 7, config(f, 0x00), config(f, 0x08)))
        .filter(|(_, _, id, _)| *id != !0)
        .collect();
    let expected = [
        (0, 0, 0x7190_8086, 0x0600_0002),
        (1, 0, 0x7191_8086, 0x0604_0002),
        (7, 0, 0x7110_8086, 0x0601_0002),
        (7, 1, 0x7111_8086, 0x0101_8001),
        (7, 3, 0x7113_8086, 0x0680_0002),
        (8, 0, 0x00B8_1013, 0x0300_0000),
        (10, 0, 0x8029_10EC, 0x0200_0000),
    ];
    assert_eq!(devices, expected);
    // Modules of 64 MB and 32 MB, with two rows each
    assert_eq!(
        (config(0, 0x60), config(0, 0x64)),
        (0x0C0A_0804, 0x0C0C_0C0C)
    );
    assert_eq!(config(0, 0x74) as u16, 0x50);
    // The capability AGP
    assert_eq!(config(0, 0x34), 0xA0);
    assert_eq!(
        (config(0, 0xA0), config(0, 0xA4)),
        (0x0010_0002, 0x1F00_0203)
    );
    // The bridge leads to bus 1, with closed windows.
    assert_eq!(config(1 << 3, 0x18), 0x0001_0100);
    assert_eq!(config(1 << 3, 0x20), 0x0000_FFF0);
    // Ultra DMA, and the interrupt of the network card
    assert_eq!(config(7 << 3 | 1, 0x48), 0x2222_000F);
    assert_eq!(config(7 << 3, 0x60), 0x800B_8080);
}

#[test]
fn the_aperture_of_the_440bx_has_a_size() {
    let mut sys = machine((MachineType::Pentium440Bx, CpuModel::IntelPentiumII, 65536));
    let bus = sys.cpu.bus_mut();
    let mut aperture = |size: Option<u32>, address: u32| {
        if let Some(size) = size {
            bus.io_write_dword(0xCF8, 0x8000_00B4);
            bus.io_write(0xCFC, size as u8);
        }
        bus.io_write_dword(0xCF8, 0x8000_0010);
        let before = bus.io_read_dword(0xCFC);
        bus.io_write_dword(0xCFC, address);
        (before, bus.io_read_dword(0xCFC))
    };
    assert_eq!(aperture(None, !0), (0xD000_0008, 0xFC00_0008));
    assert_eq!(aperture(Some(0x3F), !0), (0xFC00_0008, 0xFFC0_0008));
    assert_eq!(aperture(Some(0x20), !0), (0xF800_0008, 0xF800_0008));
    // 256 MB
    assert_eq!(aperture(Some(0), 0xCFFF_FFFF), (0xF000_0008, 0xC000_0008));
}

/// The memory ends at its size, the modules say the same, and it can all be used.
#[test]
fn the_440bx_has_up_to_1_gb() {
    const MB: u32 = 1 << 20;
    for mb in [16, 256, 512, 1024] {
        let mut sys = machine((
            MachineType::Pentium440Bx,
            CpuModel::IntelPentiumIII,
            mb * 1024,
        ));
        assert_eq!(sys.memory_kb(), mb * 1024);
        sys.cpu.bios_post();
        let bus = sys.cpu.bus_mut();
        bus.io_write(0x92, 0x02);
        assert_eq!(
            0x10_0000 + bus.free_extended_kb() * 1024 + 0x1_0000,
            mb * MB
        );
        // The last byte is that of the reserved area. Then there is nothing.
        bus.write(mb * MB - 1, 0x5A);
        assert_eq!((bus.read(mb * MB - 1), bus.read(mb * MB)), (0x5A, 0xFF));
        bus.io_write_dword(0xCF8, 0x8000_0064);
        assert_eq!(bus.io_read_dword(0xCFC) >> 24, mb / 8);

        // The size of a row and how many there are, from the description of each module
        let mut found = 0;
        for slot in 0..4 {
            let mut read = |at: u8| {
                bus.io_write(0x5000, 0xFF);
                bus.io_write(0x5003, at);
                bus.io_write(0x5004, 0xA1 | slot << 1);
                bus.io_write(0x5002, 0x48);
                bus.tick(5_000_000, 1_000_000_000);
                (bus.io_read(0x5000) == 0x02).then(|| bus.io_read(0x5005) as u32)
            };
            if let (Some(rows), Some(size)) = (read(5), read(31)) {
                found += rows * size * 4;
            }
        }
        assert_eq!(found, mb);
    }
}

#[test]
fn only_the_440bx_has_more_than_256_mb() {
    let mut sys = PcSystem::new();
    let limit = sys.set_machine_option("memory_kb", "524288");
    assert!(matches!(limit, Err(OptionError::DoesNotFit { .. })));
    for (id, value) in [
        ("machine_type", "Pentium440Bx"),
        ("cpu_model", "IntelPentiumIII"),
        ("memory_kb", "1048576"),
    ] {
        sys.set_machine_option(id, value).unwrap();
    }
    assert_eq!(sys.memory_kb(), 1 << 20);
    // It shrinks with a motherboard that cannot have so much.
    sys.set_machine_option("machine_type", "Pentium440Fx")
        .unwrap();
    assert_eq!(sys.memory_kb(), 1 << 18);
}

/// The SMBus interrupts at the end of a transfer, if it is to.
#[test]
fn the_smbus_uses_irq_9() {
    let mut sys = machine((MachineType::Pentium440Bx, CpuModel::IntelPentiumII, 65536));
    sys.cpu.bios_post();
    let bus = sys.cpu.bus_mut();
    let mut request = |control: u8| {
        bus.io_write(0x5000, 0xFF);
        bus.io_write(0x5004, 0xA1);
        bus.io_write(0x5002, control);
        bus.tick(5_000_000, 1_000_000_000);
        // Which lines interrupt, in the second controller
        bus.io_write(0xA0, 0x0A);
        bus.io_read(0xA0) & 0x02 != 0
    };
    assert!(!request(0x48));
    assert!(request(0x49));
}

/// The first 486 motherboard, with chips that no real one had, is only there for the
/// machines that have it.
#[test]
fn the_old_486_motherboard_stays_where_it_is() {
    let offered = |sys: &PcSystem, machine: &str| {
        let option = &sys.machine_options()[0];
        let offered = option.choices.iter().filter(|c| c.fits(Some(machine)));
        offered.map(|c| c.value.clone()).collect::<Vec<_>>()
    };
    let mut sys = PcSystem::new();
    let new = offered(&sys, "Unrestricted");
    assert_eq!(new.len(), MachineType::ALL.len() - 1);
    assert!(!new.contains(&"Pci486".into()));
    sys.set_machine_option("machine_type", "Pci486").unwrap();
    assert!(offered(&sys, "Pci486").contains(&"Pci486".into()));
    sys.set_machine_option("memory_kb", "65536").unwrap();
    sys.reset();
    assert_eq!(sys.machine_type(), MachineType::Pci486);
    assert_eq!(sys.cpu_model(), CpuModel::Intel80486);
}

fn value(sys: &PcSystem, id: &str) -> Option<String> {
    let mut options = sys.machine_options().into_iter();
    options.find(|o| o.id == id).map(|o| o.value)
}

#[test]
fn the_clock_changes_without_a_restart() {
    let mut sys = PcSystem::with_config(CpuModel::Intel80386, 1024, VideoAdapterType::Vga);
    assert_eq!(value(&sys, "cpu_speed").unwrap(), "Automatic");
    assert_eq!(sys.cpu_speed_mhz(), 20.0);
    // Jumps to itself
    let mut floppy = vec![0; 1_474_560];
    floppy[..2].copy_from_slice(&[0xEB, 0xFE]);
    floppy[510..512].copy_from_slice(&[0x55, 0xAA]);
    sys.mount("FloppyA", &floppy).unwrap();
    let cycles = |sys: &mut PcSystem| {
        let before = sys.cycles;
        for _ in 0..60 {
            sys.step_frame().unwrap();
        }
        (sys.cycles - before) as f64 / 1e6
    };
    sys.boot_delay_frames = 1;
    cycles(&mut sys);
    // A second takes as many cycles as the clock says, and the machine goes on.
    for (speed, mhz) in [("40", 40.0), ("4.77", 4.77), ("Automatic", 20.0)] {
        sys.set_machine_option("cpu_speed", speed).unwrap();
        assert!(sys.boot_started);
        assert_eq!(sys.cpu_speed_mhz(), mhz);
        let ran = cycles(&mut sys);
        assert!((ran / mhz - 1.0).abs() < 0.02, "{speed}: {ran}");
    }
    assert!(sys.set_machine_option("cpu_speed", "34").is_err());
}

#[test]
fn the_clock_fits_the_type() {
    let mut sys = PcSystem::new();
    sys.set_machine_option("cpu_speed", "233").unwrap();
    // It stays when the machine is built again,
    sys.set_machine_option("memory_kb", "512").unwrap();
    assert_eq!(sys.cpu_speed_mhz(), 233.0);
    // and changes with a type that never had it.
    sys.set_machine_option("machine_type", "Xt").unwrap();
    assert_eq!(sys.cpu_speed_mhz(), 10.0);
    let error = sys.set_machine_option("cpu_speed", "233");
    assert!(matches!(error, Err(OptionError::DoesNotFit { .. })));
}

#[test]
fn the_ultrasound_is_beside_the_other_cards() {
    let mut sys = PcSystem::new();
    sys.set_machine_option("machine_type", "AcpiPentium")
        .unwrap();
    assert_eq!(value(&sys, "ultrasound").unwrap(), "off");
    // Without the card there is nothing at its ports.
    assert_eq!(sys.cpu.bus_mut().io_read(0x342), 0xFF);
    let without = sys.cpu.bus().rom().to_vec();

    sys.set_machine_option("ultrasound", "on").unwrap();
    sys.set_machine_option("sound_card", "SoundBlaster16")
        .unwrap();
    sys.reset();
    assert_eq!(value(&sys, "ultrasound").unwrap(), "on");
    sys.cpu.bus_mut().io_write(0x342, 0x15);
    assert_eq!(sys.cpu.bus_mut().io_read(0x342), 0x15);
    // Its interrupt is not one for PCI devices, and the BIOS says so.
    assert_eq!(sys.cpu.bus().pci_irqs(), 0x0600);
    assert!(sys.cpu.bus().rom() != without);
    sys.set_machine_option("network_card", "Ne2000").unwrap();
    assert_eq!(sys.cpu.bus().pci_irqs(), 0x0200);

    for (id, value) in [("network_card", "None"), ("ultrasound", "off")] {
        sys.set_machine_option(id, value).unwrap();
    }
    assert!(sys.cpu.bus().rom() == without);
    sys.set_machine_option("ultrasound", "on").unwrap();
    // The XT has no slot for it.
    sys.set_machine_option("machine_type", "Xt").unwrap();
    assert_eq!(value(&sys, "ultrasound").unwrap(), "off");
    let error = sys.set_machine_option("ultrasound", "on");
    assert!(matches!(error, Err(OptionError::DoesNotFit { .. })));
}

/// The example of Disney's guide, which sends a tone of 500 Hz
#[rustfmt::skip]
const SOUND_SOURCE_PROGRAM: [u8; 46] = [
    0xFA, // CLI
    0xBA, 0x7A, 0x03, 0xB0, 0x04, 0xEE, // MOV DX,37Ah; MOV AL,4; OUT DX,AL: on
    0x31, 0xDB, // XOR BX,BX: number of the sample
    0xBA, 0x79, 0x03, // wait: MOV DX,379h
    0xEC, 0xA8, 0x40, 0x75, 0xFB, // full: IN AL,DX; TEST AL,40h; JNZ full
    0xB0, 0x40, // MOV AL,64
    0x80, 0xFB, 0x07, 0x72, 0x02, // CMP BL,7; JB first
    0xB0, 0xC0, // MOV AL,192
    0x4A, 0xEE, // first: DEC DX; OUT DX,AL
    0x42, 0x42, 0xB0, 0x0C, 0xEE, // INC DX; INC DX; MOV AL,0Ch; OUT DX,AL
    0xB0, 0x04, 0xEE, // MOV AL,4; OUT DX,AL
    0x43, 0x80, 0xFB, 0x0E, 0x72, 0xDF, // INC BX; CMP BL,14; JB wait
    0x31, 0xDB, 0xEB, 0xDB, // XOR BX,BX; JMP wait
];

/// How often the sound crosses its middle upwards in half a second
fn rising_edges(sys: &mut PcSystem) -> usize {
    let mut samples = Vec::new();
    for _ in 0..30 {
        sys.step_frame().unwrap();
        let sound = sys.get_audio_samples(735);
        samples.extend(sound.iter().step_by(2).copied());
    }
    samples.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count()
}

#[test]
fn a_program_plays_with_the_disney_sound_source() {
    let mut sys = PcSystem::new();
    sys.boot_delay_frames = 0;
    for (id, device) in [("port_sound", "DisneySoundSource"), ("machine_type", "At")] {
        sys.set_machine_option(id, device).unwrap();
    }
    assert_eq!(value(&sys, "port_sound").unwrap(), "DisneySoundSource");
    sys.boot_delay_frames = 0;
    sys.step_frame().unwrap();
    assert_eq!(
        sys.cpu.bus_mut().io_read(0x37A),
        0xEC,
        "the BIOS turns it off"
    );
    start(&mut sys, &SOUND_SOURCE_PROGRAM);
    rising_edges(&mut sys);
    let count = rising_edges(&mut sys);
    assert!((248..=252).contains(&count), "{count}");

    // Without the device the program waits for ever, and it is silent.
    sys.set_machine_option("port_sound", "None").unwrap();
    sys.boot_delay_frames = 0;
    sys.step_frame().unwrap();
    start(&mut sys, &SOUND_SOURCE_PROGRAM);
    rising_edges(&mut sys);
    assert_eq!(rising_edges(&mut sys), 0);
}

#[test]
fn a_coprocessor_is_for_processors_without() {
    let mut sys = PcSystem::new();
    // The 8088 has a socket for an 8087, which there is not.
    assert_eq!(value(&sys, "coprocessor"), None);
    sys.set_machine_option("coprocessor", "on").unwrap();
    assert!(!sys.cpu.cpu.has_fpu());

    for cpu in ["Intel80286", "Intel80386", "Intel80486SX"] {
        sys.set_machine_option("cpu_model", cpu).unwrap();
        assert_eq!(value(&sys, "coprocessor").unwrap(), "off", "{cpu}");
        sys.set_machine_option("coprocessor", "on").unwrap();
        assert!(sys.cpu.cpu.has_fpu());
        // Also after a reset, and with other parts
        sys.reset();
        sys.set_machine_option("memory_kb", "2048").unwrap();
        sys.set_machine_option("memory_kb", "1024").unwrap();
        assert_eq!(value(&sys, "coprocessor").unwrap(), "on", "{cpu}");
        sys.set_machine_option("coprocessor", "off").unwrap();
        assert!(!sys.cpu.cpu.has_fpu());
    }
    // One on the chip is not taken for a coprocessor.
    sys.set_machine_option("cpu_model", "Intel80486DX2")
        .unwrap();
    assert_eq!(value(&sys, "coprocessor"), None);
    assert!(sys.cpu.cpu.has_fpu());
    sys.set_machine_option("cpu_model", "Intel80386").unwrap();
    assert_eq!(value(&sys, "coprocessor").unwrap(), "off");
}

/// The sound card for PCI plays from the memory and shares its interrupt with the
/// network card.
#[test]
fn the_audio_pci_plays_beside_a_network_card() {
    let mut sys = PcSystem::new();
    sys.set_machine_option("machine_type", "At").unwrap();
    assert!(sys.set_machine_option("sound_card", "AudioPci").is_err());
    for (id, value) in [
        ("machine_type", "AcpiPentium"),
        ("network_card", "Rtl8139"),
        ("sound_card", "AudioPci"),
    ] {
        sys.set_machine_option(id, value).unwrap();
    }
    let bus = sys.cpu.bus_mut();
    let config = |bus: &mut PcBus, register: u32, value: Option<u32>| {
        let slot = crate::pci::COMMON_PLACES.sound as u32;
        bus.io_write_dword(0xCF8, 0x8000_0000 | slot << 8 | register);
        if let Some(value) = value {
            bus.io_write_dword(0xCFC, value);
        }
        bus.io_read_dword(0xCFC)
    };
    assert_eq!(config(bus, 0x00, None), 0x1371_1274);
    assert_eq!(config(bus, 0x3C, None) & 0xFFFF, 0x010B);
    assert_eq!(config(bus, 0x10, None), 0xC401);
    config(bus, 0x04, Some(0x05));
    let ports = 0xC400;
    for v in 0x9000..0xA000 {
        bus.write_ram(v, &[0xC0]);
    }
    // The volumes, the rate of 24 kHz, and the place in the memory
    for (register, value) in [
        (0x14, 0x0002_0000),
        (0x14, 0x0018_0808),
        (0x10, 0x7E << 25 | 1 << 24 | 0x1000),
        (0x10, 0x7F << 25 | 1 << 24 | 0x1000),
        (0x10, 0x75 << 25 | 1 << 24 | 8 << 10),
        (0x0C, 0x0C),
        (0x38, 0x9000),
        (0x3C, 0x3FF),
        (0x28, 99),
        (0x20, 1 << 9),
        (0x00, 1 << 5),
    ] {
        bus.io_write_dword(ports + register, value);
    }
    bus.audio_samples(1000);
    bus.tick(20_000, 1_000_000);
    let samples = bus.audio_samples(800);
    assert_eq!(samples[1598..], [0x4000; 2]);
    // Its interrupt is there, until software has seen it.
    let requests = |bus: &mut PcBus| {
        bus.io_write(0xA0, 0x0A);
        bus.io_read(0xA0)
    };
    assert_eq!(requests(bus), 1 << 3);
    bus.io_write_dword(ports + 0x20, 0);
    assert_eq!(requests(bus), 0);
    sys.set_machine_option("machine_type", "At").unwrap();
    // The nearest card that fits
    assert_eq!(sys.sound_card(), SoundCardType::SoundBlaster16);
}

/// A PC that plays two tones with the AudioPCI, see `audio_pci.asm`. The bits of
/// `outputs` say which of them are on.
fn audio_pci_program(machine: &str, cpu: &str, outputs: u8) -> PcSystem {
    let mut sys = PcSystem::new();
    for (id, value) in [
        ("machine_type", machine),
        ("cpu_model", cpu),
        ("sound_card", "AudioPci"),
    ] {
        sys.set_machine_option(id, value).unwrap();
    }
    let program = include_bytes!("../../../../test_roms/pc/audio_pci/audio_pci.bin");
    let mut floppy = vec![0; 1_474_560];
    floppy[..512].copy_from_slice(program);
    floppy[509] = outputs;
    sys.mount("FloppyA", &floppy).unwrap();
    sys.boot_delay_frames = 0;
    sys
}

/// The processor sets up both outputs of the card with a rate and a format of their own
/// and serves their interrupts. Each is heard with the right pitch and level, and
/// together they are the sum.
fn two_tones_at_once(machine: &str, cpu: &str) {
    const FRAMES: usize = 30;
    const SECONDS: f64 = FRAMES as f64 / 60.0;
    let left = |samples: &[i16]| -> Vec<i16> { samples.iter().step_by(2).copied().collect() };
    let right = |samples: &[i16]| left(&samples[1..]);
    let level = |samples: &[i16]| {
        let (low, high) = (samples.iter().min(), samples.iter().max());
        (*low.unwrap(), *high.unwrap())
    };
    let play = |outputs: u8| {
        let mut sys = audio_pci_program(machine, cpu, outputs);
        for _ in 0..10 {
            sys.step_frame().unwrap();
            sys.get_audio_samples(735);
        }
        let counts = |sys: &PcSystem| {
            [0x600, 0x602].map(|at| {
                let bus = sys.cpu.bus();
                u16::from_le_bytes([bus.read(at), bus.read(at + 1)])
            })
        };
        let before = counts(&sys);
        let mut samples = Vec::new();
        for _ in 0..FRAMES {
            sys.step_frame().unwrap();
            samples.extend(sys.get_audio_samples(735));
        }
        let after = counts(&sys);
        let interrupts = [after[0] - before[0], after[1] - before[1]];
        (sys, samples, interrupts)
    };
    let assert_rate = |count: u16, hz: f64| {
        let expected = hz * SECONDS;
        assert!(
            (count as f64 - expected).abs() <= 1.0,
            "{count}, {expected}"
        );
    };

    let (_, first, interrupts) = play(1 << 6);
    assert_tone(&first, 2, 44_100, 441.0);
    assert_eq!(level(&left(&first)), (-4096, 4096));
    assert_eq!(left(&first), right(&first));
    assert_rate(interrupts[0], 22_050.0 / 1103.0);
    assert_eq!(interrupts[1], 0);

    let (_, second, interrupts) = play(1 << 5);
    assert_tone(&second, 2, 44_100, 1102.5);
    assert_eq!(level(&left(&second)), (-6144, 6144));
    assert_eq!(level(&right(&second)), (-3072, 3072));
    assert_eq!(interrupts[0], 0);
    assert_rate(interrupts[1], 100.0);

    let (mut sys, both, interrupts) = play(1 << 6 | 1 << 5);
    assert_rate(interrupts[0], 22_050.0 / 1103.0);
    assert_rate(interrupts[1], 100.0);
    for ((both, first), second) in both.iter().zip(&first).zip(&second) {
        // Each is rounded by itself.
        assert!(
            (both - (first + second)).abs() <= 2,
            "{both} {first} {second}"
        );
    }

    // Both go on from a save state.
    let mut other = audio_pci_program(machine, cpu, 1 << 6 | 1 << 5);
    let sound = |sys: &mut PcSystem, _| sys.get_audio_samples(735);
    check_save_state(&mut sys, &mut other, 10, sound).unwrap();
}

#[test]
fn the_audio_pci_plays_two_tones_at_once_on_the_440bx() {
    two_tones_at_once("Pentium440Bx", "IntelPentiumII");
}

#[test]
fn the_audio_pci_plays_two_tones_at_once_on_the_430tx() {
    two_tones_at_once("AcpiPentium", "IntelPentiumMMX");
}

/// The USB controller asks the mouse in the memory of the machine and has an interrupt
/// that the BIOS tells of. Without the mouse there is no controller.
#[test]
fn a_usb_mouse_reaches_its_driver() {
    const PLACE: u8 = emu_core::pci::function_number(7, 2);
    let config = |bus: &mut PcBus, register: u32| {
        bus.io_write_dword(0xCF8, 0x8000_0000 | (PLACE as u32) << 8 | register);
        bus.io_read_dword(0xCFC)
    };
    // How many devices the routing table has: 7 to 11, or the slots only
    let routes = |sys: &PcSystem| {
        let bus = sys.cpu.bus();
        let table = (0xF_0000..0x10_0000)
            .step_by(16)
            .find(|at| (0..4).all(|i| bus.read(at + i) == b"$PIR"[i as usize]));
        let table = table.unwrap();
        let sum = (0..bus.read(table + 6) as u32)
            .fold(0u8, |sum, i| sum.wrapping_add(bus.read(table + i)));
        assert_eq!(sum, 0);
        (bus.read(table + 6) - 32) / 16
    };
    let mut sys = PcSystem::new();
    sys.set_machine_option("machine_type", "Pci486").unwrap();
    assert!(sys.set_machine_option("mouse", "Usb").is_err());
    sys.set_machine_option("machine_type", "PciPentium")
        .unwrap();
    assert_eq!(config(sys.cpu.bus_mut(), 0), u32::MAX);
    assert_eq!(routes(&sys), 4);
    sys.set_machine_option("mouse", "Usb").unwrap();
    assert_eq!(sys.mouse_type(), MouseType::Usb);
    assert_eq!(routes(&sys), 5);

    let bus = sys.cpu.bus_mut();
    assert_eq!(config(bus, 0x00), 0x7020_8086);
    // The driver of Windows 98 does not start revision 0.
    assert_eq!(config(bus, 0x08), 0x0C03_0001);
    assert_eq!(config(bus, 0x3C) & 0xFFFF, 0x040B);
    let ports = config(bus, 0x20) & !1;
    // The device is not configured, so its endpoint 1 stalls.
    let dword = |bus: &mut PcBus, at: usize, value: u32| bus.write_ram(at, &value.to_le_bytes());
    for frame in 0..1024 {
        dword(bus, 0x8000 + frame * 4, 0x9000);
    }
    dword(bus, 0x9000, 1);
    dword(bus, 0x9004, 1 << 26 | 1 << 24 | 1 << 23);
    dword(bus, 0x9008, 7 << 21 | 1 << 15 | 0x69);
    bus.io_write_word((ports + 0x10) as u16, 4);
    bus.io_write_dword(ports as u16 + 8, 0x8000);
    bus.io_write_word(ports as u16 + 4, 0x0F);
    bus.io_write_word(ports as u16, 1);
    let requests = |bus: &mut PcBus| {
        bus.io_write(0xA0, 0x0A);
        bus.io_read(0xA0)
    };
    assert_eq!(requests(bus), 0);
    bus.tick(2000, 1_000_000);
    assert_eq!(requests(bus), 1 << 3);
    assert_eq!(bus.read(0x9006) & 0xC0, 0x40);
    // A save state has the controller too.
    let state = sys.save_state();
    let bus = sys.cpu.bus_mut();
    bus.io_write_word(ports as u16 + 2, 0x3F);
    assert_eq!(requests(bus), 0);
    sys.load_state(&state).unwrap();
    let bus = sys.cpu.bus_mut();
    assert_eq!(bus.io_read_word(ports as u16 + 2), 0x03);
    assert_eq!(requests(bus), 1 << 3);

    // An older type takes the serial mouse.
    sys.set_machine_option("machine_type", "At").unwrap();
    assert_eq!(sys.mouse_type(), MouseType::Serial);
}

//! What a BIOS from a file needs that the built-in BIOS does without.
//!
//! Such a BIOS is x86 code that works on the chips alone, so none of the services
//! in Rust are there, apart from those of the video adapter: real EGA and VGA
//! adapters bring their own BIOS in a ROM, and so do these. The ROM is made here.
//! It hooks INT 10h and calls the emulator, with the same functions as the
//! built-in BIOS has. A BIOS for PCI finds it on the SVGA adapter and copies it to
//! C0000h; others look there.
//!
//! The BIOS is also in the last 256 KB of the address space, and has
//! [shadow memory](crate::shadow) in the machines with PCI.
//!
//! # References
//! - IBM PC/AT Technical Reference: ROM scan, layout of adapter ROMs
//! - PCI Local Bus Specification 2.1, section 6.3 (expansion ROMs)
//! - Plug and Play BIOS Specification 1.0a: adapter ROM header

use crate::bios::HLE_TRAP_OPCODE;
use crate::bios_io::{RUNNER, RUNNER_OFFSET};
use crate::bios_tables::set_checksum;
use crate::bus::VideoAdapterType;
use crate::shadow::ShadowMemory;

pub const VIDEO_ROM_SEGMENT: u16 = 0xC000;
pub const VIDEO_ROM_SIZE: usize = 0x8000;
/// INT 10h in it
pub const VIDEO_ENTRY: u16 = 0x0100;
/// The trap for when the BIOS starts the ROM
pub const TRAP_VIDEO_START: u8 = 0xFD;
const VIDEO_START: usize = 0x0110;
const PCI_DATA: usize = 0x0040;

/// The tables of the video functions, as places in the built-in BIOS
const TABLES: std::ops::Range<usize> = 0xA000..0xE280;
/// How far they are moved down to be in the ROM
const MOVED: u16 = 0x8000;

const _: () = assert!(RUNNER_OFFSET as usize + RUNNER.len() <= TABLES.start - MOVED as usize);
const _: () = assert!(TABLES.end - MOVED as usize <= VIDEO_ROM_SIZE);

/// Where the ROM of the video adapter has what is at `offset` in the built-in BIOS
pub fn video_rom_place(offset: u16) -> (u16, u16) {
    debug_assert!(TABLES.contains(&(offset as usize)));
    (VIDEO_ROM_SEGMENT, offset - MOVED)
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct ExternalBios {
    /// The whole file, which ends with the address space
    #[serde(skip)]
    image: Vec<u8>,
    #[serde(skip)]
    video_rom: Vec<u8>,
    pub shadow: ShadowMemory,
    /// Where the ROM of the SVGA adapter is on the PCI bus, if it is on
    pub video_rom_address: Option<u32>,
}

impl ExternalBios {
    pub fn new(image: &[u8], video: VideoAdapterType) -> Self {
        Self {
            image: image.to_vec(),
            video_rom: video_rom(video),
            ..Self::default()
        }
    }

    pub fn video_rom(&self) -> &[u8] {
        &self.video_rom
    }

    /// Take the files from the machine that a loaded save state replaces
    pub fn take_image(&mut self, running: &mut Self) {
        self.image = std::mem::take(&mut running.image);
        self.video_rom = std::mem::take(&mut running.video_rom);
    }

    /// A byte of the ROMs above the RAM
    pub fn read_high(&self, address: u32) -> Option<u8> {
        let from_end = !address as usize;
        if from_end < self.image.len() {
            return Some(self.image[self.image.len() - 1 - from_end]);
        }
        let offset = address.checked_sub(self.video_rom_address?)?;
        self.video_rom.get(offset as usize).copied()
    }
}

/// What a BIOS for PCI wants to know about the ROM of a video adapter
pub fn write_pci_data(rom: &mut [u8], video: VideoAdapterType) {
    let mut put = |at: usize, bytes: &[u8]| rom[at..at + bytes.len()].copy_from_slice(bytes);
    put(0x18, &(PCI_DATA as u16).to_le_bytes());
    // For the PCI adapters: a VGA with code for PCs, the only one in the ROM
    let units = (VIDEO_ROM_SIZE / 512) as u8;
    let id = match video {
        VideoAdapterType::GeForce3 => b"\xDE\x10\x00\x02",
        VideoAdapterType::Voodoo3 => b"\x1A\x12\x05\x00",
        _ => b"\x13\x10\xB8\x00",
    };
    put(PCI_DATA, b"PCIR");
    put(PCI_DATA + 4, id);
    put(PCI_DATA + 0x0A, &[0x18, 0, 0, 0, 0, 0x03]);
    put(PCI_DATA + 0x10, &[units, 0, 0, 0, 0, 0x80]);
}

/// The ROM of a video adapter
pub fn video_rom(video: VideoAdapterType) -> Vec<u8> {
    // The tables are the same as in the built-in BIOS.
    let mut bios = vec![0; 0x1_0000];
    crate::bios::write_video_data(&mut bios);
    let mut rom = vec![0; VIDEO_ROM_SIZE];
    let tables = TABLES.start - MOVED as usize..TABLES.end - MOVED as usize;
    rom[tables].copy_from_slice(&bios[TABLES]);

    write_pci_data(&mut rom, video);
    let mut put = |at: usize, bytes: &[u8]| rom[at..at + bytes.len()].copy_from_slice(bytes);
    // The signature, the size in units of 512 bytes, and a jump to the start
    let [low, high] = (VIDEO_START as u16 - 6).to_le_bytes();
    put(0, &[0x55, 0xAA, (VIDEO_ROM_SIZE / 512) as u8]);
    put(3, &[0xE9, low, high]);
    // Programs look for "IBM" here to tell a VGA from other adapters.
    put(0x1E, b"IBM VGA Compatible");
    // IRET after the service, and a far return after the start
    put(VIDEO_ENTRY as usize, &[HLE_TRAP_OPCODE, 0x10, 0xCF]);
    put(VIDEO_START, &[HLE_TRAP_OPCODE, TRAP_VIDEO_START, 0xCB]);
    put(RUNNER_OFFSET as usize, RUNNER);
    if video == VideoAdapterType::GeForce3 {
        crate::geforce_bios::write_driver_tables(&mut rom);
    }
    set_checksum(&mut rom, VIDEO_ROM_SIZE - 1);
    rom
}

#[cfg(test)]
mod tests {
    use crate::{MachineType, PcSystem, VideoAdapterType};
    use emu_core::cpu_8086::{CpuModel, Memory8086};
    use emu_core::pci::{CONFIG_ADDRESS, CONFIG_DATA};
    use emu_core::state_check::check_save_state;
    use emu_core::System;

    /// A small BIOS: it points INT 10h at itself, starts the ROM of the video
    /// adapter if there is one, writes an A with INT 10h, counts at 500h and halts.
    /// Assembled (NASM) from:
    ///
    /// ```text
    ///         cli
    ///         xor ax, ax
    ///         mov ss, ax
    ///         mov sp, 7000h
    ///         mov ds, ax
    ///         mov word [40h], 0
    ///         mov word [42h], 0F000h
    ///         mov ax, 0C000h
    ///         mov es, ax
    ///         cmp word [es:0], 0AA55h
    ///         jne done
    ///         call 0C000h:0003h
    ///         mov ax, 0E41h
    ///         mov bx, 7
    ///         int 10h
    /// done:   inc byte [500h]
    /// halt:   hlt
    ///         jmp halt
    /// ```
    const CODE: &[u8] = &[
        0xFA, 0x31, 0xC0, 0x8E, 0xD0, 0xBC, 0x00, 0x70, 0x8E, 0xD8, 0xC7, 0x06, 0x40, 0x00, 0x00,
        0x00, 0xC7, 0x06, 0x42, 0x00, 0x00, 0xF0, 0xB8, 0x00, 0xC0, 0x8E, 0xC0, 0x26, 0x81, 0x3E,
        0x00, 0x00, 0x55, 0xAA, 0x75, 0x0D, 0x9A, 0x03, 0x00, 0x00, 0xC0, 0xB8, 0x41, 0x0E, 0xBB,
        0x07, 0x00, 0xCD, 0x10, 0xFE, 0x06, 0x00, 0x05, 0xF4, 0xEB, 0xFD,
    ];
    const DONE: u32 = 0x500;

    /// The BIOS with `size` bytes, which are all different from RAM
    fn bios(size: usize) -> Vec<u8> {
        let mut image = vec![0x5A; size];
        let segment = size - 0x1_0000;
        image[segment..segment + CODE.len()].copy_from_slice(CODE);
        // JMP F000:0000
        image[size - 16..size - 11].copy_from_slice(&[0xEA, 0x00, 0x00, 0x00, 0xF0]);
        image
    }

    fn machine(kind: MachineType, cpu: CpuModel, video: VideoAdapterType) -> PcSystem {
        let kb = if kind == MachineType::Xt { 640 } else { 16384 };
        PcSystem::with_machine(kind, cpu, kb, video)
    }

    fn pentium_440fx() -> PcSystem {
        let cpu = CpuModel::IntelPentium;
        machine(MachineType::Pentium440Fx, cpu, VideoAdapterType::Svga)
    }

    fn configure(sys: &mut PcSystem, function: u8, register: u32, value: u32) -> u32 {
        let bus = sys.cpu.bus_mut();
        let address = 0x8000_0000 | (function as u32) << 8 | register;
        bus.io_write_dword(CONFIG_ADDRESS, address);
        bus.io_write_dword(CONFIG_DATA, value);
        bus.io_read_dword(CONFIG_DATA)
    }

    #[test]
    fn it_starts_and_finds_the_video_adapter() {
        use MachineType::*;
        use VideoAdapterType::*;
        for (kind, cpu, video) in [
            (Xt, CpuModel::Intel8088, Cga),
            (Xt, CpuModel::Intel8088, Ega),
            (Xt, CpuModel::Intel8088, Vga),
            (At, CpuModel::Intel80286, Vga),
            (Intel420, CpuModel::Intel80486, Vga),
            (Pci486, CpuModel::Intel80486, Vga),
            (PciPentium, CpuModel::IntelPentium, Svga),
            (Pentium440Fx, CpuModel::IntelPentium, Svga),
            (Pentium440Fx, CpuModel::IntelPentiumII, GeForce3),
            (Pentium440Fx, CpuModel::IntelPentiumII, Voodoo3),
            (Unrestricted, CpuModel::Intel80386, Ega),
        ] {
            let mut sys = machine(kind, cpu, video);
            sys.mount("BIOS", &bios(0x1_0000)).unwrap();
            sys.reset();
            for _ in 0..3 {
                sys.step_frame().unwrap();
            }
            let bus = sys.cpu.bus();
            assert_eq!(bus.read(DONE), 1, "{kind:?} {video:?}");
            // The CGA has no ROM, and a real BIOS has functions for it.
            let has_rom = video != Cga;
            let shown = bus.read(0xB_8000) == b'A';
            assert_eq!(shown, has_rom, "{kind:?} {video:?}");
            let vector: Vec<u8> = (0x40..0x44).map(|at| bus.read(at)).collect();
            let expected = if has_rom {
                [0, 1, 0, 0xC0]
            } else {
                [0, 0, 0, 0xF0]
            };
            assert_eq!(vector, expected, "{kind:?} {video:?}");
            // The one before is at INT 42h, and the font is in the ROM.
            if has_rom {
                assert_eq!((bus.read(0x10A), bus.read(0x10B)), (0, 0xF0));
                let word = |at| u16::from_le_bytes([bus.read(at), bus.read(at + 1)]) as u32;
                let glyph = word(0x7E) * 16 + word(0x7C) - 0x400 + 8 * b'A' as u32;
                let glyph: Vec<u8> = (glyph..glyph + 8).map(|at| bus.read(at)).collect();
                assert_eq!(glyph, crate::font::get_font_8x8(b'A'));
            }
        }
    }

    #[test]
    fn it_can_copy_itself_to_shadow_memory() {
        const LOW: u32 = 0xF_1234;
        const HIGH: u32 = LOW | 0xFFF0_0000;
        let mut sys = pentium_440fx();
        // The built-in BIOS stays as it is, whatever is in the registers.
        let before = sys.cpu.bus().read(0xF_FFFE);
        configure(&mut sys, 0, 0x58, 0x3333_3000);
        sys.cpu.bus_mut().write(0xF_FFFE, !before);
        assert_eq!(sys.cpu.bus().read(0xF_FFFE), before);

        let mut image = bios(0x4_0000);
        image[0] = 0x77;
        sys.mount("BIOS", &image).unwrap();
        sys.reset();
        let write = |sys: &mut PcSystem, v| sys.cpu.bus_mut().write(LOW, v);
        write(&mut sys, 1);
        assert_eq!(sys.cpu.bus().read(LOW), 0x5A);
        // Read the ROM and write the RAM, then read the RAM only
        configure(&mut sys, 0, 0x58, 0x0000_2000);
        write(&mut sys, 2);
        assert_eq!(sys.cpu.bus().read(LOW), 0x5A);
        configure(&mut sys, 0, 0x58, 0x0000_1000);
        write(&mut sys, 3);
        assert_eq!(sys.cpu.bus().read(LOW), 2);
        assert_eq!(sys.cpu.bus().read(0xE_1234), 0x5A);
        // The end of the address space is the ROM, all of a large one.
        sys.cpu.bus_mut().io_write(0x92, 0x02);
        assert_eq!(sys.cpu.bus().read(HIGH), 0x5A);
        assert_eq!(sys.cpu.bus().read(0xFFFC_0000), 0x77);
        sys.reset();
        assert_eq!(sys.cpu.bus().read(LOW), 0x5A);
    }

    #[test]
    fn the_video_rom_is_on_the_pci_bus() {
        const DISPLAY: u8 = 2 << 3;
        let mut sys = pentium_440fx();
        assert_eq!(configure(&mut sys, DISPLAY, 0x30, !0), 0);
        sys.mount("BIOS", &bios(0x2_0000)).unwrap();
        sys.reset();
        let size = !(configure(&mut sys, DISPLAY, 0x30, !0) & !0x7FF) + 1;
        assert_eq!(size as usize, super::VIDEO_ROM_SIZE);
        configure(&mut sys, DISPLAY, 0x30, 0xD000_0001);
        let bus = sys.cpu.bus();
        let rom: Vec<u8> = (0xD000_0000..0xD000_0000 + size)
            .map(|at| bus.read(at))
            .collect();
        assert_eq!(rom[..2], [0x55, 0xAA]);
        assert_eq!(rom.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)), 0);
        let data = u16::from_le_bytes([rom[0x18], rom[0x19]]) as usize;
        assert_eq!(&rom[data..data + 8], b"PCIR\x13\x10\xB8\x00");
        configure(&mut sys, DISPLAY, 0x30, 0xD000_0000);
        assert_eq!(sys.cpu.bus().read(0xD000_0000), 0xFF);
    }

    /// An image can bring its own ROM for the video adapter.
    #[test]
    fn a_video_rom_in_the_file_is_used() {
        let mut image = bios(0x4_0000);
        image[..4].copy_from_slice(&[0x55, 0xAA, 0x40, 0xCB]);
        let mut sys = pentium_440fx();
        sys.mount("BIOS", &image).unwrap();
        assert_eq!(sys.cpu.bus().read(0xC_0003), 0xCB);
        assert_eq!(sys.cpu.bus().read(0xC_0100), 0x5A);
    }

    #[test]
    fn the_built_in_bios_comes_back() {
        let area = |sys: &PcSystem| -> Vec<u8> {
            (0xC_0000..0x10_0000)
                .map(|at| sys.cpu.bus().read(at))
                .collect()
        };
        let mut sys = pentium_440fx();
        let before = area(&sys);
        sys.mount("BIOS", &bios(0x2_0000)).unwrap();
        assert_ne!(area(&sys), before);
        // It stays when the machine is changed.
        sys.set_machine_option("memory_kb", "32768").unwrap();
        assert!(sys.cpu.bus().external_bios.is_some());
        sys.set_machine_option("memory_kb", "16384").unwrap();
        sys.unmount("BIOS").unwrap();
        assert!(area(&sys) == before);
        assert_eq!(configure(&mut sys, 2 << 3, 0x30, !0), 0);
    }

    #[test]
    fn it_goes_on_the_same_from_a_save_state() {
        let new = || {
            let mut sys = pentium_440fx();
            sys.mount("BIOS", &bios(0x2_0000)).unwrap();
            sys.reset();
            sys
        };
        let mut sys = new();
        sys.step_frame().unwrap();
        configure(&mut sys, 0, 0x58, 0x0000_3000);
        sys.cpu.bus_mut().write(0xF_1234, 9);
        let mut other = new();
        let sound = |sys: &mut PcSystem, _| sys.get_audio_samples(735);
        check_save_state(&mut sys, &mut other, 3, sound).unwrap();
        assert_eq!(other.cpu.bus().read(0xF_1234), 9);
        assert_eq!(other.cpu.bus().read(0xFFFF_1234), 0x5A);
    }
}

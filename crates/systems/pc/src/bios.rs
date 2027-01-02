//! BIOS implementation for PC emulation
//!
//! This provides boot functionality for the PC system.
//! The BIOS sets up the system and attempts to boot from disk.

use crate::machine::Hardware;
use emu_core::cpu_8086::CpuModel;

pub use boot_priority::BootPriority;

/// Offset of the Disk Parameter Table in the BIOS ROM (F000:0250)
/// This table contains floppy drive parameters for 1.44MB format
#[allow(dead_code)]
pub const DISK_PARAMETER_TABLE_OFFSET: u16 = 0x0250;

/// Opcode used inside the BIOS ROM to call into the emulator (HLE trap).
///
/// `F1 nn` at segment F000 in real mode is intercepted by `PcCpu::step` and
/// dispatched to the Rust BIOS service `nn`. Interrupt vectors point at small
/// ROM stubs containing these traps, so programs can hook and chain BIOS
/// interrupts exactly like on a real PC.
pub const HLE_TRAP_OPCODE: u8 = 0xF1;

/// Service stubs `F1 nn CF 90` live at F000:SERVICE_STUB_BASE + nn * 4
pub const SERVICE_STUB_BASE: u16 = 0x1000;
/// End (exclusive) of the service stub area
pub const SERVICE_STUB_END: u16 = 0x1400;

/// IRQ handler entry points (offsets in segment F000)
pub const IRQ0_HANDLER: u16 = 0x1800;
pub const IRQ1_HANDLER: u16 = 0x1810;
pub const IRQ8_HANDLER: u16 = 0x1830;
pub const MASTER_EOI_HANDLER: u16 = 0x1840;
pub const SLAVE_EOI_HANDLER: u16 = 0x1850;
/// A lone IRET and RETF used by the shutdown-code resume paths
pub const IRET_INSTRUCTION: u16 = 0x1860;
pub const RETF_INSTRUCTION: u16 = 0x1861;
/// A second service stub for INT 13h, for when the motor of the floppy drive
/// has been turned on, see `PcCpu::show_floppy_motor`
pub const MOTOR_ON_STUB: u16 = 0x1864;
/// Coprocessor error (IRQ 13)
pub const IRQ13_HANDLER: u16 = 0x1870;
/// The end of the keyboard interrupt, for which there is no space above
const IRQ1_REST: u16 = 0x1A00;
/// IRQ 9 as IRQ 2, in the BIOS of a machine with a card that uses it
pub const IRQ9_HANDLER: u16 = 0x1A40;
/// Reset entry: checks the CMOS shutdown code before POST
pub const SHUTDOWN_CHECK_ENTRY: u16 = 0x0FF0;

/// Trap numbers that are not BIOS interrupt services
pub const TRAP_TIMER_TICK: u8 = 0x08;
pub const TRAP_KEYBOARD_IRQ: u8 = 0x09;
pub const TRAP_RTC_IRQ: u8 = 0x70;
pub const TRAP_SHUTDOWN_CHECK: u8 = 0xFE;
pub const TRAP_POST: u8 = 0xFF;

/// BIOS interrupt services implemented in Rust and reached through stubs
pub const HLE_SERVICES: &[u8] = &[
    0x05, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x4A,
];

/// Offset of the service stub for interrupt `n`
pub const fn service_stub(n: u8) -> u16 {
    SERVICE_STUB_BASE + (n as u16) * 4
}

// The port program runner follows the IRET/RETF at 1860h
const _: () = assert!(crate::bios_io::RUNNER_OFFSET > RETF_INSTRUCTION);
const _: () =
    assert!((crate::bios_io::RUNNER_OFFSET as usize) + crate::bios_io::RUNNER.len() <= 0x1A00);

// Every stub must fit below the IRQ handlers
const _: () = assert!(service_stub(0xFF) + 4 <= SERVICE_STUB_END);

/// Write the HLE stubs and IRQ handlers into a 64KB BIOS image
fn write_hle_code(bios: &mut [u8]) {
    for &n in HLE_SERVICES {
        let off = service_stub(n) as usize;
        // F1 nn = trap to Rust service, CF = IRET (status flags are merged
        // into the caller's FLAGS image by the emulator)
        bios[off..off + 4].copy_from_slice(&[HLE_TRAP_OPCODE, n, 0xCF, 0x90]);
    }
    let irq0: &[u8] = &[
        HLE_TRAP_OPCODE,
        TRAP_TIMER_TICK, // tick count, midnight, motor timeout
        0xCD,
        0x1C, // INT 1Ch (user timer hook)
        0x50, // PUSH AX
        0xB0,
        0x20, // MOV AL,20h
        0xE6,
        0x20, // OUT 20h,AL (EOI)
        0x58, // POP AX
        0xCF, // IRET
    ];
    // INT 09h. The trap returns what to do next in AH: 1 = INT 1Bh
    // (Ctrl+Break), 2 = INT 05h (Print Screen), 3 = wait for the end of the
    // pause, 4 and 5 = INT 15h AH=85h (SysReq), anything else = nothing.
    // When INT 15h AH=4Fh consumes the key, AH is still 4Fh.
    let irq1: &[u8] = &[
        0x50, // PUSH AX
        0xE4,
        0x60, // IN AL,60h
        0xB4,
        0x4F, // MOV AH,4Fh
        0xF9, // STC
        0xCD,
        0x15, // INT 15h (keyboard intercept)
        0x73,
        0x02, // JNC eoi (key consumed)
        HLE_TRAP_OPCODE,
        TRAP_KEYBOARD_IRQ, // process scan code in AL, action in AH
        0xB0,
        0x20, // eoi: MOV AL,20h
        0xE6,
        0x20, // OUT 20h,AL (EOI)
        0xFE,
        0xCC, // DEC AH
        0x75,
        0x02, // JNZ +2
        0xCD,
        0x1B, // INT 1Bh (Ctrl+Break)
        0xFE,
        0xCC, // DEC AH
        0x75,
        0x02, // JNZ +2
        0xCD,
        0x05, // INT 05h (Print Screen)
        0xE9,
        IRQ1_TO_REST as u8,
        (IRQ1_TO_REST >> 8) as u8, // JMP to the rest
    ];
    const IRQ1_SIZE: u16 = 31;
    const IRQ1_TO_REST: u16 = IRQ1_REST - (IRQ1_HANDLER + IRQ1_SIZE);
    const _: () = assert!(IRQ1_HANDLER + IRQ1_SIZE <= IRQ8_HANDLER);
    let irq1_rest: &[u8] = &[
        0xFE, 0xCC, // DEC AH
        0x75, 0x13, // JNZ sysreq
        0x1E, // PUSH DS
        0xB8, 0x40, 0x00, // MOV AX,40h
        0x8E, 0xD8, // MOV DS,AX
        0xFB, // STI
        0xF4, // wait: HLT
        0xF6, 0x06, 0x18, 0x00, 0x08, // TEST byte [18h],8
        0x75, 0xF8, // JNZ wait
        0x1F, // POP DS
        0x58, // POP AX
        0xCF, // IRET
        0x90, // NOP
        0xFE, 0xCC, // sysreq: DEC AH
        0x80, 0xFC, 0x01, // CMP AH,1
        0x77, 0x07, // JA done
        0x88, 0xE0, // MOV AL,AH
        0xB4, 0x85, // MOV AH,85h
        0xFB, // STI
        0xCD, 0x15, // INT 15h
        0x58, // done: POP AX
        0xCF, // IRET
    ];
    let irq8: &[u8] = &[
        0x50, // PUSH AX
        HLE_TRAP_OPCODE,
        TRAP_RTC_IRQ, // event wait, acknowledges the clock; CF = alarm
        0x73,
        0x03, // JNC +3
        0xFB, // STI
        0xCD,
        0x4A, // INT 4Ah (alarm)
        0xB0,
        0x20, // MOV AL,20h
        0xE6,
        0xA0, // OUT A0h,AL (slave EOI)
        0xE6,
        0x20, // OUT 20h,AL (master EOI)
        0x58, // POP AX
        0xCF, // IRET
    ];
    const _: () = assert!(IRQ8_HANDLER + 16 <= MASTER_EOI_HANDLER);
    let master_eoi: &[u8] = &[0x50, 0xB0, 0x20, 0xE6, 0x20, 0x58, 0xCF];
    let slave_eoi: &[u8] = &[0x50, 0xB0, 0x20, 0xE6, 0xA0, 0xE6, 0x20, 0x58, 0xCF];
    // The AT BIOS hands coprocessor errors on to INT 2, where programs for
    // the 8087 of the PC have their handler
    let irq13: &[u8] = &[
        0x50, // PUSH AX
        0x30, 0xC0, // XOR AL,AL
        0xE6, 0xF0, // OUT F0h,AL
        0xB0, 0x20, // MOV AL,20h
        0xE6, 0xA0, // OUT A0h,AL
        0xE6, 0x20, // OUT 20h,AL
        0x58, // POP AX
        0xCD, 0x02, // INT 2
        0xCF, // IRET
    ];
    for (off, code) in [
        (IRQ0_HANDLER, irq0),
        (IRQ1_HANDLER, irq1),
        (IRQ1_REST, irq1_rest),
        (IRQ8_HANDLER, irq8),
        (MASTER_EOI_HANDLER, master_eoi),
        (SLAVE_EOI_HANDLER, slave_eoi),
        (IRQ13_HANDLER, irq13),
    ] {
        let off = off as usize;
        bios[off..off + code.len()].copy_from_slice(code);
    }
    bios[IRET_INSTRUCTION as usize] = 0xCF;
    bios[RETF_INSTRUCTION as usize] = 0xCB;
    let stub = MOTOR_ON_STUB as usize;
    bios[stub..stub + 3].copy_from_slice(&[HLE_TRAP_OPCODE, 0x13, 0xCF]);
    // Port program runner for services called from virtual-8086 mode
    let runner = crate::bios_io::RUNNER_OFFSET as usize;
    bios[runner..runner + crate::bios_io::RUNNER.len()].copy_from_slice(crate::bios_io::RUNNER);
    // Reset entry: shutdown-code check, then continue with POST at F000:0000
    let entry = SHUTDOWN_CHECK_ENTRY as usize;
    bios[entry..entry + 7].copy_from_slice(&[
        HLE_TRAP_OPCODE,
        TRAP_SHUTDOWN_CHECK,
        0xEA,
        0x00,
        0x00,
        0x00,
        0xF0, // JMP F000:0000
    ]);
}

/// The BIOS of an AT hands IRQ 9 on to the handler for IRQ 2, where programs have
/// theirs: cards for the PC use that line. It is only there with such a
/// card, as save states need the BIOS that they had.
pub fn write_irq9_handler(bios: &mut [u8]) {
    let code = [
        0x50, // PUSH AX
        0xB0, 0x20, // MOV AL,20h
        0xE6, 0xA0, // OUT A0h,AL
        0x58, // POP AX
        0xCD, 0x0A, // INT 0Ah, which ends the interrupt of the first controller
        0xCF, // IRET
    ];
    let at = IRQ9_HANDLER as usize;
    let place = &mut bios[at..at + code.len()];
    debug_assert!(place.iter().all(|&v| v == 0), "there is other code");
    place.copy_from_slice(&code);
}

mod boot_priority {
    /// Boot priority options
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
    pub enum BootPriority {
        /// Boot from floppy first, then hard drive, then the CD-ROM
        #[default]
        FloppyFirst,
        /// Boot from hard drive first, then floppy, then the CD-ROM
        HardDriveFirst,
        /// Boot from floppy only
        FloppyOnly,
        /// Boot from hard drive only
        HardDriveOnly,
        /// Boot from the CD-ROM first, then floppy, then hard drive
        CdFirst,
        /// Boot from the CD-ROM only
        CdOnly,
    }

    impl emu_core::options::OptionValue for BootPriority {
        fn choices() -> Vec<Self> {
            vec![
                Self::FloppyFirst,
                Self::HardDriveFirst,
                Self::FloppyOnly,
                Self::HardDriveOnly,
                Self::CdFirst,
                Self::CdOnly,
            ]
        }

        fn label(self) -> String {
            match self {
                Self::FloppyFirst => "Floppy, then hard disk, then CD",
                Self::HardDriveFirst => "Hard disk, then floppy, then CD",
                Self::FloppyOnly => "Floppy only",
                Self::HardDriveOnly => "Hard disk only",
                Self::CdFirst => "CD, then floppy, then hard disk",
                Self::CdOnly => "CD only",
            }
            .into()
        }
    }
}

/// Generate a minimal BIOS ROM with interrupt handlers
///
/// This BIOS:
/// 1. Initializes segment registers and stack  
/// 2. Sets up interrupt vectors in low memory
/// 3. Provides basic INT 10h (video), INT 13h (disk), INT 16h (keyboard) handlers
/// 4. Jumps to boot sector at 0x0000:0x7C00 (loaded by emulator)
///
/// NOTE: INT 21h (DOS API) is NOT provided by BIOS - DOS installs it during boot
///
/// # Arguments
/// * `hardware` - the motherboard that it is for
///
/// Size: 64KB (standard BIOS size)
pub fn generate_minimal_bios(hardware: &Hardware) -> Vec<u8> {
    let mut bios = vec![0x00; 0x10000]; // 64KB of zeros

    let [model_byte, submodel_byte] = hardware.model;
    // Bit 6: second 8259, bit 5: real-time clock, bit 4: INT 15h AH=4Fh is
    // called for every key
    let feature_byte_1 = match model_byte {
        0xFE => 0x00, // An 8086 class machine
        // Bit 2: extended BIOS data area
        _ => 0x70 | (hardware.modern_bios as u8) << 2,
    };

    // Default handler for unused interrupt vectors: a lone IRET at
    // IRET_INSTRUCTION (written by write_hle_code). It must stay outside
    // the init code at F000:0000.

    // INT 10h handler at offset 0x100 - Video Services
    let int10h_offset = 0x100;
    let int10h_handler: Vec<u8> = vec![
        // For now, just return successfully (clear CF and return)
        0x50, // PUSH AX
        0x80, 0xFC, 0x0E, // CMP AH, 0x0E (teletype output)
        0x75, 0x01, // JNZ skip
        // If teletype, we could write to video memory here
        // For now just skip
        0x58, // POP AX (skip label)
        0xF8, // CLC (clear carry flag - success)
        0xCF, // IRET
    ];
    bios[int10h_offset..int10h_offset + int10h_handler.len()].copy_from_slice(&int10h_handler);

    // INT 12h handler at offset 0x180 - Get Memory Size
    // NOTE: The actual INT 12h handler is implemented in cpu.rs (handle_int12h)
    // which correctly reads the memory size from the bus.
    // This BIOS ROM handler is a fallback that should not be called in normal operation.
    let int12h_offset = 0x180;
    let int12h_handler: Vec<u8> = vec![
        // Just return (the CPU will intercept INT 12h before this executes)
        0xF8, // CLC (clear carry flag - success)
        0xCF, // IRET
    ];
    bios[int12h_offset..int12h_offset + int12h_handler.len()].copy_from_slice(&int12h_handler);

    // INT 13h handler at offset 0x200 - Disk Services
    let int13h_offset = 0x200;
    let int13h_handler: Vec<u8> = vec![
        // Return success for all disk operations
        0x30, 0xE4, // XOR AH, AH (AH = 0 = success)
        0xF8, // CLC (clear carry flag)
        0xCF, // IRET
    ];
    bios[int13h_offset..int13h_offset + int13h_handler.len()].copy_from_slice(&int13h_handler);

    // Disk Parameter Table (DPT) for 1.44MB floppy at offset 0x250
    // This table is used by INT 13h AH=08h and the floppy disk controller
    // Standard 11-byte format for PC/AT floppy controller
    let dpt_offset = 0x250;
    let disk_parameter_table: Vec<u8> = vec![
        0xDF, // Byte 0: Step rate (D), head unload time (F)
        0x02, // Byte 1: Head load time (0), DMA mode (1)
        0x25, // Byte 2: Motor turn-off delay (37 * 55ms = ~2 seconds)
        0x02, // Byte 3: Bytes per sector (2 = 512 bytes)
        0x12, // Byte 4: Sectors per track (18 for 1.44MB)
        0x1B, // Byte 5: Gap length (27 bytes)
        0xFF, // Byte 6: Data length (255 = not used when sector size specified)
        0x6C, // Byte 7: Gap length for format (108 bytes)
        0xF6, // Byte 8: Format filler byte (0xF6 standard)
        0x0F, // Byte 9: Head settle time (15ms)
        0x08, // Byte 10: Motor start time (8 * 125ms = 1 second)
    ];
    bios[dpt_offset..dpt_offset + disk_parameter_table.len()]
        .copy_from_slice(&disk_parameter_table);

    // System Configuration Table at 0xE000 (for INT 15h AH=C0h)
    // This table describes the system capabilities and is returned by INT 15h AH=C0h
    let sysconf_offset = 0xE000;
    let system_configuration_table: Vec<u8> = vec![
        0x08,
        0x00,           // WORD: Number of bytes following (8 bytes)
        model_byte,     // BYTE: Model (adapts to CPU: 0xFE=XT, 0xFC=AT, 0xF8=PS/2)
        submodel_byte,  // BYTE: Submodel
        0x01,           // BYTE: BIOS revision level (01h)
        feature_byte_1, // BYTE: Feature byte 1 (0x00 for XT, 0x70 for AT+)
        //   For AT+ (0x70):
        //   bit 7: DMA channel 3 used by hard disk BIOS (0)
        //   bit 6: 2nd 8259 installed (cascaded IRQ2) (1)
        //   bit 5: Real-time clock installed (1)
        //   bit 4: INT 15h/AH=4Fh called on INT 09h (keyboard intercept) (1)
        //   bit 3: wait for external event supported (INT 15h/AH=41h) (0)
        //   bit 2: extended BIOS data area allocated (0)
        //   bit 1: micro channel implemented (0)
        //   bit 0: reserved (0)
        0x00, // BYTE: Feature byte 2 (00h)
        0x00, // BYTE: Feature byte 3 (00h)
        0x00, // BYTE: Feature byte 4 (00h)
        0x00, // BYTE: Feature byte 5 (00h)
    ];
    bios[sysconf_offset..sysconf_offset + system_configuration_table.len()]
        .copy_from_slice(&system_configuration_table);

    // INT 16h handler at offset 0x300 - Keyboard Services
    let int16h_offset = 0x300;
    let int16h_handler: Vec<u8> = vec![
        // Return 0 in AX (no key available)
        0x30, 0xC0, // XOR AX, AX
        0xF8, // CLC
        0xCF, // IRET
    ];
    bios[int16h_offset..int16h_offset + int16h_handler.len()].copy_from_slice(&int16h_handler);

    // NOTE: INT 21h (DOS Services) is NOT provided by BIOS
    // DOS installs its own INT 21h handler when it loads (IO.SYS/MSDOS.SYS)
    // The BIOS must not provide an INT 21h handler or it will interfere with DOS initialization

    // Main boot code at offset 0 (will be reached via entry point jump)
    // This code checks if boot sector is loaded and either boots or halts
    let init_code: Vec<u8> = vec![
        0xFA, // CLI - disable interrupts
        0xB8,
        0x00,
        0x00, // MOV AX, 0x0000
        0x8E,
        0xD8, // MOV DS, AX
        0x8E,
        0xC0, // MOV ES, AX
        0x8E,
        0xD0, // MOV SS, AX
        0xBC,
        0xFE,
        0xFF, // MOV SP, 0xFFFE
        // Interrupt vectors are installed by the POST trap below
        // INT 0x1E (Disk Parameter Table Pointer) - CRITICAL for floppy boot
        // This must point to the DPT in BIOS ROM at F000:0250
        0xB8,
        0x50,
        0x02, // MOV AX, 0x0250 (offset of DPT in BIOS ROM)
        0xA3,
        0x78,
        0x00, // MOV [0x0078], AX (INT 1Eh vector = 0x0078)
        0xB8,
        0x00,
        0xF0, // MOV AX, 0xF000 (segment)
        0xA3,
        0x7A,
        0x00, // MOV [0x007A], AX
        // NOTE: INT 0x21 vector is NOT set up by BIOS - DOS will install it
        // POST in the emulator: interrupt vectors -> HLE stubs, PIC, BDA, CMOS
        HLE_TRAP_OPCODE,
        TRAP_POST,
        0xFB, // STI - enable interrupts
        // Bootstrap: INT 19h reads the boot sector of the first bootable
        // drive (boot priority) to 0000:7C00 and jumps there with DL = drive.
        // It only returns when no drive is bootable.
        0xCD,
        0x19, // INT 19h
        0xEB,
        0xFE, // JMP $ (no bootable disk)
    ];
    bios[0..init_code.len()].copy_from_slice(&init_code);

    // BIOS entry point at 0xFFF0 - CPU starts here (CS=0xFFFF, IP=0x0000)
    // Add BIOS signature first at 0xFFF5 (date)
    let date_offset = 0xFFF5;
    let date_str = b"12/15/25"; // December 15, 2025
    bios[date_offset..date_offset + date_str.len()].copy_from_slice(date_str);

    // System model byte at 0xFFFE - matches CPU model and system config table
    bios[0xFFFE] = model_byte;

    // Entry code at 0xFFF0 - must not overwrite date or model byte
    // We have space from 0xFFF0 to 0xFFF4 (5 bytes) before the date
    let entry_point_offset = 0xFFF0;
    let entry_code: Vec<u8> = vec![
        // Jump to the shutdown-code check, which continues at F000:0000
        0xEA,
        (SHUTDOWN_CHECK_ENTRY & 0xFF) as u8,
        (SHUTDOWN_CHECK_ENTRY >> 8) as u8,
        0x00,
        0xF0, // JMP FAR F000:0FF0
    ];
    bios[entry_point_offset..entry_point_offset + entry_code.len()].copy_from_slice(&entry_code);

    write_hle_code(&mut bios);
    write_video_data(&mut bios);

    bios
}

/// The fonts and tables that the functions for the video adapters use
pub fn write_video_data(bios: &mut [u8]) {
    write_rom_fonts(bios);
    crate::vga_bios::write_rom_tables(bios);
    crate::svga_bios::write_rom(bios);
    crate::geforce_bios::write_rom(bios);
    crate::voodoo3_bios::write_rom(bios);
}

/// Characters 00h-7Fh of the graphics modes, where every PC BIOS has them. Programs
/// read them there.
const GRAPHICS_FONT_OFFSET: usize = 0xFA6E;

/// Character generator tables in ROM (INT 10h AH=11h AL=30h returns
/// pointers to them; INT 43h / INT 1Fh point at the 8x8 font)
fn write_rom_fonts(bios: &mut [u8]) {
    use crate::vga_int10::{FONT_8X14_OFFSET, FONT_8X16_OFFSET, FONT_8X8_OFFSET};
    for c in 0..=255u8 {
        let i = c as usize;
        let o16 = FONT_8X16_OFFSET as usize + i * 16;
        bios[o16..o16 + 16].copy_from_slice(crate::font::get_font_8x16(c));
        let o14 = FONT_8X14_OFFSET as usize + i * 14;
        bios[o14..o14 + 14].copy_from_slice(crate::font::get_font_8x14(c));
        let o8 = FONT_8X8_OFFSET as usize + i * 8;
        bios[o8..o8 + 8].copy_from_slice(crate::font::get_font_8x8(c));
        if c < 0x80 {
            let graphics = GRAPHICS_FONT_OFFSET + i * 8;
            bios[graphics..graphics + 8].copy_from_slice(crate::font::get_font_8x8(c));
        }
    }
}

/// Write "hemu" ASCII art logo directly to video RAM
/// This is called from the PC system to display the logo at boot
#[allow(dead_code)]
pub fn write_hemu_logo_to_vram(vram: &mut [u8]) {
    // ASCII art for "hemu" using dense block-style characters
    let logo_lines = [
        "#   # #### #   # #  #",
        "##### #    ## ## #  #",
        "#   # ###  # # # #  #",
        "#   # #    #   # #  #",
        "#   # #### #   #  ##",
    ];

    let attribute = 0x0E; // Yellow on black
    let start_row = 10;
    let start_col = 29; // Center the 21-char wide logo on an 80-char screen

    // Video RAM offset for text mode (0xB8000 - 0xA0000 = 0x18000)
    let text_offset = 0x18000;

    for (row_offset, line) in logo_lines.iter().enumerate() {
        let row = start_row + row_offset;
        let screen_offset = text_offset + (row * 80 + start_col) * 2;

        for (col_offset, ch) in line.chars().enumerate() {
            let offset = screen_offset + col_offset * 2;
            if offset + 1 < vram.len() {
                vram[offset] = ch as u8;
                vram[offset + 1] = attribute;
            }
        }
    }
}

/// Write BIOS POST screen to video RAM
/// This displays a traditional PC BIOS Power-On Self-Test screen
///
/// # Arguments
/// * `vram` - Video RAM buffer to write to
/// * `cpu_model` - CPU model to display
/// * `memory_kb` - Memory size in KB to display
/// * `cpu_speed_mhz` - CPU speed in MHz to display
pub fn write_post_screen_to_vram(
    vram: &mut [u8],
    cpu_model: CpuModel,
    memory_kb: u32,
    cpu_speed_mhz: f64,
) {
    use emu_core::rtc_mc146818::RtcDateTime;

    // Local time of the host. Tests compare the memory of machines that
    // were started at different moments, so they all show the same time.
    let now = if cfg!(test) {
        RtcDateTime::from_unix(946_684_800)
    } else {
        RtcDateTime::now()
    };

    let date_str = format!("{:02}/{:02}/{:04}", now.month, now.day, now.year);
    let time_str = format!("{:02}:{:02}:{:02}", now.hour, now.minute, now.second);

    // Video RAM offset for text mode (0xB8000 - 0xA0000 = 0x18000)
    let text_offset = 0x18000;

    // Clear screen first (fill with spaces and default attribute)
    for i in (0..4000).step_by(2) {
        let offset = text_offset + i;
        if offset + 1 < vram.len() {
            vram[offset] = b' ';
            vram[offset + 1] = 0x07; // Light gray on black
        }
    }

    // Helper function to write a line of text
    let mut write_line = |row: usize, col: usize, text: &str, attr: u8| {
        let screen_offset = text_offset + (row * 80 + col) * 2;
        for (i, ch) in text.chars().enumerate() {
            let offset = screen_offset + i * 2;
            if offset + 1 < vram.len() {
                vram[offset] = ch as u8;
                vram[offset + 1] = attr;
            }
        }
    };

    // BIOS header (white on blue)
    let header_attr = 0x1F; // White on blue
    write_line(0, 0, &" ".repeat(80), header_attr);
    write_line(0, 2, "Hemu BIOS v1.0  (C) 2025 Hexagon", header_attr);
    write_line(0, 50, &date_str, header_attr);
    write_line(0, 65, &time_str, header_attr);

    // Separator
    write_line(1, 0, &"=".repeat(80), 0x07);

    // POST messages
    let post_attr = 0x0F; // Bright white on black
    let label_attr = 0x07; // Light gray on black

    write_line(3, 2, "Hemu PC/XT Compatible BIOS", post_attr);
    write_line(5, 2, "Processor:", label_attr);

    // Display CPU model name with actual emulated speed
    let cpu_name_base = cpu_model.name();
    // Display the actual emulated CPU speed
    let cpu_display = if cpu_speed_mhz.fract() == 0.0 {
        format!("{} @ {} MHz", cpu_name_base, cpu_speed_mhz as u32)
    } else {
        format!("{} @ {:.2} MHz", cpu_name_base, cpu_speed_mhz)
    };
    write_line(5, 15, &cpu_display, 0x0E); // Yellow

    write_line(7, 2, "Memory Test:", label_attr);
    let memory_str = format!("{}K OK", memory_kb);
    write_line(7, 15, &memory_str, 0x0A); // Bright green

    write_line(9, 2, "Disk Drives:", label_attr);
    write_line(10, 4, "Floppy A: Not present", 0x08); // Dark gray
    write_line(11, 4, "Floppy B: Not present", 0x08);
    write_line(12, 4, "Hard Disk C: Not present", 0x08);

    write_line(14, 2, "Boot Priority:", label_attr);
    write_line(14, 18, "Floppy First", 0x0E); // Yellow

    // Instructions at bottom
    let help_attr = 0x0B; // Bright cyan on black
    write_line(20, 2, "Mount disks: View > Mount Points", help_attr);
    write_line(21, 2, "Press ESC to stop the countdown", help_attr);
    write_line(22, 2, "Save the machine: File > Save Project", help_attr);
    write_line(
        23,
        2,
        "Boot priority: View > Machine > Start from",
        help_attr,
    );

    // Bottom line (white on blue)
    write_line(24, 0, &" ".repeat(80), header_attr);
    write_line(
        24,
        2,
        "No bootable disk found. The PC starts when you mount one.",
        header_attr,
    );
}

/// Tell on the POST screen that the user has stopped the countdown
pub fn show_post_screen_stopped(vram: &mut [u8]) {
    const LINE: usize = 0x18000 + 18 * 80 * 2;
    let line = format!("{:^80}", "Stopped. Press Enter to start the PC");
    for (cell, ch) in vram[LINE..].chunks_mut(2).zip(line.bytes()) {
        cell.copy_from_slice(&[ch, 0x0E]); // Yellow on black
    }
}

/// Update the boot countdown on the POST screen
///
/// # Arguments
/// * `vram` - Video RAM buffer to write to
/// * `seconds_remaining` - Number of seconds remaining before boot
pub fn update_post_screen_countdown(vram: &mut [u8], seconds_remaining: u32) {
    let text_offset = 0x18000;

    let mut write_line = |row: usize, col: usize, text: &str, attr: u8| {
        let screen_offset = text_offset + (row * 80 + col) * 2;
        for (i, ch) in text.chars().enumerate() {
            let offset = screen_offset + i * 2;
            if offset + 1 < vram.len() {
                vram[offset] = ch as u8;
                vram[offset + 1] = attr;
            }
        }
    };

    // Update countdown message
    let countdown_attr = 0x0E; // Yellow on black
    if seconds_remaining > 0 {
        let message = format!(
            "Booting in {} second{}... Press ESC to stay in BIOS",
            seconds_remaining,
            if seconds_remaining == 1 { "" } else { "s" }
        );
        // Center the message on row 18
        let col = (80 - message.len()) / 2;
        write_line(18, col, &message, countdown_attr);
    } else {
        // Clear the countdown line when boot starts
        write_line(18, 0, &" ".repeat(80), 0x07);
    }
}

/// Update the disk drive status on the POST screen. `cdrom` is whether the PC
/// can start from the disc in the CD-ROM drive.
pub fn update_post_screen_mounts(
    vram: &mut [u8],
    floppy_a: bool,
    floppy_b: bool,
    hard_drives: [bool; 2],
    cdrom: Option<bool>,
    bootable: bool,
    boot_priority: BootPriority,
) {
    let text_offset = 0x18000;

    let mut write_line = |row: usize, col: usize, text: &str, attr: u8| {
        let screen_offset = text_offset + (row * 80 + col) * 2;
        for (i, ch) in text.chars().enumerate() {
            let offset = screen_offset + i * 2;
            if offset + 1 < vram.len() {
                vram[offset] = ch as u8;
                vram[offset + 1] = attr;
            }
        }
    };

    // Update disk status
    let present_attr = 0x0A; // Bright green
    let absent_attr = 0x08; // Dark gray

    // Floppy A
    if floppy_a {
        write_line(10, 4, "Floppy A: Present          ", present_attr);
    } else {
        write_line(10, 4, "Floppy A: Not present      ", absent_attr);
    }

    // Floppy B
    if floppy_b {
        write_line(11, 4, "Floppy B: Present          ", present_attr);
    } else {
        write_line(11, 4, "Floppy B: Not present      ", absent_attr);
    }

    // Hard drives, each in half a line
    let present = |present| match present {
        true => ("Present    ", present_attr),
        false => ("Not present", absent_attr),
    };
    let (text, attr) = present(hard_drives[0]);
    write_line(12, 4, &format!("Hard Disk C: {text}   "), attr);
    let (text, attr) = present(hard_drives[1]);
    write_line(12, 34, &format!("Hard Disk D: {text}"), attr);

    // CD-ROM Drive
    let (text, attr) = match cdrom {
        Some(true) => ("Present, bootable    ", present_attr),
        Some(false) => ("Present, not bootable", present_attr),
        None => ("Not present          ", absent_attr),
    };
    write_line(13, 4, &format!("CD-ROM: {text}"), attr);

    // Update boot priority
    let boot_text = match boot_priority {
        BootPriority::FloppyFirst => "Floppy First   ",
        BootPriority::HardDriveFirst => "Hard Drive First",
        BootPriority::FloppyOnly => "Floppy Only    ",
        BootPriority::HardDriveOnly => "Hard Drive Only",
        BootPriority::CdFirst => "CD First       ",
        BootPriority::CdOnly => "CD Only        ",
    };
    write_line(14, 18, boot_text, 0x0E);

    // Update bottom message based on disk availability
    let text = if bootable {
        "Bootable drive detected"
    } else {
        "No bootable disk found. The PC starts when you mount one."
    };
    write_line(24, 2, &format!("{text:<78}"), 0x1F);
}

/// The BIOS of an unrestricted machine
#[cfg(test)]
pub(crate) fn bios_for(cpu_model: CpuModel) -> Vec<u8> {
    let machine = crate::machine::MachineType::Unrestricted;
    generate_minimal_bios(&machine.hardware(cpu_model))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bios_generation() {
        // Test with default 8086 CPU (should be XT)
        let bios = bios_for(CpuModel::Intel8086);

        // Check size
        assert_eq!(bios.len(), 0x10000);

        // Check that entry point has code (not all zeros)
        assert_ne!(bios[0xFFF0], 0x00);

        // Check JMP FAR instruction at entry point (0xEA = JMP FAR)
        assert_eq!(bios[0xFFF0], 0xEA); // JMP FAR

        // Check system model byte for XT
        assert_eq!(bios[0xFFFE], 0xFE); // PC XT

        // Check that main boot code exists at start
        assert_eq!(bios[0], 0xFA); // CLI instruction
    }

    #[test]
    fn test_bios_date_signature() {
        let bios = bios_for(CpuModel::Intel8086);

        let date_offset = 0xFFF5;
        let date = &bios[date_offset..date_offset + 8];
        assert_eq!(date, b"12/15/25"); // December 15, 2025
    }

    #[test]
    fn test_bios_model_byte_matches_cpu() {
        // Test XT model (8086/8088)
        let bios_8086 = bios_for(CpuModel::Intel8086);
        assert_eq!(bios_8086[0xFFFE], 0xFE); // PC XT
        assert_eq!(bios_8086[0xE002], 0xFE); // System config table model byte
        assert_eq!(bios_8086[0xE005], 0x00); // Feature byte 1 (no AT features)

        let bios_8088 = bios_for(CpuModel::Intel8088);
        assert_eq!(bios_8088[0xFFFE], 0xFE); // PC XT
        assert_eq!(bios_8088[0xE005], 0x00); // Feature byte 1 (no AT features)

        // Test AT model (286)
        let bios_286 = bios_for(CpuModel::Intel80286);
        assert_eq!(bios_286[0xFFFE], 0xFC); // PC AT
        assert_eq!(bios_286[0xE002], 0xFC); // System config table model byte
        assert_eq!(bios_286[0xE005], 0x70); // Feature byte 1 (AT features: RTC, 2nd PIC, kbd intercept)

        // Test PS/2 model (386+)
        let bios_386 = bios_for(CpuModel::Intel80386);
        assert_eq!(bios_386[0xFFFE], 0xF8); // PS/2 Model 80
        assert_eq!(bios_386[0xE002], 0xF8); // System config table model byte
        assert_eq!(bios_386[0xE005], 0x70); // Feature byte 1 (AT features)

        let bios_486 = bios_for(CpuModel::Intel80486);
        assert_eq!(bios_486[0xFFFE], 0xF8); // PS/2 Model 80
        assert_eq!(bios_486[0xE005], 0x70); // Feature byte 1 (AT features)
    }

    #[test]
    fn test_bios_sets_up_int1eh_vector() {
        // Test that BIOS initialization code sets up INT 1Eh vector
        // INT 1Eh should point to the Disk Parameter Table (DPT) at F000:0250
        let bios = bios_for(CpuModel::Intel8086);

        // The BIOS initialization code should write to memory addresses 0x78-0x7B
        // to set up the INT 1Eh vector. Let's verify the instruction sequence exists.

        // Look for the instruction sequence that sets INT 1Eh:
        // MOV AX, 0x0250 (B8 50 02)
        // MOV [0x0078], AX (A3 78 00)
        // MOV AX, 0xF000 (B8 00 F0)
        // MOV [0x007A], AX (A3 7A 00)

        let init_code = &bios[0..300]; // Search in first 300 bytes of init code

        // Find the sequence: B8 50 02 A3 78 00
        let pattern1 = [0xB8, 0x50, 0x02, 0xA3, 0x78, 0x00];
        let found1 = init_code
            .windows(pattern1.len())
            .any(|window| window == pattern1);
        assert!(
            found1,
            "BIOS should set INT 1Eh offset (0x0250) at address 0x0078"
        );

        // Find the sequence: B8 00 F0 A3 7A 00
        let pattern2 = [0xB8, 0x00, 0xF0, 0xA3, 0x7A, 0x00];
        let found2 = init_code
            .windows(pattern2.len())
            .any(|window| window == pattern2);
        assert!(
            found2,
            "BIOS should set INT 1Eh segment (0xF000) at address 0x007A"
        );

        // Verify DPT exists at offset 0x250
        assert_eq!(bios[0x250], 0xDF); // Step rate & head unload time
        assert_eq!(bios[0x251], 0x02); // Head load time & DMA mode
        assert_eq!(bios[0x254], 0x12); // Sectors per track (18 for 1.44MB)
    }
}

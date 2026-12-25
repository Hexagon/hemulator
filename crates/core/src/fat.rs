//! FAT12 and FAT16 file systems: formatting here, files in [`volume`]
//!
//! Reference: Microsoft "FAT: General Overview of On-Disk Format" 1.03 (BPB layout)

pub mod volume;

/// Bytes per sector
const SECTOR: usize = 512;

/// Fields of a FAT12/FAT16 BIOS parameter block that vary between disks
pub struct Bpb {
    pub sectors_per_cluster: u8,
    pub root_entries: u16,
    pub total_sectors: u32,
    pub media: u8,
    pub fat_sectors: u16,
    pub sectors_per_track: u16,
    pub heads: u16,
    pub hidden_sectors: u32,
    pub drive_number: u8,
    pub volume_serial: u32,
    pub fs_type: [u8; 8],
}

/// Write the boot sector, both FATs and an empty root directory
pub fn format_fat(vol: &mut [u8], b: &Bpb, fat_bits: u32) {
    let bs = &mut vol[..SECTOR];
    bs[0..3].copy_from_slice(&[0xEB, 0x3C, 0x90]); // JMP SHORT 3Eh; NOP
    bs[3..11].copy_from_slice(b"MSDOS5.0");
    bs[11..13].copy_from_slice(&(SECTOR as u16).to_le_bytes());
    bs[13] = b.sectors_per_cluster;
    bs[14..16].copy_from_slice(&1u16.to_le_bytes()); // reserved sectors
    bs[16] = 2; // FAT copies
    bs[17..19].copy_from_slice(&b.root_entries.to_le_bytes());
    let small = if b.total_sectors < 65536 {
        b.total_sectors as u16
    } else {
        0
    };
    bs[19..21].copy_from_slice(&small.to_le_bytes());
    bs[21] = b.media;
    bs[22..24].copy_from_slice(&b.fat_sectors.to_le_bytes());
    bs[24..26].copy_from_slice(&b.sectors_per_track.to_le_bytes());
    bs[26..28].copy_from_slice(&b.heads.to_le_bytes());
    bs[28..32].copy_from_slice(&b.hidden_sectors.to_le_bytes());
    let large = if small == 0 { b.total_sectors } else { 0 };
    bs[32..36].copy_from_slice(&large.to_le_bytes());
    bs[36] = b.drive_number;
    bs[38] = 0x29; // extended boot signature
    bs[39..43].copy_from_slice(&b.volume_serial.to_le_bytes());
    bs[43..54].copy_from_slice(b"NO NAME    ");
    bs[54..62].copy_from_slice(&b.fs_type);
    bs[0x3E..0x3E + NO_SYSTEM_BOOT_CODE.len()].copy_from_slice(NO_SYSTEM_BOOT_CODE);
    bs[510] = 0x55;
    bs[511] = 0xAA;
    // FAT entries 0 and 1: media descriptor and end-of-chain marks
    for copy in 0..2 {
        let fat = (1 + copy * b.fat_sectors as usize) * SECTOR;
        if fat_bits == 12 {
            vol[fat..fat + 3].copy_from_slice(&[b.media, 0xFF, 0xFF]);
        } else {
            vol[fat..fat + 4].copy_from_slice(&[b.media, 0xFF, 0xFF, 0xFF]);
        }
    }
}

/// Boot sector code (at offset 3Eh, after the BPB) of a volume with no
/// operating system: prints a message, waits for a key and calls INT 19h.
///
/// Assembled with `nasm -f bin`:
/// ```text
/// ; Hemulator boot sector code for a volume with no operating system.
/// ; Placed at offset 3Eh of a FAT12/FAT16 boot sector (after the BPB).
///         cpu 8086
///         bits 16
///         org 0x7C3E
/// start:  cli
///         xor ax, ax
///         mov ss, ax
///         mov sp, 0x7C00
///         mov ds, ax
///         sti
///         cld
///         mov si, msg
/// print:  lodsb
///         or al, al
///         jz waitkey
///         mov ah, 0x0E
///         mov bx, 7
///         int 0x10
///         jmp print
/// waitkey:   xor ax, ax
///         int 0x16
///         int 0x19
/// msg:    db 13, 10, "Non-system disk: no operating system is installed.", 13, 10
///         db "Boot from a floppy or CD to install one, or run SYS C:.", 13, 10
///         db "Press any key to restart", 13, 10, 0
/// ```
const NO_SYSTEM_BOOT_CODE: &[u8] = &[
    0xFA, 0x31, 0xC0, 0x8E, 0xD0, 0xBC, 0x00, 0x7C, 0x8E, 0xD8, 0xFB, 0xFC, 0xBE, 0x61, 0x7C, 0xAC,
    0x08, 0xC0, 0x74, 0x09, 0xB4, 0x0E, 0xBB, 0x07, 0x00, 0xCD, 0x10, 0xEB, 0xF2, 0x31, 0xC0, 0xCD,
    0x16, 0xCD, 0x19, 0x0D, 0x0A, 0x4E, 0x6F, 0x6E, 0x2D, 0x73, 0x79, 0x73, 0x74, 0x65, 0x6D, 0x20,
    0x64, 0x69, 0x73, 0x6B, 0x3A, 0x20, 0x6E, 0x6F, 0x20, 0x6F, 0x70, 0x65, 0x72, 0x61, 0x74, 0x69,
    0x6E, 0x67, 0x20, 0x73, 0x79, 0x73, 0x74, 0x65, 0x6D, 0x20, 0x69, 0x73, 0x20, 0x69, 0x6E, 0x73,
    0x74, 0x61, 0x6C, 0x6C, 0x65, 0x64, 0x2E, 0x0D, 0x0A, 0x42, 0x6F, 0x6F, 0x74, 0x20, 0x66, 0x72,
    0x6F, 0x6D, 0x20, 0x61, 0x20, 0x66, 0x6C, 0x6F, 0x70, 0x70, 0x79, 0x20, 0x6F, 0x72, 0x20, 0x43,
    0x44, 0x20, 0x74, 0x6F, 0x20, 0x69, 0x6E, 0x73, 0x74, 0x61, 0x6C, 0x6C, 0x20, 0x6F, 0x6E, 0x65,
    0x2C, 0x20, 0x6F, 0x72, 0x20, 0x72, 0x75, 0x6E, 0x20, 0x53, 0x59, 0x53, 0x20, 0x43, 0x3A, 0x2E,
    0x0D, 0x0A, 0x50, 0x72, 0x65, 0x73, 0x73, 0x20, 0x61, 0x6E, 0x79, 0x20, 0x6B, 0x65, 0x79, 0x20,
    0x74, 0x6F, 0x20, 0x72, 0x65, 0x73, 0x74, 0x61, 0x72, 0x74, 0x0D, 0x0A, 0x00,
];

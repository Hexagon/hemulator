//! FAT12, FAT16 and FAT32 file systems: formatting here, files on the first two in
//! [`volume`]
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
    bs[FAT16_CODE..FAT16_CODE + NO_SYSTEM_BOOT_CODE.len()].copy_from_slice(NO_SYSTEM_BOOT_CODE);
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

/// Fields of a FAT32 BIOS parameter block that vary between disks
pub struct Bpb32 {
    pub sectors_per_cluster: u8,
    pub total_sectors: u32,
    pub fat_sectors: u32,
    pub sectors_per_track: u16,
    pub heads: u16,
    pub hidden_sectors: u32,
    pub volume_serial: u32,
}

impl Bpb32 {
    /// Sectors before the first FAT, as FORMAT leaves them
    pub const RESERVED: u32 = 32;

    /// The parameters for a volume of `total_sectors`, with the cluster size that
    /// FORMAT chooses. The size of the FAT is by the formula in the specification.
    pub fn new(total_sectors: u32, volume_serial: u32) -> Self {
        let sectors_per_cluster: u8 = match total_sectors {
            0..=532_480 => 1,
            532_481..=16_777_216 => 8,
            16_777_217..=33_554_432 => 16,
            33_554_433..=67_108_864 => 32,
            _ => 64,
        };
        let divisor = (256 * sectors_per_cluster as u32 + 2) / 2;
        Self {
            sectors_per_cluster,
            total_sectors,
            fat_sectors: (total_sectors - Self::RESERVED).div_ceil(divisor),
            sectors_per_track: 63,
            heads: 255,
            hidden_sectors: 0,
            volume_serial,
        }
    }

    /// Sectors before the clusters: all that [`format_fat32`] writes to
    pub fn system_sectors(&self) -> u32 {
        Self::RESERVED + 2 * self.fat_sectors
    }

    pub fn clusters(&self) -> u32 {
        (self.total_sectors - self.system_sectors()) / self.sectors_per_cluster as u32
    }
}

/// Write the boot sectors and their copies, both FATs and an empty root directory
/// in cluster 2. `vol` is filled with zeros, and has at least
/// [`Bpb32::system_sectors`].
pub fn format_fat32(vol: &mut [u8], b: &Bpb32) {
    const MEDIA: u8 = 0xF8;
    const INFO_SECTOR: u16 = 1;
    const COPY_SECTOR: u16 = 6;
    const ROOT_CLUSTER: u32 = 2;
    let bs = &mut vol[..SECTOR];
    bs[0..3].copy_from_slice(&[0xEB, FAT32_CODE as u8 - 2, 0x90]); // JMP SHORT; NOP
    bs[3..11].copy_from_slice(b"MSWIN4.1");
    bs[11..13].copy_from_slice(&(SECTOR as u16).to_le_bytes());
    bs[13] = b.sectors_per_cluster;
    bs[14..16].copy_from_slice(&(Bpb32::RESERVED as u16).to_le_bytes());
    bs[16] = 2; // FAT copies
    bs[21] = MEDIA;
    bs[24..26].copy_from_slice(&b.sectors_per_track.to_le_bytes());
    bs[26..28].copy_from_slice(&b.heads.to_le_bytes());
    bs[28..32].copy_from_slice(&b.hidden_sectors.to_le_bytes());
    bs[32..36].copy_from_slice(&b.total_sectors.to_le_bytes());
    bs[36..40].copy_from_slice(&b.fat_sectors.to_le_bytes());
    bs[44..48].copy_from_slice(&ROOT_CLUSTER.to_le_bytes());
    bs[48..50].copy_from_slice(&INFO_SECTOR.to_le_bytes());
    bs[50..52].copy_from_slice(&COPY_SECTOR.to_le_bytes());
    bs[64] = 0x80; // drive number
    bs[66] = 0x29; // extended boot signature
    bs[67..71].copy_from_slice(&b.volume_serial.to_le_bytes());
    bs[71..82].copy_from_slice(b"NO NAME    ");
    bs[82..90].copy_from_slice(b"FAT32   ");
    let code = &mut bs[FAT32_CODE..FAT32_CODE + NO_SYSTEM_BOOT_CODE.len()];
    code.copy_from_slice(NO_SYSTEM_BOOT_CODE);
    // The address of the message, as the code is further on
    let message = u16::from_le_bytes([code[MESSAGE_ADDRESS], code[MESSAGE_ADDRESS + 1]]);
    let message = message + (FAT32_CODE - FAT16_CODE) as u16;
    code[MESSAGE_ADDRESS..MESSAGE_ADDRESS + 2].copy_from_slice(&message.to_le_bytes());

    // FSINFO: free clusters, and where to look for one
    let info = &mut vol[INFO_SECTOR as usize * SECTOR..][..SECTOR];
    info[0..4].copy_from_slice(b"RRaA");
    info[484..488].copy_from_slice(b"rrAa");
    info[488..492].copy_from_slice(&(b.clusters() - 1).to_le_bytes());
    info[492..496].copy_from_slice(&ROOT_CLUSTER.to_le_bytes());
    // The third boot sector has only the signature.
    for sector in 0..3 {
        vol[sector * SECTOR + 510..][..2].copy_from_slice(&[0x55, 0xAA]);
    }
    vol.copy_within(..3 * SECTOR, COPY_SECTOR as usize * SECTOR);

    // Media descriptor, end-of-chain mark, and the root directory with one cluster
    let entries = [0x0FFF_FF00 | MEDIA as u32, 0x0FFF_FFFF, 0x0FFF_FFFF];
    for copy in 0..2 {
        let fat = (Bpb32::RESERVED + copy * b.fat_sectors) as usize * SECTOR;
        for (entry, value) in vol[fat..].chunks_mut(4).zip(entries) {
            entry.copy_from_slice(&u32::to_le_bytes(value));
        }
    }
}

/// Offset of the boot code in the boot sector of a FAT12 or FAT16 volume
const FAT16_CODE: usize = 0x3E;
/// Offset of the boot code in the boot sector of a FAT32 volume
const FAT32_CODE: usize = 0x5A;
/// Offset of the address of the message in [`NO_SYSTEM_BOOT_CODE`]
const MESSAGE_ADDRESS: usize = 13;

/// Whether a boot sector is as [`format_fat`] or [`format_fat32`] made it. An
/// operating system puts its own code there.
pub fn has_no_system(boot_sector: &[u8; SECTOR]) -> bool {
    [FAT16_CODE, FAT32_CODE].into_iter().any(|start| {
        let code = &boot_sector[start..start + NO_SYSTEM_BOOT_CODE.len()];
        // The address of the message differs
        code[..MESSAGE_ADDRESS] == NO_SYSTEM_BOOT_CODE[..MESSAGE_ADDRESS]
            && code[MESSAGE_ADDRESS + 2..] == NO_SYSTEM_BOOT_CODE[MESSAGE_ADDRESS + 2..]
    })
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

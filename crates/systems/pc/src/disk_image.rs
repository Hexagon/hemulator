//! Ready-to-use PC disk images: partitioned and FAT-formatted hard disks
//! and FAT12-formatted floppies.
//!
//! A new hard disk gets an MBR with boot code, one active primary
//! partition starting at the second track, and an empty FAT16 file system,
//! the layout MS-DOS 5+ FDISK and FORMAT produce. DOS, Windows 3.x and
//! Windows 9x Setup can use it at once without running FDISK and FORMAT.
//! The volume boot sector holds a short program that says no operating
//! system is installed (as FORMAT without /S does); `SYS C:` or an OS
//! setup program replaces it.
//!
//! Geometry follows the BIOS "LBA-assisted" translation: 63 sectors per
//! track and 16, 32, 64, 128 or 255 heads, so that at most 1024 cylinders
//! are needed. [`crate::disk::disk_geometry`] reads the same geometry back
//! from the partition table.
//!
//! References: Microsoft "FAT: General Overview of On-Disk Format" 1.03
//! (FAT size formula, cluster-size table, BPB layout); Phoenix "BIOS
//! Enhanced Disk Drive Specification" 1.1 (LBA-assisted translation).

use crate::disk::FloppyFormat;

/// Bytes per sector on every PC disk this module makes
const SECTOR: usize = 512;
/// Sectors per track used by the translated hard disk geometry
const HD_SPT: u32 = 63;
/// Root directory entries on a hard disk volume
const HD_ROOT_ENTRIES: u32 = 512;

/// Smallest hard disk [`create_hard_disk`] accepts, in MB
pub const MIN_HARD_DISK_MB: u32 = 8;
/// Largest hard disk [`create_hard_disk`] accepts, in MB (FAT16 limit)
pub const MAX_HARD_DISK_MB: u32 = 2047;

/// File system to put on a new disk
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskFilesystem {
    /// All zeros: no partition table and no file system (run FDISK/FORMAT)
    None,
    /// FAT12 on floppies; one FAT16 primary partition on hard disks
    Fat,
}

/// Why a disk image could not be made
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskImageError {
    /// Size outside [`MIN_HARD_DISK_MB`]..=[`MAX_HARD_DISK_MB`]
    UnsupportedSize(u32),
}

impl std::fmt::Display for DiskImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DiskImageError::UnsupportedSize(mb) => write!(
                f,
                "hard disk size {} MB is outside {}-{} MB",
                mb, MIN_HARD_DISK_MB, MAX_HARD_DISK_MB
            ),
        }
    }
}

impl std::error::Error for DiskImageError {}

/// BIOS geometry (cylinders, heads, sectors per track) for a disk of
/// `sectors` sectors, using LBA-assisted translation
pub fn translated_geometry(sectors: u64) -> (u32, u32, u32) {
    let per_head_limit = 1024 * HD_SPT as u64;
    let heads = [16u32, 32, 64, 128]
        .into_iter()
        .find(|&h| sectors <= per_head_limit * h as u64)
        .unwrap_or(255);
    let cylinders = (sectors / (heads as u64 * HD_SPT as u64)).clamp(1, 1024) as u32;
    (cylinders, heads, HD_SPT)
}

/// Make a hard disk image of about `size_mb` MB (rounded down to whole
/// cylinders). With [`DiskFilesystem::Fat`] it is partitioned and
/// formatted; `volume_serial` is the FAT volume serial number.
pub fn create_hard_disk(
    size_mb: u32,
    filesystem: DiskFilesystem,
    volume_serial: u32,
) -> Result<Vec<u8>, DiskImageError> {
    if !(MIN_HARD_DISK_MB..=MAX_HARD_DISK_MB).contains(&size_mb) {
        return Err(DiskImageError::UnsupportedSize(size_mb));
    }
    let requested = size_mb as u64 * 1024 * 1024 / SECTOR as u64;
    let (cylinders, heads, spt) = translated_geometry(requested);
    let total = cylinders as u64 * heads as u64 * spt as u64;
    let mut image = vec![0u8; total as usize * SECTOR];
    if filesystem == DiskFilesystem::Fat {
        // The partition fills the disk from the second track (cylinder 0,
        // head 1) to the end of the last cylinder
        let start = spt;
        let sectors = total as u32 - start;
        write_mbr(&mut image[..SECTOR], start, sectors, heads, spt);
        let vol = &mut image[start as usize * SECTOR..];
        format_fat16(vol, sectors, start, heads, spt, volume_serial);
    }
    Ok(image)
}

/// Make a floppy image; with [`DiskFilesystem::Fat`] it is FAT12-formatted
/// like `FORMAT A:` would leave it
pub fn create_floppy(
    format: FloppyFormat,
    filesystem: DiskFilesystem,
    volume_serial: u32,
) -> Vec<u8> {
    let mut image = vec![0u8; format.size_bytes()];
    if filesystem == DiskFilesystem::Fat {
        // (sectors per cluster, root entries, media byte, sectors per FAT)
        let (spc, root, media, fat_sectors) = match format {
            FloppyFormat::Floppy360K => (2, 112, 0xFD, 2),
            FloppyFormat::Floppy720K => (2, 112, 0xF9, 3),
            FloppyFormat::Floppy1_2M => (1, 224, 0xF9, 7),
            FloppyFormat::Floppy1_44M => (1, 224, 0xF0, 9),
        };
        let (_, spt, heads) = format.geometry();
        let bpb = Bpb {
            sectors_per_cluster: spc,
            root_entries: root,
            total_sectors: (format.size_bytes() / SECTOR) as u32,
            media,
            fat_sectors,
            sectors_per_track: spt as u16,
            heads: heads as u16,
            hidden_sectors: 0,
            drive_number: 0x00,
            volume_serial,
            fs_type: *b"FAT12   ",
        };
        format_fat(&mut image, &bpb, 12);
    }
    image
}

/// Fields of a FAT12/FAT16 BIOS parameter block that vary between disks
struct Bpb {
    sectors_per_cluster: u8,
    root_entries: u16,
    total_sectors: u32,
    media: u8,
    fat_sectors: u16,
    sectors_per_track: u16,
    heads: u16,
    hidden_sectors: u32,
    drive_number: u8,
    volume_serial: u32,
    fs_type: [u8; 8],
}

fn write_mbr(sector: &mut [u8], start: u32, sectors: u32, heads: u32, spt: u32) {
    sector[..MBR_CODE.len()].copy_from_slice(MBR_CODE);
    let entry = &mut sector[0x1BE..0x1CE];
    entry[0] = 0x80; // active
    entry[1..4].copy_from_slice(&chs(start, heads, spt));
    // 04h: FAT16 under 32 MB; 06h: FAT16 ("BIGDOS"), both readable by DOS 4+
    entry[4] = if sectors < 65536 { 0x04 } else { 0x06 };
    entry[5..8].copy_from_slice(&chs(start + sectors - 1, heads, spt));
    entry[8..12].copy_from_slice(&start.to_le_bytes());
    entry[12..16].copy_from_slice(&sectors.to_le_bytes());
    sector[510] = 0x55;
    sector[511] = 0xAA;
}

/// Partition table CHS bytes (head, sector | cylinder bits 8-9, cylinder)
fn chs(lba: u32, heads: u32, spt: u32) -> [u8; 3] {
    let (c, h, s) = if lba / (heads * spt) > 1023 {
        (1023, heads - 1, spt)
    } else {
        (lba / (heads * spt), (lba / spt) % heads, lba % spt + 1)
    };
    [h as u8, (s as u8 & 0x3F) | ((c >> 2) as u8 & 0xC0), c as u8]
}

fn format_fat16(vol: &mut [u8], sectors: u32, hidden: u32, heads: u32, spt: u32, serial: u32) {
    // Cluster size from the Microsoft table for FAT16 volumes
    let spc: u8 = match sectors {
        0..=32_680 => 2,
        32_681..=262_144 => 4,
        262_145..=524_288 => 8,
        524_289..=1_048_576 => 16,
        1_048_577..=2_097_152 => 32,
        _ => 64,
    };
    // FAT size formula from the specification (rounds up, may be 1 high)
    let root_sectors = HD_ROOT_ENTRIES * 32 / SECTOR as u32;
    let tmp1 = sectors - (1 + root_sectors);
    let tmp2 = 256 * spc as u32 + 2;
    let fat_sectors = tmp1.div_ceil(tmp2) as u16;
    let bpb = Bpb {
        sectors_per_cluster: spc,
        root_entries: HD_ROOT_ENTRIES as u16,
        total_sectors: sectors,
        media: 0xF8,
        fat_sectors,
        sectors_per_track: spt as u16,
        heads: heads as u16,
        hidden_sectors: hidden,
        drive_number: 0x80,
        volume_serial: serial,
        fs_type: *b"FAT16   ",
    };
    format_fat(vol, &bpb, 16);
}

/// Write the boot sector, both FATs and an empty root directory
fn format_fat(vol: &mut [u8], b: &Bpb, fat_bits: u32) {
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

/// Master boot record code (offsets 0-1B7h): loads the active partition's
/// boot sector to 0000:7C00 with INT 13h AH=42h when the BIOS has the EDD
/// extensions, else AH=02h with the partition's CHS start, and jumps to it
/// with DL = drive and DS:SI = partition entry. 8086-only instructions.
///
/// Assembled with `nasm -f bin`:
/// ```text
/// ; Hemulator MBR: load the active partition's boot sector
///         cpu 8086
///         bits 16
///         org 0x0600
/// start:  cli
///         xor ax, ax
///         mov ss, ax
///         mov sp, 0x7C00
///         mov ds, ax
///         mov es, ax
///         sti
///         cld
///         mov si, 0x7C00
///         mov di, 0x0600
///         mov cx, 256
///         rep movsw
///         jmp 0:relocated
/// relocated:
///         mov [drive], dl
///         mov si, 0x07BE
///         mov cx, 4
/// find:   cmp byte [si], 0x80
///         je found
///         add si, 16
///         loop find
///         mov si, msg_nopart
///         jmp fail
/// found:  mov [entry], si
///         mov di, 3
/// retry:  mov si, [entry]
///         mov dl, [drive]
///         mov ah, 0x41
///         mov bx, 0x55AA
///         int 0x13
///         jc chs
///         cmp bx, 0xAA55
///         jne chs
///         test cl, 1
///         jz chs
///         mov si, [entry]
///         mov ax, [si+8]
///         mov [dap_lba], ax
///         mov ax, [si+10]
///         mov [dap_lba+2], ax
///         mov si, dap
///         mov dl, [drive]
///         mov ah, 0x42
///         int 0x13
///         jnc loaded
///         jmp reset
/// chs:    mov si, [entry]
///         mov dh, [si+1]
///         mov cx, [si+2]
///         mov dl, [drive]
///         mov bx, 0x7C00
///         mov ax, 0x0201
///         int 0x13
///         jnc loaded
/// reset:  xor ax, ax
///         mov dl, [drive]
///         int 0x13
///         dec di
///         jnz retry
///         mov si, msg_read
///         jmp fail
/// loaded: cmp word [0x7DFE], 0xAA55
///         mov si, msg_noos
///         jne fail
///         mov si, [entry]
///         mov dl, [drive]
///         jmp 0:0x7C00
/// fail:   lodsb
///         or al, al
///         jz halt
///         mov ah, 0x0E
///         mov bx, 7
///         int 0x10
///         jmp fail
/// halt:   xor ax, ax
///         int 0x16
///         int 0x18
///         jmp halt
/// drive:  db 0
/// entry:  dw 0
/// dap:    db 16, 0
///         dw 1
///         dw 0x7C00, 0
/// dap_lba: dw 0, 0, 0, 0
/// msg_nopart: db "No active partition", 13, 10, 0
/// msg_read:   db "Error loading operating system", 13, 10, 0
/// msg_noos:   db "Missing operating system", 13, 10, 0
///         times 0x1B8-($-$$) db 0
/// ```
const MBR_CODE: &[u8] = &[
    0xFA, 0x31, 0xC0, 0x8E, 0xD0, 0xBC, 0x00, 0x7C, 0x8E, 0xD8, 0x8E, 0xC0, 0xFB, 0xFC, 0xBE, 0x00,
    0x7C, 0xBF, 0x00, 0x06, 0xB9, 0x00, 0x01, 0xF3, 0xA5, 0xEA, 0x1E, 0x06, 0x00, 0x00, 0x88, 0x16,
    0xD0, 0x06, 0xBE, 0xBE, 0x07, 0xB9, 0x04, 0x00, 0x80, 0x3C, 0x80, 0x74, 0x0B, 0x83, 0xC6, 0x10,
    0xE2, 0xF6, 0xBE, 0xE3, 0x06, 0xE9, 0x82, 0x00, 0x89, 0x36, 0xD1, 0x06, 0xBF, 0x03, 0x00, 0x8B,
    0x36, 0xD1, 0x06, 0x8A, 0x16, 0xD0, 0x06, 0xB4, 0x41, 0xBB, 0xAA, 0x55, 0xCD, 0x13, 0x72, 0x2A,
    0x81, 0xFB, 0x55, 0xAA, 0x75, 0x24, 0xF6, 0xC1, 0x01, 0x74, 0x1F, 0x8B, 0x36, 0xD1, 0x06, 0x8B,
    0x44, 0x08, 0xA3, 0xDB, 0x06, 0x8B, 0x44, 0x0A, 0xA3, 0xDD, 0x06, 0xBE, 0xD3, 0x06, 0x8A, 0x16,
    0xD0, 0x06, 0xB4, 0x42, 0xCD, 0x13, 0x73, 0x2A, 0xEB, 0x18, 0x8B, 0x36, 0xD1, 0x06, 0x8A, 0x74,
    0x01, 0x8B, 0x4C, 0x02, 0x8A, 0x16, 0xD0, 0x06, 0xBB, 0x00, 0x7C, 0xB8, 0x01, 0x02, 0xCD, 0x13,
    0x73, 0x10, 0x31, 0xC0, 0x8A, 0x16, 0xD0, 0x06, 0xCD, 0x13, 0x4F, 0x75, 0xA2, 0xBE, 0xF9, 0x06,
    0xEB, 0x18, 0x81, 0x3E, 0xFE, 0x7D, 0x55, 0xAA, 0xBE, 0x1A, 0x07, 0x75, 0x0D, 0x8B, 0x36, 0xD1,
    0x06, 0x8A, 0x16, 0xD0, 0x06, 0xEA, 0x00, 0x7C, 0x00, 0x00, 0xAC, 0x08, 0xC0, 0x74, 0x09, 0xB4,
    0x0E, 0xBB, 0x07, 0x00, 0xCD, 0x10, 0xEB, 0xF2, 0x31, 0xC0, 0xCD, 0x16, 0xCD, 0x18, 0xEB, 0xF8,
    0x00, 0x00, 0x00, 0x10, 0x00, 0x01, 0x00, 0x00, 0x7C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x4E, 0x6F, 0x20, 0x61, 0x63, 0x74, 0x69, 0x76, 0x65, 0x20, 0x70, 0x61, 0x72,
    0x74, 0x69, 0x74, 0x69, 0x6F, 0x6E, 0x0D, 0x0A, 0x00, 0x45, 0x72, 0x72, 0x6F, 0x72, 0x20, 0x6C,
    0x6F, 0x61, 0x64, 0x69, 0x6E, 0x67, 0x20, 0x6F, 0x70, 0x65, 0x72, 0x61, 0x74, 0x69, 0x6E, 0x67,
    0x20, 0x73, 0x79, 0x73, 0x74, 0x65, 0x6D, 0x0D, 0x0A, 0x00, 0x4D, 0x69, 0x73, 0x73, 0x69, 0x6E,
    0x67, 0x20, 0x6F, 0x70, 0x65, 0x72, 0x61, 0x74, 0x69, 0x6E, 0x67, 0x20, 0x73, 0x79, 0x73, 0x74,
    0x65, 0x6D, 0x0D, 0x0A,
];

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

#[cfg(test)]
mod tests {
    use super::*;

    fn u16_at(b: &[u8], o: usize) -> u16 {
        u16::from_le_bytes([b[o], b[o + 1]])
    }
    fn u32_at(b: &[u8], o: usize) -> u32 {
        u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
    }

    #[test]
    fn geometry_uses_lba_assisted_translation() {
        assert_eq!(translated_geometry(100 * 2048), (203, 16, 63));
        assert_eq!(translated_geometry(1024 * 2048), (520, 64, 63));
        assert_eq!(translated_geometry(2047 * 2048), (519, 128, 63));
    }

    #[test]
    fn hard_disk_is_partitioned_and_formatted() {
        for mb in [MIN_HARD_DISK_MB, 20, 100, 504, 1024, MAX_HARD_DISK_MB] {
            let img = create_hard_disk(mb, DiskFilesystem::Fat, 0x1234_5678).unwrap();
            let (c, h, s) = translated_geometry(mb as u64 * 2048);
            assert_eq!(img.len() as u64, c as u64 * h as u64 * s as u64 * 512);
            // The BIOS reads the same geometry back from the partition table
            let (bc, bs, bh) = crate::disk::disk_geometry(0x80, &img);
            assert_eq!((bc as u32, bh as u32, bs as u32), (c, h, s), "{} MB", mb);

            assert_eq!(&img[510..512], &[0x55, 0xAA]);
            let e = &img[0x1BE..0x1CE];
            assert_eq!(e[0], 0x80);
            assert_eq!(u32_at(e, 8), 63);
            let sectors = u32_at(e, 12);
            assert_eq!(sectors as usize + 63, img.len() / 512);

            let vbr = &img[63 * 512..64 * 512];
            assert_eq!(&vbr[510..512], &[0x55, 0xAA]);
            assert_eq!(u16_at(vbr, 11), 512);
            assert_eq!(u32_at(vbr, 28), 63); // hidden sectors
            let total = if u16_at(vbr, 19) != 0 {
                u16_at(vbr, 19) as u32
            } else {
                u32_at(vbr, 32)
            };
            assert_eq!(total, sectors);
            assert_eq!(&vbr[54..62], b"FAT16   ");
            // FAT16 needs 4085..65525 clusters, and the FATs must hold them
            let spc = vbr[13] as u32;
            let fat = u16_at(vbr, 22) as u32;
            let data = total - 1 - 2 * fat - 32;
            let clusters = data / spc;
            assert!((4085..65525).contains(&clusters), "{} MB: {}", mb, clusters);
            assert!(fat * 256 >= clusters + 2);
            let fat0 = 64 * 512; // first FAT follows the boot sector
            assert_eq!(&img[fat0..fat0 + 4], &[0xF8, 0xFF, 0xFF, 0xFF]);
        }
    }

    #[test]
    fn sizes_outside_fat16_range_are_refused() {
        assert!(create_hard_disk(MIN_HARD_DISK_MB - 1, DiskFilesystem::Fat, 0).is_err());
        assert!(create_hard_disk(MAX_HARD_DISK_MB + 1, DiskFilesystem::Fat, 0).is_err());
    }

    #[test]
    fn unformatted_hard_disk_is_blank() {
        let img = create_hard_disk(10, DiskFilesystem::None, 0).unwrap();
        assert!(img.iter().all(|&b| b == 0));
    }

    #[test]
    fn floppy_is_fat12_formatted() {
        let img = create_floppy(FloppyFormat::Floppy1_44M, DiskFilesystem::Fat, 1);
        assert_eq!(img.len(), 1_474_560);
        assert_eq!(&img[510..512], &[0x55, 0xAA]);
        assert_eq!(u16_at(&img, 19), 2880);
        assert_eq!(img[21], 0xF0);
        assert_eq!(&img[512..515], &[0xF0, 0xFF, 0xFF]);
        assert_eq!(crate::disk::disk_geometry(0x00, &img), (80, 18, 2));
    }
}

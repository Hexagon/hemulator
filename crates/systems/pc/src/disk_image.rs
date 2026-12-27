//! Ready-to-use PC hard disk images, partitioned and FAT-formatted. Floppies are in
//! [`emu_core::floppy`].
//!
//! A new hard disk gets an MBR with boot code, one active primary
//! partition starting at the second track, and an empty FAT16 file system,
//! the layout MS-DOS 5+ FDISK and FORMAT produce. DOS, Windows 3.x and
//! Windows 9x Setup can use it at once without running FDISK and FORMAT. Above
//! 2 GB the file system is FAT32, which Windows 95 OSR2 and later can use.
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

use emu_core::disk_storage::DiskStorage;
use emu_core::fat::{format_fat, format_fat32, has_no_system, Bpb, Bpb32};
use emu_core::floppy::DiskFilesystem;

/// Bytes per sector on every PC disk this module makes
const SECTOR: usize = 512;
/// Sectors per track used by the translated hard disk geometry
const HD_SPT: u32 = 63;
/// Root directory entries on a hard disk volume
const HD_ROOT_ENTRIES: u16 = 512;

/// Smallest hard disk [`create_hard_disk`] accepts, in MB
pub const MIN_HARD_DISK_MB: u32 = 8;
/// Largest hard disk with FAT16, in MB. Larger ones get FAT32.
pub const MAX_FAT16_MB: u32 = 2047;
/// Largest hard disk, in MB. IDE addresses with 28 bits end at 128 GB, and
/// ScanDisk of Windows 98 checks volumes up to 127 GB.
pub const MAX_HARD_DISK_MB: u32 = 127 * 1024;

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

/// A new hard disk. All of it after `start` is zero, so a file for it needs little
/// space where files can have holes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewHardDisk {
    pub start: Vec<u8>,
    /// Size of the whole disk in bytes
    pub size: u64,
}

/// Make a hard disk of about `size_mb` MB (rounded down to whole cylinders). With
/// [`DiskFilesystem::Fat`] it is partitioned and formatted, with FAT16 up to
/// [`MAX_FAT16_MB`] and FAT32 above; `volume_serial` is the serial number.
pub fn new_hard_disk(
    size_mb: u32,
    filesystem: DiskFilesystem,
    volume_serial: u32,
) -> Result<NewHardDisk, DiskImageError> {
    let format = match filesystem {
        DiskFilesystem::Fat if size_mb > MAX_FAT16_MB => Format::Fat32,
        DiskFilesystem::Fat => Format::Fat16 {
            root_entries: HD_ROOT_ENTRIES,
        },
        _ => Format::None,
    };
    hard_disk(size_mb, format, volume_serial)
}

/// All of [`new_hard_disk`] in memory
pub fn create_hard_disk(
    size_mb: u32,
    filesystem: DiskFilesystem,
    volume_serial: u32,
) -> Result<Vec<u8>, DiskImageError> {
    new_hard_disk(size_mb, filesystem, volume_serial).map(NewHardDisk::into_image)
}

impl NewHardDisk {
    fn into_image(self) -> Vec<u8> {
        let mut image = self.start;
        image.resize(self.size as usize, 0);
        image
    }
}

#[derive(Clone, Copy)]
enum Format {
    None,
    Fat16 { root_entries: u16 },
    Fat32,
}

fn hard_disk(
    size_mb: u32,
    format: Format,
    volume_serial: u32,
) -> Result<NewHardDisk, DiskImageError> {
    if !(MIN_HARD_DISK_MB..=MAX_HARD_DISK_MB).contains(&size_mb) {
        return Err(DiskImageError::UnsupportedSize(size_mb));
    }
    let requested = size_mb * (1024 * 1024 / SECTOR as u32);
    let (_, heads, spt) = translated_geometry(requested as u64);
    // The disk can have more cylinders than the 1024 that the BIOS shows
    let total = requested - requested % (heads * spt);
    // The partition fills the disk from the second track (cylinder 0,
    // head 1) to the end of the last cylinder
    let start = spt;
    let sectors = total - start;
    let track = start as usize * SECTOR;
    let mut image = Vec::new();
    let kind = match format {
        Format::None => None,
        Format::Fat16 { root_entries } => {
            let bpb = fat16_parameters(sectors, start, (heads, spt), root_entries, volume_serial);
            let used = 1 + 2 * bpb.fat_sectors as usize;
            image = vec![0; track + used * SECTOR];
            format_fat(&mut image[track..], &bpb, 16);
            // 04h: FAT16 under 32 MB; 06h: FAT16 ("BIGDOS"), both readable by DOS 4+
            Some(if sectors < 65536 { 0x04 } else { 0x06 })
        }
        Format::Fat32 => {
            let bpb = Bpb32 {
                sectors_per_track: spt as u16,
                heads: heads as u16,
                hidden_sectors: start,
                ..Bpb32::new(sectors, volume_serial)
            };
            image = vec![0; track + bpb.system_sectors() as usize * SECTOR];
            format_fat32(&mut image[track..], &bpb);
            // 0Bh: FAT32; 0Ch: the same, beyond what cylinders and heads reach
            let is_in_reach = total <= 1024 * heads * spt;
            Some(if is_in_reach { 0x0B } else { 0x0C })
        }
    };
    if let Some(kind) = kind {
        write_mbr(&mut image[..SECTOR], kind, start, sectors, heads, spt);
    }
    Ok(NewHardDisk {
        start: image,
        size: total as u64 * SECTOR as u64,
    })
}

/// A hard disk with FAT16 and room for `root_entries` in the root directory, and
/// where its volume starts
pub(crate) fn hard_disk_with_root(
    size_mb: u32,
    root_entries: u16,
    volume_serial: u32,
) -> Result<(Vec<u8>, usize), DiskImageError> {
    let disk = hard_disk(size_mb, Format::Fat16 { root_entries }, volume_serial)?;
    Ok((disk.into_image(), HD_SPT as usize * SECTOR))
}

/// Whether a hard disk is as [`new_hard_disk`] made it, or only has files on it:
/// all it can do is to say that no operating system is installed.
pub fn is_without_system(disk: &impl DiskStorage) -> bool {
    /// The same in every version of [`MBR_CODE`], up to its first variable
    const MBR_START: std::ops::Range<usize> = 0..32;
    let Some(mbr) = disk.first_sector() else {
        return false;
    };
    let active = mbr[0x1BE..0x1FE].chunks(16).find(|entry| entry[0] == 0x80);
    let (Some(entry), true) = (active, mbr[MBR_START] == MBR_CODE[MBR_START]) else {
        return false;
    };
    let start = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]);
    let mut boot_sector = [0; SECTOR];
    disk.read_at(start as u64 * SECTOR as u64, &mut boot_sector) && has_no_system(&boot_sector)
}

fn write_mbr(sector: &mut [u8], kind: u8, start: u32, sectors: u32, heads: u32, spt: u32) {
    sector[..MBR_CODE.len()].copy_from_slice(MBR_CODE);
    let entry = &mut sector[0x1BE..0x1CE];
    entry[0] = 0x80; // active
    entry[1..4].copy_from_slice(&chs(start, heads, spt));
    entry[4] = kind;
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

fn fat16_parameters(
    sectors: u32,
    hidden: u32,
    (heads, spt): (u32, u32),
    root_entries: u16,
    serial: u32,
) -> Bpb {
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
    let root_sectors = root_entries as u32 * 32 / SECTOR as u32;
    let tmp1 = sectors - (1 + root_sectors);
    let tmp2 = 256 * spc as u32 + 2;
    let fat_sectors = tmp1.div_ceil(tmp2) as u16;
    Bpb {
        sectors_per_cluster: spc,
        root_entries,
        total_sectors: sectors,
        media: 0xF8,
        fat_sectors,
        sectors_per_track: spt as u16,
        heads: heads as u16,
        hidden_sectors: hidden,
        drive_number: 0x80,
        volume_serial: serial,
        fs_type: *b"FAT16   ",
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
/// ; Windows writes a time stamp to 0xDA-0xDF of each disk it meets
///         times 0xE0-($-$$) db 0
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
    0xE0, 0x06, 0xBE, 0xBE, 0x07, 0xB9, 0x04, 0x00, 0x80, 0x3C, 0x80, 0x74, 0x0B, 0x83, 0xC6, 0x10,
    0xE2, 0xF6, 0xBE, 0xF3, 0x06, 0xE9, 0x82, 0x00, 0x89, 0x36, 0xE1, 0x06, 0xBF, 0x03, 0x00, 0x8B,
    0x36, 0xE1, 0x06, 0x8A, 0x16, 0xE0, 0x06, 0xB4, 0x41, 0xBB, 0xAA, 0x55, 0xCD, 0x13, 0x72, 0x2A,
    0x81, 0xFB, 0x55, 0xAA, 0x75, 0x24, 0xF6, 0xC1, 0x01, 0x74, 0x1F, 0x8B, 0x36, 0xE1, 0x06, 0x8B,
    0x44, 0x08, 0xA3, 0xEB, 0x06, 0x8B, 0x44, 0x0A, 0xA3, 0xED, 0x06, 0xBE, 0xE3, 0x06, 0x8A, 0x16,
    0xE0, 0x06, 0xB4, 0x42, 0xCD, 0x13, 0x73, 0x2A, 0xEB, 0x18, 0x8B, 0x36, 0xE1, 0x06, 0x8A, 0x74,
    0x01, 0x8B, 0x4C, 0x02, 0x8A, 0x16, 0xE0, 0x06, 0xBB, 0x00, 0x7C, 0xB8, 0x01, 0x02, 0xCD, 0x13,
    0x73, 0x10, 0x31, 0xC0, 0x8A, 0x16, 0xE0, 0x06, 0xCD, 0x13, 0x4F, 0x75, 0xA2, 0xBE, 0x09, 0x07,
    0xEB, 0x18, 0x81, 0x3E, 0xFE, 0x7D, 0x55, 0xAA, 0xBE, 0x2A, 0x07, 0x75, 0x0D, 0x8B, 0x36, 0xE1,
    0x06, 0x8A, 0x16, 0xE0, 0x06, 0xEA, 0x00, 0x7C, 0x00, 0x00, 0xAC, 0x08, 0xC0, 0x74, 0x09, 0xB4,
    0x0E, 0xBB, 0x07, 0x00, 0xCD, 0x10, 0xEB, 0xF2, 0x31, 0xC0, 0xCD, 0x16, 0xCD, 0x18, 0xEB, 0xF8,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x10, 0x00, 0x01, 0x00, 0x00, 0x7C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x4E, 0x6F, 0x20, 0x61, 0x63, 0x74, 0x69, 0x76, 0x65, 0x20, 0x70, 0x61, 0x72,
    0x74, 0x69, 0x74, 0x69, 0x6F, 0x6E, 0x0D, 0x0A, 0x00, 0x45, 0x72, 0x72, 0x6F, 0x72, 0x20, 0x6C,
    0x6F, 0x61, 0x64, 0x69, 0x6E, 0x67, 0x20, 0x6F, 0x70, 0x65, 0x72, 0x61, 0x74, 0x69, 0x6E, 0x67,
    0x20, 0x73, 0x79, 0x73, 0x74, 0x65, 0x6D, 0x0D, 0x0A, 0x00, 0x4D, 0x69, 0x73, 0x73, 0x69, 0x6E,
    0x67, 0x20, 0x6F, 0x70, 0x65, 0x72, 0x61, 0x74, 0x69, 0x6E, 0x67, 0x20, 0x73, 0x79, 0x73, 0x74,
    0x65, 0x6D, 0x0D, 0x0A,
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

    /// Windows 95 and later write there when they meet a disk. A disk that was
    /// the second one must still start as the first.
    #[test]
    fn mbr_has_no_code_where_windows_writes() {
        assert_eq!(MBR_CODE[0xDA..0xE0], [0; 6]);
        assert!(MBR_CODE.len() <= 0x1B8);
    }

    #[test]
    fn geometry_uses_lba_assisted_translation() {
        assert_eq!(translated_geometry(100 * 2048), (203, 16, 63));
        assert_eq!(translated_geometry(1024 * 2048), (520, 64, 63));
        assert_eq!(translated_geometry(2047 * 2048), (519, 128, 63));
    }

    #[test]
    fn hard_disk_is_partitioned_and_formatted() {
        for mb in [MIN_HARD_DISK_MB, 20, 100, 504, 1024, MAX_FAT16_MB] {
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
    fn large_disks_get_fat32() {
        for mb in [2048, 4096, 8 * 1024, 32 * 1024, MAX_HARD_DISK_MB] {
            let disk = new_hard_disk(mb, DiskFilesystem::Fat, 0x1234_5678).unwrap();
            let cylinder = 63 * 512 * if mb == 2048 { 128 } else { 255 };
            let requested = (mb as u64) << 20;
            assert!(disk.size <= requested && requested - disk.size < cylinder);
            assert_eq!(disk.size % cylinder, 0);
            let img = &disk.start;
            // The BIOS reads the geometry from the partition table
            let (_, sectors, heads) = crate::disk::disk_geometry(0x80, img);
            assert_eq!(sectors as u64 * heads as u64 * 512, cylinder, "{mb} MB");

            let entry = &img[0x1BE..0x1CE];
            let is_in_reach = disk.size <= 1024 * cylinder;
            assert_eq!(entry[4], if is_in_reach { 0x0B } else { 0x0C });
            let total = u32_at(entry, 12);
            assert_eq!((total as u64 + 63) * 512, disk.size);

            let vol = &img[63 * 512..];
            assert_eq!(&vol[82..90], b"FAT32   ");
            assert_eq!(u32_at(vol, 32), total);
            assert_eq!(u32_at(vol, 28), 63);
            let (reserved, fat) = (u16_at(vol, 14) as u32, u32_at(vol, 36));
            assert_eq!(vol.len(), (reserved + 2 * fat) as usize * 512);
            let clusters = (total - reserved - 2 * fat) / vol[13] as u32;
            // More than FAT16 can have, less than ScanDisk refuses
            assert!((65_525..4_177_920).contains(&clusters), "{mb}: {clusters}");
            assert!(fat * 128 >= clusters + 2);
            assert_eq!(u32_at(vol, 512 + 488), clusters - 1);
            assert_eq!(vol[..3 * 512], vol[6 * 512..9 * 512]);
            for start in [reserved, reserved + fat] {
                assert_eq!(u32_at(vol, start as usize * 512 + 8), 0x0FFF_FFFF);
            }
        }
    }

    #[test]
    fn sizes_that_do_not_fit_are_refused() {
        assert!(create_hard_disk(MIN_HARD_DISK_MB - 1, DiskFilesystem::Fat, 0).is_err());
        assert!(create_hard_disk(MAX_HARD_DISK_MB + 1, DiskFilesystem::Fat, 0).is_err());
    }

    #[test]
    fn unformatted_hard_disk_is_blank() {
        let img = create_hard_disk(10, DiskFilesystem::None, 0).unwrap();
        assert!(img.iter().all(|&b| b == 0));
    }
}

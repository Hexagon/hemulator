//! Disk controller for PC emulation
//!
//! Provides INT 13h disk I/O services for floppy and hard drives

use crate::disk_image::translated_geometry;
use emu_core::disk_storage::DiskStorage;
use emu_core::floppy::floppy_geometry_from;
use emu_core::logging::{log, LogCategory, LogLevel};

/// Status of the BIOS when the host cannot read the file of a disk: the sector is
/// there, but its data is not good
const DATA_ERROR: u8 = 0x10;

/// Parse BIOS Parameter Block (BPB) from a disk image to determine geometry
/// Returns (sectors_per_track, heads) or None if BPB is invalid
fn parse_bpb(disk_image: &[u8]) -> Option<(u8, u8)> {
    // BPB starts at offset 0x0B in the boot sector
    // Need at least 512 bytes for a boot sector
    if disk_image.len() < 512 {
        return None;
    }

    // Read sectors per track (offset 0x18, 2 bytes, little-endian)
    let spt = u16::from_le_bytes([disk_image[0x18], disk_image[0x19]]);

    // Read number of heads (offset 0x1A, 2 bytes, little-endian)
    let heads = u16::from_le_bytes([disk_image[0x1A], disk_image[0x1B]]);

    // Validate reasonable values
    // SPT: typically 9, 15, 18 for floppies; up to 63 for hard drives
    // Heads: typically 2 for floppies; up to 255 for hard drives
    if spt == 0 || spt > 255 || heads == 0 || heads > 255 {
        return None;
    }

    Some((spt as u8, heads as u8))
}

/// Geometry (cylinders, sectors per track, heads) of a disk image.
///
/// Floppies: see [`floppy_geometry_from`].
/// Hard disks: a FAT boot sector at LBA 0 ("superfloppy" image), else the
/// geometry of the partition table (how FDISK left the disk), else 63 sectors per
/// track and as many heads as it takes to reach the disk with 1024 cylinders
/// (LBA-assisted translation, the usual BIOS choice for blank disks). Cylinders
/// follow from the image size.
pub fn disk_geometry(drive: u8, image: &dyn DiskStorage) -> (u16, u8, u8) {
    let len = image.size();
    let first = image.first_sector();
    let first = first.as_ref().map_or(&[][..], |sector| sector);
    let (spt, heads) = if drive < 0x80 {
        let floppy = floppy_geometry_from(first, len as usize);
        (floppy.sectors, floppy.heads)
    } else {
        fat_boot_sector_geometry(first)
            .or_else(|| partition_table_geometry(first, len))
            .unwrap_or_else(|| blank_disk_geometry(len))
    };
    let per_cylinder = spt as u64 * heads as u64 * 512;
    let cylinders = (len / per_cylinder).clamp(1, 1024) as u16;
    (cylinders, spt, heads)
}

/// Whether the BIOS starts a disk with this boot sector
pub fn is_bootable(drive: u8, sector: &[u8]) -> bool {
    let signature = sector[510..512] == [0x55, 0xAA];
    // Early floppies have no signature. As the AT BIOS, take what is not empty.
    let program =
        drive < 0x80 && sector[0] >= 6 && sector[..20].chunks(2).any(|word| word != &sector[..2]);
    signature || program
}

/// Geometry from a FAT boot sector at LBA 0 (no partition table)
fn fat_boot_sector_geometry(image: &[u8]) -> Option<(u8, u8)> {
    if image.len() < 512 || image[510] != 0x55 || image[511] != 0xAA {
        return None;
    }
    let bytes_per_sector = u16::from_le_bytes([image[0x0B], image[0x0C]]);
    let jump = image[0] == 0xEB || image[0] == 0xE9;
    if !jump || bytes_per_sector != 512 || image[0x15] < 0xF0 {
        return None;
    }
    parse_bpb(image)
}

fn blank_disk_geometry(size: u64) -> (u8, u8) {
    let (_, heads, sectors) = translated_geometry(size / 512);
    (sectors as u8, heads as u8)
}

/// Geometry from the MBR partition entries. DOS ends partitions with a cylinder,
/// so that the last sector of each tells the size of a track and a cylinder.
/// Newer systems align them to megabytes: then look for the geometry in which
/// the addresses of the entries belong together.
fn partition_table_geometry(image: &[u8], size: u64) -> Option<(u8, u8)> {
    if image.len() < 512 || image[510] != 0x55 || image[511] != 0xAA {
        return None;
    }
    let entries = image[0x1BE..0x1FE].chunks(16);
    let entries = entries.filter(|entry| entry[4] != 0 && entry[6] & 0x3F != 0);
    let ends = entries.clone().map(|entry| (entry[6] & 0x3F, entry[5]));
    let (sectors, head) = ends.reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))?;
    let by_end = (sectors, head.saturating_add(1));
    let fits = |&(sectors, heads): &(u8, u8)| {
        entries
            .clone()
            .all(|entry| addresses_agree(entry, sectors, heads))
    };
    let usual = [16, 32, 64, 128, 240, 255].map(|heads| (63, heads));
    let candidates = [by_end, blank_disk_geometry(size)].into_iter().chain(usual);
    Some(candidates.into_iter().find(fits).unwrap_or(by_end))
}

/// Whether both kinds of addresses in a partition entry mean the same sectors
fn addresses_agree(entry: &[u8], sectors: u8, heads: u8) -> bool {
    let number = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as u64;
    let (start, size) = (number(8), number(12));
    let agrees = |chs: &[u8], lba: u64| {
        let cylinder = (chs[1] as u64 & 0xC0) << 2 | chs[2] as u64;
        let (head, sector) = (chs[0], chs[1] & 0x3F);
        let track = cylinder * heads as u64 + head as u64;
        // What is too far away has the last address there is.
        cylinder >= 1023
            || (1..=sectors).contains(&sector)
                && head < heads
                && track * sectors as u64 + sector as u64 - 1 == lba
    };
    size != 0 && agrees(&entry[1..4], start) && agrees(&entry[5..8], start + size - 1)
}

/// Disk request parameters
#[allow(dead_code)]
pub struct DiskRequest {
    /// Drive number (0x00-0x7F = floppy, 0x80-0xFF = hard drive)
    pub drive: u8,
    /// Cylinder number
    pub cylinder: u16,
    /// Head number
    pub head: u8,
    /// Sector number (1-based)
    pub sector: u8,
    /// Number of sectors
    pub count: u8,
}

/// Disk controller state
#[derive(serde::Serialize, serde::Deserialize)]
pub struct DiskController {
    /// Last operation status
    status: u8,
    /// Bytes of the image that the last successful write changed
    last_write: std::ops::Range<u64>,
}

impl DiskController {
    /// Create a new disk controller
    pub fn new() -> Self {
        Self {
            status: 0,
            last_write: 0..0,
        }
    }

    /// Bytes of the image that the last successful write changed
    pub fn last_write(&self) -> std::ops::Range<u64> {
        self.last_write.clone()
    }

    /// Reset disk controller
    pub fn reset(&mut self) {
        self.status = 0;
    }

    /// Get last operation status
    #[allow(dead_code)]
    pub fn status(&self) -> u8 {
        self.status
    }

    /// Read sectors from disk
    ///
    /// Returns: Status code (0 = success)
    #[allow(dead_code)]
    pub fn read_sectors(
        &mut self,
        request: &DiskRequest,
        buffer: &mut [u8],
        disk_image: Option<&dyn DiskStorage>,
    ) -> u8 {
        // If no disk image mounted, return error
        let disk_image = match disk_image {
            Some(img) => img,
            None => {
                self.status = 0x80; // Timeout (disk not ready)
                return self.status;
            }
        };

        // Determine disk geometry: try to parse BPB, fall back to defaults
        let (_, sectors_per_track, heads) = disk_geometry(request.drive, disk_image);

        // Validate CHS parameters before calculating LBA
        // Sector numbering is 1-based (1 to sectors_per_track)
        // Allow exception for linear addressing mode (validated below)
        let using_linear_addressing = request.cylinder == 0
            && request.head == 0
            && request.sector > sectors_per_track
            && request.sector < 64;

        if !using_linear_addressing {
            // Validate sector number (1-based)
            if request.sector == 0 || request.sector > sectors_per_track {
                self.status = 0x01; // Invalid parameter
                return self.status;
            }

            // Validate head number
            if request.head >= heads {
                self.status = 0x01; // Invalid parameter
                return self.status;
            }

            // Calculate maximum cylinders from disk size
            let sector_size: u32 = 512;
            let total_sectors = (disk_image.size() / sector_size as u64) as u32;
            let sectors_per_cylinder = (sectors_per_track as u32) * (heads as u32);
            let max_cylinders = if sectors_per_cylinder > 0 {
                total_sectors.div_ceil(sectors_per_cylinder)
            } else {
                0
            };

            // Validate cylinder number
            if (request.cylinder as u32) >= max_cylinders {
                self.status = 0x04; // Sector not found (cylinder beyond disk capacity)
                return self.status;
            }
        }

        // Calculate LBA (Logical Block Address)
        // SYSLINUX and some bootloaders use a hybrid addressing scheme:
        // When C=0, H=0, and S > SPT (but S < 64), treat S as a direct LBA (linear sector number)
        // This is only valid for the boot sector stage, not for normal operation
        // Otherwise use standard CHS formula: LBA = (C × HPC + H) × SPT + (S - 1)
        let lba = if using_linear_addressing {
            // Linear sector addressing (used by SYSLINUX boot sector)
            log(LogCategory::Bus, LogLevel::Debug, || {
                format!(
                    "Disk read: Using linear addressing for S={} > SPT={}",
                    request.sector, sectors_per_track
                )
            });
            request.sector as u32 - 1
        } else {
            // Standard CHS addressing (already validated above)
            ((request.cylinder as u32 * heads as u32 + request.head as u32)
                * sectors_per_track as u32)
                + (request.sector as u32 - 1)
        };

        // Each sector is 512 bytes
        let sector_size: u32 = 512;
        let offset = lba as u64 * sector_size as u64;

        // Log LBA calculation for debugging
        log(LogCategory::Bus, LogLevel::Debug, || {
            format!(
                "Disk read: C={} H={} S={} -> LBA={} offset=0x{:X} (SPT={}, heads={})",
                request.cylinder,
                request.head,
                request.sector,
                lba,
                offset,
                sectors_per_track,
                heads
            )
        });

        // Check if read is within bounds
        if offset + request.count as u64 * sector_size as u64 > disk_image.size() {
            self.status = 0x04; // Sector not found
            return self.status;
        }

        // Copy data from disk image to buffer
        let bytes_to_copy = (request.count as usize * sector_size as usize).min(buffer.len());
        if !disk_image.read_at(offset, &mut buffer[..bytes_to_copy]) {
            self.status = DATA_ERROR;
            return self.status;
        }

        log(LogCategory::Bus, LogLevel::Trace, || {
            let shown = &buffer[..bytes_to_copy.min(128)];
            format!("First {} bytes read: {shown:02X?}", shown.len())
        });

        self.status = 0x00; // Success
        self.status
    }

    /// Write sectors to disk
    ///
    /// Returns: Status code (0 = success)
    #[allow(dead_code)]
    pub fn write_sectors(
        &mut self,
        request: &DiskRequest,
        buffer: &[u8],
        disk_image: Option<&mut dyn DiskStorage>,
    ) -> u8 {
        // If no disk image mounted, return error
        let disk_image = match disk_image {
            Some(img) => img,
            None => {
                self.status = 0x80; // Timeout (disk not ready)
                return self.status;
            }
        };

        // Determine disk geometry: try to parse BPB, fall back to defaults
        let (_, sectors_per_track, heads) = disk_geometry(request.drive, disk_image);

        // Validate CHS parameters (same as read_sectors)
        let using_linear_addressing = request.cylinder == 0
            && request.head == 0
            && request.sector > sectors_per_track
            && request.sector < 64;

        if !using_linear_addressing {
            if request.sector == 0 || request.sector > sectors_per_track {
                self.status = 0x01; // Invalid parameter
                return self.status;
            }

            if request.head >= heads {
                self.status = 0x01; // Invalid parameter
                return self.status;
            }

            let sector_size: u32 = 512;
            let total_sectors = (disk_image.size() / sector_size as u64) as u32;
            let sectors_per_cylinder = (sectors_per_track as u32) * (heads as u32);
            let max_cylinders = if sectors_per_cylinder > 0 {
                total_sectors.div_ceil(sectors_per_cylinder)
            } else {
                0
            };

            if (request.cylinder as u32) >= max_cylinders {
                self.status = 0x01; // Invalid parameter
                return self.status;
            }
        }

        // Calculate LBA (Logical Block Address)
        // SYSLINUX and some bootloaders use a hybrid addressing scheme:
        // When C=0, H=0, and S > SPT (but S < 64), treat S as a direct LBA (linear sector number)
        // This is only valid for the boot sector stage, not for normal operation
        // Otherwise use standard CHS formula: LBA = (C × HPC + H) × SPT + (S - 1)
        let lba = if using_linear_addressing {
            // Linear sector addressing (used by SYSLINUX boot sector)
            log(LogCategory::Bus, LogLevel::Debug, || {
                format!(
                    "Disk write: Using linear addressing for S={} > SPT={}",
                    request.sector, sectors_per_track
                )
            });
            request.sector as u32 - 1
        } else {
            // Standard CHS addressing
            ((request.cylinder as u32 * heads as u32 + request.head as u32)
                * sectors_per_track as u32)
                + (request.sector as u32 - 1)
        };

        let sector_size = 512;
        let offset = lba as u64 * sector_size as u64;

        // Check if write is within bounds
        if offset + request.count as u64 * sector_size as u64 > disk_image.size() {
            self.status = 0x04; // Sector not found
            return self.status;
        }

        // Copy data from buffer to disk image
        let bytes_to_copy = (request.count as usize * sector_size as usize).min(buffer.len());
        if !disk_image.write_at(offset, &buffer[..bytes_to_copy]) {
            self.status = DATA_ERROR;
            return self.status;
        }
        self.last_write = offset..offset + bytes_to_copy as u64;

        self.status = 0x00; // Success
        self.status
    }

    /// Read sectors using LBA (Logical Block Addressing)
    ///
    /// Returns: Status code (0 = success)
    pub fn read_sectors_lba(
        &mut self,
        lba: u32,
        count: u16,
        buffer: &mut [u8],
        disk_image: Option<&dyn DiskStorage>,
    ) -> u8 {
        // If no disk image mounted, return error
        let disk_image = match disk_image {
            Some(img) => img,
            None => {
                self.status = 0x80; // Timeout (disk not ready)
                return self.status;
            }
        };

        // Each sector is 512 bytes
        let sector_size = 512;
        let offset = lba as u64 * sector_size as u64;

        // Check if read is within bounds
        if offset + count as u64 * sector_size as u64 > disk_image.size() {
            self.status = 0x04; // Sector not found
            return self.status;
        }

        // Copy data from disk image to buffer
        let bytes_to_copy = (count as usize * sector_size as usize).min(buffer.len());
        if !disk_image.read_at(offset, &mut buffer[..bytes_to_copy]) {
            self.status = DATA_ERROR;
            return self.status;
        }

        self.status = 0x00; // Success
        self.status
    }

    /// Write sectors using LBA (Logical Block Addressing)
    ///
    /// Returns: Status code (0 = success)
    pub fn write_sectors_lba(
        &mut self,
        lba: u32,
        count: u16,
        buffer: &[u8],
        disk_image: Option<&mut dyn DiskStorage>,
    ) -> u8 {
        // If no disk image mounted, return error
        let disk_image = match disk_image {
            Some(img) => img,
            None => {
                self.status = 0x80; // Timeout (disk not ready)
                return self.status;
            }
        };

        // Each sector is 512 bytes
        let sector_size = 512;
        let offset = lba as u64 * sector_size as u64;

        // Check if write is within bounds
        if offset + count as u64 * sector_size as u64 > disk_image.size() {
            self.status = 0x04; // Sector not found
            return self.status;
        }

        // Copy data from buffer to disk image
        let bytes_to_copy = (count as usize * sector_size as usize).min(buffer.len());
        if !disk_image.write_at(offset, &buffer[..bytes_to_copy]) {
            self.status = DATA_ERROR;
            return self.status;
        }
        self.last_write = offset..offset + bytes_to_copy as u64;

        self.status = 0x00; // Success
        self.status
    }

    /// Get drive parameters
    ///
    /// Returns: (cylinders, sectors_per_track, heads) or None if invalid drive
    #[allow(dead_code)]
    pub fn get_drive_params(drive: u8, image: Option<&dyn DiskStorage>) -> Option<(u16, u8, u8)> {
        // The third is there while the PC runs from a hard disk on a CD
        if drive > 0x82 {
            return None;
        }
        Some(match image {
            Some(img) => disk_geometry(drive, img),
            None if drive < 0x80 => (80, 18, 2),
            None => (306, 17, 4),
        })
    }
}

impl Default for DiskController {
    fn default() -> Self {
        Self::new()
    }
}

/// Standard hard drive formats
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardDriveFormat {
    /// 20MB hard drive (612 cylinders, 17 sectors, 4 heads)
    HardDrive20M,
    /// 250MB hard drive (500 cylinders, 63 sectors, 16 heads)
    HardDrive250M,
    /// 1GB hard drive (2048 cylinders, 63 sectors, 16 heads)
    HardDrive1G,
    /// 20GB hard drive (40960 cylinders, 63 sectors, 16 heads)
    HardDrive20G,
}

impl HardDriveFormat {
    /// Get the size in bytes for this format
    pub fn size_bytes(&self) -> u64 {
        match self {
            HardDriveFormat::HardDrive20M => 20_971_520, // 20MB (20 * 1024 * 1024)
            HardDriveFormat::HardDrive250M => 262_144_000, // 250MB (250 * 1024 * 1024)
            HardDriveFormat::HardDrive1G => 1_073_741_824, // 1GB (1024 * 1024 * 1024)
            HardDriveFormat::HardDrive20G => 21_474_836_480, // 20GB (20 * 1024 * 1024 * 1024)
        }
    }

    /// Get the geometry (cylinders, sectors_per_track, heads) for this format
    pub fn geometry(&self) -> (u16, u8, u8) {
        match self {
            HardDriveFormat::HardDrive20M => (612, 17, 4),
            HardDriveFormat::HardDrive250M => (500, 63, 16),
            HardDriveFormat::HardDrive1G => (2048, 63, 16),
            HardDriveFormat::HardDrive20G => (40960, 63, 16),
        }
    }
}

/// Create a blank hard drive image
///
/// # Panics
///
/// Panics if the requested disk size exceeds the platform's address space (usize::MAX).
/// On 32-bit systems, this limits disk sizes to approximately 4GB.
pub fn create_blank_hard_drive(format: HardDriveFormat) -> Vec<u8> {
    let size = format.size_bytes();
    // On 32-bit systems, we can't allocate more than usize::MAX bytes
    if size > usize::MAX as u64 {
        panic!(
            "Cannot create {}GB hard drive on this platform: size ({} bytes) exceeds address space limit ({} bytes)",
            size / (1024 * 1024 * 1024),
            size,
            usize::MAX
        );
    }
    vec![0; size as usize]
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::floppy::{create_blank_floppy, FloppyFormat};

    #[test]
    fn test_controller_creation() {
        let controller = DiskController::new();
        assert_eq!(controller.status(), 0);
    }

    #[test]
    fn test_read_no_disk() {
        let mut controller = DiskController::new();
        let mut buffer = vec![0; 512];

        let request = DiskRequest {
            drive: 0x00,
            cylinder: 0,
            head: 0,
            sector: 1,
            count: 1,
        };

        let status = controller.read_sectors(&request, &mut buffer, None);
        assert_eq!(status, 0x80); // Timeout - no disk
    }

    #[test]
    fn test_read_floppy_sector() {
        let mut controller = DiskController::new();

        // Create a minimal floppy image (1.44MB = 1,474,560 bytes)
        let mut disk_image = vec![0; 1_474_560];

        // Fill first sector with pattern
        for (i, byte) in disk_image.iter_mut().enumerate().take(512) {
            *byte = (i % 256) as u8;
        }

        let mut buffer = vec![0; 512];

        let request = DiskRequest {
            drive: 0x00,
            cylinder: 0,
            head: 0,
            sector: 1,
            count: 1,
        };

        let status = controller.read_sectors(&request, &mut buffer, Some(&disk_image));

        assert_eq!(status, 0x00); // Success
        assert_eq!(buffer[0], 0);
        assert_eq!(buffer[255], 255);
        assert_eq!(buffer[256], 0);
    }

    #[test]
    fn test_write_floppy_sector() {
        let mut controller = DiskController::new();

        // Create a minimal floppy image
        let mut disk_image = vec![0; 1_474_560];

        // Create pattern to write
        let buffer: Vec<u8> = (0..512).map(|i| (i % 256) as u8).collect();

        let request = DiskRequest {
            drive: 0x00,
            cylinder: 0,
            head: 0,
            sector: 1,
            count: 1,
        };

        let status = controller.write_sectors(&request, &buffer, Some(&mut disk_image));

        assert_eq!(status, 0x00); // Success
        assert_eq!(disk_image[0], 0);
        assert_eq!(disk_image[255], 255);
        assert_eq!(disk_image[256], 0);
    }

    #[test]
    fn test_read_out_of_bounds() {
        let mut controller = DiskController::new();

        // Small disk image
        let disk_image = vec![0; 1024];
        let mut buffer = vec![0; 512];

        // Try to read beyond disk size
        let request = DiskRequest {
            drive: 0x00,
            cylinder: 10,
            head: 0,
            sector: 1,
            count: 1,
        };

        let status = controller.read_sectors(&request, &mut buffer, Some(&disk_image));

        assert_eq!(status, 0x04); // Sector not found
    }

    #[test]
    fn test_get_floppy_params() {
        let params = DiskController::get_drive_params(0x00, None);
        assert!(params.is_some());

        let (cylinders, sectors, heads) = params.unwrap();
        assert_eq!(cylinders, 80);
        assert_eq!(sectors, 18);
        assert_eq!(heads, 2);
    }

    #[test]
    fn test_get_hard_drive_params() {
        let params = DiskController::get_drive_params(0x80, None);
        assert!(params.is_some());

        let (cylinders, sectors, heads) = params.unwrap();
        assert_eq!(cylinders, 306);
        assert_eq!(sectors, 17);
        assert_eq!(heads, 4);
    }

    #[test]
    fn test_reset() {
        let mut controller = DiskController::new();
        controller.status = 0xFF;

        controller.reset();
        assert_eq!(controller.status(), 0);
    }

    #[test]
    fn test_create_blank_floppy_360k() {
        let disk = create_blank_floppy(FloppyFormat::Floppy360K);
        assert_eq!(disk.len(), 368640);
        assert_eq!(disk[0], 0);
        assert_eq!(disk[disk.len() - 1], 0);
    }

    #[test]
    fn test_create_blank_floppy_720k() {
        let disk = create_blank_floppy(FloppyFormat::Floppy720K);
        assert_eq!(disk.len(), 737280);
    }

    #[test]
    fn test_create_blank_floppy_1_44m() {
        let disk = create_blank_floppy(FloppyFormat::Floppy1_44M);
        assert_eq!(disk.len(), 1474560);
    }

    #[test]
    fn test_create_blank_hard_drive_20m() {
        let disk = create_blank_hard_drive(HardDriveFormat::HardDrive20M);
        assert_eq!(disk.len(), 20_971_520); // 20MB
        assert_eq!(disk[0], 0);
    }

    #[test]
    fn test_create_blank_hard_drive_250m() {
        let disk = create_blank_hard_drive(HardDriveFormat::HardDrive250M);
        assert_eq!(disk.len(), 262_144_000); // 250MB
    }

    #[test]
    fn test_floppy_format_geometry() {
        let (c, s, h) = FloppyFormat::Floppy1_44M.geometry();
        assert_eq!(c, 80);
        assert_eq!(s, 18);
        assert_eq!(h, 2);
    }

    #[test]
    fn test_hard_drive_format_geometry() {
        let (c, s, h) = HardDriveFormat::HardDrive20M.geometry();
        assert_eq!(c, 612);
        assert_eq!(s, 17);
        assert_eq!(h, 4);
    }

    #[test]
    fn test_linear_addressing_read() {
        // Test linear addressing mode used by SYSLINUX bootloader
        // When C=0, H=0, S > SPT (18 for floppy), sector is treated as direct LBA
        let mut controller = DiskController::new();
        let mut disk_image = vec![0; 1_474_560]; // 1.44MB floppy

        // Fill sector at LBA 20 (should be at offset 20 * 512 = 10240)
        for i in 0..512 {
            disk_image[10240 + i] = (i % 256) as u8;
        }

        let mut buffer = vec![0; 512];

        // Linear addressing: C=0, H=0, S=21 (> 18) means LBA = 21-1 = 20
        let request = DiskRequest {
            drive: 0x00,
            cylinder: 0,
            head: 0,
            sector: 21, // > 18 (SPT), so use linear addressing
            count: 1,
        };

        let status = controller.read_sectors(&request, &mut buffer, Some(&disk_image));

        assert_eq!(status, 0x00); // Success
        assert_eq!(buffer[0], 0);
        assert_eq!(buffer[255], 255);
        assert_eq!(buffer[256], 0);
    }

    #[test]
    fn test_linear_addressing_write() {
        // Test that write_sectors uses the same linear addressing as read_sectors
        let mut controller = DiskController::new();
        let mut disk_image = vec![0; 1_474_560]; // 1.44MB floppy

        // Create pattern to write
        let buffer: Vec<u8> = (0..512).map(|i| (i % 256) as u8).collect();

        // Linear addressing: C=0, H=0, S=25 (> 18) means LBA = 25-1 = 24
        let request = DiskRequest {
            drive: 0x00,
            cylinder: 0,
            head: 0,
            sector: 25, // > 18 (SPT), so use linear addressing
            count: 1,
        };

        let status = controller.write_sectors(&request, &buffer, Some(&mut disk_image));

        assert_eq!(status, 0x00); // Success

        // Verify data was written to LBA 24 (offset 24 * 512 = 12288)
        assert_eq!(disk_image[12288], 0);
        assert_eq!(disk_image[12288 + 255], 255);
        assert_eq!(disk_image[12288 + 256], 0);
    }

    #[test]
    fn test_linear_addressing_read_write_consistency() {
        // Test that reading and writing to the same linear address access the same location
        let mut controller = DiskController::new();
        let mut disk_image = vec![0; 1_474_560]; // 1.44MB floppy

        // Create pattern to write
        let write_buffer: Vec<u8> = (0..512).map(|i| ((i * 3) % 256) as u8).collect();

        // Write using linear addressing: S=30 (> 18) means LBA = 30-1 = 29
        let write_request = DiskRequest {
            drive: 0x00,
            cylinder: 0,
            head: 0,
            sector: 30, // Linear addressing
            count: 1,
        };

        let write_status =
            controller.write_sectors(&write_request, &write_buffer, Some(&mut disk_image));
        assert_eq!(write_status, 0x00);

        // Read back using the same linear addressing
        let mut read_buffer = vec![0; 512];
        let read_request = DiskRequest {
            drive: 0x00,
            cylinder: 0,
            head: 0,
            sector: 30, // Same linear address
            count: 1,
        };

        let read_status =
            controller.read_sectors(&read_request, &mut read_buffer, Some(&disk_image));
        assert_eq!(read_status, 0x00);

        // Verify data matches what was written
        assert_eq!(read_buffer, write_buffer);
    }

    #[test]
    fn test_linear_addressing_boundary() {
        // Test boundary conditions for linear addressing (S < 64)
        let mut controller = DiskController::new();
        let mut disk_image = vec![0; 1_474_560];

        // S=63 should use linear addressing (< 64)
        let buffer: Vec<u8> = (0..512).map(|i| (i % 256) as u8).collect();
        let request = DiskRequest {
            drive: 0x00,
            cylinder: 0,
            head: 0,
            sector: 63, // Linear addressing (< 64)
            count: 1,
        };

        let status = controller.write_sectors(&request, &buffer, Some(&mut disk_image));
        assert_eq!(status, 0x00);

        // Verify written to LBA 62 (offset 62 * 512 = 31744)
        assert_eq!(disk_image[31744], 0);
        assert_eq!(disk_image[31744 + 255], 255);
    }

    #[test]
    fn test_standard_chs_not_linear() {
        // Test that standard CHS addressing is NOT affected (when C!=0 or H!=0 or S<=SPT)
        let mut controller = DiskController::new();
        let mut disk_image = vec![0; 1_474_560];

        // Case 1: C=1, H=0, S=1 - should use standard CHS
        // LBA = (1 * 2 + 0) * 18 + (1-1) = 36
        let buffer: Vec<u8> = (0..512).map(|i| (i % 256) as u8).collect();
        let request = DiskRequest {
            drive: 0x00,
            cylinder: 1,
            head: 0,
            sector: 1,
            count: 1,
        };

        let status = controller.write_sectors(&request, &buffer, Some(&mut disk_image));
        assert_eq!(status, 0x00);

        // Verify written to LBA 36 (offset 36 * 512 = 18432)
        assert_eq!(disk_image[18432], 0);
        assert_eq!(disk_image[18432 + 255], 255);

        // Verify NOT written to LBA 1 (which would be linear addressing)
        assert_eq!(disk_image[512], 0); // Should still be zero
    }

    #[test]
    fn test_linear_addressing_hard_drive() {
        // Test linear addressing on hard drive (SPT=17)
        let mut controller = DiskController::new();
        let mut disk_image = vec![0; 20_971_520]; // 20MB

        let buffer: Vec<u8> = (0..512).map(|i| (i % 256) as u8).collect();

        // Linear addressing: C=0, H=0, S=20 (> 17) means LBA = 20-1 = 19
        let request = DiskRequest {
            drive: 0x80, // Hard drive
            cylinder: 0,
            head: 0,
            sector: 20, // > 17 (SPT for hard drive), so linear
            count: 1,
        };

        let status = controller.write_sectors(&request, &buffer, Some(&mut disk_image));
        assert_eq!(status, 0x00);

        // Verify written to LBA 19 (offset 19 * 512 = 9728)
        assert_eq!(disk_image[9728], 0);
        assert_eq!(disk_image[9728 + 255], 255);
    }
}

#[cfg(test)]
mod geometry_tests {
    use super::*;

    #[test]
    fn blank_hard_disk_uses_16_heads_63_sectors() {
        let img = vec![0u8; 16 * 63 * 512 * 100];
        assert_eq!(disk_geometry(0x80, &img), (100, 63, 16));
    }

    #[test]
    fn partitioned_hard_disk_uses_partition_chs() {
        let mut img = vec![0u8; 4 * 17 * 512 * 306];
        img[510] = 0x55;
        img[511] = 0xAA;
        // Partition 1: type 06, end head 3, end sector 17
        img[0x1BE + 4] = 0x06;
        img[0x1BE + 5] = 3;
        img[0x1BE + 6] = 17 | 0xC0;
        assert_eq!(disk_geometry(0x80, &img), (306, 17, 4));
    }

    #[test]
    fn blank_disks_are_translated_to_1024_cylinders() {
        for (mb, expected) in [
            (504, (1024, 63, 16)),
            (1000, (992, 63, 32)),
            (2047, (519, 63, 128)),
        ] {
            let heads = expected.2 as usize;
            let cylinders = (mb << 20) / (heads * 63 * 512);
            let img = vec![0u8; cylinders * heads * 63 * 512];
            let (_, sectors, heads) = disk_geometry(0x80, &img);
            assert_eq!((sectors, heads), (expected.1, expected.2), "{mb} MB");
        }
    }

    /// As made by a system that starts partitions at 1 MB
    #[test]
    fn partitions_that_end_inside_a_cylinder() {
        let mut img = vec![0u8; 100 << 20];
        img[510..512].copy_from_slice(&[0x55, 0xAA]);
        let (start, size) = (2048u32, 50 << 11);
        let chs = |lba: u32| {
            let (c, h, s) = (lba / 1008, lba / 63 % 16, lba % 63 + 1);
            [h as u8, s as u8 | (c >> 2) as u8 & 0xC0, c as u8]
        };
        let entry = &mut img[0x1BE..0x1CE];
        entry[1..4].copy_from_slice(&chs(start));
        entry[4] = 0x83;
        entry[5..8].copy_from_slice(&chs(start + size - 1));
        entry[8..12].copy_from_slice(&start.to_le_bytes());
        entry[12..16].copy_from_slice(&size.to_le_bytes());
        assert_eq!(disk_geometry(0x80, &img), (203, 63, 16));
    }

    #[test]
    fn floppy_geometry_from_size_without_bpb() {
        assert_eq!(disk_geometry(0x00, &vec![0u8; 737_280]), (80, 9, 2));
        assert_eq!(disk_geometry(0x00, &vec![0u8; 1_474_560]), (80, 18, 2));
    }

    #[test]
    fn floppies_without_signature_can_start() {
        let mut sector = [0u8; 512];
        assert!(!is_bootable(0, &sector));
        sector.fill(0xF6);
        assert!(!is_bootable(0, &sector));
        sector[0] = 0xFA;
        assert!(is_bootable(0, &sector));
        assert!(!is_bootable(0x80, &sector));
        sector[510..].copy_from_slice(&[0x55, 0xAA]);
        assert!(is_bootable(0x80, &sector));
    }
}

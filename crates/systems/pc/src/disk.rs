//! Disk controller for PC emulation
//!
//! Provides INT 13h disk I/O services for floppy and hard drives

use emu_core::fdc_82077::FloppyGeometry;
use emu_core::logging::{log, LogCategory, LogLevel};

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
/// Floppies: see [`floppy_geometry`].
/// Hard disks: a FAT boot sector at LBA 0 ("superfloppy" image), else the
/// end CHS of the partition table entries (how FDISK left the disk), else a
/// translated geometry of 16 heads and 63 sectors per track (the usual BIOS
/// choice for blank disks). Cylinders follow from the image size.
pub fn disk_geometry(drive: u8, image: &[u8]) -> (u16, u8, u8) {
    let len = image.len() as u64;
    let (spt, heads) = if drive < 0x80 {
        let floppy = floppy_geometry(image);
        (floppy.sectors, floppy.heads)
    } else {
        fat_boot_sector_geometry(image)
            .or_else(|| partition_table_geometry(image))
            .unwrap_or((63, 16))
    };
    let per_cylinder = spt as u64 * heads as u64 * 512;
    let cylinders = (len / per_cylinder).clamp(1, 1024) as u16;
    (cylinders, spt, heads)
}

/// Standard floppy formats: image size, cylinders, heads and sectors per track
const FLOPPY_FORMATS: [(usize, u8, u8, u8); 9] = [
    (163_840, 40, 1, 8),
    (184_320, 40, 1, 9),
    (327_680, 40, 2, 8),
    (368_640, 40, 2, 9),
    (737_280, 80, 2, 9),
    (1_228_800, 80, 2, 15),
    (1_474_560, 80, 2, 18),
    (1_720_320, 80, 2, 21),
    (2_949_120, 80, 2, 36),
];

/// Whether an image has the size of a standard floppy format
pub fn is_floppy_size(size: usize) -> bool {
    FLOPPY_FORMATS.iter().any(|format| format.0 == size)
}

/// Geometry of a floppy: from the BIOS parameter block, if the boot sector has one
/// that fits the disk, else the standard format of that size. Disks for DOS 1.x and
/// programs that start without DOS have no parameter block.
pub fn floppy_geometry(image: &[u8]) -> FloppyGeometry {
    floppy_bpb(image).unwrap_or_else(|| {
        let format = FLOPPY_FORMATS.iter().find(|f| f.0 == image.len());
        let &(_, cylinders, heads, sectors) = format.unwrap_or(&FLOPPY_FORMATS[6]);
        FloppyGeometry {
            cylinders,
            heads,
            sectors,
        }
    })
}

/// Geometry from a parameter block that makes sense for a floppy
fn floppy_bpb(image: &[u8]) -> Option<FloppyGeometry> {
    let boot = image.get(..512)?;
    let word = |at: usize| u16::from_le_bytes([boot[at], boot[at + 1]]) as usize;
    let (total, sectors, heads) = (word(0x13), word(0x18), word(0x1A));
    let sound = matches!(boot[0], 0xEB | 0xE9)
        && word(0x0B) == 512
        && boot[0x15] >= 0xF0
        && (1..=36).contains(&sectors)
        && (1..=2).contains(&heads)
        && total * 512 <= image.len();
    if !sound || total % (sectors * heads) != 0 {
        return None;
    }
    let cylinders = total / (sectors * heads);
    (35..=85).contains(&cylinders).then_some(FloppyGeometry {
        cylinders: cylinders as u8,
        heads: heads as u8,
        sectors: sectors as u8,
    })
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

/// Geometry from the ending CHS of the MBR partition entries
fn partition_table_geometry(image: &[u8]) -> Option<(u8, u8)> {
    if image.len() < 512 || image[510] != 0x55 || image[511] != 0xAA {
        return None;
    }
    let mut best: Option<(u8, u8)> = None;
    for entry in image[0x1BE..0x1FE].chunks(16) {
        if entry[4] == 0 {
            continue;
        }
        let end_head = entry[5];
        let end_sector = entry[6] & 0x3F;
        if end_sector == 0 {
            continue;
        }
        let geom = (end_sector, end_head.saturating_add(1));
        best = Some(best.map_or(geom, |b: (u8, u8)| (b.0.max(geom.0), b.1.max(geom.1))));
    }
    best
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
pub struct DiskController {
    /// Last operation status
    status: u8,
    /// Bytes of the image that the last successful write changed
    last_write: std::ops::Range<usize>,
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
    pub fn last_write(&self) -> std::ops::Range<usize> {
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
        disk_image: Option<&[u8]>,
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
            let total_sectors = (disk_image.len() as u32) / sector_size;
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
        let offset = (lba * sector_size) as usize;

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
        if offset + (request.count as usize * sector_size as usize) > disk_image.len() {
            self.status = 0x04; // Sector not found
            return self.status;
        }

        // Copy data from disk image to buffer
        let bytes_to_copy = (request.count as usize * sector_size as usize).min(buffer.len());
        buffer[..bytes_to_copy].copy_from_slice(&disk_image[offset..offset + bytes_to_copy]);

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
        disk_image: Option<&mut Vec<u8>>,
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
            let total_sectors = (disk_image.len() as u32) / sector_size;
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
        let offset = (lba * sector_size) as usize;

        // Check if write is within bounds
        if offset + (request.count as usize * sector_size as usize) > disk_image.len() {
            self.status = 0x04; // Sector not found
            return self.status;
        }

        // Copy data from buffer to disk image
        let bytes_to_copy = (request.count as usize * sector_size as usize).min(buffer.len());
        disk_image[offset..offset + bytes_to_copy].copy_from_slice(&buffer[..bytes_to_copy]);
        self.last_write = offset..offset + bytes_to_copy;

        self.status = 0x00; // Success
        self.status
    }

    /// Read sectors using LBA (Logical Block Addressing)
    ///
    /// Returns: Status code (0 = success)
    pub fn read_sectors_lba(
        &mut self,
        lba: u32,
        count: u8,
        buffer: &mut [u8],
        disk_image: Option<&[u8]>,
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
        let offset = (lba * sector_size) as usize;

        // Check if read is within bounds
        if offset + (count as usize * sector_size as usize) > disk_image.len() {
            self.status = 0x04; // Sector not found
            return self.status;
        }

        // Copy data from disk image to buffer
        let bytes_to_copy = (count as usize * sector_size as usize).min(buffer.len());
        buffer[..bytes_to_copy].copy_from_slice(&disk_image[offset..offset + bytes_to_copy]);

        self.status = 0x00; // Success
        self.status
    }

    /// Write sectors using LBA (Logical Block Addressing)
    ///
    /// Returns: Status code (0 = success)
    pub fn write_sectors_lba(
        &mut self,
        lba: u32,
        count: u8,
        buffer: &[u8],
        disk_image: Option<&mut Vec<u8>>,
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
        let offset = (lba * sector_size) as usize;

        // Check if write is within bounds
        if offset + (count as usize * sector_size as usize) > disk_image.len() {
            self.status = 0x04; // Sector not found
            return self.status;
        }

        // Copy data from buffer to disk image
        let bytes_to_copy = (count as usize * sector_size as usize).min(buffer.len());
        disk_image[offset..offset + bytes_to_copy].copy_from_slice(&buffer[..bytes_to_copy]);
        self.last_write = offset..offset + bytes_to_copy;

        self.status = 0x00; // Success
        self.status
    }

    /// Get drive parameters
    ///
    /// Returns: (cylinders, sectors_per_track, heads) or None if invalid drive
    #[allow(dead_code)]
    pub fn get_drive_params(drive: u8, image: Option<&[u8]>) -> Option<(u16, u8, u8)> {
        if drive > 0x80 {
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

/// Standard floppy disk formats
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloppyFormat {
    /// 360KB - 5.25" DD (40 tracks, 9 sectors, 2 heads)
    Floppy360K,
    /// 720KB - 3.5" DD (80 tracks, 9 sectors, 2 heads)
    Floppy720K,
    /// 1.2MB - 5.25" HD (80 tracks, 15 sectors, 2 heads)
    Floppy1_2M,
    /// 1.44MB - 3.5" HD (80 tracks, 18 sectors, 2 heads)
    Floppy1_44M,
}

impl FloppyFormat {
    /// Get the size in bytes for this format
    pub fn size_bytes(&self) -> usize {
        match self {
            FloppyFormat::Floppy360K => 368640,   // 360 * 1024
            FloppyFormat::Floppy720K => 737280,   // 720 * 1024
            FloppyFormat::Floppy1_2M => 1228800,  // 1200 * 1024
            FloppyFormat::Floppy1_44M => 1474560, // 1440 * 1024
        }
    }

    /// Get the geometry (cylinders, sectors_per_track, heads) for this format
    pub fn geometry(&self) -> (u16, u8, u8) {
        match self {
            FloppyFormat::Floppy360K => (40, 9, 2),
            FloppyFormat::Floppy720K => (80, 9, 2),
            FloppyFormat::Floppy1_2M => (80, 15, 2),
            FloppyFormat::Floppy1_44M => (80, 18, 2),
        }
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

/// Create a blank floppy disk image
pub fn create_blank_floppy(format: FloppyFormat) -> Vec<u8> {
    vec![0; format.size_bytes()]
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
    fn floppy_geometry_from_size_without_bpb() {
        assert_eq!(disk_geometry(0x00, &vec![0u8; 737_280]), (80, 9, 2));
        assert_eq!(disk_geometry(0x00, &vec![0u8; 1_474_560]), (80, 18, 2));
    }

    #[test]
    fn floppy_without_parameter_block() {
        for (size, cylinders, heads, sectors) in FLOPPY_FORMATS {
            let mut image = vec![0u8; size];
            // Program code where the parameter block would be
            image[..0x20].fill(0x90);
            let expected = FloppyGeometry {
                cylinders,
                heads,
                sectors,
            };
            assert_eq!(floppy_geometry(&image), expected);
        }
    }

    #[test]
    fn floppy_parameter_block_wins_when_it_fits() {
        // A file system of 360 KB in an image of 1.44 MB
        let mut image = create_blank_floppy(FloppyFormat::Floppy1_44M);
        let small = crate::create_floppy(FloppyFormat::Floppy360K, crate::DiskFilesystem::Fat, 0);
        image[..512].copy_from_slice(&small[..512]);
        let geometry = floppy_geometry(&image);
        assert_eq!((geometry.cylinders, geometry.sectors), (40, 9));
        // The same block in an image that is too small
        assert_eq!(floppy_geometry(&image[..184_320]).heads, 1);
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

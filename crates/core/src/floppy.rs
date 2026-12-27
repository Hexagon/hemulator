//! Floppy disks: formats, images and drives
//!
//! An image has the sectors of a disk one after the other, first those of both
//! sides of the outer cylinder. [`FloppyDrive`] turns it into the bytes that pass the
//! head, for controllers that are emulated at that level.

pub mod drive;
pub mod track;

pub use drive::FloppyDrive;

use crate::fat::{format_fat, Bpb};

const SECTOR: usize = 512;

/// Disk geometry of a drive's medium
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FloppyGeometry {
    pub cylinders: u8,
    pub heads: u8,
    pub sectors: u8,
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
    floppy_geometry_from(image, image.len())
}

/// [`floppy_geometry`] from the first sector of an image of `size` bytes
pub fn floppy_geometry_from(first: &[u8], size: usize) -> FloppyGeometry {
    parameter_block_geometry(first, size).unwrap_or_else(|| {
        let format = FLOPPY_FORMATS.iter().find(|f| f.0 == size);
        let &(_, cylinders, heads, sectors) = format.unwrap_or(&FLOPPY_FORMATS[6]);
        FloppyGeometry {
            cylinders,
            heads,
            sectors,
        }
    })
}

/// Geometry from a parameter block that makes sense for a floppy
pub fn boot_sector_geometry(image: &[u8]) -> Option<FloppyGeometry> {
    parameter_block_geometry(image, image.len())
}

fn parameter_block_geometry(first: &[u8], size: usize) -> Option<FloppyGeometry> {
    let boot = first.get(..512)?;
    let word = |at: usize| u16::from_le_bytes([boot[at], boot[at + 1]]) as usize;
    let (total, sectors, heads) = (word(0x13), word(0x18), word(0x1A));
    let sound = matches!(boot[0], 0xEB | 0xE9)
        && word(0x0B) == 512
        && boot[0x15] >= 0xF0
        && (1..=36).contains(&sectors)
        && (1..=2).contains(&heads)
        && total * 512 <= size;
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

/// Standard floppy disk formats
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

/// Create a blank floppy disk image
pub fn create_blank_floppy(format: FloppyFormat) -> Vec<u8> {
    vec![0; format.size_bytes()]
}

/// File system to put on a new disk
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DiskFilesystem {
    /// All zeros: no partition table and no file system (run FDISK/FORMAT)
    None,
    /// FAT12 on floppies; one FAT16 primary partition on hard disks
    Fat,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn u16_at(b: &[u8], o: usize) -> u16 {
        u16::from_le_bytes([b[o], b[o + 1]])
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
        let small = create_floppy(FloppyFormat::Floppy360K, DiskFilesystem::Fat, 0);
        image[..512].copy_from_slice(&small[..512]);
        let geometry = floppy_geometry(&image);
        assert_eq!((geometry.cylinders, geometry.sectors), (40, 9));
        // The same block in an image that is too small
        assert_eq!(floppy_geometry(&image[..184_320]).heads, 1);
    }

    #[test]
    fn floppy_is_fat12_formatted() {
        let img = create_floppy(FloppyFormat::Floppy1_44M, DiskFilesystem::Fat, 1);
        assert_eq!(img.len(), 1_474_560);
        assert_eq!(&img[510..512], &[0x55, 0xAA]);
        assert_eq!(u16_at(&img, 19), 2880);
        assert_eq!(img[21], 0xF0);
        assert_eq!(&img[512..515], &[0xF0, 0xFF, 0xFF]);
        assert_eq!(floppy_geometry(&img).sectors, 18);
    }
}

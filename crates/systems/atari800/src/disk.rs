//! Disk images: `.atr` with a header, and `.xfd` without

use serde::{Deserialize, Serialize};

const HEADER: usize = 16;
/// The first sectors of a disk always have 128 bytes, for the OS to start from
const BOOT_SECTORS: usize = 3;

/// Sector sizes and counts that a drive can format
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Geometry {
    pub sector_size: usize,
    pub sectors: usize,
}

impl Geometry {
    /// 90 KB
    pub const SINGLE: Self = Self {
        sector_size: 128,
        sectors: 720,
    };
    /// 130 KB
    pub const MEDIUM: Self = Self {
        sector_size: 128,
        sectors: 1040,
    };
    /// 180 KB
    pub const DOUBLE: Self = Self {
        sector_size: 256,
        sectors: 720,
    };
}

/// A disk in a drive
#[derive(Debug, Clone)]
pub struct Disk {
    /// The whole file
    image: Vec<u8>,
    data: usize,
    geometry: Geometry,
    /// The first sectors take 256 bytes in the file, though only 128 are used
    padded_boot: bool,
    write_protected: bool,
    modified: bool,
}

impl Disk {
    /// Read an image file; `None` if it is not a disk.
    pub fn from_image(image: &[u8]) -> Option<Self> {
        let has_header = is_atr(image);
        let data = if has_header { HEADER } else { 0 };
        let len = image.len() - data;
        let sector_size = if has_header {
            u16::from_le_bytes([image[4], image[5]]) as usize
        } else {
            match len {
                92_160 | 133_120 => 128,
                183_936 | 184_320 => 256,
                _ => return None,
            }
        };
        if !matches!(sector_size, 128 | 256 | 512) || len == 0 {
            return None;
        }
        let short_boot = BOOT_SECTORS * 128;
        // Some files store all sectors with 256 bytes
        let padded_boot = sector_size == 256 && len.is_multiple_of(256);
        let sectors = if sector_size == 256 && !padded_boot {
            if len <= short_boot {
                len / 128
            } else {
                BOOT_SECTORS + (len - short_boot).div_ceil(256)
            }
        } else {
            len.div_ceil(sector_size)
        };
        Some(Self {
            image: image.to_vec(),
            data,
            geometry: Geometry {
                sector_size,
                sectors,
            },
            padded_boot,
            write_protected: has_header && image[15] & 1 != 0,
            modified: false,
        })
    }

    /// An empty disk as an `.atr` file. It has to be formatted by a DOS.
    pub fn blank(geometry: Geometry) -> Vec<u8> {
        let short = if geometry.sector_size == 256 {
            BOOT_SECTORS * 128
        } else {
            0
        };
        let len = geometry.sector_size * geometry.sectors - short;
        let paragraphs = (len / 16) as u32;
        let mut image = vec![0; HEADER + len];
        image[..2].copy_from_slice(&[0x96, 0x02]);
        image[2..4].copy_from_slice(&(paragraphs as u16).to_le_bytes());
        image[4..6].copy_from_slice(&(geometry.sector_size as u16).to_le_bytes());
        image[6] = (paragraphs >> 16) as u8;
        image
    }

    pub fn geometry(&self) -> Geometry {
        self.geometry
    }

    pub fn image(&self) -> &[u8] {
        &self.image
    }

    pub fn is_modified(&self) -> bool {
        self.modified
    }

    pub fn mark_saved(&mut self) {
        self.modified = false;
    }

    pub fn is_write_protected(&self) -> bool {
        self.write_protected
    }

    /// Size of a sector, which are numbered from 1; `None` if there is no such
    /// sector.
    pub fn sector_len(&self, sector: u16) -> Option<usize> {
        let n = sector as usize;
        if n == 0 || n > self.geometry.sectors {
            None
        } else if n <= BOOT_SECTORS && self.geometry.sector_size == 256 {
            Some(128)
        } else {
            Some(self.geometry.sector_size)
        }
    }

    fn offset(&self, sector: u16) -> usize {
        let index = sector as usize - 1;
        let size = self.geometry.sector_size;
        let start = if size != 256 || self.padded_boot {
            index * size
        } else if index < BOOT_SECTORS {
            index * 128
        } else {
            BOOT_SECTORS * 128 + (index - BOOT_SECTORS) * 256
        };
        self.data + start
    }

    pub fn read(&self, sector: u16) -> Option<Vec<u8>> {
        let len = self.sector_len(sector)?;
        let start = self.offset(sector);
        let stored = self.image.get(start..).unwrap_or(&[]);
        // The last sector of some files is cut off
        let mut data = stored[..len.min(stored.len())].to_vec();
        data.resize(len, 0);
        Some(data)
    }

    /// Write a sector; false if it cannot be written.
    pub fn write(&mut self, sector: u16, data: &[u8]) -> bool {
        let Some(len) = self.sector_len(sector) else {
            return false;
        };
        if self.write_protected || data.len() != len {
            return false;
        }
        let start = self.offset(sector);
        if self.image.len() < start + len {
            self.image.resize(start + len, 0);
        }
        self.image[start..start + len].copy_from_slice(data);
        self.modified = true;
        true
    }

    /// Format the disk; false if it is write protected.
    pub fn format(&mut self, geometry: Geometry) -> bool {
        if self.write_protected {
            return false;
        }
        let mut image = Self::blank(geometry);
        if self.data == 0 {
            image.drain(..HEADER);
        }
        *self = Self {
            image,
            data: self.data,
            geometry,
            padded_boot: false,
            write_protected: false,
            modified: true,
        };
        true
    }
}

/// Whether a file has the header of an `.atr` image
pub fn is_atr(image: &[u8]) -> bool {
    image.len() > HEADER && image[..2] == [0x96, 0x02]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_density_has_three_short_sectors() {
        let mut image = Disk::blank(Geometry::DOUBLE);
        assert_eq!(image.len(), 16 + 183_936);
        image[16 + 384] = 0x55;
        let disk = Disk::from_image(&image).unwrap();
        assert_eq!(disk.geometry(), Geometry::DOUBLE);
        assert_eq!(disk.sector_len(3), Some(128));
        assert_eq!(disk.sector_len(4), Some(256));
        assert_eq!(disk.read(4).unwrap()[0], 0x55);
        assert!(disk.read(0).is_none() && disk.read(721).is_none());
        // The same with 256 bytes for each sector
        let mut raw = vec![0; 184_320];
        raw[3 * 256] = 0x66;
        let disk = Disk::from_image(&raw).unwrap();
        assert_eq!(disk.geometry(), Geometry::DOUBLE);
        assert_eq!(disk.read(4).unwrap()[0], 0x66);
    }

    #[test]
    fn write_and_format() {
        let mut disk = Disk::from_image(&Disk::blank(Geometry::SINGLE)).unwrap();
        assert!(disk.write(720, &[1; 128]) && disk.is_modified());
        assert!(!disk.write(721, &[1; 128]) && !disk.write(1, &[1; 256]));
        assert_eq!(disk.read(720).unwrap(), [1; 128]);
        disk.mark_saved();
        assert!(disk.format(Geometry::MEDIUM));
        assert_eq!(disk.geometry().sectors, 1040);
        assert_eq!(disk.read(720).unwrap(), [0; 128]);
        let mut image = disk.image().to_vec();
        image[15] = 1;
        let mut disk = Disk::from_image(&image).unwrap();
        assert!(disk.is_write_protected() && !disk.write(1, &[0; 128]));
        assert!(!disk.format(Geometry::SINGLE));
    }

    #[test]
    fn other_files_are_refused() {
        assert!(Disk::from_image(&[]).is_none());
        assert!(Disk::from_image(&[0; 1000]).is_none());
        let mut image = vec![0; 200];
        image[..2].copy_from_slice(&[0x96, 0x02]);
        assert!(Disk::from_image(&image).is_none());
    }
}

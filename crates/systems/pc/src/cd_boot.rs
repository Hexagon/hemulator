//! Starting from a CD-ROM ("El Torito", version 1.0)

use emu_core::disk_storage::DiskStorage;
use emu_core::optical::Disc;

/// BIOS drive number of the CD-ROM drive
pub const CD_DRIVE: u8 = 0xE0;

const SECTOR: usize = 2048;
/// Media type of a disc with the image of a hard disk
const HARD_DISK: u8 = 4;
/// Sector of the boot record, which points at the boot catalog
const BOOT_RECORD: u32 = 17;

/// The default entry in the boot catalog of a CD
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CdBoot {
    /// 0: no emulation, 1 to 3: a floppy of 1.2, 1.44 or 2.88 MB,
    /// 4: a hard disk
    pub media: u8,
    /// Where the start program goes
    pub segment: u16,
    /// Sectors of 512 bytes to load
    pub sectors: u16,
    /// First CD sector of the start program or the disk image
    pub lba: u32,
    /// Sectors of 512 bytes on the hard disk
    #[serde(default)]
    pub disk_sectors: u32,
}

impl CdBoot {
    /// How the PC starts from this disc, if it can
    pub fn find(disc: &Disc) -> Option<Self> {
        let record = sector(disc, BOOT_RECORD)?;
        if record[..6] != *b"\0CD001" || record[7..30] != *b"EL TORITO SPECIFICATION" {
            return None;
        }
        let catalog = sector(
            disc,
            u32::from_le_bytes(record[0x47..0x4B].try_into().ok()?),
        )?;
        let (validation, entry) = catalog[..64].split_at(32);
        if validation[0] != 1 || validation[30..] != [0x55, 0xAA] || entry[0] != 0x88 {
            return None;
        }
        let word = |at| u16::from_le_bytes([entry[at], entry[at + 1]]);
        let mut boot = Self {
            media: entry[1] & 0x0F,
            segment: match word(2) {
                0 => 0x07C0,
                segment => segment,
            },
            sectors: word(6).max(1),
            lba: u32::from_le_bytes(entry[8..12].try_into().ok()?),
            disk_sectors: 0,
        };
        let first = sector(disc, boot.lba)?;
        let bootable = match boot.media {
            0 => true,
            1..=3 => crate::disk::is_bootable(0, &first[..512]),
            HARD_DISK => {
                boot.disk_sectors = hard_disk_sectors(&first[..512])?;
                // Whole cylinders, as the BIOS shows the disk
                let image = boot.hard_disk(disc)?;
                let (_, sectors, heads) = crate::disk::disk_geometry(0x80, &image);
                let cylinder = sectors as u32 * heads as u32;
                boot.disk_sectors = boot.disk_sectors.checked_next_multiple_of(cylinder)?;
                true
            }
            _ => false,
        };
        bootable.then_some(boot)
    }

    /// The floppy that the BIOS shows as drive A:
    pub fn floppy(&self, disc: &Disc) -> Option<Vec<u8>> {
        let kilobytes = match self.media {
            1 => 1200,
            2 => 1440,
            3 => 2880,
            _ => return None,
        };
        Some(self.read(disc, kilobytes * 1024))
    }

    /// The hard disk that the BIOS shows as the first one
    pub fn hard_disk<'a>(&self, disc: &'a Disc) -> Option<CdHardDisk<'a>> {
        (self.media == HARD_DISK).then_some(CdHardDisk {
            disc,
            lba: self.lba,
            sectors: self.disk_sectors,
        })
    }

    /// The program that the PC starts
    pub fn program(&self, disc: &Disc) -> Vec<u8> {
        const MEMORY_END: usize = 0x9_F000;
        let sectors = if self.media == 0 { self.sectors } else { 1 };
        let space = MEMORY_END.saturating_sub((self.segment as usize) << 4);
        self.read(disc, (sectors as usize * 512).min(space))
    }

    /// `length` bytes of the image. What is not on the disc is zero.
    fn read(&self, disc: &Disc, length: usize) -> Vec<u8> {
        let mut data = vec![0; length];
        for (lba, part) in (self.lba..).zip(data.chunks_mut(SECTOR)) {
            let Some(sector) = sector(disc, lba) else {
                break;
            };
            part.copy_from_slice(&sector[..part.len()]);
        }
        data
    }

    /// The answer of INT 13h, AH=4Bh. `drive` is the BIOS drive number that the
    /// image has now, and `disc` the one in the drive.
    pub fn specification(&self, drive: u8, disc: Option<&Disc>) -> [u8; 0x13] {
        let mut packet = [0; 0x13];
        packet[0] = 0x13;
        packet[1] = self.media;
        packet[2] = drive;
        packet[4..8].copy_from_slice(&self.lba.to_le_bytes());
        packet[0x0C..0x0E].copy_from_slice(&self.segment.to_le_bytes());
        packet[0x0E..0x10].copy_from_slice(&self.sectors.to_le_bytes());
        // Last cylinder, sectors and last head, as from AH=08h
        let hard_disk = || {
            let image = self.hard_disk(disc?)?;
            let (cylinders, sectors, heads) = crate::disk::disk_geometry(0x80, &image);
            let [low, high] = (cylinders - 1).to_le_bytes();
            Some([low, high << 6 | sectors, heads - 1])
        };
        let geometry = match self.media {
            1 => [79, 15, 1],
            2 => [79, 18, 1],
            3 => [79, 36, 1],
            _ => hard_disk().unwrap_or_default(),
        };
        packet[0x10..].copy_from_slice(&geometry);
        packet
    }
}

/// Size of a hard disk by its partition table. Nothing else on the disc tells it.
/// `None` if the disk has no partitions, or cannot start the PC.
fn hard_disk_sectors(mbr: &[u8]) -> Option<u32> {
    if !crate::disk::is_bootable(0x80, mbr) {
        return None;
    }
    let number = |entry: &[u8], at: usize| {
        u32::from_le_bytes([entry[at], entry[at + 1], entry[at + 2], entry[at + 3]])
    };
    let partitions = mbr[0x1BE..0x1FE].chunks(16).filter(|entry| entry[4] != 0);
    let ends = partitions.map(|entry| number(entry, 8).checked_add(number(entry, 12)));
    ends.max().flatten().filter(|&end| end > 0)
}

/// The image of a hard disk on a CD. It is read from the disc when the PC does,
/// since it can be as large as the disc.
pub struct CdHardDisk<'a> {
    disc: &'a Disc,
    lba: u32,
    /// Of 512 bytes
    sectors: u32,
}

impl DiskStorage for CdHardDisk<'_> {
    fn size(&self) -> u64 {
        self.sectors as u64 * 512
    }

    fn read_at(&self, offset: u64, data: &mut [u8]) -> bool {
        if offset + data.len() as u64 > self.size() {
            return false;
        }
        let first = self.lba as u64 + offset / SECTOR as u64;
        let mut skip = (offset % SECTOR as u64) as usize;
        let mut rest = data;
        for lba in first.. {
            if rest.is_empty() {
                break;
            }
            let Some(sector) = u32::try_from(lba)
                .ok()
                .and_then(|lba| sector(self.disc, lba))
            else {
                return false;
            };
            let length = rest.len().min(SECTOR - skip);
            let (part, next) = rest.split_at_mut(length);
            part.copy_from_slice(&sector[skip..skip + length]);
            (rest, skip) = (next, 0);
        }
        true
    }

    fn write_at(&mut self, _offset: u64, _data: &[u8]) -> bool {
        false
    }
}

fn sector(disc: &Disc, lba: u32) -> Option<Vec<u8>> {
    if lba >= disc.leadout() {
        return None;
    }
    disc.read_data(lba).ok().filter(|data| data.len() == SECTOR)
}

/// A CD image that starts `program` from sector 20
#[cfg(test)]
pub fn test_cd(media: u8, sectors: u16, program: &[u8]) -> Vec<u8> {
    let sectors_used = program.len().div_ceil(SECTOR).max(1440);
    let mut image = vec![0; (20 + sectors_used) * SECTOR];
    let record = BOOT_RECORD as usize * SECTOR;
    image[record..record + 6].copy_from_slice(b"\0CD001");
    image[record + 7..record + 30].copy_from_slice(b"EL TORITO SPECIFICATION");
    image[record + 0x47] = 19;
    let catalog = 19 * SECTOR;
    image[catalog] = 1;
    image[catalog + 30..catalog + 34].copy_from_slice(&[0x55, 0xAA, 0x88, media]);
    image[catalog + 38..catalog + 40].copy_from_slice(&sectors.to_le_bytes());
    image[catalog + 40] = 20;
    image[20 * SECTOR..][..program.len()].copy_from_slice(program);
    image
}

/// A hard disk of 10 cylinders with 4 heads and 17 sectors. The one partition,
/// of 10 sectors less, starts at the second track. Every sector after the first
/// begins with its number.
#[cfg(test)]
pub fn test_hard_disk(program: &[u8]) -> Vec<u8> {
    const SECTORS: usize = 10 * 4 * 17;
    let mut disk = vec![0; SECTORS * 512];
    for (number, sector) in disk.chunks_mut(512).enumerate().skip(1) {
        sector[..2].copy_from_slice(&(number as u16).to_le_bytes());
    }
    disk[..program.len()].copy_from_slice(program);
    let entry = &mut disk[0x1BE..0x1CE];
    entry[..8].copy_from_slice(&[0x80, 1, 1, 0, 0x01, 3, 17, 9]);
    entry[8..12].copy_from_slice(&17u32.to_le_bytes());
    entry[12..].copy_from_slice(&(SECTORS as u32 - 17 - 10).to_le_bytes());
    disk[510..512].copy_from_slice(&[0x55, 0xAA]);
    disk
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(image: Vec<u8>) -> Option<CdBoot> {
        CdBoot::find(&Disc::from_iso(Box::new(image)).unwrap())
    }

    #[test]
    fn finds_the_start_program() {
        let boot = find(test_cd(0, 4, &[0xF4])).unwrap();
        assert_eq!((boot.segment, boot.sectors, boot.lba), (0x07C0, 4, 20));
        assert!(find(test_cd(2, 1, &[0xFA, 0xF4, 1, 2])).is_some());
        // An empty floppy, a hard disk without partitions and a disc without a boot record
        assert_eq!(find(test_cd(2, 1, &[])), None);
        assert_eq!(find(test_cd(4, 1, &[0xFA, 0xF4])), None);
        assert_eq!(find(vec![0; 64 * 1024]), None);
        // A catalog outside the disc
        let mut image = test_cd(0, 4, &[0xF4]);
        image[17 * SECTOR + 0x4A] = 0xFF;
        assert_eq!(find(image), None);
    }

    #[test]
    fn finds_a_hard_disk() {
        let mut disk = test_hard_disk(&[0xFA, 0xF4]);
        let disc = |disk: &[u8]| Disc::from_iso(Box::new(test_cd(4, 1, disk))).unwrap();
        let cd = disc(&disk);
        let boot = CdBoot::find(&cd).unwrap();
        assert_eq!(boot.disk_sectors, 680, "whole cylinders");
        assert_eq!(boot.program(&cd), disk[..512]);
        let packet = boot.specification(0x80, Some(&cd));
        assert_eq!((packet[1], packet[2]), (4, 0x80));
        assert_eq!(packet[0x10..], [9, 17, 3]);

        // Reads need not fit the sectors of the CD
        let mut image = boot.hard_disk(&cd).unwrap();
        let mut data = vec![0; 9 * 512];
        assert!(image.read_at(3 * 512, &mut data));
        assert!(data == disk[3 * 512..12 * 512]);
        assert!(!image.read_at(672 * 512, &mut data), "after the end");
        assert!(!image.write_at(0, &data));

        // Partitions that no disc can have, and no signature
        disk[0x1BE + 12..0x1BE + 16].fill(0xFF);
        assert_eq!(CdBoot::find(&disc(&disk)), None);
        let mut disk = test_hard_disk(&[0xFA, 0xF4]);
        disk[511] = 0;
        assert_eq!(CdBoot::find(&disc(&disk)), None);
    }
}

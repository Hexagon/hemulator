//! Starting from a CD-ROM ("El Torito", version 1.0)

use emu_core::optical::Disc;

/// BIOS drive number of the CD-ROM drive
pub const CD_DRIVE: u8 = 0xE0;

const SECTOR: usize = 2048;
/// Sector of the boot record, which points at the boot catalog
const BOOT_RECORD: u32 = 17;

/// The default entry in the boot catalog of a CD
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CdBoot {
    /// 0: no emulation, 1 to 3: a floppy of 1.2, 1.44 or 2.88 MB, 4: a hard disk
    pub media: u8,
    /// Where the start program goes
    pub segment: u16,
    /// Sectors of 512 bytes to load
    pub sectors: u16,
    /// First CD sector of the start program or the disk image
    pub lba: u32,
    /// Of the image: the last cylinder, the sectors (with the upper bits of the
    /// cylinder) and the last head
    geometry: [u8; 3],
    /// Bytes of the image
    length: usize,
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
        let media = entry[1] & 0x0F;
        let lba = u32::from_le_bytes(entry[8..12].try_into().ok()?);
        let first = sector(disc, lba)?;
        let (geometry, kilobytes) = match media {
            0 => ([0; 3], 0),
            1 => ([79, 15, 1], 1200),
            2 => ([79, 18, 1], 1440),
            3 => ([79, 36, 1], 2880),
            // The disk ends with its only partition
            4 => {
                let partition = &first[0x1BE..0x1CE];
                let word = |at| u32::from_le_bytes([0usize, 1, 2, 3].map(|i| partition[at + i]));
                let sectors = u64::from(word(8)) + u64::from(word(12));
                let on_disc = u64::from(disc.leadout().saturating_sub(lba)) * 4;
                let kilobytes = sectors.min(on_disc).div_ceil(2) as usize;
                ([partition[7], partition[6], partition[5]], kilobytes)
            }
            _ => return None,
        };
        let boot = Self {
            media,
            segment: match word(2) {
                0 => 0x07C0,
                segment => segment,
            },
            sectors: word(6).max(1),
            lba,
            geometry,
            length: kilobytes * 1024,
        };
        let bootable = match boot.drive() {
            CD_DRIVE => true,
            drive => boot.length > 0 && crate::disk::is_bootable(drive, &first[..512]),
        };
        bootable.then_some(boot)
    }

    /// BIOS drive that the PC starts from
    pub fn drive(&self) -> u8 {
        match self.media {
            0 => CD_DRIVE,
            4 => 0x80,
            _ => 0,
        }
    }

    /// The floppy or hard disk that the BIOS shows as its first one
    pub fn disk(&self, disc: &Disc) -> Option<Vec<u8>> {
        (self.media != 0).then(|| self.read(disc, self.length))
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

    /// The answer of INT 13h, AH=4Bh
    pub fn specification(&self, active: bool) -> [u8; 0x13] {
        let mut packet = [0; 0x13];
        packet[0] = 0x13;
        packet[1] = self.media;
        packet[2] = if active { self.drive() } else { CD_DRIVE };
        packet[4..8].copy_from_slice(&self.lba.to_le_bytes());
        packet[0x0C..0x0E].copy_from_slice(&self.segment.to_le_bytes());
        packet[0x0E..0x10].copy_from_slice(&self.sectors.to_le_bytes());
        packet[0x10..].copy_from_slice(&self.geometry);
        packet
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
    let mut image = vec![0; (20 + 1440) * SECTOR];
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
        // An empty floppy, a hard disk without partitions, an unknown kind and a
        // disc without a boot record
        assert_eq!(find(test_cd(2, 1, &[])), None);
        let mut empty_disk = [0; 512];
        empty_disk[510..].copy_from_slice(&[0x55, 0xAA]);
        assert_eq!(find(test_cd(4, 1, &empty_disk)), None);
        assert_eq!(find(test_cd(5, 1, &[0xFA, 0xF4])), None);
        assert_eq!(find(vec![0; 64 * 1024]), None);
        // A catalog outside the disc
        let mut image = test_cd(0, 4, &[0xF4]);
        image[17 * SECTOR + 0x4A] = 0xFF;
        assert_eq!(find(image), None);
    }
}

//! Floppy drive for disks with double density
//!
//! The drive has a head for each side, but does not know which one is used: the
//! controller passes the side with each access. The position of the disk is the
//! number of the byte under the head, see [`track::LENGTH`].

use super::track::{self, Cell, Track};
use super::{FloppyGeometry, SECTOR};
use serde::{Deserialize, Serialize};

/// Innermost cylinder that the head reaches
const LAST_CYLINDER: u8 = 82;
/// Most sectors on a track
const MAX_SECTORS: u8 = 10;

/// Image that is not one of a disk for this drive
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsupportedDisk;

impl std::fmt::Display for UnsupportedDisk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not an image of a disk with double density")
    }
}

impl std::error::Error for UnsupportedDisk {}

#[derive(Debug, Clone)]
struct Disk {
    image: Vec<u8>,
    geometry: FloppyGeometry,
    is_protected: bool,
    is_modified: bool,
}

impl Disk {
    /// Place in the image. The numbers of cylinder and side start with 0, that of the
    /// sector with 1.
    fn offset(&self, cylinder: u8, side: u8, sector: u8) -> Option<usize> {
        let FloppyGeometry {
            cylinders,
            heads,
            sectors,
        } = self.geometry;
        let exists = cylinder < cylinders && side < heads && (1..=sectors).contains(&sector);
        let track = cylinder as usize * heads as usize + side as usize;
        exists.then(|| (track * sectors as usize + sector as usize - 1) * SECTOR)
    }

    fn read_track(&self, cylinder: u8, side: u8) -> Track {
        let Some(start) = self.offset(cylinder, side, 1) else {
            return Track::unformatted();
        };
        let end = start + self.geometry.sectors as usize * SECTOR;
        let (sectors, _) = self.image[start..end].as_chunks::<SECTOR>();
        Track::formatted(cylinder, side, sectors.iter().map(|s| s.as_slice()))
    }

    /// Keep the sectors that have a place in the image. A disk in another format
    /// cannot be stored.
    fn write_track(&mut self, cylinder: u8, side: u8, track: &Track) {
        for sector in track.sectors() {
            let [id_cylinder, _, number, _] = sector.id;
            let place = self.offset(cylinder, side, number);
            let Some(place) = place.filter(|_| id_cylinder == cylinder) else {
                continue;
            };
            if sector.data.len() == SECTOR && self.image[place..][..SECTOR] != sector.data {
                self.image[place..][..SECTOR].copy_from_slice(&sector.data);
                self.is_modified = true;
            }
        }
    }
}

/// The track under one of the heads
#[derive(Debug, Clone)]
struct CurrentTrack {
    cylinder: u8,
    side: u8,
    track: Track,
    is_written: bool,
}

/// A drive. Save states have its mechanics but not the disk, which stays in the drive
/// like other media.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FloppyDrive {
    #[serde(skip)]
    disk: Option<Disk>,
    #[serde(skip)]
    current: Option<CurrentTrack>,
    cylinder: u8,
    is_motor_on: bool,
    /// The disk has been changed since the controller looked
    is_changed: bool,
}

impl FloppyDrive {
    /// Insert a disk with sectors of 512 bytes
    pub fn insert(
        &mut self,
        image: Vec<u8>,
        geometry: FloppyGeometry,
    ) -> Result<(), UnsupportedDisk> {
        let FloppyGeometry {
            cylinders,
            heads,
            sectors,
        } = geometry;
        let size = cylinders as usize * heads as usize * sectors as usize * SECTOR;
        if size == 0 || image.len() < size || heads > 2 || sectors > MAX_SECTORS {
            return Err(UnsupportedDisk);
        }
        self.eject();
        self.disk = Some(Disk {
            image,
            geometry,
            is_protected: false,
            is_modified: false,
        });
        Ok(())
    }

    /// Switch the power off and on. The disk stays in the drive.
    pub fn reset(&mut self) {
        self.flush();
        self.current = None;
        self.cylinder = 0;
        self.is_motor_on = false;
        self.is_changed = false;
    }

    pub fn eject(&mut self) {
        self.current = None;
        self.disk = None;
        self.is_changed = true;
    }

    /// Put the disk of another drive into this one
    pub fn take_disk(&mut self, old: &mut Self) {
        old.flush();
        self.disk = old.disk.take();
        self.current = None;
    }

    pub fn has_disk(&self) -> bool {
        self.disk.is_some()
    }

    /// Contents of the disk
    pub fn image(&self) -> Option<&[u8]> {
        self.disk.as_ref().map(|disk| disk.image.as_slice())
    }

    /// The disk was written to since it was last saved
    pub fn is_modified(&self) -> bool {
        self.disk.as_ref().is_some_and(|disk| disk.is_modified)
    }

    pub fn mark_saved(&mut self) {
        if let Some(disk) = &mut self.disk {
            disk.is_modified = false;
        }
    }

    /// Whether the disk was changed since the last call
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.is_changed)
    }

    pub fn set_motor(&mut self, on: bool) {
        self.is_motor_on = on;
    }

    pub fn is_turning(&self) -> bool {
        self.is_motor_on && self.disk.is_some()
    }

    /// The hole of the disk is open. Without a disk the drive reports the same.
    pub fn is_write_protected(&self) -> bool {
        self.disk.as_ref().is_none_or(|disk| disk.is_protected)
    }

    pub fn set_write_protected(&mut self, is_protected: bool) {
        if let Some(disk) = &mut self.disk {
            disk.is_protected = is_protected;
        }
    }

    /// Move the heads by a cylinder
    pub fn step(&mut self, inwards: bool) {
        self.cylinder = if inwards {
            (self.cylinder + 1).min(LAST_CYLINDER)
        } else {
            self.cylinder.saturating_sub(1)
        };
    }

    pub fn cylinder(&self) -> u8 {
        self.cylinder
    }

    fn track(&mut self, side: u8) -> Option<&mut CurrentTrack> {
        if !self.is_turning() {
            return None;
        }
        let place = (self.cylinder, side);
        let is_current = |t: &CurrentTrack| (t.cylinder, t.side) == place;
        if !self.current.as_ref().is_some_and(is_current) {
            self.flush();
            let track = self.disk.as_ref()?.read_track(self.cylinder, side);
            self.current = Some(CurrentTrack {
                cylinder: self.cylinder,
                side,
                track,
                is_written: false,
            });
        }
        self.current.as_mut()
    }

    /// The byte under the head of a side, while the disk turns
    pub fn read(&mut self, side: u8, position: usize) -> Option<Cell> {
        self.track(side).map(|t| t.track.cell(position))
    }

    pub fn write(&mut self, side: u8, position: usize, cell: Cell) {
        if let Some(current) = self.track(side) {
            current.track.set_cell(position, cell);
            current.is_written = true;
        }
    }

    /// Store what was written in the image. Call this at the end of a command.
    pub fn flush(&mut self) {
        let (Some(disk), Some(current)) = (&mut self.disk, &mut self.current) else {
            return;
        };
        if std::mem::take(&mut current.is_written) {
            disk.write_track(current.cylinder, current.side, &current.track);
        }
    }
}

const _: () = assert!(track::LENGTH > 146 + 574 * MAX_SECTORS as usize);

#[cfg(test)]
mod tests {
    use super::*;

    const GEOMETRY: FloppyGeometry = FloppyGeometry {
        cylinders: 80,
        heads: 1,
        sectors: 9,
    };

    #[test]
    fn written_sectors_reach_the_image() {
        let mut drive = FloppyDrive::default();
        drive.insert(vec![0; 368_640], GEOMETRY).unwrap();
        assert_eq!(drive.read(0, 0), None, "the motor is off");
        drive.set_motor(true);
        drive.step(true);
        let sectors: Vec<Vec<u8>> = (1..=9).map(|n| vec![n; 512]).collect();
        let track = Track::formatted(1, 0, sectors.iter().map(Vec::as_slice));
        for at in 0..track::LENGTH {
            drive.write(0, at, track.cell(at));
        }
        assert!(!drive.is_modified());
        drive.flush();
        assert!(drive.is_modified());
        let image = drive.image().unwrap();
        assert_eq!(image[9 * 512 - 1..=9 * 512], [0, 1]);
        assert_eq!(image[18 * 512 - 1..=18 * 512], [9, 0]);
        drive.mark_saved();
        drive.write(1, 0, Cell::Data(0));
        drive.flush();
        assert!(!drive.is_modified(), "the disk has one side");
    }

    #[test]
    fn heads_and_disk_changes() {
        let mut drive = FloppyDrive::default();
        assert!(!drive.take_changed());
        for _ in 0..200 {
            drive.step(true);
        }
        assert_eq!(drive.cylinder(), LAST_CYLINDER);
        drive.step(false);
        assert_eq!(drive.cylinder(), LAST_CYLINDER - 1);
        assert!(drive.insert(vec![0; 100], GEOMETRY).is_err());
        drive.insert(vec![0; 368_640], GEOMETRY).unwrap();
        assert!(drive.take_changed() && !drive.take_changed());
        drive.set_motor(true);
        // Beyond the last track
        assert_eq!(drive.read(0, 200), Some(Cell::Data(0x4E)));
        drive.eject();
        assert!(!drive.has_disk() && !drive.is_turning());
    }
}

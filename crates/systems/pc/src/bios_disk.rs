//! INT 13h functions that work on whole tracks or only on the drive: verify
//! (AH=04h), format (05h), and the commands for hard disks without data (09h,
//! 0Ch, 0Dh, 10h, 11h and 14h)
//!
//! References: IBM PC AT Technical Reference (diskette and fixed disk BIOS);
//! Ralf Brown's Interrupt List, INT 13h.

use crate::cpu::PcCpu;
use crate::disk::{disk_geometry, DiskRequest};

/// Status bytes that INT 13h returns in AH
const DONE: u8 = 0x00;
const BAD_COMMAND: u8 = 0x01;
const SECTOR_NOT_FOUND: u8 = 0x04;
const CONTROLLER_FAILED: u8 = 0x20;
const SEEK_FAILED: u8 = 0x40;
const NOT_READY: u8 = 0x80;

/// BIOS data area: the status of the last operation on a floppy and a hard disk
const FLOPPY_STATUS: u32 = 0x441;
const HARD_DISK_STATUS: u32 = 0x474;

const SECTOR_SIZE: usize = 512;
/// Offset of the byte that fills a new sector in the parameter table (INT 1Eh)
const FILL_BYTE: u16 = 8;

impl PcCpu {
    /// AH and the carry flag
    fn set_disk_result(&mut self, status: u8) {
        self.cpu.ax = self.cpu.ax & 0xFFFF_00FF | (status as u32) << 8;
        self.set_carry_flag(status != DONE);
    }

    fn disk_status_address(&self) -> u32 {
        if self.cpu.dx & 0x80 == 0 {
            FLOPPY_STATUS
        } else {
            HARD_DISK_STATUS
        }
    }

    /// Keep the result of a function for AH=01h
    pub(crate) fn note_disk_status(&mut self, drive: u8) {
        let at = if drive < 0x80 {
            FLOPPY_STATUS
        } else {
            HARD_DISK_STATUS
        };
        self.mem_write(at, (self.cpu.ax >> 8) as u8);
    }

    /// INT 13h, AH=01h: the status of the last operation
    pub(crate) fn int13h_get_status(&mut self) -> u32 {
        let status = self.mem_read(self.disk_status_address());
        self.set_disk_result(status);
        51
    }

    /// Drive, cylinder, head and sector from the registers
    fn disk_request(&self) -> DiskRequest {
        let [drive, head, ..] = self.cpu.dx.to_le_bytes();
        let [sector, cylinder, ..] = self.cpu.cx.to_le_bytes();
        DiskRequest {
            drive,
            cylinder: (sector as u16 & 0xC0) << 2 | cylinder as u16,
            head,
            sector: sector & 0x3F,
            count: self.cpu.ax as u8,
        }
    }

    /// Cylinders and sectors of a track, if there is a disk
    fn disk_shape(&self, drive: u8) -> Option<(u16, u8)> {
        let image = self.cpu.memory.disk_image(drive)?;
        let (cylinders, sectors, _) = disk_geometry(drive, &*image);
        Some((cylinders, sectors))
    }

    /// INT 13h, AH=04h: verify AL sectors. Programs find out with it whether there
    /// is a disk, and how many sectors a track has.
    pub(crate) fn int13h_verify_sectors(&mut self) -> u32 {
        let request = self.disk_request();
        let status = match self.disk_shape(request.drive) {
            None => NOT_READY,
            Some((_, sectors)) if request.sector > sectors => SECTOR_NOT_FOUND,
            Some(_) if request.count == 0 => DONE,
            Some(_) => {
                let mut data = vec![0; request.count as usize * SECTOR_SIZE];
                self.cpu.memory.disk_read(&request, &mut data)
            }
        };
        self.set_disk_result(status);
        51
    }

    /// INT 13h, AH=05h: format a track of a floppy disk. ES:BX has cylinder, head,
    /// sector and size (2 = 512 bytes) of its AL sectors.
    ///
    /// Only the sectors that the disk image has room for can be formatted. The
    /// hard disk of an AT takes this command too, but IDE drives do not.
    pub(crate) fn int13h_format_track(&mut self) -> u32 {
        let track = self.disk_request();
        let status = if self.cpu.memory.is_on_cd(track.drive) {
            0x03 // Write protected
        } else if track.drive >= 0x80 || track.count == 0 {
            BAD_COMMAND
        } else {
            self.format_track(&track)
        };
        self.set_disk_result(status);
        51
    }

    fn format_track(&mut self, track: &DiskRequest) -> u8 {
        const TABLE_VECTOR: u32 = 0x1E * 4;
        let Some((_, sectors)) = self.disk_shape(track.drive) else {
            return NOT_READY;
        };
        let (es, bx) = (self.cpu.es, self.cpu.bx as u16);
        let fields: Vec<[u8; 4]> = (0..track.count as u16)
            .map(|n| {
                let at = bx.wrapping_add(4 * n);
                [0, 1, 2, 3].map(|i| self.read_far_byte(es, at.wrapping_add(i)))
            })
            .collect();
        let is_possible = |&[cylinder, head, sector, size]: &[u8; 4]| {
            cylinder == track.cylinder as u8
                && head == track.head
                && (1..=sectors).contains(&sector)
                && size == 2
        };
        if !fields.iter().all(is_possible) {
            return CONTROLLER_FAILED;
        }
        let table = self.read_word_linear(TABLE_VECTOR);
        let segment = self.read_word_linear(TABLE_VECTOR + 2);
        let fill = self.read_far_byte(segment, table.wrapping_add(FILL_BYTE));
        for [_, _, sector, _] in fields {
            let request = DiskRequest {
                sector,
                count: 1,
                ..*track
            };
            let status = self.cpu.memory.disk_write(&request, &[fill; SECTOR_SIZE]);
            if status != DONE {
                return status;
            }
        }
        DONE
    }

    /// INT 13h, AH=09h, 0Ch, 0Dh, 10h, 11h and 14h: set up the controller, seek,
    /// reset, drive ready, recalibrate and diagnostics. A hard disk that is there
    /// can always do them; floppy drives do not have them.
    pub(crate) fn int13h_hard_disk_command(&mut self, function: u8) -> u32 {
        let request = self.disk_request();
        let status = match self.disk_shape(request.drive) {
            Some((cylinders, _)) if request.drive >= 0x80 => {
                if function == 0x0C && request.cylinder >= cylinders {
                    SEEK_FAILED
                } else {
                    DONE
                }
            }
            _ => BAD_COMMAND,
        };
        self.set_disk_result(status);
        51
    }
}

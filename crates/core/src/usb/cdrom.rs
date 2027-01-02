//! A CD-ROM or DVD-ROM drive on USB, as a device for mass storage
//!
//! The host sends a command in a wrapper to endpoint 2, the data goes one way or the
//! other, and then the drive sends a status at endpoint 1. The commands are those of the
//! drive for IDE ([`Cdrom`]). If there is less data than the host asked for, a short packet
//! ends it, so the endpoints never have to stop.
//!
//! References: Universal Serial Bus Mass Storage Class, Bulk-Only Transport, revision 1.0;
//! Mass Storage Class Specification Overview, revision 1.4.

use super::{Class, Peripheral, Request};
use crate::ata::atapi::{Cdrom, Execution, PACKET_SIZE};

pub type UsbCdrom = Peripheral<UsbDrive>;

/// Full speed: the largest packet for bulk data
const PACKET: u8 = 64;
const COMMAND_SIZE: usize = 31;
/// No command takes more than this. What a host sends after it is thrown away.
const MOST_RECEIVED: usize = 0x1_0000;

const GET_MAX_UNIT: u8 = 0xFE;
const RESET: u8 = 0xFF;

/// What comes next
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Command,
    /// The drive sends up to so many bytes.
    Input(usize),
    /// The host sends so many bytes.
    Output(usize),
    Status,
}

#[derive(Debug, Default)]
pub struct UsbDrive {
    drive: Cdrom,
    phase: Phase,
    /// The number that the host gave the command
    tag: [u8; 4],
    /// Bytes that the host expected and that were not there
    residue: u32,
    has_failed: bool,
    received: Vec<u8>,
}

impl UsbDrive {
    /// The drive itself, for changing the disc
    pub fn drive(&mut self) -> &mut Cdrom {
        &mut self.drive
    }

    /// Time passes: the tray closes.
    pub fn advance(&mut self, ns: u64) {
        self.drive.advance(ns);
    }

    fn command(&mut self, wrapper: &[u8]) {
        let is_valid = wrapper.len() == COMMAND_SIZE && wrapper.starts_with(b"USBC");
        if !is_valid {
            return;
        }
        self.tag.copy_from_slice(&wrapper[4..8]);
        let word: [u8; 4] = std::array::from_fn(|i| wrapper[8 + i]);
        let length = u32::from_le_bytes(word);
        let to_host = wrapper[12] & 0x80 != 0;
        self.residue = length;
        self.received.clear();
        // There is one unit only.
        let result = match wrapper[13] & 15 {
            0 => self.drive.execute(&wrapper[15..15 + PACKET_SIZE]),
            _ => Execution::Failed(0),
        };
        self.has_failed = matches!(result, Execution::Failed(_));
        let has_data = matches!(result, Execution::Data | Execution::Wait(_));
        self.phase = match (length as usize, to_host) {
            (0, _) => Phase::Status,
            (length, true) if has_data => Phase::Input(length),
            // Nothing comes, which an empty packet says.
            (_, true) => Phase::Input(0),
            (length, false) => Phase::Output(length),
        };
    }
}

impl Class for UsbDrive {
    const LOW_SPEED: bool = false;
    const HAS_OUTPUT: bool = true;

    fn device(&self) -> [u8; 18] {
        // The vendor is one that the USB-IF has set aside for prototypes.
        [
            18, 1, 0x10, 0x01, 0, 0, 0, PACKET, 0xFF, 0xFF, 4, 0, 0, 1, 1, 2, 3, 1,
        ]
    }

    fn configuration(&self) -> Vec<u8> {
        vec![
            // One interface, with its own power
            9, 2, 32, 0, 1, 1, 0, 0xC0, 0, //
            // Two endpoints, mass storage with SCSI commands, bulk only
            9, 4, 0, 0, 2, 8, 6, 0x50, 0, //
            // Endpoint 1 to the host and 2 from it, bulk
            7, 5, 0x81, 2, PACKET, 0, 0, //
            7, 5, 0x02, 2, PACKET, 0, 0,
        ]
    }

    fn texts(&self) -> &[&str] {
        // The serial number has to have at least 12 digits.
        &["Hemulator", "USB DVD-ROM", "000000000001"]
    }

    fn reset(&mut self) {
        // The disc and the state of the drive stay.
        let drive = std::mem::take(&mut self.drive);
        *self = Self {
            drive,
            ..Self::default()
        };
    }

    fn request(&mut self, request: Request) -> Option<Vec<u8>> {
        match (request.kind, request.request, request.index) {
            (0xA1, GET_MAX_UNIT, 0) => Some(vec![0]),
            (0x21, RESET, 0) => {
                self.phase = Phase::Command;
                Some(vec![])
            }
            _ => None,
        }
    }

    fn interrupt(&mut self) -> Option<Vec<u8>> {
        match self.phase {
            Phase::Input(left) => {
                let limit = left.min(PACKET.into());
                let data = self.drive.take_data(limit).unwrap_or_else(|_| {
                    self.has_failed = true;
                    Vec::new()
                });
                self.residue -= data.len() as u32;
                self.phase = match left - data.len() {
                    0 => Phase::Status,
                    _ if data.len() < PACKET.into() => Phase::Status,
                    left => Phase::Input(left),
                };
                Some(data)
            }
            Phase::Status => {
                self.phase = Phase::Command;
                let mut status = b"USBS".to_vec();
                status.extend(self.tag);
                status.extend(self.residue.to_le_bytes());
                status.push(self.has_failed as u8);
                Some(status)
            }
            Phase::Command | Phase::Output(_) => None,
        }
    }

    fn output(&mut self, data: &[u8]) {
        match self.phase {
            Phase::Output(left) => {
                let size = data.len().min(left);
                if self.received.len() < MOST_RECEIVED {
                    self.received.extend(&data[..size]);
                }
                self.residue -= size as u32;
                self.phase = Phase::Output(left - size);
                if left == size || data.len() < PACKET.into() {
                    if !self.has_failed {
                        let result = self.drive.receive(&self.received);
                        self.has_failed = matches!(result, Execution::Failed(_));
                    }
                    self.phase = Phase::Status;
                }
            }
            // Also where a status was not fetched: a new command ends the one before.
            _ => self.command(data),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{control, next};
    use super::super::{Answer, UsbDevice};
    use super::*;
    use crate::optical::Disc;

    struct Host {
        drive: UsbCdrom,
        data1: bool,
    }

    impl Host {
        /// The data and the status: the residue, and whether it failed
        fn command(&mut self, packet: &[u8], length: u32, to_host: bool) -> (Vec<u8>, u32, bool) {
            let mut wrapper = b"USBC\x01\x02\x03\x04".to_vec();
            wrapper.extend(length.to_le_bytes());
            wrapper.extend([(to_host as u8) << 7, 0, packet.len() as u8]);
            wrapper.extend(packet);
            wrapper.resize(COMMAND_SIZE, 0);
            self.send(&wrapper);
            let mut data = Vec::new();
            while to_host && data.len() < length as usize {
                let part = self.next();
                data.extend(&part);
                if part.len() < 64 {
                    break;
                }
            }
            if !to_host && length > 0 {
                self.send(&vec![0; length as usize]);
            }
            let status = self.next();
            assert_eq!(status[..8], *b"USBS\x01\x02\x03\x04");
            assert_eq!(status.len(), 13);
            let residue = u32::from_le_bytes(std::array::from_fn(|i| status[8 + i]));
            (data, residue, status[12] != 0)
        }

        fn next(&mut self) -> Vec<u8> {
            next(&mut self.drive).unwrap()
        }

        fn send(&mut self, data: &[u8]) {
            for _ in 0..2 {
                // A packet that comes twice counts once.
                let answer = self.drive.output(2, data, self.data1);
                assert_eq!(answer, Answer::Data(vec![]));
            }
            self.data1 = !self.data1;
        }
    }

    #[test]
    fn the_host_reads_a_disc() {
        let image: Vec<u8> = (0..20 * 2048u32)
            .map(|i| (i / 2048 + i % 251) as u8)
            .collect();
        let mut host = Host {
            drive: UsbCdrom::new(UsbDrive::default()),
            data1: false,
        };
        host.drive.reset();
        control(&mut host.drive, [0, 9, 1, 0, 0, 0, 0, 0]).unwrap();
        let units = control(&mut host.drive, [0xA1, 0xFE, 0, 0, 0, 0, 1, 0]);
        assert_eq!(units, Some(vec![0]));
        let disc = Disc::from_iso(Box::new(image.clone())).unwrap();
        host.drive.class.drive().set_disc(Some(disc));

        // INQUIRY works always, and has less than the host asks for.
        let (data, residue, failed) = host.command(&[0x12, 0, 0, 0, 96], 96, true);
        assert_eq!((data[0], data.len(), residue, failed), (5, 36, 60, false));
        // TEST UNIT READY: there is a new disc, and then all is well.
        assert_eq!(host.command(&[0], 0, false), (vec![], 0, true));
        assert_eq!(host.command(&[0], 0, false), (vec![], 0, false));
        // READ CAPACITY, and READ (10) of two sectors from 3
        let (data, ..) = host.command(&[0x25], 8, true);
        assert_eq!(data, [0, 0, 0, 19, 0, 0, 8, 0]);
        let read = [0x28, 0, 0, 0, 0, 3, 0, 0, 2];
        let (data, residue, failed) = host.command(&read, 4096, true);
        assert!(data == image[3 * 2048..5 * 2048]);
        assert_eq!((residue, failed), (0, false));
        // After the end: no data, and an error
        let read = [0x28, 0, 0, 0, 0, 20, 0, 0, 1];
        assert_eq!(host.command(&read, 2048, true), (vec![], 2048, true));
        // MODE SELECT
        let select = [0x55, 0x10, 0, 0, 0, 0, 0, 0, 24];
        assert_eq!(host.command(&select, 24, false), (vec![], 0, false));

        // The host gives up, and starts again.
        let mut wrapper = b"USBC\0\0\0\0\x08\0\0\0\x80\0\x0A\x25".to_vec();
        wrapper.resize(COMMAND_SIZE, 0);
        host.send(&wrapper);
        for request in [
            [0x21, 0xFF, 0, 0, 0, 0, 0, 0],
            [2, 1, 0, 0, 0x81, 0, 0, 0],
            [2, 1, 0, 0, 2, 0, 0, 0],
        ] {
            assert!(control(&mut host.drive, request).is_some());
        }
        host.data1 = false;
        assert_eq!(next(&mut host.drive), None);
        assert!(!host.command(&[0], 0, false).2);
    }
}

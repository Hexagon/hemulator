//! Flash memory with the command set of Intel's 28F chips, which keeps the settings of a
//! computer's firmware
//!
//! Software reads it like other memory. To change it, it writes commands to addresses in it:
//!
//! | command | |
//! |---------|---|
//! | FFh | read the contents |
//! | 70h | read the status: bit 7 = ready |
//! | 50h | clear the status |
//! | 10h or 40h, then a byte | program the byte: bits can only go from 1 to 0 |
//! | 20h, then D0h | erase a block: all its bits are 1 |
//!
//! Changes are done at once. As with the flash of virtual machines, which OVMF recognises by
//! that, the status is 0 from a clear until the next change.
//!
//! References: Intel, 28F128J3A/28F640J3A/28F320J3A data sheet (290667), section 4; EDK2
//! (BSD-2-Clause-Patent), OvmfPkg/QemuFlashFvbServicesRuntimeDxe/QemuFlash.c, for what it
//! expects of the status

const READY: u8 = 0x80;
/// A command was not followed by what it needs.
const WRONG_ORDER: u8 = 0x30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Contents,
    Status,
    /// The next byte is programmed.
    Program,
    /// The next one confirms.
    Erase,
}

#[derive(Debug, Clone)]
pub struct Flash28f {
    contents: Vec<u8>,
    block: usize,
    mode: Mode,
    status: u8,
    is_changed: bool,
}

impl Flash28f {
    /// A chip with these contents, in whole blocks of `block` bytes
    pub fn new(contents: Vec<u8>, block: usize) -> Self {
        assert!(block > 0 && contents.len().is_multiple_of(block));
        Self {
            contents,
            block,
            mode: Mode::Contents,
            status: 0,
            is_changed: false,
        }
    }

    /// The machine starts over. The contents stay.
    pub fn reset(&mut self) {
        (self.mode, self.status) = (Mode::Contents, 0);
    }

    pub fn contents(&self) -> &[u8] {
        &self.contents
    }

    /// Whether the contents have changed since the last call
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.is_changed)
    }

    pub fn read(&self, offset: usize, data: &mut [u8]) {
        match self.mode {
            Mode::Contents => {
                for (at, byte) in (offset..).zip(data) {
                    *byte = self.contents.get(at).copied().unwrap_or(0xFF);
                }
            }
            _ => data.fill(self.status),
        }
    }

    pub fn write(&mut self, offset: usize, v: u8) {
        self.mode = match (self.mode, v) {
            (Mode::Program, _) => {
                if let Some(byte) = self.contents.get_mut(offset) {
                    self.is_changed |= *byte & v != *byte;
                    *byte &= v;
                }
                self.status |= READY;
                Mode::Status
            }
            (Mode::Erase, 0xD0) => {
                let start = offset - offset % self.block;
                if let Some(block) = self.contents.get_mut(start..start + self.block) {
                    self.is_changed |= block.iter().any(|byte| *byte != 0xFF);
                    block.fill(0xFF);
                }
                self.status |= READY;
                Mode::Status
            }
            (Mode::Erase, _) => {
                self.status |= READY | WRONG_ORDER;
                Mode::Status
            }
            (_, 0x10 | 0x40) => Mode::Program,
            (_, 0x20) => Mode::Erase,
            (_, 0x70) => Mode::Status,
            (mode, 0x50) => {
                self.status = 0;
                mode
            }
            _ => Mode::Contents,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_programmed_and_erased() {
        let mut flash = Flash28f::new(vec![0xFF; 256], 128);
        let read = |flash: &Flash28f, at| {
            let mut byte = [0];
            flash.read(at, &mut byte);
            byte[0]
        };
        // How OVMF finds out that it is flash
        flash.write(0, 0x50);
        assert_eq!(read(&flash, 0), 0xFF);
        flash.write(0, 0x70);
        assert_eq!(read(&flash, 0), 0);
        for v in [0x10, 0xFF, 0x70] {
            flash.write(0, v);
        }
        assert_eq!(read(&flash, 0), 0x80);
        flash.write(0, 0xFF);
        assert!(!flash.take_changed());

        for (at, v) in [(5, 0x0F), (5, 0xF1), (200, 0)] {
            flash.write(at, 0x40);
            flash.write(at, v);
        }
        flash.write(0, 0xFF);
        assert_eq!((read(&flash, 5), read(&flash, 200)), (0x01, 0));
        assert!(flash.take_changed() && !flash.take_changed());

        // Not confirmed, then confirmed
        flash.write(5, 0x20);
        flash.write(5, 0xFF);
        assert_eq!(read(&flash, 0), 0xB0);
        flash.write(5, 0x20);
        flash.write(7, 0xD0);
        flash.write(0, 0xFF);
        assert_eq!((read(&flash, 5), read(&flash, 200)), (0xFF, 0));
        assert_eq!(read(&flash, 256), 0xFF);
        assert!(flash.take_changed());
    }
}

//! The firmware configuration device of virtual machines (fw_cfg), and the script that
//! tells the firmware where to put ACPI tables
//!
//! Free firmware such as OVMF asks it for what a virtual machine has: numbered items, and
//! files, whose directory is item 19h. Selecting an item starts at its beginning. The data
//! comes byte by byte from a port, or all at once into the memory (DMA). Everything that
//! the device says about itself is big endian, the contents of most items little endian.
//!
//! | port | |
//! |------|---|
//! | base + 0 | selects an item (16 bits) |
//! | base + 1 | the next byte |
//! | base + 4, + 8 | address of a DMA request, high and low half. The low one starts it |
//!
//! # References
//! - "QEMU Firmware Configuration (fw_cfg) Device",
//!   <https://www.qemu.org/docs/master/specs/fw_cfg.html>
//! - EDK2 (BSD-2-Clause-Patent): OvmfPkg/Include/IndustryStandard/QemuFwCfg.h and
//!   QemuLoader.h, for the numbers and the form of the script

use crate::pci_device::DeviceMemory;

/// The number of ports
pub const PORTS: u16 = 12;
/// Processors that start, and that there can be (16 bits each)
pub const PROCESSORS: u16 = 0x05;
pub const MOST_PROCESSORS: u16 = 0x0F;

const SIGNATURE: u16 = 0;
const FEATURES: u16 = 1;
const DIRECTORY: u16 = 0x19;
const FIRST_FILE: u16 = 0x20;
/// Bits that select nothing
const FLAGS: u16 = 0xC000;
const NAME_SIZE: usize = 56;

mod control {
    pub const ERROR: u32 = 1;
    pub const READ: u32 = 2;
    pub const SKIP: u32 = 4;
    pub const SELECT: u32 = 8;
    pub const WRITE: u32 = 16;
}

#[derive(Debug, Clone)]
struct Item {
    key: u16,
    content: Vec<u8>,
    writable: bool,
}

#[derive(Debug, Clone)]
pub struct FwCfg {
    items: Vec<Item>,
    names: Vec<String>,
    selected: u16,
    offset: usize,
    address: u64,
}

impl Default for FwCfg {
    fn default() -> Self {
        let mut device = Self {
            items: Vec::new(),
            names: Vec::new(),
            selected: 0,
            offset: 0,
            address: 0,
        };
        device.set(SIGNATURE, b"QEMU".to_vec());
        // The port for bytes, and DMA
        device.set(FEATURES, 3u32.to_le_bytes().to_vec());
        device.set(DIRECTORY, 0u32.to_be_bytes().to_vec());
        device
    }
}

impl FwCfg {
    /// Give an item its content.
    pub fn set(&mut self, key: u16, content: Vec<u8>) {
        self.items.retain(|item| item.key != key);
        self.items.push(Item {
            key,
            content,
            writable: false,
        });
    }

    /// Add a file. Its name has up to 55 characters.
    pub fn add_file(&mut self, name: &str, content: Vec<u8>) {
        assert!(name.len() < NAME_SIZE);
        self.names.push(name.to_owned());
        let key = FIRST_FILE + self.names.len() as u16 - 1;
        self.set(key, content);
        let mut directory = (self.names.len() as u32).to_be_bytes().to_vec();
        for (key, name) in (FIRST_FILE..).zip(&self.names) {
            let size = self.item(key).map_or(0, |item| item.content.len());
            directory.extend((size as u32).to_be_bytes());
            directory.extend(key.to_be_bytes());
            directory.extend([0; 2]);
            let end = directory.len() + NAME_SIZE;
            directory.extend(name.as_bytes());
            directory.resize(end, 0);
        }
        self.set(DIRECTORY, directory);
    }

    /// Add a file that the firmware can write to, all zeros at first.
    pub fn add_writable_file(&mut self, name: &str, size: usize) {
        self.add_file(name, vec![0; size]);
        if let Some(item) = self.items.iter_mut().find(|item| {
            // The one that was added
            item.key == FIRST_FILE + self.names.len() as u16 - 1
        }) {
            item.writable = true;
        }
    }

    /// The machine starts over: what the firmware has written is gone.
    pub fn reset(&mut self) {
        for item in self.items.iter_mut().filter(|item| item.writable) {
            item.content.fill(0);
        }
        (self.selected, self.offset, self.address) = (0, 0, 0);
    }

    pub fn file(&self, name: &str) -> Option<&[u8]> {
        let index = self.names.iter().position(|other| other == name)?;
        Some(&self.item(FIRST_FILE + index as u16)?.content)
    }

    fn item(&self, key: u16) -> Option<&Item> {
        self.items.iter().find(|item| item.key == key)
    }

    fn select(&mut self, key: u16) {
        self.selected = key & !FLAGS;
        self.offset = 0;
    }

    /// The next bytes of the item, with zeros after its end
    fn next(&mut self, data: &mut [u8]) {
        let (selected, offset) = (self.selected, self.offset);
        let content = self
            .item(selected)
            .and_then(|item| item.content.get(offset..));
        let content = content.unwrap_or_default();
        let size = content.len().min(data.len());
        data[..size].copy_from_slice(&content[..size]);
        data[size..].fill(0);
        self.offset = offset.saturating_add(data.len());
    }

    pub fn read(&mut self, offset: u16, data: &mut [u8]) {
        match offset {
            0 | 1 => {
                // Each byte of a wide access is the next one.
                for byte in data {
                    self.next(std::slice::from_mut(byte));
                }
            }
            // "QEMU CFG" in the order of the registers says that there is DMA.
            4..12 => {
                let name = b"QEMU CFG";
                for (at, byte) in (usize::from(offset) - 4..).zip(data) {
                    *byte = name.get(at).copied().unwrap_or(0);
                }
            }
            _ => data.fill(0xFF),
        }
    }

    pub fn write(&mut self, offset: u16, data: &[u8], memory: &mut dyn DeviceMemory) {
        match (offset, data) {
            (0, &[low, high]) => self.select(u16::from_le_bytes([low, high])),
            (4 | 8, &[a, b, c, d]) => {
                let half: u64 = u32::from_be_bytes([a, b, c, d]).into();
                if offset == 4 {
                    self.address = half << 32;
                } else {
                    let address = std::mem::take(&mut self.address) | half;
                    self.transfer(address, memory);
                }
            }
            _ => {}
        }
    }

    /// Carry out the request at an address: what to do, how many bytes, and where.
    fn transfer(&mut self, request: u64, memory: &mut dyn DeviceMemory) {
        let mut data = [0; 16];
        memory.read_memory(request, &mut data);
        let data = u128::from_be_bytes(data);
        let (command, length, address) = ((data >> 96) as u32, (data >> 64) as u32, data as u64);
        if command & control::SELECT != 0 {
            self.select((command >> 16) as u16);
        }
        let mut result = 0;
        let mut done = 0;
        let mut piece = vec![0; (length as usize).min(0x1_0000)];
        if command & control::READ != 0 {
            while done < length as usize {
                let size = piece.len().min(length as usize - done);
                self.next(&mut piece[..size]);
                memory.write_memory(address.wrapping_add(done as u64), &piece[..size]);
                done += size;
            }
        } else if command & control::WRITE != 0 {
            let (selected, offset) = (self.selected, self.offset);
            let item = self.items.iter_mut().find(|item| item.key == selected);
            let place = item
                .filter(|item| item.writable)
                .and_then(|item| item.content.get_mut(offset..)?.get_mut(..length as usize));
            match place {
                Some(place) => {
                    memory.read_memory(address, place);
                    self.offset += length as usize;
                }
                None => result = control::ERROR,
            }
        } else if command & control::SKIP != 0 {
            self.offset = self.offset.saturating_add(length as usize);
        }
        // Done
        memory.write_memory(request, &result.to_be_bytes());
    }
}

/// Where the firmware puts a file with tables
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    High = 1,
    /// Between F0000h and 1 MB, where systems without UEFI look
    Low = 2,
}

/// The script that the firmware carries out (the file "etc/table-loader"): load files of
/// the device into the memory, turn offsets in them into addresses, and compute checksums
#[derive(Debug, Clone, Default)]
pub struct TableLoader(Vec<u8>);

impl TableLoader {
    fn command(&mut self, number: u32, names: &[&str], rest: &[&[u8]]) {
        let end = self.0.len() + 128;
        self.0.extend(number.to_le_bytes());
        for name in names {
            let end = self.0.len() + NAME_SIZE;
            self.0.extend(name.as_bytes());
            self.0.resize(end, 0);
        }
        rest.iter().for_each(|part| self.0.extend(*part));
        self.0.resize(end, 0);
    }

    /// Load a file.
    pub fn load(&mut self, file: &str, alignment: u32, zone: Zone) {
        let alignment = alignment.to_le_bytes();
        self.command(1, &[file], &[&alignment, &[zone as u8]]);
    }

    /// `size` bytes at `offset` in a file are an offset in the file `target`.
    pub fn pointer(&mut self, file: &str, offset: u32, size: u8, target: &str) {
        let offset = offset.to_le_bytes();
        self.command(2, &[file, target], &[&offset, &[size]]);
    }

    /// The byte at `result` makes the sum of a range zero.
    pub fn checksum(&mut self, file: &str, result: u32, range: std::ops::Range<u32>) {
        let length = (range.end - range.start).to_le_bytes();
        let (result, start) = (result.to_le_bytes(), range.start.to_le_bytes());
        self.command(3, &[file], &[&result, &start, &length]);
    }

    pub fn into_script(self) -> Vec<u8> {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Memory(Vec<u8>);

    impl DeviceMemory for Memory {
        fn read_memory(&mut self, address: u64, data: &mut [u8]) {
            data.copy_from_slice(&self.0[address as usize..][..data.len()]);
        }

        fn write_memory(&mut self, address: u64, data: &[u8]) {
            self.0[address as usize..][..data.len()].copy_from_slice(data);
        }
    }

    fn device() -> FwCfg {
        let mut device = FwCfg::default();
        device.set(PROCESSORS, vec![4, 0]);
        device.add_file("etc/one", b"first".to_vec());
        device.add_writable_file("etc/two", 4);
        device
    }

    fn bytes(device: &mut FwCfg, memory: &mut Memory, key: u16, count: usize) -> Vec<u8> {
        device.write(0, &key.to_le_bytes(), memory);
        (0..count)
            .map(|_| {
                let mut byte = [0xAA];
                device.read(1, &mut byte);
                byte[0]
            })
            .collect()
    }

    #[test]
    fn firmware_finds_files_byte_by_byte() {
        let (mut device, mut memory) = (device(), Memory(vec![]));
        assert_eq!(bytes(&mut device, &mut memory, 0, 4), b"QEMU");
        assert_eq!(bytes(&mut device, &mut memory, 5, 3), [4, 0, 0]);
        assert_eq!(bytes(&mut device, &mut memory, 0x33, 2), [0, 0]);
        let directory = bytes(&mut device, &mut memory, 0x19, 4 + 2 * 64);
        assert_eq!(directory[..4], [0, 0, 0, 2]);
        assert_eq!(directory[4..20], *b"\0\0\0\x05\0\x20\0\0etc/one\0");
        assert_eq!(directory[68..84], *b"\0\0\0\x04\0\x21\0\0etc/two\0");
        assert_eq!(bytes(&mut device, &mut memory, 0x20, 6), b"first\0");
    }

    #[test]
    fn requests_go_through_the_memory() {
        let (mut device, mut memory) = (device(), Memory(vec![0xAA; 256]));
        let mut name = [0; 4];
        device.read(4, &mut name);
        assert_eq!(&name, b"QEMU");
        device.read(8, &mut name);
        assert_eq!(&name, b" CFG");
        let mut ask = |command: u32, length: u32, address: u64, memory: &mut Memory| {
            memory.0[..4].copy_from_slice(&command.to_be_bytes());
            memory.0[4..8].copy_from_slice(&length.to_be_bytes());
            memory.0[8..16].copy_from_slice(&address.to_be_bytes());
            device.write(4, &[0; 4], memory);
            device.write(8, &[0; 4], memory);
            memory.0[..4].to_vec()
        };
        // Select the first file and pass over two bytes, then read
        assert_eq!(ask(0x20 << 16 | 8 | 4, 2, 0, &mut memory), [0; 4]);
        assert_eq!(ask(2, 4, 0x20, &mut memory), [0; 4]);
        assert_eq!(memory.0[0x20..0x25], *b"rst\0\xAA");
        // Only what can be written, and not more
        memory.0[0x30..0x34].copy_from_slice(b"abcd");
        assert_eq!(ask(0x20 << 16 | 8 | 16, 4, 0x30, &mut memory)[3], 1);
        assert_eq!(ask(0x21 << 16 | 8 | 16, 5, 0x30, &mut memory)[3], 1);
        assert_eq!(ask(0x21 << 16 | 8 | 16, 4, 0x30, &mut memory)[3], 0);
        assert_eq!(device.file("etc/two"), Some(&b"abcd"[..]));
        assert_eq!(device.file("etc/three"), None);
    }

    #[test]
    fn the_script_has_lines_of_one_size() {
        let mut loader = TableLoader::default();
        loader.load("a", 64, Zone::High);
        loader.pointer("a", 16, 8, "b");
        loader.checksum("a", 9, 0..36);
        let script = loader.into_script();
        assert_eq!(script.len(), 3 * 128);
        assert_eq!(script[..6], [1, 0, 0, 0, b'a', 0]);
        assert_eq!(script[60..65], [64, 0, 0, 0, 1]);
        let second = &script[128..];
        assert_eq!((second[0], second[4], second[60]), (2, b'a', b'b'));
        assert_eq!(second[116..121], [16, 0, 0, 0, 8]);
        let third = &script[256..];
        assert_eq!(third[60..72], [9, 0, 0, 0, 0, 0, 0, 0, 36, 0, 0, 0]);
    }
}

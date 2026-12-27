---
title: "WD2793, 93C and 24C EEPROM"
seo_title: "WD2793, 93C and 24C EEPROM Emulation: Commands and Status"
description: "How Hemulator emulates the WD2793 floppy controller of the MSX and serial EEPROMs of the 93C and 24C families: commands, timing, gaps and Rust use."
parent: "CPU & Hardware References"
---

# WD2793, 93C and 24C EEPROM in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chips and how much of them is implemented. For the definition of the real chips, use the sources under [References](#references).

Chips that read and write what stays when the power is off. The floppy controller of the PC, 82077AA, is on the page of the [PC chipset](pc-chipset.md).

## Status in Hemulator

| Chip | Type | Used by | Status |
|------|------|---------|--------|
| WD2793, also FD1793, MB8877 and VL2793 | [`Wd2793`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/wd2793.rs) | Disk drives of the MSX | ✅ All commands, byte by byte. Double density with a clock of 1 MHz only |
| Floppy drive | [`FloppyDrive`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/floppy/drive.rs) | With the WD2793 | ⚠️ Up to 83 cylinders. A disk keeps only its sectors of 512 bytes, at most ten on a track, not unusual formats |
| Serial EEPROM 93C56, 93C86 | [`Eeprom93c`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/eeprom_93c.rs) | Game Boy cartridges with MBC7, C64 cartridge GMod2 | ✅ All commands. ⚠️ A write takes no time |
| Serial EEPROM 24C02, 24C256, X24C01 | [`Eeprom24c`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/eeprom_24c.rs) | SaveKey of the Atari 2600 and 7800 (24C256), NES boards by Bandai (24C02, X24C01) | ✅ All transfers. ⚠️ A write takes no time |

**Checked with**: unit tests of the commands, and disks that the MSX has written and read. See the [README of the MSX](https://github.com/Hexagon/hemulator/blob/main/crates/systems/msx/README.md).

## WD2793

| Register | Read | Write |
|----------|------|-------|
| 0 | Status, which ends the interrupt | Command |
| 1 | Track | Track |
| 2 | Sector | Sector |
| 3 | Data | Data |

| Command | Does |
|---------|------|
| $0x | Moves the head to track 0 |
| $1x | Moves the head to the track in the data register |
| $2x-$7x | Moves the head one step: same direction, inwards or outwards |
| $8x, $9x | Reads one sector, or several |
| $Ax, $Bx | Writes one sector, or several |
| $Cx | Reads the next address |
| $Dx | Interrupts a command |
| $Ex, $Fx | Reads or writes (formats) a whole track |

- A byte passes the head every 32 µs, 6,250 in a revolution. If the program does not take or give it in time, the status says so with the bit for lost data.
- The chip finds sectors by the marks on the track, so a search takes as long as the disk needs to turn. It gives up after five revolutions.
- `run` catches up with the time in nanoseconds. Call it before each access. The system chooses the drive and the side and passes them along.

## 93C EEPROM

Memory in words of 16 bits, with one line for the clock and one for data in each direction. A command is a 1, two bits for the operation and the address. The 93C56 has 128 words and 8 address bits, of which the first is ignored; the 93C86 has 1,024 words and 10 address bits.

| Bits | Operation |
|------|-----------|
| 10 | Read. The following words come without a new command |
| 01 | Write a word |
| 11 | Erase a word to $FFFF |
| 00 11, 00 00 | Allow writes, forbid them |
| 00 10, 00 01 | Erase or write all words |

`set_pins` returns true when the contents have changed, so that the system knows when to save.

## 24C EEPROM

Memory in bytes on an I2C bus: one line for the clock and one for data, which both sides can pull low.

| On the bus | Meaning |
|------------|---------|
| Data falls while the clock is high | Start |
| Data rises while the clock is high | Stop. What was written is kept from here on |
| Eight bits, then a ninth clock | A byte. The receiver confirms it by pulling data low in the ninth |

After a start comes a control byte, %1010 with three bits for the number of the chip and one for the direction (1 is read), then the address: one byte for the 24C02, two for the 24C256. Reads go on through the whole memory, writes stay within a page of 8 or 64 bytes. The older X24C01 has no control byte. Its first byte is the address with the direction, and the lowest bit comes first.

`set_lines` takes the levels that the system drives and `output` gives the one of the chip. `SaveKey` in [`save_key.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/save_key.rs) connects a 24C256 to a joystick port.

## Using the Chips from Rust

```rust
use emu_core::floppy::{floppy_geometry, FloppyDrive};
use emu_core::wd2793::Wd2793;

fn main() {
    let mut image = vec![0; 737_280];
    image[512..1024].fill(0xA5); // Sector 2 of the first track
    let geometry = floppy_geometry(&image);
    let mut drive = FloppyDrive::default();
    drive.insert(image, geometry).unwrap();
    drive.set_motor(true);

    let mut fdc = Wd2793::default();
    fdc.write(1, 0, (Some(&mut drive), 0)); // Track
    fdc.write(2, 2, (Some(&mut drive), 0)); // Sector
    fdc.write(0, 0x80, (Some(&mut drive), 0)); // Read it

    let (mut now, mut data) = (0, Vec::new());
    while !fdc.interrupt() {
        now += 16_000;
        fdc.run(now, (Some(&mut drive), 0));
        if fdc.data_request() {
            data.push(fdc.read(3, (Some(&mut drive), 0)));
        }
    }
    assert_eq!(data, [0xA5; 512]);
}
```

## References

- Western Digital WD279X-02 Floppy Disk Formatter/Controller Family data sheet
- ECMA-100, Data interchange on 90 mm flexible disk cartridges
- Microchip DS11168, 93LC46/56/66 data sheet
- Microchip DS21203, 24LC256 data sheet
- Atmel 0180, AT24C01A/02/04/08A/16A data sheet
- Xicor X24C01 data sheet
- STMicroelectronics M93C86, M93C76, M93C66, M93C56, M93C46 data sheet

---
title: "PC Chipset, 8255 and RP5C01"
seo_title: "PC Chipset Emulation: 8259, 8254, 8237, 16550, 8042"
description: "How Hemulator emulates the support chips of the PC: 8259, 8254, 8237, 16550, 8042, MC146818 and 82077, plus the 8255 and RP5C01, with known gaps."
parent: "CPU & Hardware References"
---

# PC Chipset, 8255 and RP5C01 in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chips and how much of them is implemented. For the definition of the real chips, use the sources under [References](#references).

The chips that surround the [CPU](8086.md) of a PC: interrupts, timer, DMA, serial ports, keyboard, clock and disks. Two chips with similar tasks in other machines are here too, the 8255 and the RP5C01.

## Status in Hemulator

| Chip | Type | Ports in the PC | Status |
|------|------|-----------------|--------|
| 8259A interrupt controller | [`Pic8259`, `DualPic8259`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/pic_8259.rs) | 20h-21h, A0h-A1h | ✅ Complete |
| 8254 timer | [`Pit8254`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/pit_8254.rs) | 40h-43h | ✅ Complete |
| 8237A DMA controller, two | [`Dma8237`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/dma_8237.rs) | 00h-0Fh, C0h-DFh | ⚠️ Transfers by devices. No memory to memory, and a request by software is only stored |
| 8250, 16450, 16550A serial ports | [`Uart8250`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/uart_8250.rs) | 3F8h, 2F8h | ✅ But no parity or framing errors, since the line is perfect, and no DMA signals |
| 8042 keyboard controller and keyboard | [`Kbc8042`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/kbc_8042.rs) | 60h, 64h | ⚠️ Keys always arrive in scan code set 1, also when a program turns the translation off |
| MC146818A clock with CMOS RAM | [`Mc146818`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/rtc_mc146818.rs) | 70h-71h | ✅ 128 registers |
| 82077AA floppy controller | [`Fdc82077`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/fdc_82077.rs) | 3F0h-3F5h, 3F7h | ⚠️ No scan commands. Marks for deleted data are ignored, and the data rate is not compared with the disk |
| ATA channel with hard disks and ATAPI CD-ROM drives | [`AtaChannel`, `Cdrom`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/ata/mod.rs) | 1F0h-1F7h and 3F6h, 170h-177h and 376h | ✅ PIO commands. No DMA, and times are fixed values |
| 8255 parallel ports | [`Ppi8255`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/ppi_8255.rs) | Not in the PC; SC-3000 and MSX | ⚠️ Mode 0. Modes 1 and 2 with handshake are missing |
| RP5C01 clock | [`Rp5c01`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/rtc_rp5c01.rs) | Not in the PC; MSX2 | ✅ The alarm can be set, but its output pin and those with fixed frequencies are missing |

**Checked with**: unit tests written from the data sheets, and by running systems that use the chips directly: MS-DOS, Windows 3.1, Windows 95 and Linux with its own floppy driver. There is no public test suite for them. See the [README of the PC](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pc/README.md).

## 8259A

Everything in the data sheet: start sequence ICW1-ICW4, mask, normal, specific and automatic end of interrupt, rotating priority, special mask, polling, edge or level, and the false interrupt 7 when a request disappears. `DualPic8259` connects two as in the PC/AT, with the second on input 2 of the first. The interrupts they lead to are in [PC Interrupts](pc-interrupts.md).

## 8254

Three counters with modes 0-5, binary or BCD, latches and the read-back command. The owner calls `tick` with a number of clocks (1.193182 MHz in the PC) and gets how many times each output has risen. In the PC, counter 0 is IRQ 0 and counter 2 the speaker, which port 61h turns on and off.

## 8237A

A device asks for one transfer at a time with `next_address` and learns if it was the last. The chip has 16 address bits; the page registers at 80h-8Fh add the rest. In the PC only the floppy controller uses it, on channel 2.

## 8250 to 16550A

Characters take as long as the divisor and the format say, with a clock of 1.8432 MHz. All registers, interrupts with their priorities, loopback, and the FIFO of 16 bytes with its trigger levels and timeout. 1.5 stop bits count as 2. The other end of the cable implements `SerialDevice`; the mouse on COM1 does.

## 8042

Status, the command byte, and the commands that programs use, with the A20 line and the CPU reset among them. The commands C1h and C2h, which copy the input port to the status, do nothing. The keyboard answers all its commands. A device on the second port implements `Ps2AuxDevice`; the PC does not connect one.

## MC146818A

Time and date in BCD or binary, 12 or 24 hours, alarm, and interrupts that are periodic, from the alarm or after each second. The flag for an update that is about to happen is set 244 µs before it. The time follows the emulated time.

## 82077AA

Data goes through DMA or through the FIFO. The implemented commands are read, write, read track, verify, format, read ID, seek, recalibrate, sense interrupt and drive status, specify, configure, version, dump registers, lock and perpendicular mode. Commands finish after a short, fixed delay, not after the time of a real drive.

## ATA and ATAPI

A channel has two drives, and every drive sees the writes to its registers. Hard disks have the PIO commands of ATA-3, with addresses as cylinder, head and sector or LBA. Their sectors come from the system through `AtaHost`. CD-ROM drives take packets: read data and raw sectors, table of contents, play audio tracks, eject. `advance` lets time pass, since commands end with an interrupt after a short delay. The PC has a hard disk on the first channel (IRQ 14) and a CD-ROM drive on the second (IRQ 15), from the 80286 on.

## 8255

Three ports of 8 bits, where C can be split in two halves. The control register sets the directions, which clears the outputs, or changes a single bit of port C. The owner passes the levels on the pins when a port is read.

## RP5C01

16 registers of 4 bits. The lower 13 show one of four blocks, selected by the low bits of register 13: time, alarm, and two blocks of RAM. Bit 3 of register 13 lets the clock run.

## Using the Chips from Rust

```rust
use emu_core::pic_8259::DualPic8259;
use emu_core::pit_8254::Pit8254;

fn main() {
    let mut pic = DualPic8259::new();
    pic.init_pc_at(0x00, 0x00); // Vectors 08h and 70h, nothing masked
    let mut pit = Pit8254::new();
    pit.write(3, 0x34); // Counter 0, both bytes, mode 2
    pit.write(0, 100);
    pit.write(0, 0);

    let mut interrupts = 0;
    for _ in 0..1000 {
        let edges = pit.tick(1);
        if edges[0] > 0 {
            pic.pulse_irq(0);
        }
        if pic.interrupt_pending() {
            assert_eq!(pic.acknowledge(), 0x08);
            pic.io_write(0x20, 0x20); // End of interrupt
            interrupts += 1;
        }
    }
    assert!((9..=10).contains(&interrupts));
}
```

## References

- [8259 PIC](https://wiki.osdev.org/8259_PIC), [I8042 PS/2 Controller](https://wiki.osdev.org/I8042_PS/2_Controller), [CMOS](https://wiki.osdev.org/CMOS), [ISA DMA](https://wiki.osdev.org/ISA_DMA) and [Floppy Disk Controller](https://wiki.osdev.org/Floppy_Disk_Controller) - OSDev Wiki
- Intel data sheets: 8259A (231468), 8254 (231164), 8237A, 8255A and 82077AA
- National Semiconductor PC16550D data sheet
- T10/X3T10 2008D, ATA-3, and SFF-8020i, ATA Packet Interface for CD-ROMs
- Motorola MC146818A data sheet
- Ricoh RP5C01 data sheet
- IBM PC/AT Technical Reference, and PS/2 Hardware Interface Technical Reference

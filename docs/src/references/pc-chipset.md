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
| 82093AA I/O APIC | [`IoApic`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/io_apic.rs) | Not in the PC yet; for a PC of today | ✅ With the EOI register of later versions. The polarity of a line has no effect |
| 8254 timer | [`Pit8254`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/pit_8254.rs) | 40h-43h | ✅ Complete |
| 8237A DMA controller, two | [`Dma8237`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/dma_8237.rs) | 00h-0Fh, C0h-DFh | ✅ Transfers by devices, and by software: also from memory to memory. Cascaded controllers and rotating priority have no effect |
| 8250, 16450, 16550A serial ports | [`Uart8250`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/uart_8250.rs) | 3F8h, 2F8h | ✅ But no parity or framing errors, since the line is perfect, and no DMA signals |
| 8042 keyboard controller and keyboard | [`Kbc8042`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/kbc_8042.rs) | 60h, 64h | ✅ Scan code sets 1, 2 and 3, with or without translation |
| MC146818A clock with CMOS RAM | [`Mc146818`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/rtc_mc146818.rs) | 70h-71h | ✅ 128 registers |
| 82077AA floppy controller | [`Fdc82077`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/fdc_82077.rs) | 3F0h-3F5h, 3F7h | ✅ But sectors always have 512 bytes, and times are fixed values |
| ATA channel with hard disks and ATAPI CD-ROM drives | [`AtaChannel`, `Cdrom`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/ata/mod.rs) | 1F0h-1F7h and 3F6h, 170h-177h and 376h | ✅ PIO commands, and DMA with [`BusMaster`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/ata/bus_master.rs). Times are fixed values |
| UHCI, the USB 1.1 controller of the PIIX3 and PIIX4 | [`Uhci`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/usb/uhci.rs) | C800h-C81Fh, with a USB mouse | ✅ But no stepping through transfers, no waking by a device, and no traps for the keyboard ports |
| 8255 parallel ports | [`Ppi8255`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/ppi_8255.rs) | Not in the PC; SC-3000 and MSX | ✅ Modes 0, 1 and 2 |
| RP5C01 clock | [`Rp5c01`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/rtc_rp5c01.rs) | Not in the PC; MSX2 | ✅ With the output pin for the alarm and the pulses of 16 Hz and 1 Hz |

**Checked with**: unit tests written from the data sheets, and by running systems that use the chips directly: MS-DOS, Windows 3.1, Windows 95 and Linux with its own floppy driver. There is no public test suite for them. See the [README of the PC](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pc/README.md).

## 8259A

Everything in the data sheet: start sequence ICW1-ICW4, mask, normal, specific and automatic end of interrupt, rotating priority, special mask, polling, edge or level, and the false interrupt 7 when a request disappears. `DualPic8259` connects two as in the PC/AT, with the second on input 2 of the first. The interrupts they lead to are in [PC Interrupts](pc-interrupts.md).

## 8254

Three counters with modes 0-5, binary or BCD, latches and the read-back command. The owner calls `tick` with a number of clocks (1.193182 MHz in the PC) and gets how many times each output has risen. In the PC, counter 0 is IRQ 0 and counter 2 the speaker, which port 61h turns on and off.

## 8237A

A device asks for one transfer at a time with `next_address` and learns if it was the last. The chip has 16 address bits; the page registers at 80h-8Fh add the rest. In the PC the floppy controller uses channel 2, and the Sound Blaster has its own channels.

The owner calls `software_cycle` after a write to a register and runs the cycles it returns. They are a copy of a byte from the address of channel 0 to that of channel 1, or a cycle of a channel where no device answers. In the PC they take no time.

## 8250 to 16550A

Characters take as long as the divisor and the format say, with a clock of 1.8432 MHz. All registers, interrupts with their priorities, loopback, and the FIFO of 16 bytes with its trigger levels and timeout. 1.5 stop bits count as 2. The other end of the cable implements `SerialDevice`; the mouse on COM1 and the [modem](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/modem/mod.rs) on COM2 do.

## 8042

Status, the command byte, and the commands that programs use, with the A20 line and the CPU reset among them. The keyboard answers all its commands, sends keys in the set that the program has chosen (set 2 at first), and knows in set 3 which keys repeat and which report that they are released. With translation on, as the BIOS leaves it, the controller turns set 2 into set 1. A device on the second port implements `Ps2AuxDevice`. That is `emu_core::ps2_mouse`, a mouse with three buttons and a wheel, on the machine types with PCI when it is chosen.

## PIIX4 Power Management

The registers that ACPI uses: a timer of 24 bits at 3.579545 MHz, events with their interrupt, and the sleep state, of which there is only off. The general inputs come from the owner. Not implemented: slower clocks, the states C2 and C3, standby and the SMBus.

## MC146818A

Time and date in BCD or binary, 12 or 24 hours, alarm, and interrupts that are periodic, from the alarm or after each second. The flag for an update that is about to happen is set 244 µs before it. The time follows the emulated time.

## 82077AA

Data goes through DMA or through the FIFO. The implemented commands are read, write, read track, verify, scan, format, read ID, seek, recalibrate, sense interrupt and drive status, specify, configure, version, dump registers, lock and perpendicular mode. Commands finish after a short, fixed delay, not after the time of a real drive. In a drive without a disk, commands that read or write never finish, because the chip counts turns of the disk to know when to give up: software has to time out and reset it.

A read or write that reaches the last sector before the DMA controller has counted down ends with the error "end of cylinder", as on the chip. A disk can only be read at its own data rate. Images have no place for the mark of deleted data, so the PC remembers it until the disk is removed.

## ATA and ATAPI

A channel has two drives, and every drive sees the writes to its registers. Hard disks have the PIO commands of ATA-3, with addresses as cylinder, head and sector or LBA. Their sectors come from the system through `AtaHost`. With a `BusMaster`, which is the DMA controller of a PCI chipset, both kinds of drive move their data to and from the memory without the CPU, along a table that software makes. CD-ROM drives take packets: read data and raw sectors, table of contents, play audio tracks, eject. `advance` lets time pass, since commands end with an interrupt after a short delay. The PC has two hard disks on the first channel (IRQ 14) and a CD-ROM drive on the second (IRQ 15), from the 80286 on.

## UHCI

The controller reads lists of transfers from the memory, one for each millisecond, and writes the results there. `advance` does the work of a frame at its start, and counts how much fits in it. It takes queues first in depth or first in breadth, stops one after a short packet or an error, and tries again when a device is not ready or silent. Devices implement `UsbDevice` and answer at once: "not yet" is an answer too. `Peripheral` has what all emulated devices share, the requests on the control pipe, and `usb::mouse` is one with three buttons and a wheel.

## 8255

Three ports of 8 bits, where C can be split in two halves. The control register sets the directions, which clears the outputs, or changes a single bit of port C. The owner passes the levels on the pins when a port is read. In modes 1 and 2 the device calls `strobe` to give a byte and `acknowledge` to take one. Port C then shows if the buffers are full, and `interrupt` tells if the CPU should read or write. The MSX and the SC-3000 only use mode 0.

## RP5C01

16 registers of 4 bits. The lower 13 show one of four blocks, selected by the low bits of register 13: time, alarm, and two blocks of RAM. Bit 3 of register 13 lets the clock run, and bit 2 the alarm. The pin `alarm_pin` is low as long as minute, hour, day and day of the week are those of the alarm. The MSX2 does not connect it.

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
- Intel data sheets: 8259A (231468), 8254 (231164), 8237A, 8255A, 82077AA and 82093AA (290566)
- National Semiconductor PC16550D data sheet
- T10/X3T10 2008D, ATA-3, and SFF-8020i, ATA Packet Interface for CD-ROMs
- Intel Universal Host Controller Interface Design Guide 1.1, Universal Serial Bus Specification 1.1, and Device Class Definition for Human Interface Devices 1.11
- Motorola MC146818A data sheet
- Ricoh RP5C01 data sheet
- IBM PC/AT Technical Reference, and PS/2 Hardware Interface Technical Reference

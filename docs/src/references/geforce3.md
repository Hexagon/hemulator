---
title: "NVIDIA GeForce 3"
seo_title: "NVIDIA GeForce 3 (NV20) Emulation: Status and Registers"
description: "How Hemulator emulates the NVIDIA GeForce 3 (NV20): display, command FIFO, 2D engine, what is checked, what is missing and how to use it from Rust."
parent: "CPU & Hardware References"
---

# NVIDIA GeForce 3 in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chip and how much of it is implemented. NVIDIA has published no documentation of it. What others have found out is under [References](#references).

The GeForce 3 (2001, chip NV20) is a VGA with 64 MB of memory and engines that draw by themselves. A driver writes commands into a buffer in memory, and the card fetches them from there.

## Status in Hemulator

The card is `Vga::with_model(Model::Nv20)` in [`crates/core/src/vga/nv20/`](https://github.com/Hexagon/hemulator/tree/main/crates/core/src/vga/nv20).

| Feature | Status |
|---------|--------|
| Everything the [VGA](vga.md) does | ✅ |
| Packed pixels with 8, 15, 16 and 32 bits, pixel clock, palette with 8 bits for each color, gamma table | ✅ |
| Hardware cursor, interrupt at the retrace, DDC lines with a monitor | ✅ |
| Interrupts, timer with alarm, identification, ROM | ✅ |
| Instance memory, command FIFO with 32 channels, software methods, semaphores | ✅ |
| 2D objects: rectangles, lines, triangles, text as bitmaps, blits, pictures with scaling, patterns, raster operations, blending, color key, clipping, swizzled surfaces | ✅ |
| Copies between memories, notifiers | ✅ |
| Fonts in memory for text (methods FF0h-1FFCh of the GDI object) | ❌ |
| 3D objects (classes 96h and 97h) | ❌ Their commands are accepted, and nothing is drawn |
| Video overlay, TV output, second head | ❌ |
| AGP | ❌ It is a PCI card, and says so to drivers |
| Time to draw | ❌ Drawing takes no time |

**Checked with**: unit tests that set the card up as a driver does, and `nouveau` of Linux 3.2 on the emulated Pentium II. That driver finds the card, its memory, ROM and monitor, sets modes, and uses the FIFO, the interrupt and the 2D objects for its text console. With 8, 16 and 32 bits for each pixel, the picture is the same in every pixel as when the driver draws with the processor. No driver by NVIDIA has been tried, nor Windows, and nothing has been compared with a real card.

## Address Ranges

| Range on the PCI bus | Contents |
|----------------------|----------|
| First base address, 16 MB | Registers, 32 bits each |
| Second base address, 64 MB | The memory |

| Registers | Contents |
|-----------|----------|
| $000000 | PMC: chip, interrupts of all units |
| $001800 | The configuration space |
| $002000 | PFIFO: channels and the commands on their way |
| $009000 | PTIMER: nanoseconds and an alarm |
| $100000 | PFB: size of the memory |
| $300000 | The ROM |
| $400000 | PGRAPH: the drawing engine |
| $600000 | PCRTC: start of the picture, retrace interrupt, cursor |
| $601000, $681000 | The ports of the VGA |
| $680000 | PRAMDAC: clocks, position of the cursor, mode of the DAC |
| $700000 | Instance memory: the last megabyte of the memory, with its blocks of 64 bytes in the opposite order |
| $800000 | The pointers of each channel, 64 KB apart |

In real mode, a BIOS reaches the registers through ports 3D0h-3D3h. Register 38h of the CRT controller opens them: 03h chooses the address, and 05h the data.

## Commands

A channel has a buffer in the memory of the computer or of the card, and two pointers: the driver moves *put*, and the card moves *get* until they are equal. Each command says how many values follow, for which of eight subchannels and from which method. Method 0 puts an object on a subchannel. Objects are found by a handle in a hash table in the instance memory.

A method for an object that belongs to the driver stops the channel and raises an interrupt. So does an error.

The hardware turns the fetching on when it changes to a channel. This is found nowhere in the documentation, but drivers rely on it.

## Using the Card from Rust

```rust
use emu_core::vga::nv20::{NoMemory, MEMORY_SIZE};
use emu_core::vga::{Model, Vga};

fn main() {
    let mut card = Vga::with_model(Model::Nv20);
    let read = |card: &Vga, register: u32| {
        u32::from_le_bytes([0, 1, 2, 3].map(|i| card.nv_register_read(register + i)))
    };
    assert_eq!(read(&card, 0), 0x0200_00A3); // PMC: the chip and its revision
    assert_eq!(read(&card, 0x10_020C) as usize, MEMORY_SIZE);

    // Registers take effect with their last byte.
    for (i, byte) in (0u32..).zip(1u32.to_le_bytes()) {
        card.nv_register_write(0x2500 + i, byte); // PFIFO: channels may change
    }
    if card.has_nv_commands() {
        // With a `SystemMemory` in its place, the card reads commands from there.
        card.run_nv_commands(&mut NoMemory);
    }
}
```

`nv_memory_read` and `nv_memory_write` are the second address range. `nv_interrupt` tells whether the card holds its interrupt line, and `set_nv_config` gives it a copy of its PCI configuration space.

## References

- [envytools](https://github.com/envytools/envytools) (MIT license): documentation and register database of the nouveau project
- [nouveau](https://github.com/torvalds/linux/tree/master/drivers/gpu/drm/nouveau), the driver in Linux (MIT license): the order in which a driver sets things up, contexts, and the tables in the ROM
- VESA, *BIOS Extension Core Functions 2.0* and *Display Data Channel*
- [README of the PC](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pc/README.md)

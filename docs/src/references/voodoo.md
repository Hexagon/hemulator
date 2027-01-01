---
title: "3dfx Voodoo"
seo_title: "3dfx Voodoo and Voodoo2 Emulation: Status and Registers"
description: "How Hemulator emulates the 3dfx Voodoo Graphics and Voodoo2: triangles, textures, pixel pipeline, buffers, what is checked and how to use it from Rust."
parent: "CPU & Hardware References"
---

# 3dfx Voodoo in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chips and how much of them is implemented. For the definition of the real chips, use the sources under [References](#references).

The Voodoo Graphics (1996) and Voodoo2 (1998) are 3D cards for the PCI bus. They draw triangles with textures and nothing else: the card sits beside an ordinary video adapter and takes over the monitor while a program uses it. One chip has the frame buffer (FBI), and each texture unit is a chip of its own (TMU).

## Status in Hemulator

The card is `Voodoo` in [`crates/core/src/voodoo/`](https://github.com/Hexagon/hemulator/tree/main/crates/core/src/voodoo). `Model::Graphics` has 2 MB for the picture and one TMU with 2 MB. `Model::Voodoo2` has 4 MB and two TMUs with 4 MB each.

| Feature | Status |
|---------|--------|
| Triangles from fixed and floating point registers, with subpixel correction | ✅ |
| Triangle setup, strips, fans and culling (Voodoo2) | ✅ |
| All texture formats, perspective, bilinear and trilinear filters, mipmaps | ✅ |
| Two textures in one pass (Voodoo2) | ✅ |
| Color combine units, chroma key and range, stipple | ✅ |
| Depth test with integers or floating point, fog, alpha test and blending, dithering | ✅ |
| Linear frame buffer in all formats, with and without the pixel pipeline | ✅ |
| Double and triple buffering, swaps in step with the retrace | ✅ |
| Video timing, gamma table, scan doubling, clock generator (ICS5342) | ✅ |
| Command FIFO in the memory of the card (Voodoo2) | ✅ |
| 2D blitter (Voodoo2) | ✅ |
| Interrupts (Voodoo2) | ⚠️ Only checked with unit tests |
| Time to draw | ❌ Drawing takes no time |
| Filter of the video output | ❌ Dithering is visible, as in the memory |
| Two cards together (SLI) | ❌ |
| Border color, interlaced output, bus snooping | ❌ |

**Checked with**: unit tests, and 3dfx's own test programs for DOS with 3dfx's own Glide drivers, on both cards. In Windows 95, 3dfx's drivers find the cards, and Glide and Direct3D programs run: the samples of the DirectX 5 SDK, with DirectX 6.1 and 7. The pictures have been looked at, but not compared pixel by pixel with a real card.

## Address Range

The card has 16 MB on the PCI bus, at the address in its first base address register.

| Offset | Contents |
|--------|----------|
| $000000-$3FFFFF | Registers, 32 bits each. Bits 13-10 of the address choose the chips that a write is for |
| $400000-$7FFFFF | Frame buffer. `lfbMode` chooses the buffer and the format |
| $800000-$FFFFFF | Texture memory, write only. Bits 22-21 choose the TMU |

`initEnable` at $40 of the PCI configuration space allows writes to the initialization registers and to the FIFO.

## Buffers and Swaps

`fbiInit2` gives the size of a buffer, and the depth buffer comes after the color buffers. Memory is kept line by line and not in the tiles of the chip, which programs cannot see.

A swap can wait for a number of retraces. The commands after it wait too, in a FIFO of 65,536 entries, and with triple buffering drawing goes on in the third buffer. If the FIFO is full the swap comes early, because the bus of the real computer would stop there.

`status` tells how much is free in the FIFO, whether the card is busy and how many swaps wait.

## Threads

Triangles are drawn by up to six threads that take turns by line, or fewer on computers with fewer cores. Reads of the frame buffer and downloads of textures wait for them. A unit test checks that the picture is the same as without threads.

## The Graphics Card of the Computer

With the feature `gpu` of `emu_core`, `set_gpu` gives the card a graphics card to draw with, through Vulkan, Direct3D 12 or Metal. A compute program goes through the same steps with whole numbers, so the picture is the same bit for bit. Unit tests compare it with the threads, with random settings. Textures, pixels from the processor and reads of the picture keep their order. If the graphics card stops, the threads go on. `offer_gpu`, called for each picture, lets the faster one of the two draw.

The emulator does this unless a setting is off, see [3D Card](../user/systems/pc.md#3d-card). `cargo run --release -p emu_core --features gpu --example voodoo_speed` measures both, and the choice between them.

## Using the Card from Rust

```rust
use emu_core::voodoo::{Model, Voodoo};

fn main() {
    let mut card = Voodoo::new(Model::Graphics);
    // initEnable in the configuration space: allow all writes
    card.configured(3);
    let mut write = |offset: u32, value: u32| {
        for (at, byte) in (offset..).zip(value.to_le_bytes()) {
            card.write(at, byte);
        }
    };
    write(0x214, 0xA << 4); // fbiInit1: 640 pixels per line
    write(0x20C, 480 << 16 | 639); // videoDimensions
    write(0x40_0000, 0xF800); // A red pixel in the frame buffer
    write(0x210, 0x411); // fbiInit0: the monitor shows this card

    let mut pixels = Vec::new();
    assert_eq!(card.render(&mut pixels), (640, 480));
    assert_eq!(pixels[0], 0xFFFF_0000);
}
```

`pci_function` gives the configuration space for `emu_core::pci`, and `advance` moves time on.

## References

- 3dfx Interactive, *SST-1 High Performance Graphics Engine for 3D Game Acceleration*, revision 1.61, 1999
- 3dfx Interactive, *Voodoo2 Graphics High Performance Graphics Engine for 3D Game Acceleration*, revision 1.16, 1999
- Integrated Circuit Systems, *ICS5342 GENDAC* data sheet
- [README of the PC](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pc/README.md)

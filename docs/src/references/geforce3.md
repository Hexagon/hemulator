---
title: "NVIDIA GeForce 3"
seo_title: "NVIDIA GeForce 3 (NV20) Emulation: Status and Registers"
description: "How Hemulator emulates the NVIDIA GeForce 3 (NV20): display, command FIFO, 2D and 3D engine, what is checked, what is missing and how to use it from Rust."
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
| Interrupts, timer with alarm, identification, ROM through PROM and PCI expansion ROM | ✅ |
| Instance memory, command FIFO with 32 channels, software methods, semaphores | ✅ |
| 2D objects: rectangles, lines, triangles, text as bitmaps, blits, pictures with scaling, patterns, raster operations, blending, color key, clipping, swizzled surfaces | ✅ |
| Copies between memories, notifiers | ✅ |
| Fonts in memory for text (methods FF0h-1FFCh of the GDI object) | ❌ |
| 3D: vertices one by one, from arrays, by number and in the push buffer, all primitives | ✅ |
| 3D: transformation, eight lights, fog, generated texture coordinates, clipping | ✅ Without weighted vertices and point parameters |
| 3D: vertex programs with 136 instructions and 192 constants | ✅ |
| 3D: texture formats, cube maps, volumes, mipmaps, S3TC, shadow maps | ✅ Without borders in memory and anisotropic filters |
| 3D: texture shaders | 🚧 Textures, coordinates as colors, culling, offsets, dot products for 2D textures and depth, lookups by alpha and red or green and blue. Offsets with a scale and dot products for cube maps, volumes and reflections are missing |
| 3D: register combiners with eight stages and the final one | ✅ |
| 3D: pictures with 8, 15, 16 and 32 bits, unused bits as zeros or ones | ✅ Without the formats with 7 bits of alpha and with green and blue alone |
| 3D: depth, stencil, alpha test, blending, logic operations, dither, clears | ✅ |
| Smooth edges, several samples for a pixel | ❌ |
| Video overlay, TV output, second head | ❌ |
| AGP | ❌ It is a PCI card, and says so to drivers |
| Time to draw | ❌ Drawing takes no time |

The monitor answers on CRTC registers 3Eh/3Fh. The auxiliary bus on 36h/37h has no monitor. Its clock and data lines go high when released. During a Windows XP boot with the GeForce 3, the driver wrote 21h to 37h and repeatedly checked 36h while the screen was in text mode. Returning zero there made the clock appear stuck low.

Writing the push buffer instance at 322Ch or switching channels loads the DMA control and limit registers at 3230h and 3234h. Bit 31 of the control register reports that the descriptor has been loaded. The Windows XP driver clears this bit on the idle channel and waits for it to come back before submitting a command. Hemulator reloads the descriptor immediately, even with the pusher disabled. Loading a descriptor does not fetch commands or bypass the range checks on DMA reads.

**Checked with**: unit tests that set the card up as a driver does, and `nouveau` of Linux 3.2 on the emulated Pentium II. That driver finds the card, its memory, ROM and monitor, sets modes, and uses the FIFO, the interrupt and the 2D objects for its text console. With 8, 16 and 32 bits for each pixel, the picture is the same in every pixel as when the driver draws with the processor.

The OpenGL driver of Mesa 8.0.4 draws eight test scenes on it without an error. They look like those of Mesa's software renderer, with small differences at edges, in highlights and in the interpolation of colors. That driver uses neither vertex programs nor texture shaders: those are checked with unit tests written from the documentation. Random commands do not stop the emulator. No game has been tried, and nothing has been compared with a real card.

The driver in Windows XP (`nv4_disp.dll` 6.14.0010.5673) shows the desktop with 1024x768 and 32 bits for each pixel. The tests of DirectDraw and Direct3D 7, 8 and 9 in `dxdiag` pass with it, both with the virtual CPU and with an emulated Pentium MMX. Games have not been tried with it.

For investigating a blank screen, a `--debug-dump-cycles` dump on a PC with the GeForce 3 includes a device-state section with the current display mode, blanking-related VGA registers, programmed and latched scanout starts, PCI configuration and selected interrupt and FIFO registers. This is a snapshot, not a trace of the driver.

## Address Ranges

| Range on the PCI bus | Contents |
|----------------------|----------|
| First base address, 16 MB | Registers, 32 bits each |
| Second base address, 64 MB | The memory |
| Expansion ROM base address, 32 KB | Read-only video BIOS and driver tables (when enabled) |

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

These come from what the in-box driver of Windows XP sends, and what then is on the screen:

- The memories that an object works with stay with the object, also when another object takes its subchannel for a while
- The kinds of rectangles and bitmaps of the GDI object (class 4Ah) share one clip rectangle. Those of bitmaps also share the color, the size and the place
- In a picture with 4 bits for a pixel, the left one of two pixels is in the upper half of its byte
- Bit 8 of the register 3220h says that nothing is left of what was read from the push buffer. The driver waits for it before it draws with the processor
- Bit 0 of the register 400108h is set for an interrupt that a program has asked for with a notifier. Bit 16 of the register 400718h tells that a notifier has been written, and bit 20 that the program waits for the interrupt; the driver clears bit 16. The registers 40014Ch to 40015Ch show the object, and 400158h where it is in the instance memory. When the driver of XP does not find all of this, it takes the interrupt for an error and starts the engine again
- The contexts of channels that have been saved are still there after the graphics engine was turned off with the register 200h
- The pointer of the mouse has its place in registers 2Fh to 31h of the CRT controller, and bit 0 of 31h turns it on. The driver that comes with Windows XP leaves them at 0: it has the place in 60080Ch, and turns the pointer on with bit 0 of 600810h (seen in the emulator)
- With 2 in the register 600804h (its name in `nouveau` is HSYNC), a new start address in 600800h is for the next line. The driver changes it in the interrupt at the end of a picture, and then draws in the memory of the old picture at once
- A driver asks class 97h how far it has come: method 1D70h writes its value to the memory that 1A4h names, at the offset of 1D6Ch. Direct3D waits for this with every picture. The sources name these methods, and 1D74h as a second one that writes
- Method 1828h with 0 takes the last vertex again. Direct3D uses it between two triangles in the push buffer (1818h), when the second one begins with the vertex that ended the first
- Format 03h of a texture is the format 02h without alpha

## 3D

The object of class 97h ("Kelvin") takes vertices between two writes of method 17FCh, which gives the primitive. Each vertex has 16 attributes with four numbers. They go through the fixed transformation and lighting, or through a vertex program. The triangles are cut off behind the viewer and drawn row by row:

1. Up to four texture units read textures, or work with what an earlier one has read
2. Up to eight combiners compute A×B and C×D, or dot products, and their sum, from registers with colors and constants
3. The final combiner mixes the color with the fog
4. Alpha, stencil and depth decide whether the pixel is drawn, and it is blended with the old one

The picture is divided into bands that several threads draw. It is the same for any number of threads. Triangles wait until something needs what they draw or read, or the card has done all its commands, so that many small things can be divided among the threads together. Compressed textures are read in blocks, of which the last ones are kept. Two tests that only run when asked for help with changes here: `random_pictures` prints a sum of 400 pictures with random settings, and `speed` the time for scenes as in games.

With the feature `gpu` of `emu_core`, the graphics card of the computer can draw instead, through Vulkan, Direct3D 12 or Metal. `offer_gpu`, called for each picture, lets the faster one of the two draw. The emulator does this unless a setting is off, see [3D Card](../user/systems/pc.md#3d-card).

- A compute program goes through the same steps for each pixel. The depth is calculated with whole numbers, and is the same to the last bit. Colors are calculated with the floating point of the graphics card, and may differ by a step or two of 255
- The graphics card has a copy of the memory, and gets what has changed before it draws. What it draws stays there until something reads or writes it: the display, a copy in 2D, the processor or a save state
- The processor draws in surfaces that are in the memory of the computer, have 8 bits for each pixel, or are in the instance memory
- Unit tests compare both with random settings. `speed_of_a_graphics_card` is `speed` for it

These are not in the documentation, and are taken from how drivers use the chip or from other generations:

- When both units of a vertex program work in one instruction, the scalar one writes temporary register R1
- Highlights and spotlights are not powers. The driver sends three numbers for a quotient that comes close
- A pixel belongs to a triangle if its center is inside, in steps of 1/16 pixel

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
- [Mesa](https://www.mesa3d.org/) 8.0.4, the OpenGL driver nouveau for the older cards (MIT license): how a driver uses the 3D object
- OpenGL extensions NV_vertex_program, NV_vertex_program1_1, NV_register_combiners, NV_register_combiners2, NV_texture_shader and NV_fog_distance, in the [registry of Khronos](https://github.com/KhronosGroup/OpenGL-Registry)
- VESA, *BIOS Extension Core Functions 2.0* and *Display Data Channel*
- [README of the PC](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pc/README.md)

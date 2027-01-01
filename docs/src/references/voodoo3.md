---
title: "3dfx Voodoo3"
seo_title: "3dfx Voodoo3 Emulation: Status, Memory Map and Registers"
description: "How Hemulator emulates the 3dfx Voodoo3: VGA, 2D engine, 3D engine, overlay and cursor in one chip, what is checked and how to use it from Rust."
parent: "CPU & Hardware References"
---

# 3dfx Voodoo3 in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chip and how much of it is implemented. For the definition of the real chip, use the sources under [References](#references).

The Voodoo3 (1999, called Avenger inside 3dfx) is a whole display adapter: a VGA, a 2D engine for Windows, and a 3D engine that is nearly that of the [Voodoo2](voodoo.md) with two texture units. All of it is one chip with one memory.

## Status in Hemulator

The chip without its VGA is `Avenger` in [`crates/core/src/voodoo/avenger/`](https://github.com/Hexagon/hemulator/tree/main/crates/core/src/voodoo/avenger). [`crates/core/src/vga/avenger.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/vga/avenger.rs) joins it with the VGA (`Model::Avenger`). The card is a Voodoo3 3000 for the PCI bus with 16 MB.

| Feature | Status |
|---------|--------|
| VGA with the extended CRT registers, and the window at $A0000 with banks | ✅ |
| Desktop with 8, 16, 24 and 32 bits for each pixel, palette, clock generator | ✅ |
| Cursor of the X11 and the Windows kind | ✅ |
| Overlay: scaling, color keys, RGB and YUV 4:2:2 | ✅ |
| Overlay with one color for four pixels (YUV 4:1:1) | ❌ |
| 2D: rectangles, copies on the screen and from the processor, stretching, lines, polygons, patterns, color keys, all raster operations | ✅ |
| 3D: everything under [3dfx Voodoo](voodoo.md#status-in-hemulator) for the Voodoo2, textures and buffers anywhere in the memory, in lines or tiles | ✅ |
| Two command FIFOs in the memory of the card | ✅ |
| Memory seen in tiles, and YUV data in planes | ✅ |
| What the monitor says about itself (DDC) | ✅ |
| Interrupts at the retrace | ✅ |
| Commands and textures in the memory of the computer (AGP) | ❌ |
| Video input, stereo pictures | ❌ |
| Filter that hides the dithering of 3D pictures | ❌ |
| Time to draw | ❌ Drawing takes no time |

Checked with 3dfx's own driver (1.02.18) in Windows 95: the desktop up to 1024x768 with 32 bits, a DOS window and full-screen DOS and back, the 30 test programs of the Glide 2 SDK, and samples of the DirectX 5 SDK in a window and in full screen.

The same driver works in Windows 98 SE: the desktop up to 1024x768 with 32 bits, the tests of DirectDraw and Direct3D in `dxdiag`, and four of the Glide test programs.

In Windows XP, its own driver (`3dfxvs.dll` 5.00.2489.0028) shows the desktop up to 1024x768 with 32 bits, and passes the tests of DirectDraw and Direct3D 7, 8 and 9 in `dxdiag`. It has no Glide. 3dfx's driver for Windows 2000 adds it, and two of the Glide test programs work with it. Windows 2000 has not been tried.

## Address Range

| Region | Size | Contents |
|--------|------|----------|
| First base address | 32 MB | Registers |
| Second base address | 32 MB | The memory of the card, in lines, and in tiles from the address in a register on |
| Third base address | 256 ports | The first registers, and the ports of the VGA at $B0-$DF |

| Offset in the registers | Contents |
|--------|----------|
| $0000000-$007FFFF | Initialization, video, cursor and overlay |
| $0080000-$00FFFFF | Memory layout and command FIFOs |
| $0100000-$01FFFFF | 2D engine. From $80 on, writes are data for the command |
| $0200000-$05FFFFF | 3D engine |
| $0600000-$09FFFFF | Textures |
| $0C00000-$0FFFFFF | YUV data in planes |
| $1000000-$1FFFFFF | Frame buffer of the 3D engine |

## Not as on the Card

The VGA has 256 KB of its own. On the card they are a part of the 16 MB, which a register chooses. The first bytes of the memory are cleared when the BIOS changes the mode, so programs see no difference unless they look at the picture of the VGA through the second region.

Bits that lock registers of the VGA, or turn it off, do nothing.

## What a BIOS Has to Leave Behind

The Windows drivers of 3dfx read the first scratch register of the CRT controller ($1C) and compare it with the high byte of the address of the ports. If they differ, the driver gives up without a message and Windows starts with 16 colors. Hemulator's BIOS sets it in each mode.

The specification does not say where a line of a copy from the processor starts when `srcFormat` has a stride instead of packed lines. 3dfx's driver shows it: each line has double words of its own, and a double word with two lines in it, as in the mask of an icon with 16 x 16 pixels, is sent twice.

The BIOS also has to write the registers of the chip at the ports with 32 bits at a time. While a DOS window sets a mode in Windows 95, 3dfx's virtual device driver watches only the first port of each register. Two writes of 16 bits get past it, and the mode of the DOS window then replaces the picture of the desktop.

## Using the Chip from Rust

```rust
use emu_core::voodoo::avenger::Avenger;

fn main() {
    let mut card = Avenger::new();
    let mut write = |offset: u32, value: u32| {
        for (at, byte) in (offset..).zip(value.to_le_bytes()) {
            card.write_register(at, byte);
        }
    };
    write(0x98, 480 << 12 | 640); // vidScreenSize
    write(0xE4, 1 << 20); // vidDesktopStartAddr
    write(0xE8, 640 * 4); // vidDesktopOverlayStride
    // vidProcCfg: the desktop with 32 bits per pixel, without the palette
    write(0x5C, 1 | 1 << 7 | 1 << 10 | 3 << 18);

    // The 2D engine: a red rectangle of 100 x 50 pixels
    write(0x10_000C, 480 << 16 | 640); // clip0Max
    write(0x10_0010, 1 << 20); // dstBaseAddr
    write(0x10_0014, 5 << 16 | 640 * 4); // dstFormat
    write(0x10_0064, 0xFF_0000); // colorFore
    write(0x10_0068, 50 << 16 | 100); // dstSize
    write(0x10_006C, 0); // dstXY
    write(0x10_0070, 0xCC << 24 | 1 << 8 | 5); // command: fill a rectangle, now

    let mut line = vec![0; 640];
    card.draw_line(49, &mut line);
    assert_eq!(line[99], 0xFFFF_0000);
    assert_eq!(line[100], 0xFF00_0000);
}
```

`emu_core::vga::avenger` does this for the VGA, and `pci_function` gives the configuration space for `emu_core::pci`.

## References

- 3dfx Interactive, *Avenger High Performance Graphics Engine for 3D Game Acceleration*, revision 0.97, 1999
- [README of the PC](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pc/README.md)

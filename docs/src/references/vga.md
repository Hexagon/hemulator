---
title: "CGA, EGA and VGA"
seo_title: "CGA, EGA and VGA Emulation: Registers and Status"
description: "How Hemulator emulates the CGA, EGA and VGA adapters of the PC: planes, write modes, mid-frame changes, I/O ports, what is missing and Rust use."
parent: "CPU & Hardware References"
---

# CGA, EGA and VGA in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chips and how much of them is implemented. For the definition of the real chips, use the sources under [References](#references).

The three color adapters of the IBM PC are emulated from their registers. The picture comes from the chip alone, so modes that programs make by setting registers work as well as those of the BIOS. For the BIOS functions see [INT 10h](pc-interrupts.md#int-10h-video).

## Status in Hemulator

`Cga` is in [`crates/core/src/cga.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/cga.rs). `Vga` in [`crates/core/src/vga.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/vga.rs) is both the VGA and, with `Model::Ega`, the EGA.

| Feature | CGA | EGA | VGA |
|---------|-----|-----|-----|
| Text and graphics modes of the BIOS | ✅ | ✅ | ✅ |
| Modes that programs make themselves | ✅ | ✅ | ✅ |
| Changes in the middle of a picture | ✅ By line | ✅ By line | ✅ By line |
| Planes, latches, write and read modes | - | ✅ | ✅ |
| Split screen, panning, preset row | - | ✅ | ✅ |
| 256 colors, chained and unchained | - | - | ✅ |
| Timing of lines from the registers | ✅ | ✅ | ⚠️ Always 31.78 µs per line |
| Underlined text | - | ✅ | ✅ |
| Interrupt at the vertical retrace | - | ✅ IRQ 9 | ✅ IRQ 9 |
| Light pen | ❌ | ❌ | ❌ |
| Composite colors, snow | ❌ | - | - |

Hercules, MDA and Super VGA are not emulated. Super VGA is [issue #925](https://github.com/Hexagon/hemulator/issues/925).

**Checked with**: unit tests of the memory paths, modes and status bits, and by running DOS, Windows 3.1 and Windows 95. See the [README of the PC](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pc/README.md).

## CGA

16 KB of memory at B8000h, seen again at BC000h, and a 6845 that generates the picture. The result is always the 640×200 dots of the monitor.

| Port | Contents |
|------|----------|
| 3D4h, 3D5h | Index and data of the 6845. 3D0h-3D7h are the same two. Only registers 14-17 can be read |
| 3D8h | Mode: 80 columns in bit 0, graphics in bit 1, no color burst in bit 2, picture on in bit 3, 640 dots in bit 4, blinking in bit 5 |
| 3D9h | Color of the border or background in bits 3-0, bright colors in bit 4, palette in bit 5 |
| 3DAh | Read: bit 0 outside the picture, bit 3 vertical sync |

## EGA and VGA

256 KB in four planes of 64 KB. The CPU sees them through a window that the graphics controller places at A0000h, B0000h or B8000h.

| Port | Contents |
|------|----------|
| 3C0h, 3C1h | Attribute controller: index and data in turn on 3C0h. A read of 3DAh starts over with the index |
| 3C2h, 3CCh | Miscellaneous output, write and read |
| 3C4h, 3C5h | Sequencer: map mask, fonts, memory mode |
| 3C6h-3C9h | DAC: mask, read index, write index, data (VGA) |
| 3CEh, 3CFh | Graphics controller: write and read mode, bit mask, rotation |
| 3D4h, 3D5h | CRT controller. At 3B4h with bit 0 of the miscellaneous output clear |
| 3DAh | Read: bit 0 outside the picture, bit 3 vertical retrace |

| Write mode | What goes to the planes |
|------------|-------------------------|
| 0 | The byte, rotated, or set/reset, combined with the latches through the bit mask |
| 1 | The latches |
| 2 | Bits 3-0 of the byte as a color, through the bit mask |
| 3 | Set/reset, where the rotated byte and the bit mask are both 1 (VGA) |

Read mode 0 gives a plane, read mode 1 the dots that have a certain color. Every read fills the latches.

The EGA lacks the DAC, 256 colors, write mode 3 and the protection of CRT registers 0-7, and most of its registers cannot be read. Its colors are 16 of 64. The start address takes effect at the vertical retrace.

### CS8240

`Model::Cs8240` is the EGA made of chips from Chips and Technologies, as on the Eizo EXEGA-II. It has one more register, F9h of the CRT controller, which can only be written. With both bits set, a mode with 200 lines is shown as 400 lines, where each is there twice.

| Bit | Contents |
|-----|----------|
| 0 | Every row of a character or picture is shown twice |
| 1 | The vertical counter runs at half speed, so all vertical registers count pairs of lines |

The register is made from the data sheet and has not been compared with a card. A mode set by the built-in BIOS clears it.

## Using the Chip from Rust

```rust
use emu_core::vga::Vga;

fn main() {
    let mut vga = Vga::new();
    let mut out = |index_port, index, value| {
        vga.io_write(index_port, index);
        vga.io_write(index_port + 1, value);
    };
    out(0x3C4, 4, 0x06); // Planar memory
    out(0x3C4, 2, 0x0F); // All planes
    out(0x3CE, 6, 0x05); // Window at A0000h
    out(0x3CE, 5, 0x02); // Write mode 2: the byte is a color
    out(0x3CE, 8, 0x80); // Only the leftmost dot
    vga.mem_read(0xA0000); // Fill the latches
    vga.mem_write(0xA0000, 0x05);

    let dot = [0, 1, 2, 3].map(|plane| vga.plane(plane)[0]);
    assert_eq!(dot, [0x80, 0, 0x80, 0]);
}
```

`advance` lets time pass, and `picture` returns what the monitor shows.

## References

- [FreeVGA](http://www.osdever.net/FreeVGA/vga/vga.htm) - registers and memory of the VGA
- IBM Personal System/2 Hardware Interface Technical Reference, "Video Subsystem"
- IBM Personal Computer Technical Reference, Options and Adapters, "Color/Graphics Monitor Adapter"
- Motorola MC6845 data sheet
- [Chips and Technologies CS8240 Enhanced Graphics CHIPSet](https://theretroweb.com/chips/6487), revision 4, 1987
- Richard F. Ferraro, Programmer's Guide to the EGA, VGA and Super VGA Cards

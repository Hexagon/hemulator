---
title: "MDA, Hercules, CGA, EGA and VGA"
seo_title: "MDA, Hercules, CGA, EGA, VGA Emulation: Registers, Status"
description: "How Hemulator emulates the MDA, Hercules, CGA, EGA and VGA adapters of the PC: memory, I/O ports, mid-frame changes, what is missing and Rust use."
parent: "CPU & Hardware References"
---

# MDA, Hercules, CGA, EGA and VGA in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chips and how much of them is implemented. For the definition of the real chips, use the sources under [References](#references).

The video adapters of the IBM PC are emulated from their registers. The picture comes from the chip alone, so modes that programs make by setting registers work as well as those of the BIOS. For the BIOS functions see [INT 10h](pc-interrupts.md#int-10h-video).

## Status in Hemulator

`Cga` is in [`crates/core/src/cga.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/cga.rs), and `Mda`, which is also the Hercules, in [`crates/core/src/mda.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/mda.rs). They share the 6845 in [`crates/core/src/crtc_6845.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/crtc_6845.rs). `Vga` in [`crates/core/src/vga/mod.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/vga/mod.rs) is both the VGA and, with `Model::Ega`, the EGA.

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

The MDA and the Hercules have their own [section](#mda-and-hercules).

**Checked with**: unit tests of the memory paths, modes and status bits, and by running DOS, Windows 3.1 and Windows 95. See the [README of the PC](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pc/README.md).

## MDA and Hercules

| Feature | MDA | Hercules |
|---------|-----|----------|
| Text of 80×25 characters in 9×14 dots, with underlining | ✅ | ✅ |
| Graphics with 720×348 dots in two pages | - | ✅ |
| Formats that programs make with the 6845 | ✅ | ✅ |
| Changes in the middle of a picture | ✅ By line | ✅ By line |
| Light pen | - | ❌ |
| Printer port of the card (3BCh-3BEh) | ❌ | ❌ |
| Fonts in the memory (Hercules Plus) | - | - |

The MDA has 4 KB of memory, which is seen eight times from B0000h to B7FFFh. The Hercules has 64 KB from B0000h, but looks like an MDA until port 3BFh turns the rest on. The result is always the 720×350 dots of the monitor, and each is dark, dim, normal or bright. The color comes from the monitor (`Phosphor`).

| Port | Contents |
|------|----------|
| 3B4h, 3B5h | Index and data of the 6845. 3B0h-3B7h are the same two. Only registers 14-17 can be read |
| 3B8h | Mode: picture on in bit 3, blinking in bit 5. Hercules: graphics in bit 1, second page in bit 7 |
| 3BAh | Read: horizontal sync in bit 0, the dot at the beam in bit 3. Hercules: bit 7 is 0 in the vertical sync, and bits 6-4 are 0. MDA: bits 7-4 are 1 |
| 3BFh | Hercules: bit 0 allows graphics and the memory from B1000h, bit 1 the second page at B8000h |

| Attribute | Looks |
|-----------|-------|
| 00h, 08h, 80h, 88h | Nothing |
| 70h, 78h | Dark or dim on normal |
| F0h, F8h | The same and blinking, or on bright if blinking is off |
| Others | Normal or bright (bit 3) on dark, underlined if bits 2-0 are 1, blinking with bit 7 |

In graphics, the two lowest bits of the line select a quarter of the page: line *y* begins at *(y mod 4)* × 2000h + *(y div 4)* × 90.

**Checked with**: unit tests of the attributes, status bits, memory and both pages, a program that finds the card and draws on it, and FreeDOS. Not compared with a real card.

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
- IBM Personal Computer Technical Reference, Options and Adapters, "Monochrome Display and Printer Adapter"
- John Elliott: [Monochrome Display Adapter](https://www.seasip.info/VintagePC/mda.html) and [Hercules Graphics Card Plus](https://www.seasip.info/VintagePC/hercplus.html)
- [Hercules Graphics Adapter](https://pdos.csail.mit.edu/6.1810/2017/readings/hardware/vgadoc/HERCULES.TXT) in VGADOC
- Motorola MC6845 data sheet
- [Chips and Technologies CS8240 Enhanced Graphics CHIPSet](https://theretroweb.com/chips/6487), revision 4, 1987
- Richard F. Ferraro, Programmer's Guide to the EGA, VGA and Super VGA Cards

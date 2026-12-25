---
title: "ANTIC and GTIA"
seo_title: "Atari ANTIC and GTIA Emulation: DMA, Colors, Status"
description: "How Hemulator emulates Atari's ANTIC and GTIA: display lists, DMA cycles, interrupts, players, priority, registers and how to use them from Rust."
parent: "CPU & Hardware References"
---

# Atari ANTIC and GTIA in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chips and how much of them is implemented. For the definition of the real chips, use the sources under [References](#references).

Together the two chips make the picture of the Atari 8-bit computers and the Atari 5200. ANTIC follows a program of its own, the display list, takes the data from the memory and sends it to GTIA, two codes per machine cycle. GTIA adds players and missiles and chooses the colors.

## Status in Hemulator

The chips are `Antic` and `Gtia` in [`crates/core/src/atari8/`](https://github.com/Hexagon/hemulator/tree/main/crates/core/src/atari8). `machine.rs` there connects them with the CPU and the [POKEY](pokey.md): it decides who has the bus in each cycle.

| Feature | Status |
|---------|--------|
| Modes 2 to 15, narrow, normal and wide, with scrolling in both directions | ✅ |
| The cycles that ANTIC takes from the CPU, `WSYNC` included | ✅ Each at its place in the line |
| Abnormal DMA after changes in the middle of a line | ✅ Follows from a model of the DMA clock |
| Display list and vertical blank interrupts | ✅ |
| Players and missiles, delays, sizes, collisions | ✅ |
| Priorities with their mixed colors, the modes with 16 shades, 9 colors and 16 hues | ✅ |
| Register changes in the middle of a line | ✅ Exact to the color clock |
| NTSC with 262 lines and PAL with 312 | ✅ |
| Colors of PAL | ❌ Those of NTSC are used |
| Light pen | ❌ `PENH` and `PENV` do not change |

**Checked with**: Acid800 1.2 on the Atari 800XL and Acid5200 1.2 on the Atari 5200, all 57 and 47 tests pass. The test picture in `test_roms/atari800` is the same as in the atari800 emulator, pixel by pixel.

## ANTIC

A line has 114 cycles. The memory is refreshed in nine of them, and lines 8 to 247 can have a picture.

| Address | Write | Read |
|---------|-------|------|
| $0 | DMACTL: width of the picture, missiles, players, single lines, display list in bits 0-1, 2, 3, 4, 5 | |
| $1 | CHACTL: blank, invert and reflect characters | |
| $2, 3 | DLISTL and DLISTH, address of the display list | |
| $4, 5 | HSCROL, VSCROL | |
| $7 | PMBASE, players and missiles | |
| $9 | CHBASE, font | |
| $A | WSYNC, stops the CPU until cycle 105 | |
| $B | | VCOUNT, line divided by two |
| $E | NMIEN: vertical blank in bit 6, display list in bit 7 | |
| $F | NMIRES | NMIST |

## GTIA

It works in color clocks, two per cycle and 228 per line. The modes with 320 pixels have two pixels in each.

| Address | Write | Read |
|---------|-------|------|
| $00-$07 | HPOSP0-3, HPOSM0-3 | Collisions of missiles and players with the playfield |
| $08-$0C | SIZEP0-3, SIZEM | Collisions of missiles with players in $08-$0B |
| $0D-$11 | GRAFP0-3, GRAFM | Collisions of players in $0C-$0F, triggers in $10-$13 |
| $12-$1A | COLPM0-3, COLPF0-3, COLBK | $14: 15 for NTSC, 1 for PAL |
| $1B | PRIOR: priority, fifth player, mixed colors, GTIA modes in bits 6-7 | |
| $1C, 1D | VDELAY, GRACTL | |
| $1E | HITCLR | |
| $1F | CONSOL: speaker in bit 3 | Start, Select and Option, low when pressed |

## Using the Chips from Rust

`Board` is what differs between the machines: memory and address decoding. `Hardware` has the chips and the board, and `step_cpu` runs an instruction with the time that it takes.

```rust
use emu_core::apu::pokey::{Pokey, NTSC_CLOCK};
use emu_core::atari8::machine::{step_cpu, Board, Bus, Chips, Hardware};
use emu_core::cpu_6502::Cpu6502;

struct Ram(Vec<u8>);

impl Board for Ram {
    fn peek(&self, chips: &Chips, addr: u16) -> u8 {
        match addr >> 8 {
            0xD0 => chips.gtia.read(addr),
            0xD4 => chips.antic.read(addr),
            _ => self.0[addr as usize],
        }
    }

    fn read(&mut self, chips: &mut Chips, addr: u16) -> u8 {
        self.peek(chips, addr)
    }

    fn write(&mut self, chips: &mut Chips, addr: u16, val: u8) {
        match addr >> 8 {
            0xD0 => chips.gtia.write(addr, val),
            0xD4 => chips.write_antic(addr, val),
            _ => self.0[addr as usize] = val,
        }
    }
}

fn main() {
    let mut memory = vec![0; 0x10000];
    // LDA #$1A; STA COLBK; JMP *
    memory[0x600..0x608].copy_from_slice(&[0xA9, 0x1A, 0x8D, 0x1A, 0xD0, 0x4C, 0x05, 0x06]);
    memory[0xFFFC..0xFFFE].copy_from_slice(&[0x00, 0x06]);

    let chips = Chips::new(Pokey::new(NTSC_CLOCK, 44_100.0));
    let mut hardware = Hardware::new(chips, Ram(memory));
    hardware.power_on();
    let mut cpu = Cpu6502::new(Bus::new(hardware));
    cpu.reset();
    while cpu.memory.hardware().chips.antic.frames() < 2 {
        step_cpu(&mut cpu);
    }
    let hardware = cpu.memory.hardware();
    // Colors as hue and brightness, 336 x 240 pixels
    assert!(hardware.chips.gtia.frame().iter().all(|&color| color == 0x1A));
}
```

## References

- [Altirra Hardware Reference Manual](https://www.virtualdub.org/downloads/Altirra%20Hardware%20Reference%20Manual.pdf) - Avery Lee, chapters 4 and 6
- [Acid800 and Acid5200](https://www.virtualdub.org/altirra.html) - test program
- [De Re Atari](https://www.atariarchives.org/dere/) - Atari, 1982
- READMEs of the [Atari 5200](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari5200/README.md) and [Atari 800](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari800/README.md)

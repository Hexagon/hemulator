# Game Boy and Game Boy Color

Emulates the first Game Boy (DMG) and the Game Boy Color (CGB, at normal and double speed).

**For overall architecture**, see [ARCHITECTURE.md](../../../ARCHITECTURE.md)

## Current Status

Game Boy: **fully working**. Game Boy Color: **functional**. Both run on the same code, which is compared with test ROMs and the emulator Gambatte. Few commercial games have been tried: 9,400 frames of Tomb Raider (Game Boy Color), from the start into the first level, match Gambatte except for two while the display is off.

| Test | Result |
|------|--------|
| Mooneye, acceptance and emulator-only | All tests for the DMG and the CGB pass. Those that fail are made for other models (first DMG and CGB revisions, MGB, SGB, AGB) |
| blargg: `cpu_instrs`, `instr_timing`, `mem_timing`, `halt_bug`, `dmg_sound`, `oam_bug` | Pass, except number 7 of `oam_bug`: that ROM overwrites itself when run alone, with that corrected it passes |
| Random programs that write to the picture registers in the middle of lines, compared with Gambatte | No pixel differs for scrolling, window position, palettes and LCDC, on the DMG and on the CGB at both speeds, apart from the race in [Known gaps](#known-gaps) |
| Sound of random register writes, compared with Gambatte | Median difference below 0.5 dB |

## Structure

The CPU calls the bus for each machine cycle, and the bus runs everything else for that time.

```
GbSystem (system.rs)            mounts, input, save states, debugger
  └── CpuLr35902 (emu_core)     every machine cycle is one call to the bus
      └── Bus (bus.rs)          memory map, interrupts, OAM DMA, VRAM DMA, speed switch
          ├── Ppu (ppu.rs)      picture, dot by dot: fetcher, pixel queues, window, sprites
          ├── Apu (apu.rs)      four channels, clocked by the divider; both models
          ├── Timer (timer.rs)  the 16-bit divider and TIMA with its reload delay
          ├── Serial (serial.rs) serial port with nothing connected
          └── Cartridge (cartridge/)
```

- **`ppu.rs`** has the timing of each model as constants with explanations. Registers written during a line take effect at the dot they do on the console, and the length of mode 3 follows from what the fetcher does.
- **`apu.rs`** catches up when a register is touched or samples are taken, so it costs little.
- **`boot.rs`** sets the state that the boot ROM leaves, including the colours the CGB gives to games for the first Game Boy. A real boot ROM can be mounted instead.
- **`cartridge/`** has the bank controllers.

### Cartridges

| Controller | Remarks |
|------------|---------|
| None, MBC1, MBC2, MBC3, MBC5 | MBC1 also as a multicart, MBC3 with clock |
| MBC5 with rumble | The gamepad shakes |
| MBC7 | Tilt sensor and EEPROM |
| MMM01, HuC1, HuC3 | HuC3 with clock; no infrared light arrives |
| Game Boy Camera | The sensor sees a pattern |
| Rocket Games, Sachen | Unlicensed; they do not start with a real boot ROM, whose check of the logo they evade by counting |

Save RAM is written in the common `.sav` format, with the clock after it. The clock keeps running while the emulator is closed.

## Using it

```rust
use emu_core::System;
use emu_gb::{buttons, GbSystem, Model};

let mut gb = GbSystem::new();
gb.set_model(Some(Model::Cgb)); // None: chosen from the cartridge
gb.mount("Cartridge", &std::fs::read("game.gb")?)?;
gb.set_buttons(buttons::START);
let frame = gb.step_frame()?;
```

## Testing

```bash
cargo test -p emu_gb

# Test ROMs that tell their result (Mooneye, blargg); not included
cargo run --release -p emu_gb --example testbench -- --model cgb path/to/roms

# Run a ROM without a window and save pictures
cargo run --release -p emu_gb --example run
```

The tests use `test_roms/gb/test.gb`, `test_roms/gbc/test.gbc` and small programs built in the tests.

## Known gaps

- Controllers MBC6 and TAMA5 (one game each, or nearly)
- Link cable, infrared port, printer
- Super Game Boy, Game Boy Pocket and the differences between revisions
- DMG: turning the window or the sprites off or on in the very dot after the window starts

## References

- [Pan Docs](https://gbdev.io/pandocs/)
- [LR35902 reference](../../../docs/src/references/lr35902.md)
- [User Manual](https://hemulator.56k.guru/user/systems/game-boy/)

# CHIP-8

The CHIP-8 family: an interpreted language of the 1970s for games on
microcomputers with a hexadecimal keypad, and the interpreters that followed it.

## Current Status

| Interpreter | Display | Notes |
|---|---|---|
| CHIP-8 (COSMAC VIP) | 64x32 | Waits for the next frame after each sprite, logic clears VF |
| CHIP-8 (modern) | 64x32 | Without those two, as most emulators run it |
| CHIP-8 Hires | 64x64 | The two-page interpreter of the COSMAC VIP |
| CHIP-48 | 64x32 | On the HP48 calculator |
| SUPER-CHIP 1.1 | 64x32, 128x64 | As on the HP48 calculator |
| SUPER-CHIP | 64x32, 128x64 | As most emulators run it |
| XO-CHIP | 64x32, 128x64 | Four colors, 64 KB, sampled sound |

Not supported: Mega-CHIP (`mount` returns an error), CHIP-8X, and machine code
in programs (0NNN).

SUPER-CHIP 1.1 draws both resolutions in one picture, as on the calculator. In the
low one it scrolls by half pixels, and the picture stays when the resolution changes.

## Which interpreter?

The interpreters do different things for the same instruction (`Quirks` in
`variant.rs`), and programs carry no information about what they were written for.
`detect.rs` finds out:

1. Known programs are looked up by their SHA-1 in `programs.txt`, which
   `tools/import_database.py` makes from the
   [CHIP-8 database](https://github.com/chip-8/chip-8-database) (MIT license). It
   also has their speed, and which keys they use like a gamepad.
2. Of others, the code is followed from the start, and the extensions it uses
   tell the interpreter.
3. If a running program uses an extension that was not found that way, the
   interpreter is replaced by one that has it.

`Chip8System::new_with_mode` and `set_mode` choose the interpreter instead, and
`set_speed` the number of instructions per frame.

```rust
use emu_chip8::Chip8System;
use emu_core::System;

let mut system = Chip8System::new();
system.mount("Program", &std::fs::read("program.ch8")?)?;
let frame = system.step_frame()?;
let sound = system.get_audio_samples(735); // 44.1 kHz
```

## Files

- `cpu.rs`: the instructions
- `variant.rs`: the interpreters and their quirks
- `detect.rs`, `programs.txt`: which one a program needs
- `display.rs`: two planes of one bit per pixel, sprites and scrolling
- `sound.rs`: the beep, and the 128 one-bit samples of XO-CHIP
- `debugger.rs`: registers, memory and disassembly for the inspector

## Tests

Unit tests cover the instructions, the quirks, detection, save states, reset and
random programs. The interpreters also pass
[Timendus' test suite](https://github.com/Timendus/chip8-test-suite) (CHIP-8, both
SUPER-CHIPs and XO-CHIP), which is not in this repository because of its license.

## References

- [CHIP-8 variant opcode table](https://chip8.gulrak.net/)
- [CHIP-8 database](https://chip-8.github.io/database/)
- [XO-CHIP specification](https://johnearnest.github.io/Octo/docs/XO-ChipSpecification.html)
- [Mastering SuperChip](https://johnearnest.github.io/Octo/docs/SuperChip.html)
- [Guide to making a CHIP-8 emulator](https://tobiasvl.github.io/blog/write-a-chip-8-emulator/)

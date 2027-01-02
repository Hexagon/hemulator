# Starling-16

A 16-bit console that never existed, made up from real chips of its time. Its Dream Machine revision combines a 14.32 MHz 68000, 512 KiB RAM, SuperGrafx video, GSU-1 graphics acceleration and SPC700/S-DSP plus HuC6280 PSG audio.

**Preview**: the machine, its language and its formats can still change, and games made now may need changes.

Games, the guides for making them, and the hardware are in a [repository of their own](https://github.com/Oliodh/Starling) with the site [starling.56k.guru](https://starling.56k.guru):
- [Games](https://starling.56k.guru/games/)
- [Make a game](https://starling.56k.guru/guides/starling-16-first-game/)
- [The language](https://starling.56k.guru/guides/starling-16-lua/)
- [The hardware, its memory map, and games in C](https://starling.56k.guru/guides/starling-16-machine/)

How to use the console in Hemulator is on its [page](../../../docs/src/user/systems/starling-16.md).

This page is about the code.

## Parts

| Part | Where |
|---|---|
| Machine, mounts and save states | `src/system.rs` |
| Memory map | `src/bus.rs` |
| Processor and chips | `emu_core`: 68000, HuC6270, HuC6202, HuC6260, sound of the HuC6280, Super FX GSU-1, SPC700/S-DSP, 24C65 |
| Compiler for games in Lua | `src/compiler/` |
| The library that every game calls | `src/library/`, in the same language |
| Start screen, without a cartridge | `src/start.s16` |
| Files for games in C | `src/kit/`, `src/compiler/kit.rs` |
| Command line program `starling` | `src/bin/starling.rs` |
| Programs of the guides, for the tests | `examples/` |

## The Compiler

A text file goes through these steps:

1. `cart.rs` separates the program from the pictures, maps, tunes and waves.
2. `lexer.rs` and `parser.rs` make a tree of it (`ast.rs`).
3. `types.rs` finds the type of every variable. There are no types at run time.
4. `codegen.rs` makes 68000 code, and `asm.rs` its bytes.
5. `start.rs` has the start of the ROM and the handlers of exceptions.

The library is compiled the same way, once, and is in every ROM. `layout.rs` has all the addresses that both sides know. `builtins.rs` has the functions of the library with their parameters. A new one goes there, into `src/library/` and into the [guide](https://github.com/Oliodh/Starling/blob/main/docs/src/guides/starling-16-lua.md) in the other repository. A change of the language or the hardware belongs there too.

If a file has a mistake, the machine gets a ROM that shows the message, so the console itself never needs to know about files in Lua.

## Dream geometry and interrupts

The Lua/C SDK includes a clipped integer `triangle`, fixed-point point rotation
(`rotate`, `rotate_x`, `rotate_y`), and a composable native GSU canvas
(`gsu_clear`, `gsu_triangle`, `gsu_present`). The 256×192 canvas occupies the first
24 KiB of GSU RAM; native code is emitted above $8000. The host generates clipped
scanline endpoints; the GSU executes PLOT/LOOP for every filled pixel. Tiles are
uploaded through the real VDC bus. This is not a measured real-time 3D renderer.
The pure CPU triangle draws directly into the normal drawing layer.

Game header hooks `irq2()` and `irq3()` run in the normal game loop when their
16-bit event counts change, coalescing multiple interrupts. C can additionally
install an immediate RTS callback via `irq_native(level, handler)` (NULL removes
it); the trampoline saves all registers and acknowledges the GSU first.
Only level 2 (reserved cartridge expansion) and level 3 (GSU) are available.
Native callbacks must be short, avoid reentrant library functions, and acknowledge
an expansion device themselves. The video interrupts are unchanged.

## Tests

`cargo test -p emu_starling`. The tests also run every program in `examples/`.

The ordinary suite does not require an external C compiler. To build and run the
generated starter kit and an IRQ/geometry ROM with GCC for the 68000:

```sh
STARLING_CROSS=m68k-linux-gnu- cargo test -p emu_starling --lib dream_c_kit -- --ignored
```

Use `STARLING_CROSS=m68k-elf-` for a bare-metal toolchain. The test invokes make,
mounts the actual resulting ROMs, and validates pixels and EEPROM results.

## Limitations

- The machine has not been built, and nothing here has run on real chips. The GSU has no cartridge ROM bus on Starling: programs and data are uploaded to its 64 KiB private RAM. Cartridge expansion address space and IRQ2 are reserved; no expansion chips are registered yet. The SNES mouse interface is represented by latched signed deltas and two buttons, rather than a serial wire model.
- The processor runs a whole instruction at a time; ordinary accesses take four CPU clocks (six master ticks). VDC waits retain their timing. GSU tile transfer uses real 68000 bus accesses; there is no host-side accelerated renderer.

## Sources

See the references for the [68000](../../../docs/src/references/68000.md), [HuC6270](../../../docs/src/references/huc6270.md) and [HuC6280](../../../docs/src/references/huc6280.md). The compiler and the library were written for Hemulator. The Dream Machine proposal is in [Starling #1](https://github.com/Oliodh/Starling/issues/1#issuecomment-8232445053). The GSU implementation previously lived in the SNES crate and follows the already credited ISC-licensed ares GSU; no third-party code or data was added. The sound driver is original and uses the existing documented [SPC700 IPL protocol](../../../docs/src/references/spc700-ipl-protocol.md).

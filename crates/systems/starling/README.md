# Starling-16

A 16-bit console that never existed, made up from real chips of its time. Hemulator is the first emulator that runs it.

**The console and its documentation have a repository of their own, [Oliodh/Starling](https://github.com/Oliodh/Starling)**, with the site [starling.56k.guru](https://starling.56k.guru):
- [The console](https://starling.56k.guru/console/)
- [Make a game](https://starling.56k.guru/guides/)
- [The language](https://starling.56k.guru/guides/starling-16-lua/)
- [The hardware and its memory map](https://starling.56k.guru/specification/)

Issues about the console, its language or its documentation go there. The site of Hemulator only has a [short page](../../../docs/src/user/systems/starling-16.md).

This page is about the code.

## Parts

| Part | Where |
|---|---|
| Machine, mounts and save states | `src/system.rs` |
| Memory map | `src/bus.rs` |
| Processor and chips | `emu_core`: 68000, HuC6270, HuC6202, HuC6260, sound of the HuC6280, 24C65 |
| Compiler for games in Lua | `src/compiler/` |
| The library that every game calls | `src/library/`, in the same language |
| Built-in menu and games | `src/games/` |
| Files for games in C | `src/kit/`, `src/compiler/kit.rs` |
| Command line program `starling` | `src/bin/starling.rs` |
| Games of the guide, and the programs of the language reference | `examples/`, `examples/reference/` |

## The Compiler

A text file goes through these steps:

1. `cart.rs` separates the program from the pictures, maps, tunes and waves.
2. `lexer.rs` and `parser.rs` make a tree of it (`ast.rs`).
3. `types.rs` finds the type of every variable. There are no types at run time.
4. `codegen.rs` makes 68000 code, and `asm.rs` its bytes.
5. `start.rs` has the start of the ROM and the handlers of exceptions.

The library is compiled the same way, once, and is in every ROM. `layout.rs` has all the addresses that both sides know. `builtins.rs` has the functions of the library with their parameters. A new one goes there, into `src/library/`, and into the [language reference](https://github.com/Oliodh/Starling/blob/main/docs/src/guides/starling-16-lua.md) in the other repository.

If a file has a mistake, the machine gets a ROM that shows the message, so the console itself never needs to know about files in Lua.

## Tests

`cargo test -p emu_starling`. The tests also run every program in `examples/`, and the built-in games with random buttons.

The C project is not compiled by a test, since that needs GCC for the 68000.

## Limitations

- The machine has not been built, and nothing here has run on real chips.
- The processor runs a whole instruction at a time, and accesses always take four clocks.

## Sources

See the references for the [68000](../../../docs/src/references/68000.md), [HuC6270](../../../docs/src/references/huc6270.md) and [HuC6280](../../../docs/src/references/huc6280.md). The compiler, the library and the games were written for Hemulator.

# Built-in 5200 OS

`altirra_5200_os.rom` is the 2 KB 5200 OS ROM replacement from the Altirra
emulator. It is a clean implementation, not the original Atari ROM, and is used
when no BIOS is mounted.

> Altirra - Atari 800/800XL emulator
> 5200 OS ROM replacement
> Copyright (C) 2008-2018 Avery Lee
>
> Copying and distribution of this file, with or without modification, are
> permitted in any medium without royalty provided the copyright notice and
> this notice are preserved. This file is offered as-is, without any warranty.

## Changes

Homebrew conversions of Atari 400/800 games often copy the routine that shows
the title screen out of the original ROM ($FD58-$FEA8) and call the copy, with
the end patched to return. The replacement ROM has other code there, so these
games crashed. Seven bytes of code were moved so that $FD58 holds an `RTS`: the
title screen is skipped and the game starts.

| Address | Original | Now |
|---------|----------|-----|
| $FD52 | `LDA #$F8`, `STA $D409`, `LDX #$0B` | `JMP $FEB0`, `$FF` x 3, `RTS` |
| $FEB0 | unused | `LDA #$F8`, `STA $D409`, `LDX #$0B`, `JMP $FD59` |

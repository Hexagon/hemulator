---
title: "Atari 5200"
seo_title: "Atari 5200 Emulator, No BIOS Needed (Windows and Linux)"
description: "Play Atari 5200 games on Windows and Linux without a BIOS file. Cycle-accurate, with analog sticks, keypads, 4 players and save states."
parent: "Guides"
nav_order: 2
---

# Atari 5200 Emulator Without a BIOS File

Hemulator emulates the Atari 5200 SuperSystem on Windows and Linux. Open a cartridge image and it starts: a free replacement for the console's BIOS, from the Altirra emulator, is built in.

![The homebrew game Curse of the Lost Miner in Hemulator](/img/atari-5200-curse-of-the-lost-miner.png)

## Start a Game

1. [Download Hemulator](../download.md) and start it.
2. Press **Ctrl+O** and choose a cartridge image: `.a52`, `.bin` or `.car`.
3. Press **Enter** (Start). Many games also want a key on the keypad, for example to choose the number of players.

Hemulator comes without games. Use dumps of your own cartridges, or homebrew.

## Controls

The 5200 controller has an analog stick, two fire buttons and a keypad:

| Atari 5200 | Keyboard | Gamepad |
|------------|----------|---------|
| Stick | Arrow keys | Left stick (analog) or D-pad |
| Bottom / top fire | Z / X | A / B |
| Start / Pause / Reset | Enter / Left Shift / S | Start / Back / - |
| Keypad 0-9 | Number row | X = 1, Y = 2 |
| Keypad `*` / `#` | `-` / `=` | LB / RB |

Games read how far the stick is moved, so a gamepad with an analog stick is closest to the original. Everything can be changed under **View → Input Configuration**, and up to four players can join.

## Accuracy

- All 47 tests in the Acid5200 hardware test suite pass.
- 69 commercial cartridges, 29 prototypes and 117 homebrew games and hacks were started and run with scripted input. All of them start, and the commercial games look the same as in the atari800 emulator apart from random events.
- The CPU, ANTIC, GTIA and POKEY are emulated cycle by cycle, so effects that change colors or graphics in the middle of a line work.

The games have not been played from start to finish. The trackball is not emulated; games that use it can be played with an analog stick.

## Questions

**Can I use an original BIOS?** Yes. Mount the 2 KB file under **View → Mount Points**.

**My file is called .bin or .rom.** It is recognized by its contents. If it still opens as another system, start with `hemu --system atari5200 game.bin`.

**Does it run Atari 400/800 games?** No. The computers have the same chips, but another memory layout and operating system.

More details: [Atari 5200 in Supported Systems](../user/systems.md#atari-5200).

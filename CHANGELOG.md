# Changelog

All notable changes to Hemulator are documented here. This file is updated automatically by the release workflow.

## [v0.0.39-10](https://github.com/Hexagon/hemulator/releases/tag/v0.0.39-10) - 2026-01-20

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.39-9...v0.0.39-10

## [v0.0.39-9](https://github.com/Hexagon/hemulator/releases/tag/v0.0.39-9) - 2026-01-19

### What's Changed

* Game Boy: STAT interrupt blocking, boot ROM integration, and cycle-accurate rendering evaluation by @Copilot in https://github.com/Hexagon/hemulator/pull/525

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.39-8...v0.0.39-9

## [v0.0.39-8](https://github.com/Hexagon/hemulator/releases/tag/v0.0.39-8) - 2026-01-19

### What's Changed

* Implement SNES mosaic effect and verify hardware multiply/divide by @Copilot in https://github.com/Hexagon/hemulator/pull/523
* Expose paddle controller API and document exotic banking scheme support by @Copilot in https://github.com/Hexagon/hemulator/pull/524

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.39-7...v0.0.39-8

## [v0.0.39-7](https://github.com/Hexagon/hemulator/releases/tag/v0.0.39-7) - 2026-01-19

### What's Changed
* Investigation: SNES SimCity rendering issue - no code changes required by @Copilot in https://github.com/Hexagon/hemulator/pull/522

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.39-6...v0.0.39-7

## [v0.0.39-6](https://github.com/Hexagon/hemulator/releases/tag/v0.0.39-6) - 2026-01-19

### What's Changed
* Fix SNES 16x16 tile rendering and 65C816 CPU instruction bugs by @Copilot in https://github.com/Hexagon/hemulator/pull/520

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.039-5...v0.0.39-6

## [v0.0.39-4](https://github.com/Hexagon/hemulator/releases/tag/v0.0.39-4) - 2026-01-19

### What's Changed
* Fix TMS9918A display blank bit - tiles rendered when display blanked by @Copilot in https://github.com/Hexagon/hemulator/pull/516

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.39-3...v0.0.39-4

## [v0.039-5](https://github.com/Hexagon/hemulator/releases/tag/v0.039-5) - 2026-01-19

### What's Changed
* Fix TMS9918A and SMS VDP display blank bit semantics by @Copilot in https://github.com/Hexagon/hemulator/pull/518

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.39-4...v0.039-5

## [v0.0.39.1](https://github.com/Hexagon/hemulator/releases/tag/v0.0.39.1) - 2026-01-18

### What's Changed
* Update system status: Mark SMS and ColecoVision as "In Development", SG-1000 as "Experimental" by @Copilot in https://github.com/Hexagon/hemulator/pull/510
* Fix TMS9918A sprite rendering and frame buffer population by @Copilot in https://github.com/Hexagon/hemulator/pull/512
* Add ColecoVision controller mappings for Player 1 and Player 2 by @Copilot in https://github.com/Hexagon/hemulator/pull/513

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.38...v0.0.39.1

## [v0.0.39-3](https://github.com/Hexagon/hemulator/releases/tag/v0.0.39-3) - 2026-01-18

### What's Changed

* Add optional BIOS mount point for SMS system by @Copilot in https://github.com/Hexagon/hemulator/pull/515

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.39-2...v0.0.39-3

## [v0.0.39-2](https://github.com/Hexagon/hemulator/releases/tag/v0.0.39-2) - 2026-01-18

### What's Changed
* Fix ColecoVision Player 2 keypad conflicts and TMS9918A sprite transparency by @Copilot in https://github.com/Hexagon/hemulator/pull/514

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.39.1...v0.0.39-2

## [v0.0.39-0](https://github.com/Hexagon/hemulator/releases/tag/v0.0.39-0) - 2026-01-18

### What's Changed
* Update system status: Mark SMS and ColecoVision as "In Development", SG-1000 as "Experimental" by @Copilot in https://github.com/Hexagon/hemulator/pull/510
* Fix TMS9918A sprite rendering and frame buffer population by @Copilot in https://github.com/Hexagon/hemulator/pull/512

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.38...v0.0.39-0

## [v0.0.38](https://github.com/Hexagon/hemulator/releases/tag/v0.0.38) - 2026-01-18

### What's Changed

* Fix SNES window masking and implement color clipping by @Copilot in https://github.com/Hexagon/hemulator/pull/496
* Add sprite priority rotation and direct color mode to SNES PPU by @Copilot in https://github.com/Hexagon/hemulator/pull/495
* Add transparency documentation reference to SNES implementation by @Copilot in https://github.com/Hexagon/hemulator/pull/497
* [WIP] Review SNES SA1 register documentation by @Copilot in https://github.com/Hexagon/hemulator/pull/499
* Document and fix SNES hardware timing to match superfamicom.org/timing specification by @Copilot in https://github.com/Hexagon/hemulator/pull/498
* Fix DMA/HDMA transfer modes 2 and 4, add wiki.superfamicom.org reference by @Copilot in https://github.com/Hexagon/hemulator/pull/500
* Fix SPC700 control register port clearing and document implementation status by @Copilot in https://github.com/Hexagon/hemulator/pull/501
* Add SNES tilemap viewer with visible window highlighting to inspector by @Copilot in https://github.com/Hexagon/hemulator/pull/502
* Add comprehensive SNES hardware edge case documentation and test coverage by @Copilot in https://github.com/Hexagon/hemulator/pull/504
* Implement complete S-DSP audio synthesis with BRR sample playback for SNES by @Copilot in https://github.com/Hexagon/hemulator/pull/503
* UI cleanup + add todo by @Hexagon in https://github.com/Hexagon/hemulator/pull/506

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.37...v0.0.38

## [v0.0.37](https://github.com/Hexagon/hemulator/releases/tag/v0.0.37) - 2026-01-17

### What's Changed

* SNES Color math fixes
* Implement hardware-accurate OAM/VRAM access restrictions for GBC by @Copilot in https://github.com/Hexagon/hemulator/pull/479
* Add missing file extensions to Getting Started documentation by @Copilot in https://github.com/Hexagon/hemulator/pull/494

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.36...v0.0.37

## [v0.0.36](https://github.com/Hexagon/hemulator/releases/tag/v0.0.36) - 2026-01-17

### What's Changed
* Fix SNES BG layer character size handling for 16x16 tiles by @Copilot in https://github.com/Hexagon/hemulator/pull/490
* Fix Bad Dudes gray screen from corrupted iNES headers by @Copilot in https://github.com/Hexagon/hemulator/pull/491
* Fix NES PPU sprite overflow hardware bug implementation by @Copilot in https://github.com/Hexagon/hemulator/pull/492

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.35...v0.0.36

## [v0.0.35](https://github.com/Hexagon/hemulator/releases/tag/v0.0.35) - 2026-01-17

### What's Changed
* Add XYLR button mappings to controls documentation by @Copilot in https://github.com/Hexagon/hemulator/pull/481
* Add SNES cartridge inspector support by @Copilot in https://github.com/Hexagon/hemulator/pull/480
* Update documentation: reorder navigation, replace deprecated F-keys with menu options, remove duplicate docs, streamline README by @Copilot in https://github.com/Hexagon/hemulator/pull/482
* Remove System-Specific Documentation section with broken links by @Copilot in https://github.com/Hexagon/hemulator/pull/483
* Fix SNES color conversion and sprite tile ordering by @Copilot in https://github.com/Hexagon/hemulator/pull/488

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.34...v0.0.35

## [v0.0.34](https://github.com/Hexagon/hemulator/releases/tag/v0.0.34) - 2026-01-16

### What's Changed

* Fix unimplemented tile decoders and improve TODO documentation by @Copilot in https://github.com/Hexagon/hemulator/pull/470
* Review PR #467: Add save state support and document DSP-1 limitations by @Copilot in https://github.com/Hexagon/hemulator/pull/469
* Fix N64 viewport Y-axis transformation in RSP HLE by @Copilot in https://github.com/Hexagon/hemulator/pull/473
* Complete SNES color math implementation with sub-screen blending and window clipping by @Copilot in https://github.com/Hexagon/hemulator/pull/472
* Implement SuperFX graphics coprocessor by @Copilot in https://github.com/Hexagon/hemulator/pull/471
* Add default key mappings for X, Y, L, R buttons by @Copilot in https://github.com/Hexagon/hemulator/pull/474
* Restructure system selection workflow and menu organization by @Copilot in https://github.com/Hexagon/hemulator/pull/475
* Fix critical SNES VRAM and sprite rendering hardware bugs by @Copilot in https://github.com/Hexagon/hemulator/pull/478
* Fix NES PPU VBlank and sprite 0 hit timing for hardware accuracy (NTSC/PAL) by @Copilot in https://github.com/Hexagon/hemulator/pull/477

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.33...v0.0.34

## [v0.0.33](https://github.com/Hexagon/hemulator/releases/tag/v0.0.33) - 2026-01-15

### What's Changed
* Fix: Allow saving projects after system creation without ROM by @Copilot in https://github.com/Hexagon/hemulator/pull/466
* Add page crossing cycle penalties to 6502 CPU by @Copilot in https://github.com/Hexagon/hemulator/pull/458
* Add DSP-1 coprocessor support and enhancement chip framework for SNES by @Copilot in https://github.com/Hexagon/hemulator/pull/467

**Full Changelog**: https://github.com/Hexagon/hemulator/compare/v0.0.32...v0.0.33

---
title: "Emulation Methods"
seo_title: "How Hemulator Emulates Each System: LLE, HLE, JIT"
description: "Which parts of each system Hemulator emulates at low level (LLE), high level (HLE) or not yet, and where it uses a JIT recompiler."
parent: "Supported Systems"
nav_order: 21
---

# Emulation Methods

How each system is emulated. **LLE** (low-level): the hardware is modelled and the original code and firmware run on it. **HLE** (high-level): the emulator implements a component's behaviour or firmware itself. **Stub**: not emulated yet. **Interpreter / JIT**: how guest code is executed (JIT recompiles hot code to native code). **Virtual**: the processor of your computer runs the code, in a virtual machine. The GUI shows the same information for the running system in the status bar (hover for details) and under **View → Metrics**.

| System | CPU execution | Emulated at low level | High level / not yet emulated |
|--------|---------------|-----------------------|-------------------------------|
| **NES** | Interpreter | 2A03 CPU (cycle-accurate), PPU, APU, mappers | – |
| **Game Boy / Game Boy Color** | Interpreter | LR35902, PPU (dot by dot), APU, timer, DMA, bank controllers | HLE boot ROM (sets the state after it, no logo) unless a real one is mounted |
| **GBA** | Interpreter | ARM7TDMI, PPU, APU, DMA | HLE BIOS (SWI calls implemented by the emulator) |
| **Nintendo DS** | Interpreter | ARM946E-S (ARMv5TE, CP15) and ARM7TDMI, 2D and 3D engines, sound, IPC, timers, DMA, cartridge bus, save chip, touch screen | HLE BIOS (GBA SWI calls); cartridges start without the BIOS or firmware |
| **CHIP-8** | Interpreter | CHIP-8 VM (no real hardware) | – |
| **Starling-16** | Interpreter | 68000 (instruction level), two HuC6270 with HuC6202 and HuC6260, sound generator of the HuC6280, pads, EEPROM | – |
| **SMS / Game Gear** | Interpreter | Z80, VDP, SN76489, YM2413 (Master System) | Real BIOS optional; built-in HLE BIOS otherwise |
| **Game & Watch** | Interpreter | SM500, SM5A, SM510, SM511 or SM512 with divider, buzzer or melody generator; LCD segments | – |
| **ColecoVision** | Interpreter | Z80, TMS9918A, SN76489, real BIOS (required) | – |
| **SG-1000 / SC-3000** | Interpreter | Z80, TMS9918A, SN76489AN, 8255 PPI (SC-3000) | – |
| **MSX / MSX2** | Interpreter | Z80A, TMS9918A or V9938 (with its commands), AY-3-8910 or YM2149, 8255 PPI, RP5C01 clock, cartridge mappers, Konami SCC, cassette, YM2413, WD2793 disk interface; built-in C-BIOS and zerobas or a real BIOS | – |
| **Atari 2600** | Interpreter | 6507, TIA, RIOT (cycle-accurate), cartridge hardware incl. DPC and the ARM7TDMI of DPC+/CDF | HLE Supercharger BIOS (loads are instant) and DPC+/CDF driver |
| **Atari 5200** | Interpreter | 6502C, ANTIC, GTIA, POKEY (cycle-accurate), BIOS (built-in Altirra replacement ROM or a real one) | – |
| **Atari 400/800, XL, XE** | Interpreter | 6502C, ANTIC, GTIA, POKEY (cycle-accurate), 6520 PIA, serial bus, OS (built-in AltirraOS or a real one) | Disk drives (commands of the drive; sectors at once unless turned off), loader for programs |
| **Atari 7800** | Interpreter | 6502C, MARIA, TIA sound, RIOT, POKEY on cartridges, real BIOS (optional) | Without a BIOS, cartridges start at once |
| **C64** | Interpreter | 6510, VIC-II, SID, CIAs (cycle-accurate), 1541 with its own 6502, real KERNAL, BASIC and character ROMs (required) | HLE disk loading (first program only) without a 1541 ROM |
| **Mega Drive** | Interpreter | 68000 (with prefetch), Z80, VDP (each memory access in its slot), YM2612, SN76489, SVP, pads with three and six buttons | – |
| **Saturn** | Interpreter | Two SH-2, SCU with DMA and DSP, VDP1, VDP2, 68EC000, SCSP with its DSP, real BIOS (optional) | HLE CD block and SMPC (command-level models of their firmware); HLE BIOS that starts the disc directly unless a real one is mounted |
| **PC Engine** | Interpreter | HuC6280 with its sound generator, HuC6270 and HuC6260 (dot by dot), HuC6202 (SuperGrafx), backup memory, pads, multitap, mouse and Memory Base 128, MSM5205 and registers of the CD-ROM units | CD-ROM drive (commands) |
| **SNES** | Interpreter | 65C816, PPU, SPC700, S-DSP, Super FX (GSU), SA-1, S-DD1 | HLE: DSP-1 |
| **N64** | JIT for CPU and RSP (Cranelift, x86-64/AArch64), interpreter on other hosts | VR4300, RSP running game microcode, pixel-accurate RDP, VI, AI | HLE PIF boot (IPL1/IPL2); the cartridge's IPL3 runs |
| **PS1** | Interpreter | R3000A, GTE, GPU, SPU, MDEC, real BIOS (required for discs) | HLE CD-ROM controller (command-level model of its firmware) |
| **PC/DOS** | JIT on the 386 and later (hot blocks of common instructions are recompiled with Cranelift on x86-64/AArch64, the rest is interpreted), interpreter on older processors; or a virtual machine for the Pentium and later on 64-bit Windows and Linux (x86-64) | 8086 to Pentium III and AMD K6-2, x87, MDA/Hercules/CGA/EGA/EXEGA-II/VGA/SVGA (Cirrus GD5446)/Voodoo3/GeForce 3, 3dfx Voodoo and Voodoo2, chipset (PIC, PIT, DMA, FDC, KBC, RTC, PCI), IDE with an ATAPI CD-ROM drive, Sound Blaster 16 with OPL3 and a General MIDI synthesizer, Ensoniq AudioPCI, Gravis UltraSound, Roland MPU-401, game port, NE2000, RTL8029 and RTL8139 network cards, USB controller, parallel port | HLE BIOS and video BIOS (a real BIOS ROM can be mounted), built-in XMS/DPMI host, modem (its commands and sounds) with a built-in internet provider, router behind the network cards, printer |
| **PC (64-bit)** | Virtual: a virtual machine with several cores (Windows Hypervisor Platform or KVM) | NVMe disk, USB (xHCI) with keyboard, pointer and DVD drive, I/O APIC, timer, clock, ACPI power management, serial port, network card (Intel 82574L); UEFI (EDK2) | Plain picture in the memory. No sound or 3D |

# PC Emulation - IBM PC/XT

This crate implements IBM PC/XT emulation for the Hemulator project.

**For overall architecture**, see [ARCHITECTURE.md](../../../ARCHITECTURE.md)

## Current Status

The PC emulator is **functional**: DOS and Windows run, with known gaps. MS-DOS 6.22 installs and boots from hard disk, FreeDOS boots, Windows 3.1 runs in standard mode (`WIN /S`) and 386 enhanced mode (`WIN /3`: Program Manager, full-screen MS-DOS Prompt) and Small Linux 0.8.1 boots to a shell. EMM386 runs DOS in virtual-8086 mode. Windows 95 OSR2 installs from a hard-disk copy of the WIN95 folder and boots to the desktop. Swedish and other national keyboard layouts work through the guest's KEYB. Sound comes from the PC speaker and a Sound Blaster 16.

### What Works

- ✅ **CPU (8086)** - Complete instruction set from `emu_core::cpu_8086`
- ✅ **CPU Model Selection** - 8086, 8088, 80186, 80188, 80286 and 80386 (protected mode, paging, virtual-8086 mode, task switching). 486, Pentium, Pentium II, Pentium III and AMD K6-2 models can be selected too: the 386 core with the clock counts of those processors and the added integer instructions (XADD, CMPXCHG, BSWAP, CPUID, RDTSC, CMPXCHG8B, and CMOVcc, SYSENTER, FXSAVE, 4 MB pages, global pages and 64-bit page table entries on the Pentium II, SSE on the Pentium III, and 3DNow!, SYSCALL and global pages on the K6-2)
- ✅ **Fast execution on the 386 and later** - `Cpu8086::run` (`emu_core` `cpu_8086/fast/`) decodes instructions in RAM once into blocks and executes them until the memory is written. Instructions it does not handle go to `Cpu8086::step`, the same core instruction by instruction. The devices get their time in steps of 10 µs, or when their ports are used. On x86-64 and AArch64 hosts, blocks that run often and mostly consist of common instructions (moves, arithmetic, the stack and jumps, on registers and RAM) are compiled to native code with Cranelift (`fast/jit.rs`), with the same results and timing; `HEMU_X86_JIT=0` in the environment turns that off
- ✅ **x87 FPU** - `emu_core::x87` in the 486DX and Pentium models: all 387 instructions with 80-bit results, precision and rounding control, masked and unmasked exceptions (#MF, or IRQ 13 with port F0h). Tests compare it bit for bit with the FPU of an Intel host. `Cpu8086::run` uses the host's own floating point for common instructions when the result and the exceptions are the same (`x87/host.rs`). MMX on the Pentium MMX shares its registers
- ✅ **Memory** - 640KB conventional plus configurable extended memory (up to 256 MB, 1 GB on the 440BX), 128KB VRAM, 256KB ROM
- ✅ **BIOS** - Minimal custom BIOS built from assembly
- ✅ **Another BIOS** - A file in the slot `BIOS` replaces the built-in one, see [External BIOS](#external-bios)
- ✅ **PIT (8254)** - Complete 8254 from `emu_core::pit_8254`: modes 0-5, BCD, counter latch, read-back of count and status, GATE inputs (counter 2 gate = port 61h bit 0), IRQ 0 on OUT0
- ✅ **Video Adapters** - MDA, Hercules, CGA, EGA, Eizo EXEGA-II, VGA, SVGA (Cirrus Logic GD5446), 3dfx Voodoo3 and NVIDIA GeForce 3 with their registers and memory
- ✅ **3D card** - 3dfx Voodoo Graphics or Voodoo2 (`emu_core::voodoo`) on the PCI bus, option `accelerator`
- ✅ **INT 10h Video BIOS** - Extensive implementation with teletype, cursor control, scrolling, read/write char/attr; all standard BIOS modes (text 00h-03h/07h, CGA 04h-06h, EGA/VGA 0Dh-12h, 13h), and VESA BIOS extensions 2.0 with the SVGA, the Voodoo3 and the GeForce 3
- ✅ **PCI** - `emu_core::pci` with configuration mechanism 1 and the PCI BIOS (INT 1Ah AH=B1h) on the 486 and later: host bridge, PIIX3 with its IDE function (the 420ZX has the 82378ZB, without one), the SVGA adapter, the Voodoo3 or the GeForce 3, and the 3D card
- ✅ **Disk Controller** - Full INT 13h disk I/O (read, write, get params, reset)
- ✅ **Boot Sector Loading** - Loads from floppy/hard drive with boot priority
- ✅ **Keyboard** - Host keys by physical position as MF-II set-1 scan codes (all 102/105 keys incl. ISO `<>`, keypad, cursor block, F11/F12, Pause/Break, Japanese keys) through the 8042
- ✅ **INT 09h / INT 16h** - AT BIOS keyboard handler (shift/lock state in the BDA, Alt+keypad codes, Ctrl+Break, Print Screen, Ctrl+Alt+Del) and INT 16h 00h-03h, 05h, 09h, 0Ah, 10h-12h. National layouts work through the guest's KEYB (verified: FreeDOS KEYB SV gives the same result as QEMU/SeaBIOS)
- ✅ **Mount System** - Multi-slot disk image mounting with validation and GUI integration
- ✅ **Persistent Disk State** - Guest writes are tracked per drive and written back to the image file every 2 seconds, on eject, when another image is mounted, when switching system/project and on exit
- ✅ **Disk Creation** - Ready-to-use images from the GUI (View → Mount Points → **New...**) or `--create-blank-disk`: hard disks 8 MB-127 GB with MBR and an active FAT16 (up to 2 GB) or FAT32 partition, FAT12 floppies
- ✅ **Folder as a hard disk** (`shared_folder.rs`) - The second hard disk can be a folder of the host. It becomes a FAT16 volume in memory with long names (`emu_core::fat::volume`), so the guest needs no driver. Guest writes are compared with what both sides had last, and done in the folder: changed, new and renamed files, but files of the host are never deleted. A volume that does not fit together, as while the guest writes, is left alone and tried again. The disk is made again from the folder when the BIOS starts (POST), if the folder has changed. Verified with MS-DOS 7.1 (SCANDISK finds no errors) and Windows 95
- ✅ **Motherboards** (`machine.rs`, `MachineType` in the code and in projects) - IBM XT, IBM AT, 386 ISA, 420ZX, 430VX, 430TX, 440FX and 440BX decide the chips, the parts that fit and the functions of the built-in BIOS. All that differs between them is in the table `Hardware`; the bus and the BIOS ask it and never the processor. An installed system depends on what its type shows, so a new chipset is a new type. The XT has an 8255 at 60h-63h with switches, one 8259 and one 8237, resets the keyboard through port 61h and refreshes its memory with DMA channel 0, so a BIOS made for an XT passes its self-test (GLaBIOS 0.4.1). What fits is what was made for the motherboard (`fits_cpu` and so on). When a part is not offered any more, the machines that have it keep it (`keeps_cpu`), so projects from released versions open unchanged. `Unrestricted`, "Generic (no limits)", is every PC from before there were types, and must stay as it is. The tests in `machine_tests.rs` check ports and BIOS functions for each type
- ✅ **Machine Configuration** - View → Machine changes CPU model and memory size (**Apply and restart**, inserted media stays)
- ✅ **Presets** - Complete PCs (IBM XT and AT, 386, DOS gaming, Windows 3.1, 95 and 95 3D, Pentium II and III) in `crates/frontend/common/src/pc_presets.rs`, for View → Machine and the guide File → New PC
- ✅ **Diskette change line** - INT 13h AH=15h/16h report disk swaps so DOS rereads the FAT
- ✅ **Project Files** - Save/load complete PC configurations with .hemu files
- ✅ **GUI Mount Point Management** - Mount/eject disks under View → Mount Points

### Video Adapter Support

The adapters are chips in `emu_core` that know nothing of the PC BIOS:

- **MDA and Hercules** (`emu_core::mda`): text in 9x14 dots with the attributes of the MDA, and on the Hercules two pages of 720x348 dots. The picture is made line by line from the 6845. The color of the monitor (green, amber or white) is the option `monitor_color`, which changes at once and is not part of a save state. They fit the XT, AT and unrestricted machines. A program that draws on the Hercules after it has found it is in `smoke_tests.rs`, and FreeDOS starts with both. Not compared with a real card
- **CGA**: text with 40 or 80 columns and a blinking cursor, 320x200 with four colors from both palettes (and the cyan, red and white one), 640x200 with two colors. The picture is made line by line, so colors, modes and scrolling can change in the middle of it, and the 6845 can be programmed for other formats
- **EGA**: 256 KB of memory in four planes and an Enhanced Color Display: text with 14-line characters, 320x200, 640x200 and 640x350 with 16 of 64 colors, and the modes of the CGA
- **EXEGA-II**: the EGA card of Eizo from 1987 (board MB-B04), with the CS8240 chips of Chips and Technologies (`Model::Cs8240`). They are compatible with IBM's EGA, and the 82C434A adds CRTC register F9h, which doubles the lines for monitors with 400. Made from the data sheet of the chips: no manual or BIOS of the card was found, so its own BIOS, switches and clocks are not emulated, nor the monochrome and Hercules modes that the chips allow. The sale listing that names the chips says 82C434, and only the 82C434A is documented to have the register
- **VGA**: all of its BIOS modes, 256 colors among them, and modes that programs make by setting the registers
- **SVGA**: a Cirrus Logic GD5446 with 4 MB: everything the VGA does, 640x480, 800x600, 1024x768 and 1280x1024 with 256 colors, high and true color in the lower resolutions, a linear frame buffer, a hardware cursor and a blitter. Programs find its modes through the VESA BIOS extensions 2.0
- **Voodoo3**: the Avenger chip of 3dfx with 16 MB, as a PCI card (`Model::Avenger`): the VGA, modes up to 1600x1200 with 32 bits, cursor, overlay, the 2D engine and the 3D engine (`voodoo::avenger`). Its interrupt goes to the line of its slot. The option `accelerator` has no effect beside it. 3dfx's driver works in Windows 95, with Glide and Direct3D (DirectX 7); it works in Windows 98 SE too. Windows XP has its own driver, without Glide, which 3dfx's driver for Windows 2000 adds. Windows 2000 has not been tried
- **GeForce 3**: the NV20 of NVIDIA with 64 MB, as a PCI card (`Model::Nv20`): the VGA, modes up to 1600x1200 with 32 bits, cursor, command FIFO, the 2D objects and the 3D object (`vga/nv20/kelvin`: vertex programs, lighting, texture shaders and register combiners, drawn by several threads). It gets commands and pictures from the RAM as bus master (`CardRam` in `bus.rs`), and raises the interrupt that the BIOS gives it in its slot. `nouveau` of Linux 3.2 (Ubuntu 12.04, i386) runs its text console on it, on the 440FX with a Pentium II: with 8, 16 and 32 bits for each pixel, the picture is the same with acceleration and without (`nofbaccel=1`). The OpenGL driver of Mesa 8.0.4 (`nouveau_vieux_dri.so`) draws eight test scenes there without an error: depth, mipmaps, lighting, fog, blending, stencil, lines, arrays and environment maps. They look like those of Mesa's software renderer, with small differences at edges, in highlights (the driver sends an approximation) and in colors, which are interpolated with perspective here. Vertex programs are only checked with unit tests. The 32 KB PCI expansion ROM is exposed with either the built-in or an external BIOS, with the same image as PROM. The driver in Windows XP runs the desktop and all tests of DirectDraw and Direct3D 7, 8 and 9 in `dxdiag`. The command-line debug dump includes GeForce display, PCI and FIFO register snapshots to aid further diagnosis. Games, NVIDIA's drivers and X11 have not been verified
- **3dfx Voodoo Graphics or Voodoo2** beside the video adapter: full-screen 3D for Glide and Direct3D programs. 3dfx's drivers for DOS and Windows 95 work. While the card has the monitor (`fbiInit0` bit 0), `PcBus::render` takes the picture from it
- Light pens are not emulated, nor two video adapters at once

The adapters draw on the CPU. The frontend scales and filters the picture on the GPU.

### Font Support

The PC emulator includes the public domain fonts of the VGA BIOS of QEMU and Bochs, which look like IBM's:

- **8x8 font**: CGA text, and graphics modes with 200 lines (256 characters)
- **8x14 font**: MDA and Hercules text, EGA text modes and 640x350 (256 characters)
- **8x16 font**: VGA text modes and 640x480 (256 characters)

All fonts include complete CP437 (Code Page 437) character set with:
- Printable ASCII (0x20-0x7E)
- Box-drawing characters (0xB0-0xDF) - properly implemented for DOS/QBasic GUIs
- Extended ASCII, accented characters, mathematical symbols (0x80-0xFF)

### What's Missing

- ✅ **Audio**: PC speaker, from the timer output and the data bit of port 61h over time, so tones, clicks and digitized sound work. The `sound_card` option adds a Sound Blaster 16 (CT1745 mixer, DSP 4.05) with OPL3 music: port 220h, IRQ 5, DMA 1 and 5, AdLib ports 388h. Digitized sound with 8 and 16 bits up to 44.1 kHz, Creative ADPCM with 4, 2.6 and 2 bits as in the firmware of the DSP, CD audio through its mixer. A General MIDI synthesizer (`emu_core::midi`) is on the MIDI connector of the card, as a Wave Blaster would be, and plays what comes to the MPU-401 at 330h in UART mode and to the MIDI commands of the DSP. It follows Roland's GS for the Sound Canvas: filter, envelopes and vibrato, changes to single drums, types of reverb and chorus, and the settings of the parts. Roland gives no units for most of them, so the strength is our own choice. Its instruments are in `assets/gm.bank` ([origin](assets/README.md)). The mixer starts where the drivers of the card leave it, louder than a card without them. Each port access takes 1 µs, as on the ISA bus. Recording is silent (`emu_core::sound_blaster`, `emu_core::apu::ymf262`, `emu_core::apu::creative_adpcm`). The synthesizer was compared with FluidSynth playing the original FluidR3 bank: all programs and kits, and whole pieces of music
- ✅ **AudioPCI**: the value `AudioPci` of `sound_card` puts an Ensoniq ES1371 (`emu_core::es1371`) with an AC '97 codec (`emu_core::ac97`) on the PCI bus, as the device in the fourth slot with ports C400h and the interrupt of the network card, which it shares. Both outputs with their own rate, formats and volume, the input, interrupts and power levels work. Recording gives silence, the MIDI port is connected to nothing, and the legacy events for DOS are left out. Verified with the drivers in Windows XP SP3 (tones with the right pitch and no gaps, two sounds at once, MIDI music), in Linux (`snd-ens1371`, a melody on one output and a tone on the other at once, with `aplay` of Ubuntu 14.04 and Linux 3.13 on the 440BX, and with Linux 6.8 on the 430TX with a Pentium MMX: the right notes and levels in a recording) and with Creative's driver in Windows 98 (a sound file and MIDI music at once). That driver tries the interrupt with bit 24 (FIRQ) of the legacy register first. It is silent until the setup program of its CD-ROM has run (`ctsetup.exe`), as the driver alone finds no settings for its mixer and turns all of it off. In the tests, the program in `test_roms/pc/audio_pci` plays two tones at once on the 440BX and the 430TX
- ✅ **Gravis UltraSound**: the `ultrasound` option adds a second sound card (`emu_core::ultrasound`) with the GF1 and 1 MB of memory: port 240h and 340h, IRQ 11, DMA 3. 14 to 32 voices with 8 or 16 bits, loops, volume ramps, timers and DMA in both directions. The latches start as `ULTRINIT` of the driver disk would set them. IRQ 11 is not given to PCI devices while the card is there. Not implemented: recording, and the registers and AdLib ports that SBOS and MegaEm need
- ✅ **MIDI card**: the `midi_card` option adds a Roland MPU-401 (`emu_core::mpu401`, `midi_card.rs`) with its intelligent mode at port 330h, with the General MIDI synthesizer at the other end of its cable. Its interrupt is IRQ 2 on the XT and IRQ 9 on the others, where the built-in BIOS hands it on to INT 0Ah and leaves it enabled. Only the BIOS of a machine with the card does that, so that save states of the others still fit theirs. IRQ 9 is not given to PCI devices while the card is there, and it does not fit the motherboards with ACPI, whose own interrupt that is. With PCI, it is refused together with both the NE2000 and the UltraSound, which would leave no interrupt for the slots. Next to it, the Sound Blaster 16 has its MPU-401 (UART mode only) turned off, as with its jumper. Checked with programs in `midi_card_tests.rs` that look for the card and play a track; no commercial game has been tried. Not implemented: MIDI input, sync to a tape or a MIDI clock, and the metronome
- ✅ **IDE**: two hard disks (primary channel, shared with INT 13h) and ATAPI CD-ROM drive with audio tracks (secondary master), on the 80286 and later. The machine types with PCI and a PIIX have its bus master at port F000h, with multiword DMA mode 2. The others, the 420ZX and `Unrestricted` too, only have PIO
- ✅ **Parallel**: LPT1 (`emu_core::parallel_port`) at 378h with IRQ 7 and INT 17h, and a printer (`emu_core::printer`) whose documents the frontend saves as text or PostScript
- ✅ **Sound on the parallel port**: the `port_sound` option puts a Covox Speech Thing or a Disney Sound Source (`emu_core::printer_port_sound`) between LPT1 and the printer. The Covox follows the data lines, with the filter of its patent. The Sound Source has its queue of 16 samples at 7 kHz, its power switch and its full signal on ACK
- ✅ **Serial**: COM1/COM2 16550A UARTs with a Microsoft serial mouse on COM1, or a PS/2 mouse with a wheel
- ✅ **USB**: the value `Usb` of `mouse` adds the USB controller of the PIIX3 or PIIX4 (`emu_core::usb::uhci`), function 2 of the chip with ports C800h and interrupt pin D, and a mouse in its first socket (`emu_core::usb::mouse`). The second socket is empty. Verified in Linux 3.16 and 5.15 on all four motherboards that have it. No BIOS functions and no other devices yet
- ✅ **Modem**: the `modem` option puts a U.S. Robotics Sportster (`emu_core::modem`) on COM2, and an internet provider (`emu_dialup`) at the other end of the line. Verified with Dial-Up Networking in Windows 95 OSR2, and with Internet Explorer 5's dialer and Trumpet Winsock 3.0 in Windows for Workgroups 3.11
- ✅ **Network card**: the `network_card` option puts an NE2000 compatible card (`emu_core::ne2000`, DP8390) at ports 300h-31Fh with IRQ 10, behind a router with address translation (`emu_nat::Router`). Verified with the Crynwr packet driver and mTCP in FreeDOS, and with the `ne` driver of Linux. The value `Rtl8029` puts a Realtek RTL8029AS (`emu_core::rtl8029`) on the PCI bus instead, as device 10 with ports C000h and IRQ 11 from the BIOS; its interrupt follows the routing registers of the PIIX (60h-63h) and the register for level triggered lines (4D0h, 4D1h). Verified with `ne2k-pci` of Linux, with and without ACPI, and with the packet driver of Realtek in FreeDOS. Both cards work in Windows 95 OSR2 (the NE2000 with the driver of Windows, the RTL8029AS with the one of Realtek) and in Windows 98 SE with its own drivers; Windows for Workgroups 3.11 is not tried yet. The value `Rtl8139` puts a Realtek RTL8139 (`emu_core::rtl8139`) with 100 Mbit/s in the same place. It is a `PciDevice` that moves frames itself, with its registers at ports C000h and in memory at E3000000h. Verified with the drivers in Windows XP SP3 (90 Mbit/s by the clock of the PC, 9.3 with the RTL8029AS) and in Linux (`8139too`)
- ✅ **Game port**: two joysticks at ports 200h-207h (`emu_core::game_port`), and INT 15h AH=84h. The second one uses the lines of buttons 3 and 4 of the first
- ⏳ **INT 21h**: DOS API functions are mostly stubs

## Architecture

### Interrupts and the BIOS

The BIOS services are implemented in Rust, but they are reached the way a
real PC reaches them, so DOS, TSRs and Windows can hook and chain them:

- **Hookable vectors**: POST (`F1 FF` trap in the ROM init code) points the
  BIOS vectors (INT 05h, 10h-1Ah, 4Ah) at small ROM stubs at F000:1000+n*4.
  Each stub is `F1 nn` (an HLE trap into the Rust service) followed by IRET.
  The service's status flags (CF, ZF, ...) are merged into the caller's FLAGS
  image on the stack before the IRET.
- **Floppy disk controller and DMA**: an 82077AA FDC at 3F0h-3F7h (IRQ 6) works on the same floppy images as INT 13h and transfers through 8237 DMA channel 2 (two 8237s at 00h-0Fh and C0h-DFh, page registers 80h-8Fh). Protected-mode drivers such as Linux's floppy driver use it directly.
- **Hardware IRQs**: devices raise lines on the 8259 PIC pair
  (`emu_core::pic_8259`, vectors 08h/70h). The CPU acknowledges the PIC and
  vectors through the IVT (real mode) or IDT (protected mode). The default
  handlers are x86 code in ROM: IRQ 0 updates the tick count and runs
  `INT 1Ch`; IRQ 1 reads port 60h, calls `INT 15h AH=4Fh` and stores the key
  in the BIOS buffer; IRQ 8 acknowledges the RTC. All send EOI.
- **Keyboard**: host keys go through the 8042 controller
  (`emu_core::kbc_8042`) as set-1 scan codes, by physical position
  (`keyboard.rs`). After port 60h is read, the next device byte arrives
  1 ms later like on real hardware, so a driver that hooks INT 09h, reads
  port 60h and chains to the BIOS reads the same byte twice. The BIOS
  translation (`bios_keyboard.rs`) keeps all state in the BIOS Data Area
  (0040:0017h/18h/19h/96h/97h) so KEYB and other TSRs can see and change it.
- **CMOS/RTC**: MC146818 (`emu_core::rtc_mc146818`) on ports 70h/71h with
  the AT configuration bytes (floppy/disk types, memory sizes, checksum).
- **CPU reset**: 8042 command FEh, port 92h bit 0, or a triple fault reset
  the CPU only. The reset entry checks CMOS shutdown codes 05h, 09h, 0Ah, 0Bh and
  0Ch and resumes via 40:67, which is how 286 software leaves protected mode.
- **Fallback**: if a vector is still 0000:0000 (a program run without POST),
  an `INT nn` instruction is handled inline as before. DOS-level services
  (INT 21h, 2Fh, 33h, ...) are emulated only when no OS handler is installed.

### VGA

Display memory and the ports 3B0h-3BBh and 3BFh-3DFh belong to the adapter:
`emu_core::mda::Mda` (6845, 4 KB or 64 KB), `emu_core::cga::Cga` (6845, 16 KB, mode and color registers) or
`emu_core::vga::Vga`, which is the VGA and, with `Model::Ega`, the EGA (four
64KB planes, sequencer, graphics controller, CRTC, attribute controller, and
the DAC of the VGA). `emu_core::vga::gd5446::Gd5446` puts the extensions of the
Cirrus Logic GD5446 on it, `emu_core::vga::nv20::Nv20` those of the GeForce 3, and
`emu_core::vga::avenger` joins it with the Voodoo3. The picture comes from the chip alone, so programs that
set the registers directly (mode X, split screen, Windows drivers) display
correctly. `VideoAdapterType` selects the adapter.

- `mda_bios.rs`: BIOS mode 07h on the MDA and the Hercules.
- `cga_bios.rs`: the registers of BIOS modes 00h-06h on the CGA.
- `vga_bios.rs`: register tables for BIOS modes 00h-07h and 0Dh-13h (EGA:
  00h-06h, 0Dh, 0Eh and 10h), DAC
  palettes (EGA 64-color and the default 256-color palette) and font loading
  into plane 2.
- `vga_int10.rs`: INT 10h for the adapters: mode set with the BIOS data area,
  cursor shape emulation and hardware cursor, pages, scrolling, characters in
  text and graphics modes, pixels, palette/DAC (AH=10h), fonts (AH=11h,
  including AL=30h pointers to ROM fonts at F000:A000/B000/C000), AH=12h,
  AH=13h and AH=1Ah.
- `svga_bios.rs`: the extended modes of the SVGA adapter and their registers.
- `geforce_bios.rs`: the same for the GeForce 3, and the tables in its ROM that
  drivers look for. The registers are set through the ports of the card, so that
  the calls also work from virtual-8086 mode.
- `voodoo3_bios.rs`: the same for the Voodoo3.
- `vbe.rs`: INT 10h AH=4Fh (VESA) and the AH=12h functions of Cirrus Logic. The
  functions 4F04h (save state), 4F0Ah (protected mode interface) and, with the
  SVGA adapter, 4F15h (DDC) are not supported.
- `pci.rs`: the PCI devices of the machine and the PCI BIOS.
- `pci_cards.rs`: what connects devices with the interface `emu_core::pci_device` to
  the machine: their ports and memory, their shared interrupts and their access to the
  memory. A new card goes there; the display adapter and the 3D card are in `bus.rs`.
- `bios_tables.rs`: what the BIOS of the machine types with PCI has for later
  systems: the PCI interrupt routing table, the BIOS32 service directory, SMBIOS 2.1 (not for the 486)
  and, for every machine with an EGA or later, a video ROM at C0000h (X servers
  only call INT 10h there). In protected mode
  the trap opcodes cannot work, so the entries write to port B2h, the port that
  makes a real chipset run the BIOS, and `management_interrupt` does the work.
- `acpi.rs`: the ACPI 1.0 tables of the 430TX, at the end of the
  memory, and the registers of its PIIX4 (`emu_core::piix4_power`). The motherboard
  is described in `acpi_dsdt.asl`; compile it to `acpi_dsdt.aml` after a change.
- `external_bios.rs`, `shadow.rs`: see [External BIOS](#external-bios).
- `apm.rs`: Advanced Power Management 1.2. A PC that is turned off stays off until
  it is reset.
- CPU writes are also mirrored into the flat buffer so text-reading tools
  (inspector, tests) keep working.

### Serial ports

`serial.rs` puts a 16550A (`emu_core::uart_8250::Uart8250`) at 3F8h (COM1,
IRQ 4) and 2F8h (COM2, IRQ 3). As on the IBM adapter the interrupt reaches the
8259 only while MCR OUT2 is set. Characters are clocked at the programmed
baud rate and frame format, so drivers see real transmit/receive timing.

A Microsoft serial mouse (`emu_core::serial_mouse::SerialMouse`) is plugged
into COM1. It is powered by DTR and RTS and answers a reset (RTS raised) with
`M`, then sends 3-byte packets at 1200 baud 7N1, which is what Windows 3.1 and
CTMOUSE expect. Host input goes through `PcSystem::mouse_motion` and
`PcSystem::mouse_buttons`, which also feed the built-in INT 33h driver. In the GUI, clicking the screen captures the host mouse (Ctrl+F10 releases it).

The machine types with PCI can have a PS/2 mouse (`emu_core::ps2_mouse::Ps2Mouse`)
on the second port of the keyboard controller instead, with IRQ 12. `bios_mouse.rs`
has its BIOS functions (INT 15h, AH=C2h). `PcSystem::mouse_wheel` turns its wheel.

A USB mouse needs a chipset with a USB controller. `usb.rs` joins the two and is a
device on the PCI bus. Without the mouse there is no controller, and the routing table
of the BIOS has no entry for it, so systems that were installed before it existed see
the same hardware as always.

A modem (`emu_core::modem::Modem`) can be plugged into COM2. Its sound is mixed
with the other sound sources in `PcBus::audio_samples`. What answers its calls
is `emu_dialup::Provider`: a text login or PPP, then address translation in user
space with smoltcp, name lookups by the host, and a web proxy that fetches
encrypted pages for old browsers. The machine options `internet_*` are
`emu_dialup::Settings`, which the proxy and the gateway read for every new
connection: safe mode, HTTPS helper, smaller pictures, simpler pages, and access
to private addresses.

A network card (`emu_core::ne2000::Ne2000`) can be put in with the machine option
`network_card`. `network.rs` maps it to ports 300h-31Fh and IRQ 10, and plugs
its cable into `emu_nat::Router` (option `network`), which gives the PC an
address with DHCP and passes TCP, UDP, name lookups and ping on through ordinary
sockets of the host. The value `Bridge` plugs it into a network of the host
instead (`emu_bridge`, only on Linux). A machine without the card has nothing at these ports. With
the card in a machine with PCI, the BIOS takes IRQ 10 out of what the PCI slots
can have: in the routing table, in INT 1Ah function B10Fh and in the DSDT. The
address of the card is the option `network_address`, made when the first card is
put in. `network_local_network` is shared with the router and takes effect
without a restart; the modem's `internet_*` options do not apply to the card.

INT 14h is implemented on top of the UART (init with divisor and line
format, transmit/receive with the DSR/CTS handshake and the BDA timeout at
40:7C, status). The BIOS data area lists both ports.

### Component Structure

```
PcSystem
  └── PcCpu (wraps Cpu8086<PcBus>)
      └── PcBus (implements Memory8086)
          ├── 640KB Conventional Memory
          ├── 128KB Video Memory
          ├── 256KB ROM Area
          │   └── 64KB BIOS ROM
          ├── Video adapter: MDA, Hercules, CGA, EGA, VGA, SVGA, Voodoo3 or GeForce 3
          ├── 3D card: none, Voodoo Graphics or Voodoo2
          ├── Disk Controller
          │   ├── Floppy A: / B:
          │   └── Hard Drive C:
          └── Keyboard
```

### Memory Map

- **0x00000-0x9FFFF**: Conventional memory (640KB)
- **0xA0000-0xBFFFF**: Video memory (128KB)
- **0xC0000-0xFFFFF**: ROM area (256KB)
- **0xF0000-0xFFFFF**: BIOS ROM (64KB)

### Mount Points

The PC system supports these mount points for loading system files and disk images:

1. **BIOS** (Slot 1): Custom or replacement BIOS ROM (optional, has default BIOS)
2. **Floppy A** (Slot 2): Floppy drive A:
3. **Floppy B** (Slot 3): Floppy drive B:
4. **Hard Drive C** (Slot 4): Hard disk drive C:
5. **Hard Drive D** (Slot 5): Second hard disk, an image or a folder. Without the first one it is drive 80h for the BIOS, but the PC does not start from it
6. **CD-ROM**: ISO, CUE, CHD or BIN

**Loading via command-line:**
```bash
# Using --bios for BIOS (equivalent to --slot1)
hemu --bios custom.bin --slot2 boot.img

# Using legacy slot syntax
hemu --slot1 custom.bin --slot2 boot.img --slot4 hdd.img

# Mixed syntax works too
hemu --bios custom.bin --slot2 boot.img --slot4 hdd.img
```

**Note**: `--bios` and `--slot1` are interchangeable for PC systems. Use `--bios` for consistency with other systems.

## Building

```bash
# Build PC crate
cargo build --package emu_pc

# Run tests
cargo test --package emu_pc

# Run with disk image
cargo run --release -p emu_gui -- --slot2 boot.img
```

## Testing

The PC crate includes comprehensive tests:

- Unit and integration tests:
  - CPU tests (8086 instruction set, INT 13h, INT 16h keyboard integration)
  - Video adapter tests (MDA, Hercules, CGA, EGA, VGA, SVGA, Voodoo3 and GeForce 3 modes)
  - Bus tests (memory access)
  - Disk controller tests
  - Keyboard tests (including peek functionality)
  - **Mount validation tests** (disk size validation)
  - System integration tests

- **Test Boot Sectors**: Various test ROMs in `test_roms/pc/` (see test_roms/pc/README.md)

## Usage Example

```rust
use emu_pc::{PcSystem, VideoAdapterType, BootPriority};
use emu_core::System;

// Create system with specific CPU model
let mut pc = PcSystem::with_cpu_model(emu_pc::PcCpuModel::Intel80286);

// Put a VGA in it
pc.set_video_adapter(VideoAdapterType::Vga);

// Load disk image
let disk_data = std::fs::read("boot.img")?;
pc.mount("FloppyA", &disk_data)?;

// Set boot priority
pc.set_boot_priority(BootPriority::FloppyFirst);

// Run the system - disk writes happen in memory
let frame = pc.step_frame()?;

// Drives the guest wrote to are reported by `modified_media()`; the GUI
// writes them back to their image files and calls `mark_media_saved()`.
```

## GUI Workflow

The PC emulator has a specialized GUI workflow designed for systems with multiple mount points.

### Creating a PC System

1. **Launch Hemulator**: Run `hemu` with no arguments
2. **New PC**: Click "File" → "New PC..." for a preset with a hard disk, saved as a project
3. **Or an empty PC**: Click "File" → "New Project" → "PC"
4. **Mount Points Available**: **View → Mount Points** (side panel, to the left) shows all mount points:
   - **BIOS**: Custom BIOS ROM (optional)
   - **Floppy A**: Primary floppy disk drive
   - **Floppy B**: Secondary floppy disk drive
   - **Hard Drive C:** and **D:**: Hard disk drives

### Mounting Disk Images

**From the side panel** (recommended for PC systems):
1. Open **View → Mount Points**
2. Click "Mount..." next to any mount point (BIOS, Floppy A, Floppy B, Hard Drive)
3. Select a disk image file
4. The mounted file appears next to the mount point name
5. Click "Eject" to unmount

**Using .hemu Project Files**:
1. Create or edit a `.hemu` project file with mount paths (see below)
2. Click "📁 File" → "📁 Open Project..."
3. Select your `.hemu` file
4. All disks are automatically mounted

### Project Files (.hemu)

PC systems use `.hemu` project files to save complete system configurations. This includes:
- Mounted disk images (BIOS, Floppy A, Floppy B, Hard Drive)
- CPU model (8086, 80186, 80286, etc.)
- Memory size (64 KB - 1 GB)
- Video adapter (MDA, Hercules, CGA, EGA, VGA, SVGA, Voodoo3, GeForce 3)
- Boot priority (Floppy First, Hard Drive First, etc.)

**Example `.hemu` file**:
```json
{
  "version": 2,
  "system": "pc",
  "mounts": {
    "FloppyA": "images/freedos.img",
    "FloppyB": "images/data.img",
    "HardDrive": "images/hdd.img"
  },
  "machine": {
    "boot_priority": "FloppyFirst",
    "machine_type": "Xt",
    "cpu_model": "Intel8086",
    "memory_kb": 640,
    "video_mode": "CGA"
  }
}
```

**Saving Projects**:
1. Configure your PC system (mount disks, set CPU model, etc.)
2. Click "📁 File" → "💾 Save Project..."
3. Choose a location and filename
4. The emulator remembers this location for quick re-saves

**Loading Projects**:
- Click "📁 File" → "📁 Open Project..."
- Or use "🕒 Recent Files" to quickly reload recent projects
- All configuration is automatically restored

### Persistent Disk State

**Important**: Guest writes change the mounted image in memory. The GUI writes changed images back to their files on eject, when another image is mounted, when switching system or project and on exit. Keep a copy of images you want unchanged.

### Boot Priority

PC systems can boot from different devices. Set boot priority in:
- **Side panel**: **View → Machine** → "Start from"
- **.hemu file**, in `machine`: `"boot_priority": "FloppyFirst"` (or `"HardDriveFirst"`, `"FloppyOnly"`, `"HardDriveOnly"`, `"CdFirst"`, `"CdOnly"`)

Bootable CDs (El Torito) start without emulation, or with the image of a floppy or a hard disk. For INT 13h the image is a read-only drive 00h or 80h, and the real drives have the next numbers until the program ends the emulation (AH=4Bh, AL=0). The size of a hard disk image comes from its partition table, so it needs one. The image is read from the disc when the PC reads it, and a save state holds only that it is in use.

### Workflow Examples

**Quick Testing**:
1. Create new PC system
2. Mount a floppy image under View → Mount Points
3. System automatically boots from floppy
4. No project file needed

**DOS Development Workflow**:
1. Create a `.hemu` project with FreeDOS on Floppy A and work disk on Floppy B
2. Save project as `dos_dev.hemu`
3. Edit code externally
4. Rebuild disk image with your changes
5. Reload project to test (File → Open Project → Recent Files)

**See also**: [workbench/README.md](../../../workbench/README.md) for rapid iteration workflow with auto-building and disk injection

## Keyboard Input

**Full Passthrough**: All keys sent to emulated PC, by physical key position.

The GUI's Send Ctrl+Alt+Delete command uses `PcSystem::send_ctrl_alt_delete`
to enqueue the extended Delete make/break code between the Ctrl and Alt make
and break codes on the same guest keyboard path as physical keys. Modifiers
and Delete already held by the host are not released by the command.

**National layouts** (Swedish, German, French, ...): as on a real PC, the
BIOS only knows the US layout and the guest OS supplies the layout. Load
KEYB in DOS, e.g. `KEYB SV` (MS-DOS 6.22: `KEYB SV,,C:\DOS\KEYBOARD.SYS`,
FreeDOS: `KEYB SV`), or pick the layout in Windows Setup. Without KEYB,
the Swedish å/ä/ö keys type `[` `'` `;` as on a US keyboard.

**Host Modifier** (Right Ctrl by default):
Hold it for the keyboard shortcuts of the emulator, e.g. Right Ctrl + F4 for a
screenshot. Without it every key goes to the guest.

## Known Limitations

See [User Manual](https://hemulator.56k.guru/user/systems/pc/) for user-facing limitations.

**Technical Limitations**:
- **Save states do not hold the disks**: a state has a print of each hard disk (size and a hash per 64 KB). Pieces that a state names are kept before they are written over, and put back when the state is loaded, see `src/state.rs`. Hard disks of 2 GB or more, which are used from their file, have no save states
  - Disk writes happen in memory; the GUI writes modified images back to their files on eject, remount, system/project switch and exit
- INT 10h (Video BIOS) extensively implemented (teletype, cursor control, scrolling, character I/O and all standard mode sets)
- INT 21h (DOS API) is partially implemented (character I/O works; file operations are stubs)
- Frame-based timing (not cycle-accurate)
- The parallel port has no bidirectional mode, EPP or ECP. Serial ports have no parity/framing error injection
- Protected mode (80286/80386): descriptor tables, segment loads with protection checks, interrupt/trap/call gates, privilege changes with TSS stack switch, exceptions with error codes, double/triple fault, LAR/LSL/VERR/VERW/ARPL/LLDT/LTR, hardware task switching (286/386 TSS, task gates), 32-bit code/stack segments (D/B bit) and 386 paging (TLB, #PF, CR0.WP, INVLPG). Small Linux 0.8.1 (Linux 2.0) boots to a shell. Virtual-8086 mode (IRETD/task switch entry, IOPL-sensitive instructions, interrupts to ring 0 with the V86 segment frame) and the TSS I/O permission bitmap; BIOS services also work when a V86 monitor reflects them (EMM386 4.49 runs DOS 6.22 with EMS and UMBs). A BIOS service or BIOS interrupt handler that uses a page that is not present, its stack included, is undone and gets the page fault, so it runs again when the monitor has mapped the page (Windows 95 takes pages of DOS away when it changes DOS window). INT 10h called from V86 records its VGA port accesses and the display memory accesses that depend on them (clearing memory after a mode set, font loads into plane 2); when the TSS I/O bitmap traps any of those ports, the register changes are undone and a small 8086 runner in the BIOS ROM (`bios_io.rs`, F000:1880) performs them as IN/OUT and memory instructions, reading mode tables and palettes from ROM (F000:D000-DDFF). Windows 3.1's VDDVGA learns the text mode registers this way; without it `WIN /3` stopped with "Video initialization failed". Segment limits and access rights are checked on all operands. The 286 has LOADALL, which Windows 3.1 needs on it. Not yet: Pentium VME. The [8086 reference page](https://hemulator.56k.guru/references/8086/) lists what each CPU model does and lacks
- Hard disk CHS geometry is derived from the image (FAT BPB, partition table, else 63 sectors/16 heads, up to 1024 cylinders). Disks created by hemulator use LBA-assisted translation (63 sectors, 16-255 heads), so CHS reaches 8 GB; above that, programs use the INT 13h extensions and LBA, up to 127 GB (28-bit LBA). Images of 2 GB or more are not read into memory: `emu_core::disk_storage::DiskFile` reads the file as needed and keeps changed 64 KB blocks until they are saved; CMOS reports them as drive types 47 and 48. INT 19h loads the boot sector from A: then C:
- 80386 operand/address-size forms (0x66/0x67) and the 386 0F integer instructions are implemented (`emu_core` `cpu_8086/op386.rs`); real mode keeps the limits loaded in protected mode ("unreal mode")
- INT 10h calls from V86 mode are only replayed as port accesses for the VGA, not the EGA

## Performance

- **Target**: ~60 FPS
- **Typical**: Runs at full speed on modern CPUs
- **Single-threaded**: Uses one CPU core

### The time of the devices

All devices have one time, `PcBus::elapsed_ns`, and it belongs to the bus. They are never told of it by the processor itself, so a processor can run anywhere, and several could share the bus. The time has two sources:

- **Emulated clock cycles** (`PcBus::add_cycles`): a PC that starts from the same state does exactly the same again. The devices learn of the cycles ten microseconds later at most, and at once when a program uses a port
- **The clock of the host** (`PcBus::add_host_cycles`, `src/bus/host_clock.rs`), when the processor of the host runs the programs. It stops about once a millisecond, so time comes in large steps. The devices take a step in parts, each up to the next event that could be lost: the timer, the periodic interrupt of the clock chip, a character at a serial port. If the interrupt of the last event is still unanswered, the next one waits, for 10 ms at most. It does not wait when the program reads the count of the timer over and over instead

A pause, a breakpoint and the time between two pictures do not count: `vm::Clock` starts anew with each run of the processor. Nor does the time in which the host runs other programs. So the PC never jumps ahead. The tests in `host_clock.rs` use a clock of their own.

A new device that loses something when it gets a long time at once belongs in `PcBus::take_host_cycles`: it says when its next event is.

### The virtual machine

With the option `processor_mode` at `Virtual`, the processor of the host runs the programs (`src/vm/`, 64-bit Windows, and Linux on x86-64). `vm/whp.rs` uses the Windows Hypervisor Platform. Its library is loaded at run time, so Hemulator starts without it. `vm/kvm.rs` uses KVM, and `vm/mod.rs` is the same for both. If the hypervisor is unavailable, changing to Virtual returns the reason and leaves the emulator selected; the GUI displays the warning when applying settings or opening a saved machine.

- `PcCpu` stays in charge. `Cpu8086::state` and `set_state` (`cpu_8086/outside.rs`) hand the registers over, for a millisecond at a time. The RAM (`ram.rs`) is the same memory for both, so save states and changing between the two need nothing special
- Ports are answered at once in `Vm::run_until_stop`. For the display memory, CPUID, the model-specific registers and the calls into the built-in BIOS (F1), the state comes back and the emulator executes the instruction. After an access to the memory of a device it goes on until 400 instructions have passed without another one, since more of them often follow. After 16 bytes it decodes the program in blocks
- Each stop for a port costs 12 to 25 µs, and a real ISA bus takes about 1 µs. When a program reads a port of the sound card 16 times in a row with the same answer, it is waiting for the card, and the emulator goes on with the loop until it is over (`Waiting`). Each access then takes 1 µs at least, so a loop that counts its reads does not give up too early. The Sound Blaster 16 driver of Windows XP reads port 331h 65,536 times like that, ten times over during the start: 0.15 s each time instead of 0.45 to 1 s
- KVM has begun with an instruction when it stops for a port or the memory of a device, and has to finish it. So `Vm` answers the access there, and the emulator goes on after the instruction (`finish_access`). CPUID is a table that KVM gets at the start. The ROMs are not in its memory: KVM cannot execute the code there and says so, and that is how the emulator gets the calls into the BIOS. An AMD processor does not stop for F1
- KVM forgets old pages only when it sees a change of the control registers, so paging is turned off and on again before each run. It gets the time stamp counter as a difference to that of the host, since it ignores a new time that is less than a second away
- Real mode is always emulated: the BIOS answers software interrupts itself there. So are processors before the Pentium, and everything while the debugger has breakpoints
- Time is that of the host, but at most 2 ms pass at a time. When the host gives its processor to other programs for longer, the PC stands still: drivers have timers that end in a blue screen when their work takes too long. The time stamp counter runs outside too, so the clock speed that programs see is that of the host divided by `HEAD_START`
- In the list of processors it is one more choice, "Virtual CPU", but it is stored in an option of its own (`MachineOption::joins`). `cpu_model` stays what CPUID tells the programs, and what runs them on a computer without virtual machines and in versions before there was one. `cpu_speed` has no effect meanwhile (`MachineOption::unused`)
- There is one processor, so there is no setting for cores. None of the motherboards has local APICs, an I/O APIC or tables for several processors, and the emulator has one core too. That comes with a motherboard of its own (issue #1277), since the hardware that an installed system sees must not change
- When the processor of the host refuses to go on, the emulator does, and the log says why

Tried with Windows XP SP3, Windows 98 SE, MS-DOS 6.22 with HIMEM and Lubuntu 18.04 (PAE). Windows XP reaches its desktop in 50 seconds, on a Core i7 of 2018.

## 32-bit (80386) Support Status

The 80386 model runs 32-bit software: 32-bit registers, operand/address-size prefixes, SIB addressing, the 386 0F instructions, 32-bit code and stack segments, paging and virtual-8086 mode. Small Linux 0.8.1, Windows 3.1 in 386 enhanced mode and Windows 95 run on it. The real-mode instruction set is checked against the SingleStepTests 80386 suite (`crates/core/src/cpu_8086/tests/tests_sst386.rs`, ignored by default). 93% of 368,300 sampled cases agree (2026-12-24). Missing: real-mode segment-limit #GP/#SS, LOCK #UD, debug-register #DB. An x87 FPU can be added to the 386 (`set_fpu_fitted`) and is part of the 486DX and Pentium models.

## Future Improvements

**Short Term**:
- Expand INT 21h DOS API (file I/O, etc.)

**Medium Term**:
- More complete DOS compatibility

## External BIOS

The built-in BIOS is a ROM of stubs whose trap opcodes (`F1 nn`) run services in
Rust. It only works in this emulator. A file in the slot `BIOS` is x86 code that
does everything through the hardware, so with one (`PcBus::external_bios`):

- No interrupt is answered by the emulator, and trap opcodes only work in the video
  ROM. The start screen and the early loading of the boot sector are left out.
- The file (up to 256 KB) ends at 1 MB, and is also at the end of the 4 GB.
- The shadow memory registers of the host bridge work (`shadow.rs`). With the
  built-in BIOS they are only stored, as before.
- EGA, VGA, SVGA, Voodoo3 and GeForce 3 have an option ROM at C0000h whose stubs lead to the services
  of `vga_int10.rs`. On the PCI bus it is also in the expansion ROM register of the
  adapter, for a BIOS that copies it to shadow memory. A file that has an option ROM
  of its own at C0000h keeps it.
- The clock memory has the memory size and the boot order that a setup program would
  have stored.

SeaBIOS only unlocks the shadow memory of chipsets it knows, by host bridge. The type
440FX has that host bridge (8086h:1237h), the PIIX3 as device 1 and the
interrupt routing of the reference board. The other types keep their identities.

Known not to work: the BIOS of Bochs. It starts the floppy drive without a seek, which
only its own controller allows.

## The 440BX

`MachineType::Pentium440Bx` is a reference board with the 82443BX and the PIIX4E:

- Host bridge 8086h:7190h with the AGP capability, the AGP aperture (64 MB at
  D0000000h) and the row boundaries of the memory. The registers of the aperture keep
  what is written, but nothing is translated through its table, as no AGP card exists
  yet.
- PCI-to-PCI bridge 8086h:7191h as device 1, with the AGP slot on bus 1. Cards for it
  belong behind it with `PciBus::add_behind`.
- PIIX4E as device 7: IDE with Ultra DMA/33, power management and the SMBus at 5000h,
  where each memory module has its SPD (`memory_modules.rs`). The USB controller is
  only there with the value `Usb` of `mouse`.
- Up to four modules of 16 to 256 MB (`memory_modules.rs`), 1 GB together.
- ACPI with a DSDT of its own, from the same source as that of the 430TX:
  `iasl -D BOARD_440BX -p acpi_dsdt_440bx acpi_dsdt.asl`.
- There is no local APIC and no memory for the system management mode.

Verified with Ubuntu 14.04 (Linux 3.13, i386 with PAE) on the emulated Pentium III with 1 GB:
it installs from its CD over the network, starts from the hard disk and turns the PC off.
It finds all of the memory, and a file of 800 MB in it reads back unchanged. Its drivers
use the disks with UDMA/33 (`ata_piix`) and find the aperture (`agpgart-intel`), the bridge
to bus 1 and the SMBus (`i2c_piix4`).

Its BIOS is the built-in one, whose services are reached through invalid opcodes in
ROM. It needs no file and knows this chipset, and running the processor in another way
(#1263) only has to stop at such an opcode. Another BIOS can be mounted,
but SeaBIOS does not know this host bridge.

## Contributing

When adding PC features:

1. **Video Adapters**: The chips are in `emu_core` (`mda`, `cga`, `vga`, `vga::gd5446`, `vga::nv20`, `vga::avenger`, `voodoo`), their BIOS in `src/mda_bios.rs`, `src/cga_bios.rs`, `src/vga_bios.rs`, `src/svga_bios.rs`, `src/geforce_bios.rs`, `src/voodoo3_bios.rs`, `src/vbe.rs` and `src/vga_int10.rs`
2. **BIOS Interrupts**: Add the service to `src/cpu.rs` (`dispatch_hle`), and its number to `HLE_SERVICES` in `src/bios.rs` so that it gets a ROM stub
3. **Tests**: Add unit tests for new functionality
4. **Documentation**: Update this README, the [User Manual](https://hemulator.56k.guru/user/systems/pc/) and, for BIOS and DOS services, the **Hemulator** lines in [PC Interrupts](../../../docs/src/references/pc-interrupts.md)

## References

- **[The Definitive KVM API Documentation](https://docs.kernel.org/virt/kvm/api.html)** (Linux): the calls, structures and reasons to stop that `vm/kvm.rs` uses, through the crates `kvm-ioctls` (Apache-2.0 or MIT) and `kvm-bindings` (Apache-2.0)
- **[Windows Hypervisor Platform API](https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/hypervisor-platform)** (Microsoft Learn): the functions, registers and reasons to stop that `vm/whp.rs` uses. What it does with INT1, port accesses and the time stamp counter, and what each of them costs, was measured

- [Chips and Technologies CS8240 Enhanced Graphics CHIPSet, revision 4, 1987](https://theretroweb.com/chips/6487) - the chips of the EXEGA-II
- **Sound Blaster Series Hardware Programming Guide**, second edition (Creative Labs, 1996), and the [disassembled firmware of DSP 2.02](https://github.com/schlae/sb-firmware) for ADPCM
- **[ENSONIQ AudioPCI 97 ES1371 Specification](https://bitsavers.org/components/ensoniq/ES1371_199710.pdf)**, revision 1.1 (1997), and **[Audio Codec '97](https://sunsite.icm.edu.pl/Linux/alsa/manuals/intel/ac97r21.pdf)**, revision 2.1 (Intel, 1998). The specification does not say which numbers the rate converter gets for a rate; the [FreeBSD driver](https://github.com/freebsd/freebsd-src/blob/main/sys/dev/sound/pci/es137x.c) (BSD license) shows it
- **UltraSound Low Level Toolkit**, revisions 2.01 and 2.10 (Advanced Gravis and Forte Technologies, 1993), and [US patent 5,659,466](https://patents.google.com/patent/US5659466A/en) on a compatible chip, for the volume steps, the pan positions and the interrupts of the Gravis UltraSound
- **MPU-401 Technical Reference Manual** and **Owner's Manual** (Roland, 1985), for the MIDI card. Only extracts of them were read
- **SoundFont Technical Specification** 2.04, **General MIDI System Level 1**, and the MIDI implementation in the owner's manual of the Roland SC-88Pro, for the synthesizer
- **[GLaBIOS](https://github.com/640-KB/GLaBIOS)**: the source of an open BIOS for the XT, for the 8255, the reset of the keyboard and the memory refresh
- **Intel 440FX PCIset** data sheet (82441FX PMC, 290549): the registers 59h-5Fh of the shadow memory, `shadow.rs`
- **Intel 440BX AGPset** data sheet (82443BX, 290633) and specification update (290639), and **82371AB PIIX4** data sheet (290562): `pci.rs`, `emu_core::piix4_smbus`
- **PCI-to-PCI Bridge Architecture Specification** 1.0, **System Management Bus Specification** 1.0 and **Intel PC SDRAM Serial Presence Detect Specification** 1.2B: the AGP bridge and `memory_modules.rs`
- **PCI Local Bus Specification** 2.1, 6.3 (expansion ROMs), and **Plug and Play BIOS Specification** 1.0A: `external_bios.rs`
- **[SeaBIOS](https://www.seabios.org/)** 1.16.3: the BIOS that the 440FX is tested with
- **Advanced Power Management BIOS Interface Specification**, revision 1.2 (Intel and Microsoft): `apm.rs`
- **PCI IRQ Routing Table Specification** 1.0 (Microsoft), **Standard BIOS 32-bit Service Directory Proposal** 0.4 (Phoenix) and **System Management BIOS Reference Specification** 2.1 (DMTF): `bios_tables.rs`
- **BIOS Enhanced Disk Drive Specification** 1.1 and 3.0 (Phoenix): INT 13h from 41h
- **"El Torito" Bootable CD-ROM Format Specification**, version 1.0 (Phoenix and IBM): `cd_boot.rs`; QEMU with SeaBIOS as reference for a CD with a hard disk image
- **Microsoft Knowledge Base [Q151911](https://ftp.zx.net.nz/pub/Patches/ftp.microsoft.com/MISC/KB/en-us/151/911.HTM)**, MS-DOS Compatibility Mode Problems with PCI IDE Controllers: why Windows 95 loses its disk driver when an installation moves to the type Pentium with ACPI. `MSHDC.INF` of OSR2 has no PIIX4 (8086h:7111h), so `PCI.VXD` gives the secondary channel no ports unless the user turns it on. The identity and class code of the function are those of the data sheet, so there is nothing to change here (#1173)
- **Architecture**: [ARCHITECTURE.md](../../../ARCHITECTURE.md)
- **User Manual**: [User Manual](https://hemulator.56k.guru/user/systems/pc/)
- **Contributing**: [Contributing Guide](https://hemulator.56k.guru/developer/contributing/)
- **CPU Reference**: [8086 CPU Reference](https://hemulator.56k.guru/references/8086/)
- **SingleStepTests 80386**: per-instruction tests captured from a real 386EX (https://github.com/SingleStepTests/80386), MOO format (https://github.com/dbalsom/moo). Run with `SST386_DIR=... cargo test -p emu_core --release sst386 -- --ignored` (see `crates/core/src/cpu_8086/tests/tests_sst386.rs`)
- **Intel 8254 Programmable Interval Timer data sheet** (order no. 231164): modes, read-back command, status byte (`emu_core::pit_8254`)
- **Interrupt Reference**: [PC Interrupts Reference](https://hemulator.56k.guru/references/pc-interrupts/)
- **OSDev Wiki**: https://wiki.osdev.org/
- **Intel 8259A** Programmable Interrupt Controller data sheet (ICW/OCW, AEOI, special mask, poll mode)
- **Motorola MC146818A** Real-Time Clock data sheet; IBM PC/AT Technical Reference (CMOS layout, shutdown codes)
- **IBM PS/2 Hardware Interface Technical Reference**: Keyboard/Auxiliary Device Controller (8042), keyboard scan code set 1; mouse commands and packets (`ps2_mouse.rs`)
- **IBM PC/AT Technical Reference** BIOS listing (KB_INT, K16) and **IBM PS/2 and PC BIOS Interface Technical Reference** (Keyboard Services, scan code/character tables): INT 09h/16h (`bios_keyboard.rs`)
- **SeaBIOS** `src/kbd.c`: F0h/E0h keystroke conventions for enhanced keys; QEMU + SeaBIOS + FreeDOS KEYB 2.10 used as reference for the Swedish layout test
- **USB HID Usage Tables** (Keyboard page) / SDL2 `SDL_Scancode` and Microsoft "Keyboard Scan Code Specification": host key to set-1 mapping
- **Intel 80286 Programmer's Reference Manual** (1987) and **80386 Programmer's Reference Manual** (1986): protected mode, descriptors, gates, exceptions, chapter 5.2 (paging) and chapter 7 (multitasking, TSS layout)
- **Intel 82077AA CHMOS Single-Chip Floppy Disk Controller** datasheet (1994): registers, command set, result-phase C/H/R rules (`emu_core::fdc_82077`)
- **Intel 8237A High Performance Programmable DMA Controller** datasheet (1993) and OSDev wiki "ISA DMA": registers, page registers 81h-8Fh (`emu_core::dma_8237`)
- **QEMU** (`qemu-system-i386 -d cpu`): instruction-level reference traces used to check the 32-bit code path while booting Linux 2.0
- **Ralf Brown's Interrupt List**: INT 15h AH=4Fh, BIOS data area, CMOS shutdown byte
- **IBM PC/AT Technical Reference**: port 61h refresh-request toggle (bit 4), fixed-disk parameter table / CMOS type 47; Ralf Brown INT 13h AH=08h (ES:DI only for floppies), INT 19h bootstrap
- **IBM Personal Computer Technical Reference, Options and Adapters** (Monochrome Display and Printer Adapter), [John Elliott's notes](https://www.seasip.info/VintagePC/mda.html) on the MDA and the Hercules Plus, and `HERCULES.TXT` in VGADOC: attributes, status bits, port 3BFh (`emu_core::mda`)
- **IBM VGA Technical Reference** (PS/2 Hardware Interface Technical Reference, Video Subsystem): registers, memory organization, BIOS mode parameter tables
- **Cirrus Logic CL-GD5446 Technical Reference Manual**: extension registers, blitter, hardware cursor
- **envytools** (https://github.com/envytools/envytools, MIT license) and the driver **nouveau** in Linux (`drivers/gpu/drm/nouveau`, MIT license): registers, FIFO, objects and ROM tables of the GeForce 3 (`emu_core::vga::nv20`, `geforce_bios.rs`)
- **Mesa 8.0.4**, the driver `nouveau` for OpenGL (`src/mesa/drivers/dri/nouveau`, MIT license): how a driver uses the 3D object of the GeForce 3, and what the numbers for fog, highlights and spotlights mean. The **OpenGL extensions** NV_vertex_program, NV_vertex_program1_1, NV_register_combiners, NV_register_combiners2, NV_texture_shader and NV_fog_distance ([registry](https://github.com/KhronosGroup/OpenGL-Registry)): what the shaders compute (`emu_core::vga::nv20::kelvin`)
- **VESA Display Data Channel** and **E-EDID**: what the monitor of the GeForce 3 says about itself (`emu_core::ddc`)
- **3dfx Avenger High Performance Graphics Engine for 3D Game Acceleration** (revision 0.97): the Voodoo3 (`emu_core::voodoo::avenger`, `emu_core::vga::avenger`, `voodoo3_bios.rs`)
- **3dfx SST-1 High Performance Graphics Engine for 3D Game Acceleration** (revision 1.61) and **Voodoo2 Graphics High Performance Graphics Engine for 3D Game Acceleration** (revision 1.16): registers, pixel pipeline, command FIFO; **ICS5342 GENDAC** data sheet (`emu_core::voodoo`)
- **VESA BIOS Extension (VBE) Core Functions 2.0**
- **PCI BIOS Specification 2.1** and **PCI Local Bus Specification 2.1**: configuration space
- **FreeVGA project** (http://www.osdever.net/FreeVGA/vga/vga.htm): sequencer, graphics controller, CRTC and attribute controller details
- **Richard F. Ferraro, Programmer's Guide to the EGA, VGA and Super VGA Cards**: write/read modes, latches, default palettes
- **National Semiconductor PC16550D** UART with FIFOs data sheet; **INS8250/NS16450** data sheets: registers, interrupt priorities, FIFO trigger and timeout
- **U.S. Robotics Sportster 28,800 and 56K user's guides** (commands, S-registers, result codes), **ITU-T V.8, V.34 and V.90** for the order of the sounds, **RFC 1661, 1332, 1334, 1877 and 1994** for PPP
- **IBM PC/AT Technical Reference**, Serial/Parallel Adapter (OUT2 interrupt gating) and BIOS listing (INT 14h)
- **Microsoft Mouse Programmer's Reference**: serial mouse protocol (power from DTR/RTS, `M` identification, 3-byte packets)
- **Intel Universal Host Controller Interface Design Guide 1.1**, **USB 1.1 Specification** and **HID 1.11**: USB controller and mouse
- **Intel 80386 Programmer's Reference Manual** (1986), chapter 15 (virtual-8086 mode: entering/leaving V86, IOPL-sensitive instructions, interrupt frame) and chapter 8.3 (I/O permission bitmap)
- **Microsoft Windows 3.1 DDK**, virtual display devices (VDD): a VDD traps the VGA ports of a virtual machine and calls INT 10h inside it to learn mode register values, so BIOS video services must use real port I/O
- **IBM VGA Technical Reference**, BIOS mode set order (sequencer reset, misc output, CRTC unlock, attribute controller via the input status flip-flop) and font loading through plane 2 at A0000h
- **Ralf Brown's Interrupt List**: INT 15h AH=87h descriptor table layout (source base at 12h, target base at 1Ah)

## License

Same as the parent Hemulator project.

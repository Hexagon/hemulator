---
title: "PC (DOS and Windows)"
seo_title: "PC Emulator for DOS, Windows 3.1 and 95 | Hemulator"
description: "The PC in Hemulator: which systems run, disks, processor, memory and video settings, project files, and known limitations."
parent: "Supported Systems"
nav_order: 18
---

# PC (DOS and Windows)

> Guide: [Run Windows 95 and Windows 3.1](../../guides/windows-95-3.1-emulator.md)

**Status**: ✅ Functional (DOS and Windows run)

## What Runs

The [list of operating systems](../../compatibility/operating-systems.md) shows what runs on each [motherboard](#motherboard). In short:

- **MS-DOS**: 6.22 installs from its floppies and boots from the hard disk; 3.3 and 6.21 boot. HIMEM.SYS, EMM386 (EMS and upper memory) and SMARTDRV work
- **FreeDOS**
- **Windows 3.1** and **Windows for Workgroups 3.11**. Windows 3.1 runs in standard mode (`WIN /S`) and 386 enhanced mode (`WIN /3`), with the full-screen MS-DOS Prompt
- **Windows 95 OSR2**: Setup from a copy of the WIN95 folder on the hard disk, and the desktop
- **Windows 98 SE** on the 420ZX, 430VX and 440BX, and **Windows XP** on the 430TX and 440BX
- **Linux**: Tiny Core Linux 15, Debian 8 on the 430TX, Ubuntu 14.04 on the 440BX, and Small Linux 0.8.1 to a shell
- `.com` and `.exe` programs can be opened without DOS, but have little access to files that way. Boot a real DOS for programs that need files

## Set Up a PC

**File → New PC...** sets up a PC in one go: the hardware, a new hard disk, and the floppy, CD or folder to install from. It is saved as a [project file](#project-files) with the hard disk beside it, and starts at once.

| Preset | Motherboard | Hardware | Hard disk | Screen filter |
|--------|-------------|----------|-----------|---------------|
| **IBM XT** | IBM XT (8088) | 8088, 640 KB, CGA, PC speaker | 20 MB | Commodore 1702 |
| **IBM AT** | IBM AT (80286) | 80286 with 8 MHz, 1 MB, EGA, PC speaker | 20 MB | Commodore 1702 |
| **386 PC** | 386 ISA | 80386 with 33 MHz, math coprocessor, 8 MB, VGA, Sound Blaster 16 | 250 MB | VGA Monitor |
| **DOS gaming** | 420ZX (486) | 486DX2, 16 MB, VGA, Sound Blaster 16 | 504 MB | VGA Monitor |
| **Windows 3.1** | 420ZX (486) | 486DX2, 16 MB, VGA, Sound Blaster 16, modem | 250 MB | VGA Monitor |
| **Windows 95** | 420ZX (486) | 486DX2, 32 MB, SVGA, Sound Blaster 16, modem | 504 MB | VGA Monitor |
| **Windows 95 3D** | 430VX (Pentium) | Pentium MMX, 64 MB, Voodoo3, Sound Blaster 16, modem | 504 MB | VGA Monitor |
| **Windows 98** | 440BX (Pentium II and III, AGP) | Pentium II as [Virtual CPU](#virtual-cpu), 128 MB, Voodoo3, Sound Blaster 16, network card | 4 GB | VGA Monitor |
| **Windows XP** | 440BX (Pentium II and III, AGP) | Pentium III as [Virtual CPU](#virtual-cpu), 512 MB, GeForce 3, Sound Blaster 16, network card | 16 GB | VGA Monitor |
| **Windows 10**, **Modern Linux** | None to choose | A [PC (64-bit)](pc-64-bit.md): the processor of your own computer, 4 cores, 8 GB | 64 GB | None |

On a computer without the Virtual CPU, the PCs for Windows 98 and XP get an emulated processor, and **New PC...** says what is missing. [Recommended PCs for Windows](../../guides/recommended-windows-pcs.md) has the steps after that, such as the driver for the Voodoo3.

All but the last two are also at the top of **View → Machine**, for a PC that you already have. Its disks stay, but an installed Windows has to find the new hardware.

An existing hard disk image is never replaced: the new one gets a number in its name.

## Files

| Mount point | Files |
|-------------|-------|
| Floppy A:, Floppy B: | `.img`, `.ima`: 160 KB to 2.88 MB, with or without DOS on them |
| Hard Drive C: | `.img`, `.vhd` |
| Hard Drive D: | `.img`, `.vhd`, or a [folder on your computer](#use-a-folder-as-drive-d) |
| CD-ROM | `.iso`, `.bin`, `.img`, or `.cue` or `.chd` for discs with audio tracks |
| BIOS | `.bin`, `.rom`. Optional, one is built in. See [Use Another BIOS](#use-another-bios) |

Mount files under **View → Mount Points**, or from the [command line](../getting-started.md#pc-xt-slot-based-loading):

```bash
./hemu --slot2 boot.img --slot4 hdd.img
```

What the PC writes is saved in the image file within 2 seconds, and when you eject it or exit. Programs notice when a floppy is swapped.

### Put Files in the PC

**Drop files or folders on the picture of the PC.** They are then on a CD in its CD-ROM drive, at once and without a restart: open **My Computer** and the CD. You can also press **Files...** or **Folder...** next to **CD-ROM Drive** under **View → Mount Points**.

- The CD takes the place of the one that was in the drive. Drop more files, and there is a new CD with only those
- Windows 95 and later show the long names. DOS needs a driver for the CD-ROM drive, such as `MSCDEX`, and shows short names like `MYFILE~1.TXT`
- The PC can only read the CD. Copy the files to C: to change them. To get files out of the PC, use [a folder as drive D:](#use-a-folder-as-drive-d)
- The files are not copied: leave them where they are until the PC has read them. A folder is on the CD as it was when you put it in, so put it in again after you have changed what is in it
- A single image of a disk or a disc (`.img`, `.vhd`, `.iso`, `.cue`, `.chd`, `.bin`), a project or a package is opened instead, as in other systems
- A project remembers a folder, but not loose files. In a project file: `"CDROM": "my-files"`

### Use a Folder as Drive D:

Press **Folder...** next to **Hard Drive D:** under **View → Mount Points** and choose a folder. Its files are then on a hard disk in the PC, with long names in Windows 95. No driver is needed, and it works in DOS and all versions of Windows. This is the easiest way to get files out of the PC.

- **Restart the PC** after you mount the folder, or put new files in it. DOS and Windows only look for new files on a hard disk when they start
- **What the PC saves on D:** is in the folder a few seconds after it has stopped writing. Windows 95 can keep files in memory for a while first
- **Files that were in the folder are never deleted.** If you delete one in the PC, it is still in the folder, and is back on D: after a restart. Files that the PC has made are deleted
- If a file has changed in both places, the one from the PC is saved with `(PC)` in its name
- **Use a folder made for this**, and not one with files that you have no copy of: programs in the PC can change everything in it
- There is room for almost 2 GB. Links are left out, and so are files with names that DOS cannot have
- A CD-ROM drive that was D: becomes E:
- From the command line: `./hemu --slot4 hdd.img --slot5 shared`. In a project file: `"HardDrive2": "shared"`

### Creating Disks

Press **New...** next to a drive under **View → Mount Points**, pick a size and save the file. It is then mounted.

- New hard disks are ready to use as C:, with one active partition: FAT16 up to 2 GB, and FAT32 above. Boot DOS from a floppy, and run `SYS C:` or the setup of the operating system to make C: bootable. Untick **Partition and format** for a blank disk
- 504 MB is a good size for Windows 95. The largest size is 127 GB
- FAT32 needs a system that supports it, such as FreeDOS, Windows 95 OSR2 or Windows 98. MS-DOS 6.22, Windows 3.1 and the first Windows 95 do not see such a disk
- For NTFS, let the setup of Windows format the disk. Hemulator does not make NTFS disks
- A disk of 2 GB or more is used straight from its file, and only its changes are kept in memory until they are saved. The file takes only the room of what is on the disk, where the file system of your computer allows it
- From the command line: `./hemu --create-blank-disk hdd.img 504m` or `8g`, and `360k`, `720k`, `1.2m` and `1.44m` for floppies. Add `-raw` for an unformatted image

## Hardware Settings

**View → Machine** has the motherboard, processor and its speed, memory, video adapter, 3D card, sound card, modem, network card, mouse and boot order. Choose one of the [presets](#set-up-a-pc) or each part by itself. Press **Apply and restart** to use new values; inserted disks stay. **File → Save Project** keeps them in a project file.

### Motherboard

The motherboard decides which parts fit, which chips there are and what the built-in BIOS can do, so that old programs find an old PC, and new systems a new one.

| Motherboard | Processor | Memory | Video | 3D card | Sound card | Network card | Mouse |
|---|---|---|---|---|---|---|---|
| **IBM XT (8088)** | 8088 | 256 to 640 KB | MDA to VGA | – | – | – | Serial |
| **IBM AT (80286)** | 80286 | 512 KB to 16 MB | MDA to VGA | – | Sound Blaster 16 | NE2000 | Serial |
| **386 ISA** | 80386 | 1 to 16 MB | MDA to VGA | – | Sound Blaster 16 | NE2000 | Serial |
| **420ZX (486)** | 486 models | 2 to 128 MB | EGA to SVGA | – | All | All | Serial, PS/2 |
| **486 PCI** (only in older projects) | 486 models | 1 to 64 MB | EGA to SVGA | – | All | All | Serial, PS/2 |
| **430VX (Pentium)** | Pentium, Pentium MMX, AMD K6-2 | 8 to 128 MB | VGA, SVGA, Voodoo3, GeForce 3 | ✅ | All | All | Serial, PS/2, USB |
| **430TX (Pentium, ACPI)** | Pentium, Pentium MMX, AMD K6-2 | 16 to 256 MB | VGA, SVGA, Voodoo3, GeForce 3 | ✅ | All | All | Serial, PS/2, USB |
| **440FX (external BIOS)** | Pentium, Pentium MMX, Pentium II | 16 to 256 MB | SVGA, Voodoo3, GeForce 3 | ✅ | All | All | Serial, PS/2, USB |
| **440BX (Pentium II and III, AGP)** | Pentium II, Pentium III | 16 MB to 1 GB | VGA, SVGA, Voodoo3, GeForce 3 | ✅ | All | All | Serial, PS/2, USB |
| **Generic (no limits)** | All | All | All | ✅ | All | All | Serial |

What the built-in BIOS and the chips offer:

| Motherboard | Clock | Disks | Start from CD | Power management | Up to v0.0.47 called |
|---|---|---|---|---|---|
| **IBM XT (8088)** | No: DOS asks for the date and time | Floppies and hard disks, no CD-ROM drive | – | – | XT |
| **IBM AT (80286)** | ✅ | IDE | – | – | AT |
| **386 ISA** | ✅ | IDE | – | – | AT, with an 80386 |
| **420ZX (486)** | ✅ | IDE | ✅ | APM | |
| **486 PCI** (only in older projects) | ✅ | IDE with DMA | ✅ | APM | 486 with PCI |
| **430VX (Pentium)** | ✅ | IDE with DMA | ✅ | APM | Pentium with PCI |
| **430TX (Pentium, ACPI)** | ✅ | IDE with DMA | ✅ | APM, ACPI | Pentium with ACPI |
| **440FX (external BIOS)** | ✅ | IDE with DMA | ✅ | APM | |
| **440BX (Pentium II and III, AGP)** | ✅ | IDE with Ultra DMA/33 | ✅ | APM, ACPI | |
| **Generic (no limits)** | ✅ | IDE | ✅ | – | Unrestricted |

- The other lists only show what fits. When you change the motherboard, a part that does not fit is replaced by the nearest one that does
- A project from an earlier version keeps all its parts, also those that are not offered for its motherboard any more, such as a 3D card with a 486. Once you change such a part, it is not in the list again
- **420ZX (486)** has the chips that Intel made for a 486 with PCI. The processor moves the data of its disks, as in real ones
- **486 PCI** has the chips of the 430VX, which no real 486 motherboard had. It is not offered any more, but projects that have it keep it. If you change it to **420ZX (486)**, an installed Windows 95 needs a [repair](../../guides/windows-95-3.1-emulator.md#windows-95-moved-to-420zx-486)
- The 440FX was made for the Pentium Pro and the Pentium II. It needs [SeaBIOS](#use-another-bios)
- **440BX (Pentium II and III, AGP)** has the chips of most PCs from 1998 to 2000, and is the only one with more than 256 MB. Its memory comes in modules, so the size is a multiple of 16 MB. The AGP slot is there, but there is no card for it yet: the Voodoo3 and the GeForce 3 go in a PCI slot
- **Generic (no limits)** is no real motherboard: every part fits, also where no real PC had it. It is how the PC was before there was a choice, so projects from then open with it, and their parts stay the same. One thing was added since: EGA and later adapters have their BIOS in a ROM of their own, which the desktop of some Linux systems needs. **File → New PC...** always takes a real one. Keep the motherboard of a PC with an installed system: with another one, Windows can ask for new drivers
- With [another BIOS](#use-another-bios), the motherboard only decides the hardware
- Systems from the late 1990s and later, such as Linux, need **420ZX (486)** or later. Their BIOS has the memory map, large disks, PCI interrupts and power management (APM), and from the Pentium a description of the machine (SMBIOS)
- With power management, the system can turn the PC off when it shuts down. The picture goes black, and **Emulation → Reset** turns the PC on again. Linux needs `apm=power-off` as a boot option for that, except with **430TX (Pentium, ACPI)** and **440BX (Pentium II and III, AGP)**
- **Emulation → Press Power Button** asks the system to shut down, as the button of a real PC does. Windows 2000 and XP and newer Linux systems do, on **430TX (Pentium, ACPI)** and **440BX (Pentium II and III, AGP)**. Other systems do not listen to it, and nothing happens: shut them down from their own menu
- These two also describe their parts to the system, which finds the Sound Blaster 16 and the PS/2 mouse by itself. Choose the motherboard before you install: Windows 2000 and XP may not start with another one

### Use Another BIOS

The built-in BIOS, HemuBIOS, needs no file. To use another one, mount its file as **BIOS** under **View → Mount Points** and choose **Emulation → Reset**. Eject it to get HemuBIOS back.

| BIOS | Motherboard | Result |
|---|---|---|
| [SeaBIOS](https://www.seabios.org/) 1.16.3, `bios.bin` or `bios-256k.bin` | **440FX (external BIOS)** | Works: starts from floppy, hard disk and CD. Tested with FreeDOS, Windows 3.1, Windows 95 and Tiny Core Linux |
| Bochs BIOS | Any | Does not work. It relies on details of the Bochs emulator that real hardware does not have |

- A BIOS only works with the chipset it was made for. SeaBIOS stops with a black screen on the others
- The BIOS file does the start-up test, the start screen, the keyboard and the disks. Power management and ACPI are only there if the BIOS brings them
- An EGA, VGA, SVGA, Voodoo3 or GeForce 3 adapter has its own video BIOS from Hemulator, as a real card has. MDA, Hercules and CGA have none, so the BIOS has to know them
- **Start from** is stored in the clock memory the way SeaBIOS reads it. Another BIOS may have its own setup for that
- An installed Windows can ask for new drivers when you change to **440FX (external BIOS)**, since it is another motherboard

### Processor

8086, 8088, 80186, 80188, 80286, 80386, 486 (SX, DX2, SX2, DX4), Pentium, Pentium MMX, Pentium II, Pentium III and AMD K6-2. Windows 95 needs at least a 386.

- **CPU speed** is the clock, from 4.77 to 450 MHz. **Automatic** is the usual one of the model, such as 60 MHz for the Pentium, 166 MHz for the Pentium MMX, 300 MHz for the Pentium II and the AMD K6-2, and 450 MHz for the Pentium III. It changes at once, like the turbo button of a real PC: choose a lower one if an old DOS game runs too fast, or if your computer cannot keep up with a fast one. Some systems measure the speed only when they start, so restart them if the time in programs seems wrong
- The list has the clocks that processors for the motherboard had. **Generic (no limits)** has all of them
- The 486 DX and Pentium models have a floating point unit (x87), and those from the Pentium MMX on have MMX
- **Pentium II** is for the **440BX** and **Generic** motherboards, or the **440FX** with an external BIOS. It has the instructions that programs from about 2000 on want, but needs a fast computer to keep up
- **Pentium III** adds SSE, for calculations with several numbers at once in games and video players. It is for the **440BX** and **Generic** motherboards. Windows 98 and later use it. If your computer cannot keep up with 450 MHz, choose a lower **CPU speed**
- **AMD K6-2** is a Pentium MMX with **3DNow!**, for the 3D of games from 1998 to 2001. It is for the **430VX**, **430TX** and **Generic** motherboards
- **Math coprocessor** puts one beside an 80286, 80386, 486 SX or SX2, for programs that calculate a lot. It behaves as a 387. There is none for the 8086 to 80188
- What is implemented is listed on the [x86 reference page](../../references/8086.md)

<a id="emulator-or-virtual-machine"></a>

#### Virtual CPU

**Virtual CPU**, last in the list of processors, lets the processor of your own computer run the programs. That is much faster, and good for Windows 98, Windows XP and Linux. The other processors in the list are emulated: they have the speed that you choose, work on every computer, and are the right choice for DOS games.

- It is in the list for the motherboards that take a Pentium or later
- Programs see the Pentium model that you had, such as **Virtual CPU (Intel Pentium III)**. If you had an older processor, or the AMD K6-2, they see the newest that fits the motherboard. Choose the model first if you want another one: an installed system then finds the same processor whether it is emulated or not
- You can change between the two at any time, also while the PC runs. Nothing restarts, unless the model becomes another one
- The motherboard, memory, video adapter, 3D card, sound card and everything else work as with an emulated processor, and are chosen in the same way
- **CPU speed** is **Set by this computer**: programs see a processor that is about as fast as yours. The speed that you chose is back with an emulated processor. Old games can run too fast, so use an emulated one for them
- It has one core. The motherboards here had one processor, and programs from their time gain little from more

It needs 64-bit Windows, or Linux on a processor from Intel or AMD. If virtualization is unavailable, the processor is emulated and Hemulator opens a warning with the reason. A project keeps the choice, also when you save it on such a computer.

On Windows:

1. Open **Turn Windows features on or off** from the Start menu.
2. Select **Windows Hypervisor Platform**, and press **OK**.
3. Restart your computer. If it still does not work, turn virtualization on in the BIOS of your computer (often called VT-x, AMD-V or SVM).

On Linux it uses KVM, which needs Linux 5.16 or later. Most distributions have it ready. If the warning says that your user may not use `/dev/kvm`, add yourself to its group, log out and log in again:

```bash
sudo usermod -aG kvm $USER
```

If there is no `/dev/kvm`, turn virtualization on in the BIOS of your computer. Inside another virtual machine, its program must allow nested virtualization.

Good to know:

- Programs in real mode, which is most of DOS, are still emulated, at full speed
- Programs that draw straight to the display memory gain less than those that calculate
- Save states work with both, and one from the virtual CPU opens with the emulated one too
- With breakpoints or a trace in the debugger, the processor is emulated meanwhile
- On Windows, one PC at a time can have it. With another PC in Hemulator on the virtual CPU, the processor is emulated, and the warning says so. Close the other PC, and choose the virtual CPU again

### Memory

256 KB to 256 MB, and up to 1 GB with the **440BX**. The first 640 KB is conventional memory, and the rest is extended memory. Most DOS programs need at least 512 KB.

### Video

- **MDA**: text with 80 columns for a monochrome monitor, as in the first business PCs. Letters can be bright, underlined, reversed or blink
- **Hercules**: the text of the MDA, and graphics with 720x348 dots in programs that support the card. Programs that need a CGA do not run on it
- **CGA**: text with 40 or 80 columns, 320x200 with four colors and 640x200 with two
- **EGA**: 256 KB of memory, up to 640x350 with 16 of 64 colors, and the modes of the CGA
- **EXEGA-II**: an EGA card by Eizo from 1987. It runs what the EGA runs, and programs written for its chips can double the lines of the modes with 200 for monitors with 400. Most programs see no difference
- **VGA**: all BIOS modes, with up to 256 colors, and modes that programs make themselves by setting the registers
- **SVGA**: a Cirrus Logic GD5446 with 4 MB. It does everything the VGA does, and up to 1280x1024 with 256 colors, high and true color, and has a blitter and a hardware cursor. DOS programs find its modes through the VESA BIOS extensions 2.0, and Windows 95 has a driver for it
- **Voodoo3**: the 3dfx card Voodoo3 3000 from 1999 with 16 MB, for the Pentium models. It does everything the VGA does, and is a fast 2D card and a 3D card in one: up to 1600x1200 in true color, Direct3D and Glide. Windows 95 and 98 need 3dfx's driver, and Windows XP has its own: see [Drivers](../../guides/recommended-windows-pcs.md#drivers). 3D has 16-bit color, as on the real card
- **GeForce 3**: the NVIDIA card from 2001 with 64 MB, for the Pentium models. It does everything the VGA does, shows up to 1600x1200 in true color, and draws in 2D and 3D, with vertex and pixel shaders. The 3D has been tried with OpenGL programs in Linux (the driver `nouveau`), and with the tests of `dxdiag` in Windows XP, which has a driver for the card, but not with games. NVIDIA's own drivers have not been tried. The processor of your computer draws the 3D, on several cores, so large pictures with many layers are slow

With the MDA and the Hercules, **Monitor color** in **View → Machine** makes the picture green, amber or white. It changes at once.

The picture is made line by line, so colors, modes and scrolling can change in the middle of it.

### 3D Card

Choose a card under **3D card** in **View → Machine**. It is beside the video adapter and takes over the picture while a program uses it, so it only works in full screen. It needs a motherboard for the Pentium, or a 486 or later in a generic PC. With the video adapter **Voodoo3** the choice is grayed out, because that is a 3D card itself.

- **3dfx Voodoo**: 4 MB, up to 640x480 with a depth buffer
- **3dfx Voodoo2**: 12 MB, up to 800x600 with a depth buffer, and two textures at a time

Your computer draws for these cards, the Voodoo3 and the GeForce 3 with its processor or its graphics card. Hemulator times both, and uses the faster one: the graphics card for games that draw many layers over each other, and the processor for simple 3D. The picture is the same. The graphics card needs Vulkan, Direct3D 12 or Metal; without them, or if it stops working, the processor draws. The inspector shows the name of the graphics card.

To draw with the processor only, turn off **3D with the graphics card** in the [settings](../configuration.md) (Ctrl+,). If you have used version 0.0.52 or 0.0.53, it is off until you turn it on.

Install 3dfx's driver for the card in Windows 95, and then the version of DirectX that the driver asks for. Direct3D and Glide programs work with both cards. Windows 98, 2000 and XP have not been tested; 3dfx's drivers for 2000 and XP have no Direct3D for these cards. DOS programs for Glide need `GLIDE2X.OVL` for the same card, which comes with the game or the driver. The [reference page](../../references/voodoo.md) lists what is implemented.

### Sound

The PC speaker plays tones and digitized sound. Choose **Sound Blaster 16** under **View → Machine** for a sound card with OPL3 music (AdLib) and General MIDI. It is at port 220h with IRQ 5 and DMA channels 1 and 5, and has an MPU-401 at 330h. DOS programs find it with this line in `AUTOEXEC.BAT`:

```
SET BLASTER=A220 I5 D1 H5 P330 T6
```

Music often sounds best with **General MIDI**. Choose that in the setup program of the game, with port 330h. The instruments are built in. If the game also offers **Roland Sound Canvas** (SC-55 or GS), choose that: the effects and changed sounds of such music are played too, but with the same built-in instruments.

**Ensoniq AudioPCI (PCI)** is a card for the PCI bus, for the motherboards with PCI and in place of the Sound Blaster 16. Systems with Plug and Play find it by themselves and it moves the sound from the memory on its own. It is for Windows XP and Linux, which have a driver for it. Windows 98 finds it as **PCI Multimedia Audio Device** and has no driver of its own. Creative's driver for the **Sound Blaster PCI 128** works: music and sound effects play at the same time. Install it with the setup program of its CD-ROM. The driver alone, chosen in the Device Manager, starts with the sound turned off and has no volume control. The Sound Blaster 16 works there without all that. DOS programs do not know the card, so choose the Sound Blaster 16 for DOS too. Windows XP calls it **Creative Sound Blaster PCI** and sets it up at the first start, at a low volume. The card has no synthesizer of its own; Windows XP plays MIDI music with one in software.

**Sound on the printer port** is for DOS games from about 1988 to 1993 that know no sound card in your PC, or to hear what came before them. Choose one under **View → Machine**, and then in the setup of the game. Both are on LPT1, work with every motherboard, and the printer still prints:

- **Covox Speech Thing**: a converter without a chip, which many people built themselves. Programs call it Covox, or a DAC on LPT1.
- **Disney Sound Source**: plays 7,000 samples a second. Programs can find it by themselves.

A game sends each sample itself, so choose a CPU that is fast enough for it. Both work best without the virtual CPU.

**Gravis UltraSound** is a second sound card with 1 MB of memory for samples, which many demos and some games of the 1990s sound best with. Turn it on under **View → Machine**; it works beside the Sound Blaster and needs any motherboard but the XT. It is at port 240h with IRQ 11 and DMA channel 3. Programs find it with this line in `AUTOEXEC.BAT`:

```
SET ULTRASND=240,3,3,11,11
```

Choose the same values if a setup program asks for them. The card starts as `ULTRINIT` from its driver disk would set it up, so that program is not needed. Programs that bring their own samples, as most demos do, need nothing more. Programs that play music with the instruments of the card also need the files of the driver disk, which are not included, and `SET ULTRADIR=` with their folder.

**MIDI card: Roland MPU-401** under **View → Machine** is for DOS games from the late 1980s and early 1990s that do not find the MPU-401 of a Sound Blaster, because they need the intelligent mode of Roland's own card. It is at port 330h with IRQ 2, which is IRQ 9 from the 80286 on, and plays with the built-in General MIDI instruments. It works alone, also in an XT, or beside the other sound cards. A Sound Blaster 16 then leaves port 330h to it, and keeps the rest. The card does not fit the two motherboards with ACPI, which need its interrupt themselves, and on those with PCI not together with both the NE2000 and the Gravis UltraSound.

### Modem and Internet

Choose a U.S. Robotics Sportster under **View → Machine → Modem**: 28,800 bit/s, or 56K. It is on COM2 (2F8h, IRQ 3) and follows the usual AT commands. Dialing and the handshake are heard, until the connection is made, as with `ATM1`.

Whatever number it calls, a provider in Hemulator answers. It needs no extra software and no administrator rights:

| | |
|---|---|
| Phone number | `555-0156` |
| User name and password | `hemulator`, `hemulator` |
| Protocol | PPP, with PAP, CHAP or a text login |
| Address | `10.56.0.2`, assigned |
| DNS server | `10.56.0.1`, assigned |

- **Web**: pages are fetched by the provider, which also opens the encrypted sites that an old browser cannot. Type `http://`, not `https://`. The start page is `http://www.hemulator/`
- **Safe mode**, on from the start: only web pages and pictures come through, without scripts, ActiveX, Java and downloads. Other programs are stopped
- **Other programs**, with safe mode off: TCP and UDP connections go out as they are, for example telnet, IRC and passive FTP. Ports 25, 135, 137 to 139 and 445 are closed
- **Help for old browsers**: pictures get smaller, in formats that they know, and pages lose what only new browsers understand
- **Security**: the PC reaches the public internet, but not your computer or local network, unless you allow it. Nothing can connect to the PC from outside

Each of these can be turned on and off below the modem under **View → Machine → Network**, also during a call.

The guide shows [how to set it up in Windows](../../guides/windows-95-3.1-emulator.md#dial-up-to-the-internet).

### Network Card

Choose a card under **View → Machine → Network card**:

- **NE2000 compatible** is an Ethernet card for the ISA bus, which DOS, Windows 3.11, Windows 95 and later, OS/2 and Linux have drivers for. You tell the driver its ports and interrupt. The XT has no slot for it
- **Realtek RTL8029AS** is the same kind of card for the PCI bus, for the motherboards with PCI. Systems with Plug and Play, such as Windows 95 and later and Linux, find it and set it up themselves
- **Realtek RTL8139** is a card for the PCI bus with 100 Mbit/s, one of the most common of its time. It moves the data to and from the memory by itself, so it is much faster than the other two. Windows XP and Linux have a driver for it

| | NE2000 compatible | Realtek RTL8029AS | Realtek RTL8139 |
|---|---|---|---|
| Speed | 10 Mbit/s | 10 Mbit/s | 100 Mbit/s |
| Ports | 300h to 31Fh | C000h to C01Fh, unless the system moves them | C000h to C0FFh, and memory at E3000000h, unless the system moves them |
| Interrupt | IRQ 10 | IRQ 11, unless the system chooses another | The same |

| | |
|---|---|
| Address of the PC | `10.56.1.2`, assigned by DHCP |
| Router and DNS server | `10.56.1.1`, assigned by DHCP |
| Subnet mask | `255.255.255.0` |

Unless you choose something else, the cable goes to a router inside Hemulator, which shares the internet connection of your computer (NAT). It needs no extra software and no administrator rights. Unlike the modem, it has no dialing, no speed limit of a telephone line, and no web proxy: what programs send and receive passes unchanged, on every port.

- **Network card: network** chooses what the cable is plugged into: **Internet through this computer (NAT)**, **Straight to your local network (bridge)**, see [Bridge](#bridge), or **Not connected**. It changes at once, without a restart
- **Network card: reach local network** is for the router, and has no effect on the bridge. It lets the PC reach your computer and the other devices on your network. It is off from the start, and changes at once. Turning it off also ends the connections that it allowed
- **Network card: address** is the hardware (MAC) address of the card. It is made when the card is added, and saved in the project. Two copies of a project have the same address, which does not matter behind this router. **Make a new address** gives the card another one
- **A project cannot open your network by itself.** When you open a project that someone else made, or that you moved or unpacked from a package, and it wants to reach the local network, that is turned off and the status bar says so. Turn it on under **View → Machine** to allow it. Hemulator remembers that for this project file. The project file keeps what it asked for, also when you save it again without allowing it. The same holds for **Modem: reach local network**. Projects in **File → Recent** that had it on in an earlier version, before this permission existed, keep it on
- The settings of the modem (**Modem: …**) do not apply to the card, also in a PC that has both
- An old browser gets web pages as they are, so sites that demand modern encryption do not open in it. The modem's provider helps with that; the card is a plain network connection

In the PC, the driver of the NE2000 compatible card needs the ports and the interrupt above. The rest comes from DHCP.

| System | Driver for the NE2000 compatible card | Tested |
|---|---|---|
| DOS | A packet driver, such as the one of Crynwr: `NE2000 0x60 10 0x300`. Programs for it, such as mTCP, do the rest: `DHCP`, `PING`, `FTP`, `TELNET`, `HTGET` | FreeDOS with mTCP |
| Linux | `modprobe ne io=0x300 irq=10`, then a DHCP client such as `udhcpc -i eth0` | Tiny Core 15 |
| Windows 95 and later | **Control Panel → Add New Hardware**, choose the hardware yourself: **Network adapters → Novell/Anthem → NE2000 Compatible**, with interrupt 10 and I/O range 300 to 31F. Add the protocol **TCP/IP** under **Control Panel → Network** if it is not there. The same can be done in one place: **Control Panel → Network → Add → Adapter**, then **Properties → Resources** of the adapter. Windows 98 suggests other values and marks them with a star, because they are taken: type `10` and `300 - 31F` in their place | Windows 95 OSR2, Windows 98 SE |
| Windows for Workgroups 3.11 | **Network Setup → Drivers → Add Adapter → NE2000 Compatible**, interrupt 10 and base I/O port 300h. TCP/IP is a separate download from Microsoft (TCP/IP-32). If the network does not start, see that `CONFIG.SYS` has the line `DEVICE=C:\WINDOWS\IFSHLP.SYS`, which Windows normally adds | Windows for Workgroups 3.11 with TCP/IP-32 3.11b: an address, ping, names and a page over Telnet. No browser yet |
| Windows 3.1 | Has no network of its own. Load the packet driver and then `WINPKT 0x60` before `WIN`; programs for DOS then use the network in an MS-DOS Prompt. Without `WINPKT` such a program can stop Windows | Windows 3.1 on DOS 6.22, with mTCP |

The Realtek RTL8029AS:

| System | Driver | Tested |
|---|---|---|
| Linux | `ne2k-pci`, which loads by itself. Then a DHCP client such as `udhcpc -i eth0`, if the system does not start one | Tiny Core 15, with and without ACPI |
| Windows 95 and later | Found at the first start as a **PCI Ethernet Controller**. Windows 95 has no driver for it: give the wizard the folder with the one from Realtek (`NETRTP.INF`, `RTL8029.SYS`). It works without a restart. Windows 98 finds it as **Realtek RTL8029(AS) PCI Ethernet NIC** and has a driver: press **Next** until it is installed, with the CD of Windows in the drive, and restart | Windows 95 OSR2 with the driver of Realtek, version 5.06, and Windows 98 SE with its own |
| DOS | The packet driver of Realtek, `PCIPKT 0x60`, which finds the card itself. Realtek also has NDIS and ODI drivers | FreeDOS with mTCP |

The Realtek RTL8139:

| System | Driver | Tested |
|---|---|---|
| Linux | `8139too`, which loads by itself | Lubuntu 18.04 |
| Windows XP | Has a driver, and sets it up by itself at the first start | Windows XP SP3: 20 MB from the internet in 2 seconds, against 18 with the RTL8029AS |
| Windows 95 to 2000, DOS | Take one from Realtek if the system has none for it | Not yet |

What a router with NAT cannot carry goes over the [bridge](#bridge) on Linux. Without it:

| | Instead |
|---|---|
| Connections to the PC from outside: servers, active FTP, and games that expect them | Passive FTP |
| IPX, NetBEUI and other protocols than IP: file sharing between old Windows machines, IPX games | Nothing yet |
| Broadcasts and multicast, such as finding other computers on the network | Type the address |
| Other IP protocols than TCP, UDP and ping, such as those of some VPNs, and IPv6 | Nothing yet |
| `traceroute` | Nothing yet |

- **Ping** of other computers works on Windows, macOS and most Linux distributions. On the others, only the router answers
- **Internet Explorer in Windows 98** starts the sign-up for MSN in place of the first page, each time until it is done. A network card needs no sign-up. To skip it, open `regedit` and give `HKEY_CURRENT_USER\Software\Microsoft\Internet Connection Wizard` the binary value `Completed` with `01 00 00 00`
- **Names** are looked up by the DNS server that your computer uses, whatever a program asks for

#### Bridge

With a bridge, the PC is a computer of its own on your local network, beside your real ones. It gets its address from your own router, other computers can connect to it, and everything that Ethernet carries goes through: shared folders and printers, servers, IPX and NetBEUI.

**It opens your network and the PC to each other.** Old systems have known security holes, so only connect one that you trust, to a network that you trust. Hemulator asks before it connects. A project cannot turn the bridge on by itself: when you open one that wants it for the first time, the cable is not plugged in until you choose the bridge under **View → Machine**.

The bridge is only there on Linux so far. It needs two things that an administrator makes once: a network bridge that your network adapter is in, and a TAP device in it that belongs to you. Hemulator never changes the network of your computer, and needs no administrator rights itself.

These commands make them until the next restart. Put in the name of your network adapter (`ip link` lists them) for `enp3s0`. **The network of your computer is interrupted**, since its address moves from the adapter to the bridge, so do not do this over a remote connection:

```bash
sudo ip link add br0 type bridge
sudo ip link set br0 up
sudo ip tuntap add dev hemu0 mode tap user $USER
sudo ip link set hemu0 master br0 up
sudo ip addr flush dev enp3s0
sudo ip link set enp3s0 master br0
sudo dhclient br0        # or another DHCP client
```

To keep it after a restart, make the same bridge and TAP device in the network settings of your distribution, such as NetworkManager or systemd-networkd.

- Hemulator takes the first TAP device that is free and in a bridge. Every PC that runs at the same time needs one: `hemu0`, `hemu1` and so on
- Your computer and the PC reach each other too
- Use an adapter with a cable. A Wi-Fi adapter can normally only send with its own address, so it cannot be in a bridge
- Two copies of a project have the same hardware address, and cannot be on one network. Choose **Make a new address** under **Network card: address** in one of them
- If the PC gets no address, look at the firewall of your computer. Docker, for example, can block what passes through a bridge

If the bridge cannot be used, a message says why, and the cable is not plugged in. Hemulator never uses the router in its place.

Tested with FreeDOS and mTCP: an address from a DHCP server on the network, connections to the host and another computer, and a connection from the other computer to the PC.

### PCI Bus

The motherboards with PCI, and generic PCs from the 486, have a PCI bus with a host bridge, a PIIX3 (with ACPI a PIIX4, and with the 420ZX an 82378ZB, which has no IDE controller), the SVGA adapter, the Voodoo3 or the GeForce 3, the 3D card, and the PCI BIOS (INT 1Ah, AH=B1h).

### Hard Disk and CD-ROM Drive

All machines from the 80286 have an IDE controller with the hard disk and an ATAPI CD-ROM drive. DOS needs a driver for the CD-ROM drive: any ATAPI driver in `CONFIG.SYS`, and `MSCDEX` in `AUTOEXEC.BAT`. Audio tracks are heard together with the PC speaker, or through the mixer of the sound card.

An XT uses its hard disks through the BIOS and has no CD-ROM drive.

The PC can start from a bootable CD if it has a motherboard with PCI or is a generic PC. The start screen shows whether the disc is bootable. A PC with a new hard disk, or one that cannot start, starts from the CD by itself, and from the hard disk when an operating system is installed there. To start from the CD anyway, choose **CD, then floppy, then hard disk** in **View → Machine → Start from**. Press Esc on the start screen to stop the countdown, and Enter to go on. If the disc has the image of a boot floppy, that is drive A: and a mounted Floppy A: becomes B:. If it has the image of a hard disk, that is drive C: and your own hard disks come after it, so your C: is D: while you run from the CD. Nothing can be written to the disk on the CD.

The start floppy of Windows 98 calls the CD drive E:, and the installed Windows calls it D:. If Windows 98 asks for its CD although it is in the drive, press **OK** and type `D:\WIN98` under **Copy files from**.

### Keyboard, Mouse and Ports

- **Keyboard**: every key goes to the PC by its position. Load `KEYB` in DOS for a [national layout](../controls.md#national-keyboard-layouts-pc). Hold **Right Ctrl** for the emulator's own shortcuts, see [PC/DOS Keyboard Input](../controls.md#pc-dos-keyboard-input)
- **Ctrl+Alt+Delete**: choose **Emulation → Send Ctrl+Alt+Delete** to send the combination to the PC even if the host OS intercepts the physical keys
- **Mouse**: a Microsoft serial mouse on COM1, with a built-in driver for DOS (INT 33h). The motherboards with PCI can have a **PS/2 mouse** with a wheel instead: choose it under **View → Machine → Mouse** before you install the operating system. The driver for DOS works with both. The motherboards for a Pentium or later can have a **USB mouse**, also with a wheel, for systems that have drivers for USB 1.1 (UHCI), such as Linux. The USB controller is only in the PC together with this mouse. The BIOS does not use it, so a system without drivers has no mouse, except programs that use the built-in driver for DOS. Click the picture to capture it, and press Ctrl+F10 to release it
- **Gamepad**: a gamepad is a joystick with four buttons on the [game port](../controls.md#pc-joystick), and a second one is joystick 2. In Windows 95, calibrate it under **Control Panel → Joystick** first
- **Serial ports**: COM1 with the serial mouse, and COM2 for the modem
- **Printer**: a printer is always connected to LPT1, see [Printing](#printing)

### Printing

The PC has a parallel port (LPT1 at 378h, IRQ 7) with a printer that saves what it prints as files. Print from any DOS program, or with `COPY FILE.TXT PRN`. In Windows, add the printer **Generic / Text Only** on LPT1.

A few seconds after the last character, the document is saved in `printouts/pc/` in the data folder, which **Help → Open Data Folder** shows. The log has the name of the file.

- Text is saved as a `.txt` file. Bold, underlined and other codes for Epson printers are left out, and so are pictures. A form feed stays between two pages
- PostScript is saved as it is, in a `.ps` file. To print pictures and fonts from Windows, add a PostScript printer such as the **Apple LaserWriter**, and open the file with a PostScript viewer

## Project Files

A `.hemu` project file keeps the mounted disks and the hardware settings, and what is on the disks stays in their image files. Save one with **File → Save Project** and open it with **File → Open Project**. It is a text file that can also be written by hand:

```json
{
  "version": 2,
  "system": "pc",
  "mounts": {
    "FloppyA": "dos622_boot.img",
    "HardDrive": "freedos.img",
    "HardDrive2": "shared"
  },
  "machine": {
    "boot_priority": "FloppyFirst",
    "cpu_model": "Intel8086",
    "memory_kb": 640,
    "video_mode": "CGA"
  }
}
```

Only `version` and `system` are required. An unknown value is replaced by the default, and the status bar says so. A project with an unknown motherboard does not open, since an installed system could be damaged by another machine. A value that does not fit the motherboard is not used.

| Setting | Default | Values |
|---------|---------|--------|
| `machine_type` | `Unrestricted` | `Unrestricted`, `Xt`, `At`, `Isa386`, `Intel420`, `Pci486`, `PciPentium`, `AcpiPentium`, `Pentium440Fx`, `Pentium440Bx` |
| `cpu_model` | `Intel8086` | `Intel8086`, `Intel8088`, `Intel80186`, `Intel80188`, `Intel80286`, `Intel80386`, `Intel80486`, `Intel80486SX`, `Intel80486DX2`, `Intel80486SX2`, `Intel80486DX4`, `IntelPentium`, `IntelPentiumMMX`, `IntelPentiumII`, `IntelPentiumIII`, `AmdK62` |
| `cpu_speed` | `Automatic` | `Automatic`, or MHz: `4.77`, `6`, `8`, `10`, `12`, `16`, `20`, `25`, `33`, `40`, `50`, `60`, `66`, `75`, `90`, `100`, `120`, `133`, `150`, `166`, `200`, `233`, `266`, `300`, `333`, `350`, `400`, `450` |
| `processor_mode` | `Emulated` | `Emulated`, `Virtual`. `Virtual` needs 64-bit Windows or Linux on x86-64, and a Pentium or later from Intel in `cpu_model`, see [Virtual CPU](#virtual-cpu) |
| `coprocessor` | `off` | `on`, `off`. With the 80286, 80386, 486 SX and SX2 |
| `memory_kb` | `640` | 256 to 262144 (256 MB), with `Pentium440Bx` 16384 to 1048576 (1 GB) in steps of 16384 |
| `video_mode` | `CGA` | `MDA`, `Hercules`, `CGA`, `EGA`, `EXEGA-II`, `VGA`, `SVGA`, `Voodoo3`, `GeForce 3` |
| `monitor_color` | `Green` | `Green`, `Amber`, `White`. With the MDA and the Hercules |
| `accelerator` | `None` | `None`, `Voodoo`, `Voodoo2` |
| `sound_card` | `None` | `None`, `SoundBlaster16`, `AudioPci` (motherboards with PCI) |
| `ultrasound` | `off` | `on`, `off`. Not with the `Xt` |
| `port_sound` | `None` | `None`, `Covox`, `DisneySoundSource` |
| `midi_card` | `None` | `None`, `Mpu401`. Not with `AcpiPentium` and `Pentium440Bx` |
| `modem` | `None` | `None`, `Sportster28800`, `Sportster56K` |
| `network_card` | `None` | `None`, `Ne2000`, `Rtl8029`, `Rtl8139` (both for motherboards with PCI) |
| `network` | `Nat` | `None`, `Nat`, `Bridge`. The bridge is only used after you have allowed it for the project, see [Bridge](#bridge). An unknown value, such as one of a later version, is `None`: the cable is not plugged in |
| `network_local_network` | `off` | `on`, `off`. Only used after you have allowed it for the project, see [Network Card](#network-card) |
| `network_address` | Made for each card | The address of the card, such as `02:48:4D:12:34:56` |
| `mouse` | `Serial` | `Serial`, `Ps2`, `Usb` |
| `internet_safe_mode` | `on` | `on`, `off` |
| `internet_https_helper` | `on` | `on`, `off` |
| `internet_small_pictures` | `on` | `on`, `off` |
| `internet_simple_pages` | `on` | `on`, `off` |
| `internet_local_network` | `off` | `on`, `off`. Only used after you have allowed it for the project |
| `boot_priority` | `FloppyFirst` | `FloppyFirst`, `HardDriveFirst`, `FloppyOnly`, `HardDriveOnly`, `CdFirst`, `CdOnly` |

Files of version 1 have the settings beside `mounts`, which also works. Other systems have project files too, see [Configuration](../configuration.md#mount-points-and-project-files).

## Known Limitations

- **Sound**: recording is silent, on both sound cards. Music for the Roland MT-32 plays with the wrong instruments, also with the MIDI card. That card has no MIDI input, and has not been tried with commercial games yet. The Gravis UltraSound cannot imitate a Sound Blaster with the drivers SBOS and MegaEm; choose the Sound Blaster 16 for that
- **3D card**: only full screen, as on the real cards. The picture has visible dithering, because the filter in the output of the card is missing. 3D programs need a fast computer with the Pentium models, because they use all the time the processor has
- **Network**: only Linux has the [bridge](#bridge) to your own network. Without it nothing can connect to the PC, and only IP passes (see [Network Card](#network-card)). The fastest card has 100 Mbit/s; there is none with 1 Gbit/s. The provider of the modem has no SLIP, answers ping only at its own address, and does not support active FTP. The modem does not answer calls or send faxes
- **Disks**: hard disks can have up to 127 GB
- **Ports**: no light pen. The parallel port sends only (no EPP or ECP), and the sound devices for it are not emulated
- **Voodoo3**: only as a PCI card, and without the filter that hides the dithering of 3D pictures
- **GeForce 3**: no video overlay, second monitor, AGP or smoothed edges, and some effects of pixel shaders (reflections with bump maps) are missing
- **Video**: one video adapter at a time, so no monochrome monitor beside a color one. The Hercules has no light pen and none of the fonts of the Hercules Plus. In virtual-8086 mode, pixels and text that the video BIOS draws in graphics modes go straight to video memory, so a program that virtualizes it does not see them
- **BIOS and DOS services**: the [PC interrupt list](../../references/pc-interrupts.md) says which are supported
- **Power management**: no standby or hibernation. ACPI needs the motherboard **430TX (Pentium, ACPI)** or **440BX (Pentium II and III, AGP)**
- **Windows 95 moved to 430TX (Pentium, ACPI)**: Windows 95 is older than the chipset of this motherboard. If it was installed with another one, drive C: changes to the slower MS-DOS compatibility mode. Install Windows 95 with the motherboard you want to use, or [repair the installation](../../guides/windows-95-3.1-emulator.md#drive-c-became-slow-in-windows-95)
- **Windows 98 and XP** install and run, but few programs have been tested in them, and **Windows 2000** has not been tested at all: see the [list of operating systems](../../compatibility/operating-systems.md). Please [report](https://github.com/Hexagon/hemulator/issues/new?template=os_report.yml) how they run
- **Timing** is not cycle-accurate

For technical details, see [crates/systems/pc/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pc/README.md).

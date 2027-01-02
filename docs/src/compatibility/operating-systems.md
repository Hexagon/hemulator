---
title: "Operating Systems"
seo_title: "Operating Systems That Run on the PC | Hemulator"
description: "Which versions of DOS, Windows, Linux and other operating systems run in Hemulator's PC emulator, for each motherboard from the XT to Pentium."
parent: "Game Compatibility"
nav_order: 26
edit_url: ""
---

<!-- Written by .github/scripts/os_reports.py from docs/os-reports.json. Do not edit. -->

# Operating Systems on the PC

What runs depends on the [motherboard](../user/systems/pc.md#motherboard), which is chosen in **File → New PC...** and **View → Machine**. Choose it before you install: an installed system may not start on another one.

**[Report an operating system](https://github.com/Hexagon/hemulator/issues/new?template=os_report.yml)**, also when it runs well. Reports of problems [stay open](https://github.com/Hexagon/hemulator/issues?q=is%3Aissue+is%3Aopen+label%3A%22os+report%22) until they are solved.

## Overview

<div class="os-overview">

| Operating system | IBM XT (8088) | IBM AT (80286) | 386 ISA | 420ZX (486) | 486 PCI | 430VX (Pentium) | 430TX (Pentium, ACPI) | 440FX (external BIOS) | 440BX (Pentium II and III, AGP) | Generic (no limits) |
|---|:---:|:---:|:---:|:---:|:---:|:---:|:---:|:---:|:---:|:---:|
| **MS-DOS 3.3** | ? | ? | ? | ? | ? | ? | ? | ? | ? | ✅ |
| **MS-DOS 6.21** | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| **MS-DOS 6.22** | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| **FreeDOS 1.4** | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| **Windows 3.1** | – | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| **Windows for Workgroups 3.11** | – | – | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| **Windows 95 OSR2** | – | – | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ? | ✅ |
| **Windows 98 SE** | – | – | – | ✅ | ✅ | ✅ | 🟡 | ✅ | ✅ | 🟡 |
| **Windows 2000** | – | – | – | – | – | ? | ? | ? | ? | ? |
| **Windows XP** | – | – | – | – | – | ? | ✅ | ? | ✅ | ✅ |
| **Small Linux 0.8.1** | – | – | ? | ? | ? | ? | ? | ? | ? | ✅ |
| **Debian 8** | – | – | – | – | – | 🟡 | ✅ | 🟡 | 🟡 | 🟡 |
| **Ubuntu 14.04** | – | – | – | – | – | – | – | ? | ✅ | ? |
| **Tiny Core Linux 15** | – | – | – | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| **OpenBSD 7.8** | – | – | – | – | – | 🟡 | 🟡 | 🟡 | 🟡 | 🟡 |
| **KolibriOS** | – | – | – | – | – | ✅ | ✅ | ✅ | ✅ | ✅ |
| **ReactOS 0.4.15** | – | – | – | – | – | 🟡 | 🟡 | 🟡 | 🟡 | ❌ |

</div>

✅ works · 🟡 runs, with problems or only partly tested · ❌ does not start · ? not tested yet · – needs a newer PC than this

**Version** below is the first version with that result, or the one in the newest report.

## IBM XT (8088)

8088 and up to 640 KB of memory, for DOS.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.21 | ✅ Works | 0.0.51 | Installed on the hard disk ([#1406](https://github.com/Hexagon/hemulator/issues/1406)) |
| MS-DOS 6.22 | ✅ Works | 0.0.46 | Installs from its floppies and starts from the hard disk |
| FreeDOS 1.4 | ✅ Works | 0.0.46 | Starts from a floppy |

</div>

**Not tested yet**: MS-DOS 3.3.

**Needs a newer PC**: Windows 3.1 (a 286), Windows for Workgroups 3.11 (a 386), Windows 95 OSR2 (a 386), Windows 98 SE (a 486), Windows 2000 (a Pentium), Windows XP (a Pentium), Small Linux 0.8.1 (a 386), Debian 8 (a Pentium), Ubuntu 14.04 (a Pentium II), Tiny Core Linux 15 (a 486), OpenBSD 7.8 (a Pentium), KolibriOS (a Pentium), ReactOS 0.4.15 (a Pentium).

## IBM AT (80286)

80286 and up to 16 MB of memory. It cannot start from a CD.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.21 | ✅ Works | 0.0.51 | Installed on the hard disk ([#1411](https://github.com/Hexagon/hemulator/issues/1411)) |
| MS-DOS 6.22 | ✅ Works | 0.0.48 | Starts from the hard disk and runs Windows 3.1 |
| FreeDOS 1.4 | ✅ Works | 0.0.46 | Starts from a floppy |
| Windows 3.1 | ✅ Works | 0.0.48 | Standard mode, to the Program Manager |

</div>

**Not tested yet**: MS-DOS 3.3.

**Needs a newer PC**: Windows for Workgroups 3.11 (a 386), Windows 95 OSR2 (a 386), Windows 98 SE (a 486), Windows 2000 (a Pentium), Windows XP (a Pentium), Small Linux 0.8.1 (a 386), Debian 8 (a Pentium), Ubuntu 14.04 (a Pentium II), Tiny Core Linux 15 (a 486), OpenBSD 7.8 (a Pentium), KolibriOS (a Pentium), ReactOS 0.4.15 (a Pentium).

## 386 ISA

80386 and up to 16 MB of memory. It cannot start from a CD.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.21 | ✅ Works | 0.0.51 | Installed on the hard disk ([#1413](https://github.com/Hexagon/hemulator/issues/1413)) |
| MS-DOS 6.22 | ✅ Works | 0.0.46 | Installs from its floppies and starts from the hard disk. Runs Windows 3.1 |
| FreeDOS 1.4 | ✅ Works | 0.0.46 | Starts from a floppy |
| Windows 3.1 | ✅ Works | 0.0.46 | 386 enhanced mode, with the MS-DOS Prompt |
| Windows for Workgroups 3.11 | ✅ Works | 0.0.53 | Installs on MS-DOS 6.22 and runs in 386 enhanced mode, with VGA. The network has not been tested |
| Windows 95 OSR2 | ✅ Works | 0.0.47 | Installs and starts to the desktop with 16 MB and VGA |

</div>

**Not tested yet**: MS-DOS 3.3, Small Linux 0.8.1.

**Needs a newer PC**: Windows 98 SE (a 486), Windows 2000 (a Pentium), Windows XP (a Pentium), Debian 8 (a Pentium), Ubuntu 14.04 (a Pentium II), Tiny Core Linux 15 (a 486), OpenBSD 7.8 (a Pentium), KolibriOS (a Pentium), ReactOS 0.4.15 (a Pentium).

## 420ZX (486)

486 and up to 128 MB of memory. The presets for Windows 3.1 and Windows 95 use it.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.21 | ✅ Works | 0.0.53 | Starts from its floppy, to the command prompt |
| MS-DOS 6.22 | ✅ Works | 0.0.48 | Starts from the hard disk and runs Windows 3.1 |
| FreeDOS 1.4 | ✅ Works | 0.0.48 | Starts from a floppy |
| Windows 3.1 | ✅ Works | 0.0.48 | An installation from another motherboard starts to the Program Manager |
| Windows for Workgroups 3.11 | ✅ Works | 0.0.53 | An installation from the 386 starts in 386 enhanced mode, to the Program Manager, with VGA |
| Windows 95 OSR2 | ✅ Works | 0.0.48 | Installs and starts to the desktop, with SVGA. One that is moved here from another motherboard needs a [repair](../guides/windows-95-3.1-emulator.md#windows-95-moved-to-420zx-486) |
| Windows 98 SE | ✅ Works | 0.0.51 | Runs from the hard disk |
| Tiny Core Linux 15 | ✅ Works | 0.0.48 | Starts from the CD to the desktop, with network card and power off |

</div>

**Not tested yet**: MS-DOS 3.3, Small Linux 0.8.1.

**Needs a newer PC**: Windows 2000 (a Pentium), Windows XP (a Pentium), Debian 8 (a Pentium), Ubuntu 14.04 (a Pentium II), OpenBSD 7.8 (a Pentium), KolibriOS (a Pentium), ReactOS 0.4.15 (a Pentium).

## 486 PCI

486 and up to 64 MB of memory. Only projects from v0.0.48 and earlier have it: **420ZX (486)** took its place.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.21 | ✅ Works | 0.0.53 | Starts from its floppy, to the command prompt |
| MS-DOS 6.22 | ✅ Works | 0.0.46 | Starts from the hard disk and runs Windows 3.1 |
| FreeDOS 1.4 | ✅ Works | 0.0.46 | Starts from a floppy |
| Windows 3.1 | ✅ Works | 0.0.46 | 386 enhanced mode, with the MS-DOS Prompt |
| Windows for Workgroups 3.11 | ✅ Works | 0.0.48-1 | Installed on MS-DOS 6.22, with VGA. In 0.0.48-1 and earlier it stops with an error about the video if `CONFIG.SYS` loads `DISPLAY.SYS` (code pages): take that line out |
| Windows 95 OSR2 | ✅ Works | 0.0.48-1 | Installs and runs, with SVGA, Sound Blaster 16 and modem |
| Windows 98 SE | ✅ Works | 0.0.51 | Installed on the hard disk ([#1417](https://github.com/Hexagon/hemulator/issues/1417)) |
| Tiny Core Linux 15 | ✅ Works | 0.0.46 | Starts from the CD |

</div>

**Not tested yet**: MS-DOS 3.3, Small Linux 0.8.1.

**Needs a newer PC**: Windows 2000 (a Pentium), Windows XP (a Pentium), Debian 8 (a Pentium), Ubuntu 14.04 (a Pentium II), OpenBSD 7.8 (a Pentium), KolibriOS (a Pentium), ReactOS 0.4.15 (a Pentium).

## 430VX (Pentium)

Pentium, Pentium MMX or AMD K6-2 and up to 128 MB of memory.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.21 | ✅ Works | 0.0.53 | Starts from its floppy, to the command prompt |
| MS-DOS 6.22 | ✅ Works | 0.0.46 | Starts from the hard disk and runs Windows 3.1 |
| FreeDOS 1.4 | ✅ Works | 0.0.46 | Starts from a floppy |
| Windows 3.1 | ✅ Works | 0.0.46 | 386 enhanced mode, with the MS-DOS Prompt |
| Windows for Workgroups 3.11 | ✅ Works | 0.0.53 | An installation from the 386 starts in 386 enhanced mode, to the Program Manager, with VGA |
| Windows 95 OSR2 | ✅ Works | 0.0.46 | Installs and runs, with sound, modem and 3D card |
| Windows 98 SE | ✅ Works | 0.0.49 | Installs from the CD and runs, with SVGA and Sound Blaster 16. Both network cards work, with a web page in Internet Explorer 5 (tried in 0.0.50). The Voodoo3 works with 3dfx's driver, with Direct3D and Glide (tried in 0.0.52). Modem and programs have not been tested ([#1259](https://github.com/Hexagon/hemulator/issues/1259)) |
| Debian 8 | 🟡 Partly | 0.0.53 | The installer starts from the CD. An installation has not been tested |
| Tiny Core Linux 15 | ✅ Works | 0.0.46 | Desktop from the CD, with network card. Turning the PC off needs the boot option `apm=power-off` |
| OpenBSD 7.8 | 🟡 Partly | 0.0.46 | The installer starts. An installation has not been tested |
| KolibriOS | ✅ Works | 0.0.46 | Starts from a floppy or the CD |
| ReactOS 0.4.15 | 🟡 Partly | 0.0.46 | Installs from the CD, but the installer can stop at 91 %, which is a fault in ReactOS |

</div>

**Not tested yet**: MS-DOS 3.3, Windows 2000, Windows XP, Small Linux 0.8.1.

**Needs a newer PC**: Ubuntu 14.04 (a Pentium II).

## 430TX (Pentium, ACPI)

Pentium, Pentium MMX or AMD K6-2 and up to 256 MB of memory. The choice for the newest systems.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.21 | ✅ Works | 0.0.53 | Starts from its floppy, to the command prompt |
| MS-DOS 6.22 | ✅ Works | 0.0.46 | Starts from the hard disk and runs Windows 3.1 |
| FreeDOS 1.4 | ✅ Works | 0.0.46 | Starts from a floppy |
| Windows 3.1 | ✅ Works | 0.0.46 | 386 enhanced mode, with the MS-DOS Prompt |
| Windows for Workgroups 3.11 | ✅ Works | 0.0.53 | An installation from the 386 starts in 386 enhanced mode, to the Program Manager, with VGA |
| Windows 95 OSR2 | ✅ Works | 0.0.46 | A new installation works. One that is moved here from another motherboard needs a [repair](../guides/windows-95-3.1-emulator.md#drive-c-became-slow-in-windows-95) |
| Windows 98 SE | 🟡 Partly | 0.0.50 | An installed system from the 430VX runs, without ACPI, and both network cards work. Setup and ACPI have not been tested |
| Windows XP | ✅ Works | 0.0.49 | Professional SP3 installs from the CD and runs, with SVGA, Sound Blaster 16 and network card, and turns the PC off. The GeForce 3 and the Voodoo3 work, with Direct3D (tried in 0.0.52). Modem, web pages and programs have not been tested |
| Debian 8 | ✅ Works | 0.0.46 | Installs from the CD, starts from the hard disk and turns the PC off |
| Tiny Core Linux 15 | ✅ Works | 0.0.46 | Starts from the CD or the hard disk, with network card, and turns the PC off |
| OpenBSD 7.8 | 🟡 Partly | 0.0.46 | The installer starts. An installation has not been tested |
| KolibriOS | ✅ Works | 0.0.46 | Starts from a floppy or the CD |
| ReactOS 0.4.15 | 🟡 Partly | 0.0.46 | Installs from the CD, but the installer can stop at 91 %, which is a fault in ReactOS. An installed system starts, with SVGA |

</div>

**Not tested yet**: MS-DOS 3.3, Windows 2000, Small Linux 0.8.1.

**Needs a newer PC**: Ubuntu 14.04 (a Pentium II).

## 440FX (external BIOS)

Pentium, Pentium MMX or Pentium II, up to 256 MB of memory and SVGA. The choice for SeaBIOS instead of the built-in BIOS.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.21 | ✅ Works | 0.0.53 | Starts from its floppy, to the command prompt |
| MS-DOS 6.22 | ✅ Works | 0.0.53 | Starts from the hard disk |
| FreeDOS 1.4 | ✅ Works | 0.0.48 | Starts from a floppy, also with SeaBIOS |
| Windows 3.1 | ✅ Works | 0.0.48 | With SeaBIOS. An installation from another motherboard starts to the Program Manager |
| Windows for Workgroups 3.11 | ✅ Works | 0.0.53 | An installation from the 386 starts in 386 enhanced mode, to the Program Manager, with VGA |
| Windows 95 OSR2 | ✅ Works | 0.0.48 | With SeaBIOS. An installation from another motherboard starts to the desktop and asks for the driver of the new disk controller. A new installation has not been tested |
| Windows 98 SE | ✅ Works | 0.0.53 | An installation from another motherboard starts to the desktop, as a Virtual CPU, and asks for drivers from its CD. Setup, sound and programs have not been tested |
| Debian 8 | 🟡 Partly | 0.0.53 | The installer starts from the CD. An installation has not been tested |
| Tiny Core Linux 15 | ✅ Works | 0.0.48 | With the network card, also with SeaBIOS: desktop from the CD |
| OpenBSD 7.8 | 🟡 Partly | 0.0.53 | The installer starts. An installation has not been tested |
| KolibriOS | ✅ Works | 0.0.53 | Starts from a floppy to the desktop |
| ReactOS 0.4.15 | 🟡 Partly | 0.0.53 | The installer starts from the CD and stops at 92 % of the files, which is a fault in ReactOS |

</div>

**Not tested yet**: MS-DOS 3.3, Windows 2000, Windows XP, Small Linux 0.8.1, Ubuntu 14.04.

## 440BX (Pentium II and III, AGP)

Pentium II or Pentium III and up to 1 GB of memory, as in most PCs from 1998 to 2000.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.21 | ✅ Works | 0.0.53 | Starts from its floppy, to the command prompt |
| MS-DOS 6.22 | ✅ Works | 0.0.53 | Starts from the hard disk |
| FreeDOS 1.4 | ✅ Works | 0.0.50 | Starts from a floppy |
| Windows 3.1 | ✅ Works | 0.0.53 | 386 enhanced mode, to the Program Manager. Installed on another motherboard |
| Windows for Workgroups 3.11 | ✅ Works | 0.0.53 | An installation from the 386 starts in 386 enhanced mode, to the Program Manager, with VGA |
| Windows 98 SE | ✅ Works | 0.0.53 | Installs from the CD with the Pentium II as Virtual CPU and the Voodoo3, and runs. Glide and Direct3D work with 3dfx's driver. Sound and games have not been tested |
| Windows XP | ✅ Works | 0.0.53 | Professional SP3 installs from the CD with the Pentium III as Virtual CPU, 512 MB and the GeForce 3, and runs. Direct3D works. Sound and games have not been tested |
| Debian 8 | 🟡 Partly | 0.0.53 | The installer starts from the CD. An installation has not been tested |
| Ubuntu 14.04 | ✅ Works | f14bae3 | Installs from the network installer's CD over the RTL8139 network card, starts from the hard disk to a text login, uses 1 GB of memory and turns the PC off. Tried with the emulated Pentium III and SVGA. A desktop and sound have not been tested |
| Tiny Core Linux 15 | ✅ Works | 0.0.53 | Starts from the CD to the desktop |
| OpenBSD 7.8 | 🟡 Partly | 0.0.53 | The installer starts. An installation has not been tested |
| KolibriOS | ✅ Works | 0.0.53 | Starts from a floppy to the desktop |
| ReactOS 0.4.15 | 🟡 Partly | 0.0.53 | The installer starts from the CD and stops at 92 % of the files, which is a fault in ReactOS |

</div>

**Not tested yet**: MS-DOS 3.3, Windows 95 OSR2, Windows 2000, Small Linux 0.8.1.

## Generic (no limits)

Any processor with any parts. Projects from before there was a choice of motherboard open with it.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 3.3 | ✅ Works | 0.0.39 | Starts from a floppy |
| MS-DOS 6.21 | ✅ Works | 0.0.39 | Starts from a floppy |
| MS-DOS 6.22 | ✅ Works | 0.0.39 | Installs from its floppies and starts from the hard disk. HIMEM, EMM386 and SMARTDRV work |
| FreeDOS 1.4 | ✅ Works | 0.0.39 | Starts from a floppy or the hard disk |
| Windows 3.1 | ✅ Works | 0.0.39 | Standard and 386 enhanced mode, with the MS-DOS Prompt |
| Windows for Workgroups 3.11 | ✅ Works | 0.0.43 | With the internet through the modem. The network card has not been tested |
| Windows 95 OSR2 | ✅ Works | 0.0.43 | Installs and runs, with sound, modem and 3D card |
| Windows 98 SE | 🟡 Partly | 0.0.46 | The CD starts, and an installed system runs with its own disk driver. Setup has not been tested |
| Windows XP | ✅ Works | 0.0.53 | An installed Professional SP3 runs as a Virtual CPU, and its own driver for the Sound Blaster 16 plays sound. It does not start on another motherboard |
| Small Linux 0.8.1 | ✅ Works | 0.0.39 | Starts from floppies to a shell |
| Debian 8 | 🟡 Partly | 0.0.53 | The installer starts from the CD. An installation has not been tested |
| Tiny Core Linux 15 | ✅ Works | 0.0.50 | Starts from the CD to the desktop, with SVGA. The network card was tried in 0.0.46 |
| OpenBSD 7.8 | 🟡 Partly | 0.0.46 | The installer starts. An installation has not been tested |
| KolibriOS | ✅ Works | 0.0.46 | Starts from a floppy or the CD |
| ReactOS 0.4.15 | ❌ Does not start | 0.0.46 | Needs disks with DMA. Use a motherboard with PCI |

</div>

**Not tested yet**: Windows 2000, Ubuntu 14.04.

Settings and known limitations are on the page about [the PC](../user/systems/pc.md), and the guide shows how to [install Windows 95 and 3.1](../guides/windows-95-3.1-emulator.md).

---
title: "Operating Systems"
seo_title: "Operating Systems That Run on the PC | Hemulator"
description: "Which versions of DOS, Windows, Linux and other operating systems run in Hemulator's PC emulator, for each PC type from XT to Pentium."
parent: "Game Compatibility"
nav_order: 25
edit_url: ""
---

<!-- Written by .github/scripts/os_reports.py from docs/os-reports.json. Do not edit. -->

# Operating Systems on the PC

What runs depends on the [PC type](../user/systems/pc.md#machine-type), which is chosen in **File → New PC...** and **View → Machine**. Choose it before you install: an installed system may not start on another type.

**[Report an operating system](https://github.com/Hexagon/hemulator/issues/new?template=os_report.yml)**, also when it runs well. Reports of problems [stay open](https://github.com/Hexagon/hemulator/issues?q=is%3Aissue+is%3Aopen+label%3A%22os+report%22) until they are solved.

## Overview

<div class="os-overview">

| Operating system | XT | AT | 486 with PCI | Pentium with PCI | Pentium with ACPI | Pentium with 440FX | Unrestricted |
|---|:---:|:---:|:---:|:---:|:---:|:---:|:---:|
| **MS-DOS 3.3** | ? | ? | ? | ? | ? | ? | ✅ |
| **MS-DOS 6.21** | ? | ? | ? | ? | ? | ? | ✅ |
| **MS-DOS 6.22** | ✅ | ✅ | ✅ | ✅ | ✅ | ? | ✅ |
| **FreeDOS 1.4** | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| **Windows 3.1** | – | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| **Windows for Workgroups 3.11** | – | ? | ? | ? | ? | ? | ✅ |
| **Windows 95 OSR2** | – | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| **Windows 98 SE** | – | – | ? | ? | ? | ? | 🟡 |
| **Windows 2000** | – | – | – | ? | ? | ? | ? |
| **Windows XP** | – | – | – | ? | ? | ? | ? |
| **Small Linux 0.8.1** | – | ? | ? | ? | ? | ? | ✅ |
| **Debian 8** | – | – | – | ? | ✅ | ? | ? |
| **Tiny Core Linux 15** | – | – | ✅ | ✅ | ✅ | ✅ | 🟡 |
| **OpenBSD 7.8** | – | – | 🟡 | 🟡 | 🟡 | ? | 🟡 |
| **KolibriOS** | – | ? | ✅ | ✅ | ✅ | ? | ✅ |
| **ReactOS 0.4.15** | – | – | – | 🟡 | 🟡 | ? | ❌ |

</div>

✅ works · 🟡 runs, with problems or only partly tested · ❌ does not start · ? not tested yet · – needs a newer PC than this type

**Version** below is the first version with that result, or the one in the newest report.

## XT

8086 to 80188 and up to 640 KB of memory, for DOS.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.22 | ✅ Works | 0.0.46 | Installs from its floppies and starts from the hard disk |
| FreeDOS 1.4 | ✅ Works | 0.0.46 | Starts from a floppy |

</div>

**Not tested yet**: MS-DOS 3.3, MS-DOS 6.21.

**Needs a newer PC**: Windows 3.1 (a 286), Windows for Workgroups 3.11 (a 386), Windows 95 OSR2 (a 386), Windows 98 SE (a 486), Windows 2000 (a Pentium), Windows XP (a Pentium), Small Linux 0.8.1 (a 386), Debian 8 (a Pentium), Tiny Core Linux 15 (a 486), OpenBSD 7.8 (a 486), KolibriOS (a 386), ReactOS 0.4.15 (a Pentium).

## AT

80286 or 80386 and up to 16 MB of memory. It cannot start from a CD.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.22 | ✅ Works | 0.0.46 | Installs from its floppies and starts from the hard disk. Runs Windows 3.1 |
| FreeDOS 1.4 | ✅ Works | 0.0.46 | Starts from a floppy |
| Windows 3.1 | ✅ Works | 0.0.46 | 386 enhanced mode, with the MS-DOS Prompt |
| Windows 95 OSR2 | ✅ Works | 0.0.47 | Installs and starts to the desktop on an 80386 with 16 MB and VGA |

</div>

**Not tested yet**: MS-DOS 3.3, MS-DOS 6.21, Windows for Workgroups 3.11, Small Linux 0.8.1, KolibriOS.

**Needs a newer PC**: Windows 98 SE (a 486), Windows 2000 (a Pentium), Windows XP (a Pentium), Debian 8 (a Pentium), Tiny Core Linux 15 (a 486), OpenBSD 7.8 (a 486), ReactOS 0.4.15 (a Pentium).

## 486 with PCI

486 and up to 64 MB of memory. The presets for Windows 3.1 and Windows 95 use it.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.22 | ✅ Works | 0.0.46 | Starts from the hard disk and runs Windows 3.1 |
| FreeDOS 1.4 | ✅ Works | 0.0.46 | Starts from a floppy |
| Windows 3.1 | ✅ Works | 0.0.46 | 386 enhanced mode, with the MS-DOS Prompt |
| Windows 95 OSR2 | ✅ Works | 0.0.47 | Installs and starts to the desktop, with SVGA |
| Tiny Core Linux 15 | ✅ Works | 0.0.46 | Starts from the CD |
| OpenBSD 7.8 | 🟡 Partly | 0.0.46 | The installer starts. An installation has not been tested |
| KolibriOS | ✅ Works | 0.0.46 | Starts from a floppy or the CD |

</div>

**Not tested yet**: MS-DOS 3.3, MS-DOS 6.21, Windows for Workgroups 3.11, Windows 98 SE, Small Linux 0.8.1.

**Needs a newer PC**: Windows 2000 (a Pentium), Windows XP (a Pentium), Debian 8 (a Pentium), ReactOS 0.4.15 (a Pentium).

## Pentium with PCI

Pentium or Pentium MMX and up to 128 MB of memory.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.22 | ✅ Works | 0.0.46 | Starts from the hard disk and runs Windows 3.1 |
| FreeDOS 1.4 | ✅ Works | 0.0.46 | Starts from a floppy |
| Windows 3.1 | ✅ Works | 0.0.46 | 386 enhanced mode, with the MS-DOS Prompt |
| Windows 95 OSR2 | ✅ Works | 0.0.46 | Installs and runs, with sound, modem and 3D card |
| Tiny Core Linux 15 | ✅ Works | 0.0.46 | Desktop from the CD, with network card. Turning the PC off needs the boot option `apm=power-off` |
| OpenBSD 7.8 | 🟡 Partly | 0.0.46 | The installer starts. An installation has not been tested |
| KolibriOS | ✅ Works | 0.0.46 | Starts from a floppy or the CD |
| ReactOS 0.4.15 | 🟡 Partly | 0.0.46 | Installs from the CD, but the installer can stop at 91 %, which is a fault in ReactOS |

</div>

**Not tested yet**: MS-DOS 3.3, MS-DOS 6.21, Windows for Workgroups 3.11, Windows 98 SE, Windows 2000, Windows XP, Small Linux 0.8.1, Debian 8.

## Pentium with ACPI

Pentium or Pentium MMX and up to 256 MB of memory. The type for the newest systems.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| MS-DOS 6.22 | ✅ Works | 0.0.46 | Starts from the hard disk and runs Windows 3.1 |
| FreeDOS 1.4 | ✅ Works | 0.0.46 | Starts from a floppy |
| Windows 3.1 | ✅ Works | 0.0.46 | 386 enhanced mode, with the MS-DOS Prompt |
| Windows 95 OSR2 | ✅ Works | 0.0.46 | A new installation works. One that is moved here from another type needs a [repair](../guides/windows-95-3.1-emulator.md#drive-c-became-slow-in-windows-95) |
| Debian 8 | ✅ Works | 0.0.46 | Installs from the CD, starts from the hard disk and turns the PC off |
| Tiny Core Linux 15 | ✅ Works | 0.0.46 | Starts from the CD or the hard disk, with network card, and turns the PC off |
| OpenBSD 7.8 | 🟡 Partly | 0.0.46 | The installer starts. An installation has not been tested |
| KolibriOS | ✅ Works | 0.0.46 | Starts from a floppy or the CD |
| ReactOS 0.4.15 | 🟡 Partly | 0.0.46 | Installs from the CD, but the installer can stop at 91 %, which is a fault in ReactOS. An installed system starts, with SVGA |

</div>

**Not tested yet**: MS-DOS 3.3, MS-DOS 6.21, Windows for Workgroups 3.11, Windows 98 SE, Windows 2000, Windows XP, Small Linux 0.8.1.

## Pentium with 440FX

Pentium or Pentium MMX, up to 256 MB of memory and SVGA. The type for SeaBIOS instead of the built-in BIOS.

<div class="os-list">

| Operating system | Result | Version | Notes |
|---|---|---|---|
| FreeDOS 1.4 | ✅ Works | 0.0.48 | Starts from a floppy, also with SeaBIOS |
| Windows 3.1 | ✅ Works | 0.0.48 | With SeaBIOS. An installation from another type starts to the Program Manager |
| Windows 95 OSR2 | ✅ Works | 0.0.48 | With SeaBIOS. An installation from another type starts to the desktop and asks for the driver of the new disk controller. A new installation has not been tested |
| Tiny Core Linux 15 | ✅ Works | 0.0.48 | With the network card, also with SeaBIOS: desktop from the CD |

</div>

**Not tested yet**: MS-DOS 3.3, MS-DOS 6.21, MS-DOS 6.22, Windows for Workgroups 3.11, Windows 98 SE, Windows 2000, Windows XP, Small Linux 0.8.1, Debian 8, OpenBSD 7.8, KolibriOS, ReactOS 0.4.15.

## Unrestricted

Any processor with any parts. Projects from before there were PC types open with it.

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
| Small Linux 0.8.1 | ✅ Works | 0.0.39 | Starts from floppies to a shell |
| Tiny Core Linux 15 | 🟡 Partly | 0.0.46 | Starts from the CD to a command prompt, with network card. The desktop needs one of the types with PCI |
| OpenBSD 7.8 | 🟡 Partly | 0.0.46 | The installer starts. An installation has not been tested |
| KolibriOS | ✅ Works | 0.0.46 | Starts from a floppy or the CD |
| ReactOS 0.4.15 | ❌ Does not start | 0.0.46 | Needs disks with DMA. Use one of the types with PCI |

</div>

**Not tested yet**: Windows 2000, Windows XP, Debian 8.

Settings and known limitations are on the page about [the PC](../user/systems/pc.md), and the guide shows how to [install Windows 95 and 3.1](../guides/windows-95-3.1-emulator.md).

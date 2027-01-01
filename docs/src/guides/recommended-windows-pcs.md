---
title: "Recommended PCs for Windows"
seo_title: "Run Windows XP, 98 and 95 with 3D in an Emulator"
description: "Which emulated PC to choose in Hemulator for Windows XP with a GeForce 3, and for Windows 98 and 95 with a Voodoo3: settings, drivers and steps."
parent: "Guides"
nav_order: 2
---

# Recommended PCs for Windows XP, 98 and 95

These are the settings that we have tried and recommend. You need your own Windows CD and product key, as Microsoft still owns Windows.

| | Windows XP with 3D | Windows 98 SE with 3D | Windows 95 with 3D |
|---|---|---|---|
| **Motherboard** | 440BX (Pentium II and III, AGP) | 440BX (Pentium II and III, AGP) | 430VX (Pentium) |
| **Processor** | Pentium III, as Virtual CPU | Pentium II, as Virtual CPU | Pentium MMX |
| **Memory** | 512 MB | 128 MB | 64 MB |
| **Video adapter** | GeForce 3 | Voodoo3 | Voodoo3 |
| **3D card** | None | The Voodoo3 is one | The Voodoo3 is one |
| **Sound card** | Sound Blaster 16 | Sound Blaster 16 | Sound Blaster 16 |
| **Hard disk** | 4 GB or more | 2 GB or more | 504 MB or more |
| **3D driver** | Comes with Windows XP | 3dfx driver kit 1.02.18 | 3dfx driver kit 1.02.18 |
| **DirectX** | Comes with Windows XP | Comes with Windows 98 SE | DirectX 7 |

The PCs for Windows XP and 98 need Hemulator 0.0.53 or later. Everything is in **View → Machine**. Keep a copy of the hard disk image before you change the hardware of an installed Windows.

The **Virtual CPU** lets the processor of your own computer run Windows, which is much faster. It needs 64-bit Windows on your computer, and **Windows Hypervisor Platform** turned on: see [Virtual CPU](../user/systems/pc.md#virtual-cpu). Without it, an emulated Pentium MMX is the better choice, as a Pentium II or III needs a faster computer. Use it with the motherboard **430TX (Pentium, ACPI)** and 256 MB for Windows XP, and with **430VX (Pentium)** and 128 MB for Windows 98. Everything works in the same way, but slower.

## Drivers

Hemulator has no drivers for Windows. These are the ones that we have tried. The links go to copies at the Internet Archive, which is not ours.

| Windows | Card | Driver |
|---|---|---|
| **XP** | GeForce 3 | The one in Windows XP, installed by itself |
| **XP** | Voodoo3 | The one in Windows XP, installed by itself: desktop and Direct3D, but no Glide |
| **XP** | Voodoo3, for Glide | [3dfx's driver for Windows 2000](https://archive.org/details/voodoo33500driverswin2k) |
| **98 SE** | Voodoo3 | [Voodoo3 driver kit 1.02.18](https://archive.org/details/voodoo3windows9xdriverkitversion1.02.18) |
| **95** | Voodoo3 | The same [driver kit 1.02.18](https://archive.org/details/voodoo3windows9xdriverkitversion1.02.18), and then [DirectX 7](https://archive.org/details/7.0-directx-7) |

To get them into Windows, put the unpacked files in a folder and use it as [drive D:](windows-95-3.1-emulator.md#get-files-into-windows). Windows XP with a CD drive may call it E:.

## Windows XP with 3D

The GeForce 3 is the card to choose. Windows XP has a driver for it, so there is nothing to download, and it has Direct3D 7, 8 and 9 with vertex and pixel shaders.

1. **Make the PC**: choose **File → New PC...** and **Pentium III PC**, which has the right motherboard, 512 MB of memory and a hard disk of 16 GB. Choose the image of your Windows XP CD as the CD-ROM, and press **Create and Start...**.
2. **Choose Virtual CPU** in the list of processors in **View → Machine** before you install. Press **Apply and restart**.
3. **Install Windows XP** from the CD, and let it start to the desktop. Shut it down.
4. **Change the video adapter** to **GeForce 3**, and press **Apply and restart**. Windows XP finds the card and installs its own driver.
5. **Choose the size of the picture**: right-click the desktop, and choose **Properties → Settings**. 1024x768 with the highest color quality (32 bit) is a good start.
6. **Test it**: choose **Start → Run**, type `dxdiag`, and use the buttons on the **Display** tab.

Good to know:

- We have tried Windows XP Professional SP3. It was installed on the motherboard 430TX with the SVGA adapter, and then moved to this PC. Setup on this PC, with the GeForce 3 from the start, has been tried as far as the license agreement. The steps above, with SVGA first, have been tried on the 430TX but not on this PC
- If you move an installed Windows XP to this PC, wait until it has found its new parts and asks for a restart. If the picture turns black and stays so, choose **Emulation → Reset**
- The tests of DirectDraw and Direct3D in `dxdiag` pass. Games have not been tried systematically
- Keep the driver that comes with Windows XP. Those from NVIDIA have not been tried
- Your computer draws the 3D with its processor or its [graphics card](../user/systems/pc.md#3d-card). If a game is slow, choose a smaller picture in it
- A PC with a hard disk of 2 GB or more [cannot save states](../user/save-states.md). Shut Windows down instead

### Glide in Windows XP

Glide is the 3D interface of 3dfx, which some games from 1996 to 2000 need. Choose the **Voodoo3** instead of the GeForce 3 for them. It has Direct3D too, but no shaders.

1. **Change the video adapter** to **Voodoo3**, and press **Apply and restart**. Windows XP installs its own driver, and the desktop and Direct3D work.
2. **Run `install.exe`** in the folder of 3dfx's driver for Windows 2000. Choose **Continue Anyway** when Windows XP says that it has not been tested, and **Yes** when it asks whether to replace a newer file.
3. **Restart Windows XP.** Glide programs then work.

We have tried this on the motherboard 430TX, not yet on the 440BX.

## Windows 98 SE with 3D

The **Voodoo3** is one card for both the desktop and 3D, with Direct3D and Glide.

1. **Make the PC** with the preset **Pentium II PC**, which has the right motherboard, 128 MB of memory and a hard disk of 4 GB. Choose the image of your Windows 98 CD as the CD-ROM. Choose **Virtual CPU** in the list of processors in **View → Machine** before you install.
2. **Install Windows 98** from its CD, and let it start to the desktop. If the PC starts from the CD again after the first part of Setup, choose **Hard disk, then floppy, then CD** under **Start from**. Shut Windows down when it is done.
3. **Put the driver kit**, unpacked, in the folder that is drive D:.
4. **Change the video adapter** to **Voodoo3**, and press **Apply and restart**. Windows finds a **Standard PCI Graphics Adapter (VGA)**, and asks for a driver.
5. **Give it the folder `driver`** of the kit, and choose **3dfx Voodoo3**. If it asks whether to keep a newer file, choose **Yes**. Restart when it asks.
6. **Choose the picture** under **Control Panel → Display → Settings**. 1024x768 with High Color (16 bit) is a good start, as 3D on this card has 16-bit color. True Color (32 bit) works too, after a restart.
7. **Test it**: choose **Start → Run**, type `dxdiag`, and use the buttons on the **Display** tab.

Good to know:

- We have tried it on an installed Windows 98 SE, which was moved to this PC from the motherboard 430VX. Setup on this PC, with the Voodoo3 from the start, has been tried as far as the license agreement. The steps above, with SVGA first, have not been tried on this PC
- The tests of DirectDraw and Direct3D in `dxdiag` pass with the DirectX 6.1 that comes with Windows 98 SE, and 3dfx's Glide test programs run. Games have not been tried
- On the laptop where we tried it, Glide programs ran about 1.6 times as fast with the Virtual CPU as with the emulated processor

Without 3D, keep the SVGA adapter: Windows 98 has a driver for it.

## Windows 95 with 3D

The **Voodoo3** is one card for both the desktop and 3D. It works with Direct3D and Glide, in a window and in full screen, and has a desktop in up to 1024x768 with 32-bit color. Choose the preset **Windows 95 3D**, install Windows, and then follow [Add a 3D Card](windows-95-3.1-emulator.md#voodoo3). Three things are easy to miss:

- It needs 3dfx's [driver kit 1.02.18](https://archive.org/details/voodoo3windows9xdriverkitversion1.02.18)
- Choose **High Color** after you have installed the driver, not before
- [DirectX 7](https://archive.org/details/7.0-directx-7) has to be installed for Direct3D

Without 3D, the preset **Windows 95** with a 486 and SVGA is enough, and does not need a fast computer. We have not tried the Virtual CPU with Windows 95.

Which other systems run on each motherboard is in the [list of operating systems](../compatibility/operating-systems.md).

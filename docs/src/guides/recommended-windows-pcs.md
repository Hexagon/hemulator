---
title: "Recommended PCs for Windows"
seo_title: "Run Windows XP, 98 and 95 with 3D in an Emulator"
description: "Which emulated PC to choose in Hemulator for Windows XP with a GeForce 3, Windows 98, and Windows 95 with a Voodoo3: settings and steps."
parent: "Guides"
nav_order: 2
---

# Recommended PCs for Windows XP, 98 and 95

These are the settings that we have tried and recommend. You need your own Windows CD and product key, as Microsoft still owns Windows.

| | Windows XP with 3D | Windows 98 SE | Windows 95 with 3D |
|---|---|---|---|
| **Motherboard** | 430TX (Pentium, ACPI) | 430VX (Pentium) | 430VX (Pentium) |
| **Processor** | Pentium MMX, as Virtual CPU | Pentium MMX, as Virtual CPU | Pentium MMX |
| **Memory** | 256 MB | 128 MB | 64 MB |
| **Video adapter** | GeForce 3 | SVGA | Voodoo3 |
| **3D card** | None | None | The Voodoo3 is one |
| **Sound card** | Sound Blaster 16 | Sound Blaster 16 | Sound Blaster 16 |
| **Hard disk** | 4 GB or more | 2 GB or more | 504 MB or more |
| **3D driver** | Comes with Windows XP | – | From 3dfx, not included |

Everything is in **View → Machine**. Keep a copy of the hard disk image before you change the hardware of an installed Windows.

The **Virtual CPU** lets the processor of your own computer run Windows, which is much faster. It needs 64-bit Windows on your computer, and **Windows Hypervisor Platform** turned on: see [Virtual CPU](../user/systems/pc.md#virtual-cpu). Without it, choose the emulated Pentium MMX. Everything works in the same way, but slower.

## Windows XP with 3D

The GeForce 3 is the card to choose. Windows XP has a driver for it, so there is nothing to download, and it has Direct3D 7, 8 and 9 with vertex and pixel shaders.

1. **Make the PC**: choose **File → New PC...** and **Pentium II PC**, which has a hard disk of 4 GB. Choose the image of your Windows XP CD as the CD-ROM, and press **Create and Start...**.
2. **Change the hardware** in **View → Machine** before you install: the motherboard **430TX (Pentium, ACPI)**, the processor **Pentium MMX**, 256 MB of memory, and the video adapter **SVGA**. Then choose **Virtual CPU** in the list of processors. Press **Apply and restart**.
3. **Install Windows XP** from the CD, and let it start to the desktop. Shut it down.
4. **Change the video adapter** to **GeForce 3**, and press **Apply and restart**. Windows XP finds the card and installs its own driver.
5. **Choose the size of the picture**: right-click the desktop, and choose **Properties → Settings**. 1024x768 with the highest color quality (32 bit) is a good start.
6. **Test it**: choose **Start → Run**, type `dxdiag`, and use the buttons on the **Display** tab.

Good to know:

- We have installed Windows XP Professional SP3 with the SVGA adapter, and then changed to the GeForce 3. Setup with the GeForce 3 from the start has not been tried
- The tests of DirectDraw and Direct3D in `dxdiag` pass. Games have not been tried systematically
- Keep the driver that comes with Windows XP. Those from NVIDIA have not been tried
- The processor of your computer draws the 3D. If a game is slow, choose a smaller picture in it
- A PC with a hard disk of 2 GB or more [cannot save states](../user/save-states.md). Shut Windows down instead

## Windows 98 SE

Choose SVGA and Sound Blaster 16: Windows 98 has drivers for both. The preset **Windows 95 3D** has the right motherboard. Before you install, change the memory to 128 MB and the 3D card to **None**, and choose a hard disk of 2 GB or more in the New PC guide. Windows 98 starts Setup from its CD.

For 3D, the **Voodoo3** is the card that should fit best, but neither it nor the other 3dfx cards have been tried in Windows 98 yet.

## Windows 95 with 3D

The **Voodoo3** is one card for both the desktop and 3D. It works with Direct3D and Glide, in a window and in full screen, and has a desktop in up to 1024x768 with 32-bit color. Choose the preset **Windows 95 3D**, install Windows, and then follow [Add a 3D Card](windows-95-3.1-emulator.md#voodoo3). Three things are easy to miss:

- It needs 3dfx's driver kit 1.02.18 for Windows 95
- Choose **High Color** after you have installed the driver, not before
- DirectX 7 has to be installed for Direct3D

Without 3D, the preset **Windows 95** with a 486 and SVGA is enough, and does not need a fast computer. We have not tried the Virtual CPU with Windows 95.

Which other systems run on each motherboard is in the [list of operating systems](../compatibility/operating-systems.md).

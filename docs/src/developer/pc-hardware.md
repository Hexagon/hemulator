---
title: "PC Hardware and 3D Plan"
seo_title: "PC Emulation Plan: Hardware for Each Era and 3D Graphics"
description: "Which PC hardware Hemulator emulates for each era, from DOS to Windows 11, where emulation ends and virtualization begins, and how 3D is drawn."
parent: "Developer Manual"
nav_order: 5
---

# PC Hardware and 3D Plan

Hemulator does not try to emulate every PC part. It has **one recommended PC for each era**, and those should be stable. This page says which ones, and how 3D graphics is done from the first 3dfx cards to today. Much of it is not built yet: the [tracking issue](https://github.com/Hexagon/hemulator/issues/1263) has the order and the state.

To choose a PC to use today, see [Recommended PCs for Windows](../guides/recommended-windows-pcs.md) instead.

## Rules

1. **Start from the recommended PC.** New hardware is added when the recommended PC of an era needs it, not because it existed
2. **Exceptions need a program.** A part outside the table is added when a named game or program needs it and does not work well with what is there. The issue says which program, and what was tried first
3. **Stability before hardware.** Faults in the recommended PCs come before new parts. A part is done when the operating system installs, starts, shuts down, and runs 3D and sound with it, not when its driver loads
4. **The settings stay small.** A preset is a recommended PC. A new part must not give combinations that cannot work, and a setting that follows from another is not a setting
5. **Nothing is taken away.** Projects that use other parts keep working

## Recommended PC for each era

"Works" has been tried. "Goal" is the PC that the era should end up with. The guide recommends only what works, so a goal moves there when it has been tried at least as well as what it replaces.

| Era | Works today | Goal | Exceptions |
|---|---|---|---|
| **DOS, 1981–1987** | IBM XT, 8088, 640 KB, CGA | The same | IBM AT with EGA, and MDA or Hercules, for programs that need them |
| **DOS and Windows 3.1, 1988–1995** | 420ZX, 486DX2, 16 MB, VGA, Sound Blaster 16 | The same | A slower processor for games that run too fast. Gravis UltraSound for programs made for it |
| **Windows 95, 1995–1997** | 430VX, Pentium MMX, 64 MB, Voodoo3, Sound Blaster 16 | The same | Voodoo or Voodoo2 for Glide games that need the older cards. 486 and SVGA without 3D |
| **Windows 98, 1998–2000** | 440BX, Pentium II as Virtual CPU, 128 MB, Voodoo3, Sound Blaster 16: an installed system runs, and Setup reaches the license agreement. With the emulated processor: 430VX, Pentium MMX | 440BX, Pentium II, 128 MB, Voodoo3 | The PCI sound card for programs that need it |
| **Windows XP, 2001–2003** | 440BX, Pentium III as Virtual CPU, 512 MB, GeForce 3: an installed system runs, and Setup reaches the license agreement. A whole installation: 430TX, Pentium MMX as Virtual CPU, 256 MB | 440BX, Pentium III as Virtual CPU, 512 MB, GeForce 3 | Voodoo3 for Glide |
| **Windows XP, 2004–2007** | – | The same PC, with 1 GB and a GeForce 6800 | SSE2, if a program refuses to start without it |
| **Windows Vista and 7** | – | No PC of its own. To be tried on the last Windows XP PC | More than one core, 64 bits or more memory, if a program needs it |
| **Windows 10 and 11, Linux of today** | – | The processor of your own computer, 4 cores, 8 GB, a virtual disk and a virtual graphics card | A real graphics card, on Linux |

Not planned: a Pentium 4 motherboard, other graphics cards of the same years, two graphics cards together, and cards for DirectX 10 and later.

## Where emulation ends

| | Processor | 3D |
|---|---|---|
| **Until about 2000** | Emulated | Emulated 3dfx card |
| **Windows XP** | Virtual CPU where the computer has it, otherwise emulated | Emulated NVIDIA card |
| **Windows 10 and 11, Linux of today** | Always virtual | Virtual card, or a real one |

An emulated processor is right for old programs, which expect a certain speed. It reaches a few hundred MHz, and games for Windows XP from about 2002 on ask for 1 to 2 GHz. A virtual processor solves that without more emulated processors.

## How 3D is done

### Until DirectX 9: an emulated card

The card is emulated down to its registers, so the original driver runs, and no driver of our own has to be installed.

- **Voodoo3** up to Windows 98, **GeForce 3** for DirectX 8, and **GeForce 6800** for DirectX 9. The GeForce 6800 is built on the GeForce 3, and is **the last card that we emulate**
- **The graphics card of your computer draws.** The emulated card reads the commands of the guest, and turns triangles, textures and shader programs into work for the host. The processor can always draw the same picture: it is the fallback, and what the tests compare with
- The order is the 3dfx cards, then the GeForce 3, then the GeForce 6800. If DirectX 8 is not fast enough this way, DirectX 9 will not be either, so the speed of the GeForce 3 is measured before the next card is made

### DirectX 10 and later: a virtual card

There is no card to emulate here. Those from DirectX 10 on are many times larger to emulate, and their programs need close to the full speed of the host's card. Instead the guest gets a **virtual card** (virtio-gpu). Its driver in the guest sends the drawing as Vulkan commands, and the graphics card of the host runs them.

| Guest | State of the driver, January 2027 |
|---|---|
| **Linux** | Part of Linux and Mesa, for OpenGL and Vulkan |
| **Windows 10 and 11** | Several free projects with DirectX 9 to 12 and Vulkan, such as [viogpu-wddm](https://github.com/utmapp/viogpu-wddm) and [Venera](https://github.com/xddxdd/Venera). All are experimental, and Windows has to be in test mode to load them |
| **Windows 7 and older** | None that we know of. They use the emulated cards |

Linux guests therefore come first. Windows guests get a plain display until a driver can be installed without test mode. We do not write a driver for Windows.

What is open: the part on the host that runs the commands is made for Linux. Whether it can work on a Windows host is the first thing to find out. Commands from a guest are also data from a stranger, and must not be able to harm the host.

### A real card

Only a real graphics card gives full speed. That works **on Linux hosts**, with a card that the host can do without (VFIO). Microsoft [does not support it](https://learn.microsoft.com/en-us/troubleshoot/windows-server/virtualization/troubleshoot-hyper-v-gpu-assignment-partitioning-passthrough-issues) with Windows 10 or 11 as the host, neither handing over a card nor sharing it, so there the virtual card is the only way.

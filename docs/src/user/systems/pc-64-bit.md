---
title: "PC (64-bit)"
seo_title: "64-bit PC with UEFI: a Virtual Machine in Hemulator"
description: "The 64-bit PC in Hemulator runs Windows 10 and Linux of today in a virtual machine with UEFI: what it needs, cores, memory, disk, discs and known limitations."
parent: "Supported Systems"
nav_order: 19
---

# PC (64-bit)

**Status**: 🚧 In Development

A PC of today, for 64-bit systems that start with UEFI. The processor of your own computer runs them, in a virtual machine. For DOS and for Windows up to XP, use the [PC](pc.md): that one has the hardware and the speed that they expect.

## What You Need

- 64-bit Windows or Linux, on a processor from Intel or AMD
- Virtualization, turned on in the BIOS of your computer
- On Windows, the feature **Windows Hypervisor Platform**, under **Turn Windows features on or off**
- On Linux, access to `/dev/kvm`. On most distributions, `sudo usermod -aG kvm $USER` gives it from the next time you log in

It does not run on Arm computers, and there is no emulated processor to use instead.

## Install a System

1. Choose **File → New PC...** and then **Windows 10** or **Modern Linux**. They are the same PC
2. Choose the size of the hard disk. Its file is small at first and grows with what you install
3. Choose the `.iso` of the system as the **DVD or CD**
4. Press **Create and Start...**. The PC starts from the disc when nothing is on the hard disk. The disc of Windows asks for a key first: **Press any key to boot from CD or DVD**. Press one within a few seconds, and only this first time
5. When the system is installed, let it restart. If the disc starts again, eject it under **Mount Points** and choose **Emulation → Reset**

Windows 10 has to be the 64-bit edition. It has drivers for all that is in this PC, so nothing else is needed.

Take the ordinary edition of a Linux. Small ones for servers in a cloud can lack the driver for the screen, such as the "virt" edition of Alpine: they run, but the picture stands still.

To start from a disc again later, press Escape right after a reset, and choose it in the Boot Manager.

## Files

- **Hard Disk**: raw images, such as `.img`. What the system writes goes to the file while it runs
- **CD/DVD Drive**: `.iso`
- **UEFI Settings**, which say what to start. Hemulator keeps them in a file with the name of the hard disk and `.nvram` at the end. Move the two together

## BIOS

None is needed. The free UEFI [EDK2](https://github.com/tianocore/edk2) is built in.

## Settings

Only these two, under **View → Machine**. They restart the PC.

- **Cores**: 4 from the start
- **Memory**: 8 GB from the start

A project can be opened on a smaller computer. The PC then gets as many cores as there are, and at most half of the memory, and the status bar says so.

## Network

The PC has a network card that reaches the internet through your computer, with nothing to set up. It does not reach your computer itself or the others at home, and they do not reach the PC.

## Picture

A plain screen of up to 1024x768 without acceleration. It is made for installing and for the desktop, and **not for games or other 3D**.

## Pausing and Turning Off

The system stands still while Hemulator is paused. Shut it down from within, or with **Emulation → Press Power Button**, which asks the system to do so: closing Hemulator is like pulling the plug. The button does nothing until a system listens to it. **Emulation → Reset** turns it on.

## Known Limitations

- No sound and no 3D yet
- Windows 11 refuses to install, as it needs Secure Boot and a TPM, which are missing
- No save states
- On Windows, one PC at a time can use the virtualization, also counting a PC with the [Virtual CPU](pc.md#virtual-cpu)
- The speed of the processor cannot be changed

## Controls

The keyboard goes to the PC while it has the focus. The pointer follows that of your computer, without capturing it. See [Controls](../controls.md).

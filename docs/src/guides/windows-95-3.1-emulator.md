---
title: "Windows 95 and 3.1"
seo_title: "Run Windows 95 and 3.1 in an Emulator, No BIOS Files"
description: "Install Windows 95 or Windows 3.1 on an emulated 386 PC in Hemulator. The BIOS is built in, so you only need your own Windows and DOS disks."
parent: "Guides"
nav_order: 1
url: /guides/windows-95-3.1-emulator/ # the dot would otherwise become a hyphen
---

# Run Windows 95 and Windows 3.1 in an Emulator

Hemulator has a PC emulator with its own BIOS and VGA BIOS built in. There are no ROM files to find: you need the program and your own Windows and DOS disks.

![The Windows 95 desktop running in Hemulator](/img/windows-95-desktop.png)

*Microsoft Windows 95 screenshot [used with permission from Microsoft](https://www.microsoft.com/en-us/legal/intellectualproperty/copyright/permissions).*

## What to Expect

**Works**: Windows 95 OSR2 Setup and the desktop, Windows 3.1 in standard and 386 enhanced mode with the MS-DOS Prompt, MS-DOS 6.22, FreeDOS, a serial mouse, 16-color VGA, Super VGA, Sound Blaster 16, a gamepad as joystick, DirectX games, 3D with an emulated 3dfx Voodoo or Voodoo2, and national keyboard layouts.

**Does not work yet**: networking. DOS and Windows games have not been tested systematically. If you mainly want to play games from this era, DOSBox-X, 86Box or PCem fit better today.

## What You Need

- [Hemulator](../download.md) for Windows or Linux
- For Windows 95: the `WIN95` folder from your Windows 95 CD, and an image of a Windows 95 boot floppy with `HIMEM.SYS`
- For Windows 3.1: images of your MS-DOS 6.22 and Windows 3.1 floppies

Microsoft still owns both products, so use disks and product keys that you have a license for. They are not included with Hemulator.

## Set Up the PC

Windows 95 needs a 386, and both versions should have VGA and some extended memory. The easiest way is a project file. Save this as `windows.hemu`:

```json
{
  "version": 1,
  "system": "pc",
  "mounts": {
    "FloppyA": "boot.img",
    "HardDrive": "hdd.img"
  },
  "boot_priority": "FloppyFirst",
  "cpu_model": "Intel80386",
  "memory_kb": 16384,
  "video_mode": "VGA"
}
```

For more colors in Windows 95, use `"cpu_model": "Intel80486DX2"` and `"video_mode": "SVGA"`. That is a machine with a PCI bus and a Cirrus Logic GD5446, which Windows 95 has a driver for.

Then create the hard disk in the same folder. It gets a partition and a FAT16 file system, so it is ready as C: at once:

```bash
hemu --create-blank-disk hdd.img 504m
```

Put your floppy image next to it as `boot.img`, and open the project with **File → Open Project**. The hardware can also be changed in **View → Machine**.

For games, add `"sound_card": "SoundBlaster16"` and use 32 MB of memory (`"memory_kb": 32768`). `"cpu_model": "IntelPentiumMMX"` is the fastest processor, but it needs a fast computer. Choose the hardware before you install, so that Setup finds it.

## Install Windows 95

Setup runs from the hard disk here, so the boot floppy needs no CD-ROM driver. With an ATAPI driver and `MSCDEX` on the floppy it can also run from the CD, which you mount under **CD-ROM Drive**.

1. **Mount the folder that `WIN95` is in** as drive D:, with **Folder...** next to **Hard Drive D:** under **View → Mount Points**.
2. **Check the boot floppy.** Its `CONFIG.SYS` should load `HIMEM.SYS`. Leave out `EMM386.EXE` and CD-ROM drivers.
3. **Start the PC** from the floppy, copy the files to C: and start Setup:
   ```
   md C:\WIN95
   copy D:\WIN95\*.* C:\WIN95
   C:
   cd \WIN95
   setup /is
   ```
   Windows asks for these files again when you add hardware, so it is good to have them on C:. `/is` skips the ScanDisk check at the start.
4. **Follow Setup.** It takes close to two hours at normal speed. Choose 200% or 400% in the **Emulation** menu if your computer can keep up.
5. **When Setup restarts the PC**, eject the floppy so that it starts from the hard disk. The first start takes several minutes and asks for a time zone and a printer; you can cancel the printer.

## Add a 3D Card

Windows 95 supports the emulated 3dfx cards with 3dfx's own drivers, which are not included.

1. **Install Windows first**, on a machine with SVGA (see above). Shut it down.
2. **Copy the driver** for Windows 95 into a folder in `hdd.img`, and the DirectX setup too.
3. **Choose the card** in **View → Machine → 3D card**, or with `"accelerator": "Voodoo2"` in the project file (`"Voodoo"` is the first model). Press **Apply and restart**.
4. **Windows finds a PCI Multimedia Video Device.** Press **Next**, then **Other Locations...**, and type the folder of the driver. If it asks for a disk, type the same folder again.
5. **Install DirectX** after the restart. The readme of the driver says which version: 5 or later for the Voodoo, and 7 for the last Voodoo2 driver.

Direct3D and Glide programs then use the card in full screen.

## Install Windows 3.1

1. **Install MS-DOS 6.22** from its first floppy. Change disks under **View → Mount Points** when it asks.
2. **Restart from the hard disk**, insert the first Windows floppy, and run `A:\SETUP`.
3. **Start Windows** with `WIN`. `WIN /3` forces 386 enhanced mode and `WIN /S` standard mode.

![Windows 3.1 in 386 enhanced mode in Hemulator](/img/windows-31-enhanced-mode.png)

*Microsoft Windows 3.1 screenshot [used with permission from Microsoft](https://www.microsoft.com/en-us/legal/intellectualproperty/copyright/permissions).*

## Get Files into Windows

Put the files in a folder on your computer, mount it as **Hard Drive D:** with **Folder...** under **View → Mount Points**, and restart Windows. The files are on drive D:, and what you save there in Windows is in the folder. See [Use a Folder as Drive D:](../user/systems/pc.md#use-a-folder-as-drive-d).

## Tips

- **Mouse**: click the screen to capture the mouse, and press **Ctrl+F10** to release it. It is a Microsoft serial mouse on COM1, which both versions of Windows find by themselves.
- **Gamepad**: it is a joystick for the PC. Calibrate it under **Control Panel → Joystick** in Windows 95.
- **Function keys** go to the emulated PC. Hold **Right Ctrl** to use Hemulator's own shortcuts.
- **Keyboard layout**: choose it in Windows Setup. In DOS, load `KEYB`, for example `KEYB SV`. See [National Keyboard Layouts](../user/controls.md#national-keyboard-layouts-pc).
- **Your changes** are written to `hdd.img` within 2 seconds. Shut Windows down before you exit, as on a real PC. Keep a copy of the file after a successful installation.

## If Something Goes Wrong

| Problem | Try |
|---------|-----|
| Setup says that it needs a 386 or better | Check **View → Machine**: choose Intel 80386 and press **Apply and restart** |
| Setup reports too little memory | Set 16 MB in the same place, and check that `HIMEM.SYS` is loaded |
| "No bootable disk" | Check that the floppy image is a boot disk, and that it is mounted as Floppy A: |
| The PC starts Setup again after the restart | Eject the floppy |

Other problems: [report them on GitHub](https://github.com/Hexagon/hemulator/issues/new?template=bug_report.yml). The full list of what the PC emulator supports is in [Supported Systems](../user/systems/pc.md).
